//! Divides layers by what is painted on the surface of an object.
//!
//! Seen from the side, the paint on an outline colours the area nearest to it ([`sides`]). Tops and bottoms are coloured
//! as painted, down through the shell ([`faces`]). Where both apply, tops and bottoms win.

mod faces;
mod sides;

use rslicer_config::enums::FuzzySkin;
use rslicer_geometry::{AreaOps, EPSILON, MultiPolygon, UNITS_PER_MM, mm_to_units_f64};
use rslicer_mesh::Paint;
use rslicer_print::{FlowRole, ObjectContext, RegionId, SliceError};

use super::{Phases, Regions, append, near};
use crate::plate::PrintObject;
use crate::regions::painted_colors;
use crate::snapshot::Part;
use rslicer_model::PartKind;

/// Outlines that were cut apart are merged again if they are this close, in units.
const GAP: f64 = 100.0;
/// Remains thinner than twice this appear where outlines were simplified, and cannot be printed.
const SLIVER: f64 = 50.0;
/// Nothing smaller than this can be printed, in square units.
const MIN_AREA: f64 = 0.01 * UNITS_PER_MM * UNITS_PER_MM;

/// Painted parts and the states to look at.
struct Brush<'a> {
    /// With the index of the part.
    parts: Vec<(usize, &'a Paint)>,
    states: Vec<u8>,
}

impl<'a> Brush<'a> {
    fn new(object: &'a PrintObject, states: Vec<u8>, paint: impl Fn(&Part) -> &Paint) -> Self {
        let solid = object.object.parts.iter().enumerate().filter(|(_, p)| p.kind == PartKind::Solid);
        let parts = solid.map(|(i, p)| (i, paint(p))).filter(|(_, p)| !p.is_empty()).collect();
        Self { parts, states }
    }

    /// Position of a state in `states`.
    fn index(&self, state: u8) -> Option<usize> {
        self.states.iter().position(|s| *s == state)
    }
}

/// The whole outline of each layer, without gaps, details and near-duplicate points that only cause trouble.
fn outlines(phases: &Phases, layers: &[Regions]) -> Result<Vec<MultiPolygon>, SliceError> {
    phases.layers(70..72, layers.iter().collect(), |_, regions: &Regions| {
        let grown: Vec<_> = regions.iter().map(|r| r.offset(GAP)).collect();
        Ok(grown.merged().without_small(MIN_AREA).offset(-GAP).simplify(SLIVER))
    })
}

/// Gives painted areas the filament they are painted with.
// Orca: PrintObjectSlice.cpp::apply_mm_segmentation, MultiMaterialSegmentation.cpp::segmentation_by_painting
pub fn apply_colors(
    phases: &Phases,
    context: &ObjectContext,
    object: &PrintObject,
    layers: Vec<Regions>,
) -> Result<Vec<Regions>, SliceError> {
    let colors = painted_colors(&object.object.parts, context.tools.filament_count());
    if colors.is_empty() {
        return Ok(layers);
    }
    let brush = Brush::new(object, colors, |p| &p.colors);
    let outlines = outlines(phases, &layers)?;
    let mut sides = sides::divide(phases, context, object, &brush, &outlines)?;

    let slicing = &context.config.slicing;
    let (depth, key_depth) =
        (slicing.mmu_segmented_region_max_width, slicing.mmu_segmented_region_interlocking_depth);
    if (depth > 0.0 || key_depth > 0.0) && !slicing.interlocking_beam {
        // Every other layer reaches in deeper, which holds the colours together.
        sides = phases.layers(80..81, sides, |layer, areas| {
            let depth = if layer.0 % 2 == 0 && key_depth != 0.0 { key_depth } else { depth };
            Ok(cut_depth(areas, &outlines[layer.index()], mm_to_units_f64(depth)))
        })?;
    }

    let faces = faces::project(phases, context, object, &brush, &outlines)?;
    let work = layers.into_iter().zip(sides.into_iter().zip(faces)).collect();
    phases.layers(83..84, work, |_, (regions, (sides, faces))| {
        let colors = merge(sides, faces);
        Ok(recolor(regions, |region, k| object.regions.painted(region, brush.states[k]), &colors).0)
    })
}

/// Gives painted areas fuzzy skin. Tells whether that changed anything.
// Orca: PrintObjectSlice.cpp::apply_fuzzy_skin_segmentation,
// MultiMaterialSegmentation.cpp::fuzzy_skin_segmentation_by_painting
pub fn apply_fuzzy_skin(
    phases: &Phases,
    context: &ObjectContext,
    object: &PrintObject,
    layers: Vec<Regions>,
) -> Result<(Vec<Regions>, bool), SliceError> {
    let brush = Brush::new(object, vec![1], |p| &p.fuzzy_skin);
    let is_off = |r: &rslicer_print::RegionContext| r.config.fuzzy.fuzzy_skin == FuzzySkin::Disabled;
    if brush.parts.is_empty() || context.regions.iter().all(is_off) {
        return Ok((layers, false));
    }
    let outlines = outlines(phases, &layers)?;
    let sides = sides::divide(phases, context, object, &brush, &outlines)?;
    // Only outer walls are fuzzy.
    let height = context.config.slicing.layer_height;
    let mut depth = 0.0f64;
    for region in context.region_ids() {
        let role = FlowRole::OuterWall;
        let nozzle = context.tools.nozzle(context.filament(region, role)).diameter;
        let width = context.region(region).walls.outer_wall_line_width;
        let width = role.resolve_width(width, context.config.slicing.line_width, nozzle);
        depth = depth.max(rslicer_print::Flow::new(width, height, nozzle)?.width());
    }
    let work = layers.into_iter().zip(sides).collect();
    let layers = phases.layers(83..84, work, |layer, (regions, sides)| {
        let fuzzy = cut_depth(sides, &outlines[layer.index()], mm_to_units_f64(depth));
        Ok(recolor(regions, |region, _| object.regions.fuzzy(region), &fuzzy))
    })?;
    let changed = layers.iter().any(|(_, changed)| *changed);
    Ok((layers.into_iter().map(|(regions, _)| regions).collect(), changed))
}

// Orca: MultiMaterialSegmentation.cpp::cut_segmented_layers
fn cut_depth(areas: Vec<MultiPolygon>, outline: &MultiPolygon, depth: f64) -> Vec<MultiPolygon> {
    if depth <= 0.0 || areas.iter().all(MultiPolygon::is_empty) {
        return areas;
    }
    let core = outline.offset(-depth);
    areas.into_iter().map(|a| if a.is_empty() { a } else { a.difference(&core) }).collect()
}

/// Areas painted from the side, and tops and bottoms on top of them. The first of `faces` is the unpainted part.
// Orca: MultiMaterialSegmentation.cpp::merge_segmented_layers
fn merge(sides: Vec<MultiPolygon>, faces: Vec<MultiPolygon>) -> Vec<MultiPolygon> {
    if faces.iter().all(MultiPolygon::is_empty) {
        return sides;
    }
    let visible = faces.merged();
    let combine = |(side, face): (MultiPolygon, MultiPolygon)| {
        let mut area = if side.is_empty() { side } else { side.difference(&visible) };
        if area.is_empty() || face.is_empty() {
            append(&mut area, face);
            return area;
        }
        area.extend(face.iter());
        // Takes away the notches that rounding leaves where the two meet.
        area.closed(EPSILON.into())
    };
    sides.into_iter().zip(faces.into_iter().skip(1)).map(combine).collect()
}

/// Moves the painted parts of regions to others. `target` gives the region for each entry of `painted`.
fn recolor(
    regions: Regions,
    target: impl Fn(RegionId, usize) -> Option<RegionId>,
    painted: &[MultiPolygon],
) -> (Regions, bool) {
    if painted.iter().all(MultiPolygon::is_empty) {
        return (regions, false);
    }
    let mut out = vec![MultiPolygon::new(); regions.len()];
    let mut pieces = vec![0; regions.len()];
    let mut changed = false;
    let mut put = |region: RegionId, area: MultiPolygon| {
        if !area.is_empty() {
            pieces[region.index()] += 1;
            append(&mut out[region.index()], area);
        }
    };
    for (i, area) in regions.into_iter().enumerate().filter(|(_, area)| !area.is_empty()) {
        let region = RegionId::from_index(i);
        let mut taken = MultiPolygon::new();
        for (k, paint) in painted.iter().enumerate().filter(|(_, p)| !p.is_empty()) {
            // Paint of the region's own colour stays, and so does what it covers.
            let Some(target) = target(region, k).filter(|t| *t != region) else { continue };
            if near(&area, paint) {
                let stolen = area.intersection(paint);
                changed |= !stolen.is_empty();
                put(target, stolen);
                taken.extend(paint.iter());
            }
        }
        put(region, if taken.is_empty() { area } else { area.difference(&taken).opened(SLIVER) });
    }
    for (region, _) in out.iter_mut().zip(pieces).filter(|(_, pieces)| *pieces > 1) {
        *region = region.closed(GAP);
    }
    (out, changed)
}
