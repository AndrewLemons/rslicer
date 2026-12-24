//! Solid infill behind sloping walls and under tops, so that shells are as thick as asked for everywhere.

use rslicer_config::Step;
use rslicer_config::enums::VerticalShells;
use rslicer_geometry::{
    AreaOps, EPSILON, EPSILON_MM, ExPolygonRef, Join, MultiPolygon, UNITS_PER_MM, mm_to_units_f64,
};
use rslicer_print::{
    IslandLayer, Job, LayerId, Layered, ObjectContext, RegionId, SliceError, SurfaceKind, WallAreas,
};

use super::areas::{LineTable, State, append};
use super::classify::spiral_shell_layers;
use SurfaceKind::{Bottom, BottomBridge, Internal, InternalSolid, Top, Void};

/// What the shells of the layers nearby project from.
struct Projected {
    top: MultiPolygon,
    bottom: MultiPolygon,
    /// Where the layer has infill. Whatever is not infill on a layer nearby needs a shell here.
    infill: MultiPolygon,
}

/// The settings and spacings that shells of regions differ in.
#[derive(Clone, Copy, PartialEq)]
struct Thickness {
    top_layers: i32,
    top: f64,
    bottom_layers: i32,
    bottom: f64,
    outer_spacing: f64,
}

// Orca: PrintObject.cpp::discover_vertical_shells
pub(super) fn vertical_shells(
    job: &Job,
    object: &ObjectContext,
    lines: &LineTable,
    islands: &Layered<IslandLayer>,
    areas: &Layered<WallAreas>,
    exposed: &State,
    fill: &mut State,
) -> Result<(), SliceError> {
    let wanted = |region: RegionId| {
        object.region(region).shells.ensure_vertical_shell_thickness == VerticalShells::All
    };
    if !object.region_ids().any(wanted) {
        return Ok(());
    }
    let layers =
        if object.print.spiral.spiral_mode { spiral_shell_layers(object) } else { object.plan.len() };
    // Regions of an object count as one body, unless each gets a shell of its own.
    let merge_regions = object.regions.len() > 1 && !object.config.slicing.interface_shells;
    let groups: Vec<Vec<RegionId>> = if merge_regions {
        vec![object.region_ids().collect()]
    } else {
        object.region_ids().map(|r| vec![r]).collect()
    };
    for group in groups.into_iter().filter(|group| group.iter().any(|&r| wanted(r))) {
        let projected = job.par_layers(Step::Shells, layers, |layer| {
            let mut out = Projected {
                top: MultiPolygon::new(),
                bottom: MultiPolygon::new(),
                infill: areas[layer].fill.all().clone(),
            };
            for &region in &group {
                // A little more, so that shells of neighbouring layers overlap.
                let grow = 0.05 * mm_to_units_f64(lines.get(layer, region).solid.spacing());
                let exposed = &exposed[layer][region.index()];
                append(&mut out.top, &exposed.of(Top).offset(grow));
                append(&mut out.bottom, &(exposed.of(Bottom), exposed.of(BottomBridge)).offset(grow));
            }
            if merge_regions {
                out.top = out.top.merged();
                out.bottom = out.bottom.merged();
                append(&mut out.infill, &behind_walls(object, lines, islands, layer));
            }
            out.infill = out.infill.merged();
            Ok(out)
        })?;
        let context = Context { object, islands, projected: &projected };
        let solid = job.par_layers(Step::Shells, layers, |layer| {
            let mut known: Vec<(Thickness, (MultiPolygon, MultiPolygon))> = Vec::new();
            let mut out = Vec::new();
            for &region in group.iter().filter(|&&r| wanted(r)) {
                let shells = &object.region(region).shells;
                let lines = lines.get(layer, region);
                let thickness = Thickness {
                    top_layers: shells.top_shell_layers,
                    top: shells.top_shell_thickness,
                    bottom_layers: shells.bottom_shell_layers,
                    bottom: shells.bottom_shell_thickness,
                    outer_spacing: mm_to_units_f64(lines.outer.spacing()),
                };
                let at = known.iter().position(|(t, _)| *t == thickness).unwrap_or_else(|| {
                    known.push((thickness, context.accumulate(layer, thickness)));
                    known.len() - 1
                });
                let (shell, infill) = &known[at].1;
                let spacing = 1.05 * mm_to_units_f64(lines.solid.spacing());
                let own = &fill[layer][region.index()];
                if let Some(solid) = context.regularize(layer, own, shell, infill, spacing) {
                    out.push((region, solid));
                }
            }
            Ok(out)
        })?;
        for (layer, solid) in solid.into_vec().into_iter().enumerate() {
            let regions = &mut fill[LayerId::from_index(layer)];
            for (region, solid) in solid {
                regions[region.index()] = solid;
            }
        }
    }
    Ok(())
}

/// The islands without their walls. This leaves no gap between the infill of neighbouring regions, where there are walls
/// that belong to none of the outside.
fn behind_walls(
    object: &ObjectContext,
    lines: &LineTable,
    islands: &Layered<IslandLayer>,
    layer: LayerId,
) -> MultiPolygon {
    let (mut depth, mut min_spacing) = (0.0_f64, f64::MAX);
    for region in object.region_ids() {
        let walls = object.region(region).walls.wall_loops;
        if walls > 0 {
            let (outer, inner) = (&lines.get(layer, region).outer, &lines.get(layer, region).inner);
            depth =
                depth.max(0.5 * (outer.width() + outer.spacing()) + f64::from(walls - 1) * inner.spacing());
            min_spacing = min_spacing.min(outer.spacing().min(inner.spacing()));
        }
    }
    if depth == 0.0 {
        return MultiPolygon::new();
    }
    let close = 0.3 * mm_to_units_f64(min_spacing);
    islands[layer].areas().offset_twice(close, -mm_to_units_f64(depth) - close, rslicer_geometry::MITER)
}

struct Context<'a> {
    object: &'a ObjectContext,
    islands: &'a Layered<IslandLayer>,
    projected: &'a Layered<Projected>,
}

impl Context<'_> {
    /// Joins the tops above and the bottoms below within the thickness of the shells, and finds where all of those layers
    /// have infill.
    fn accumulate(&self, layer: LayerId, thickness: Thickness) -> (MultiPolygon, MultiPolygon) {
        let plan = &self.object.plan;
        let count = self.projected.len();
        let i = layer.index();
        let at = LayerId::from_index;
        let own = &self.projected[layer];
        let mut infill = own.infill.clone();
        let mut shell: Vec<&MultiPolygon> = Vec::new();
        let mut anchors = MultiPolygon::new();
        let mut narrow = |other: &MultiPolygon| {
            if !infill.is_empty() {
                infill = infill.intersection(other);
            }
        };
        if thickness.top_layers > 0 {
            let within = |n: usize| {
                n < i + thickness.top_layers as usize
                    || plan[at(n)].print_z - plan[layer].print_z < thickness.top - EPSILON_MM
            };
            let above = (i + 1..count).take_while(|&n| within(n));
            for n in above.clone() {
                narrow(&self.projected[at(n)].infill);
                shell.push(&self.projected[at(n)].top);
            }
            if above.count() == 0 && i + 1 < count {
                // A shell of one layer still has to hold on to something.
                let grown = own.top.offset(thickness.outer_spacing);
                append(&mut anchors, &grown.intersection(self.islands[at(i + 1)].areas()));
            }
        }
        if thickness.bottom_layers > 0 {
            let within = |n: usize| {
                n + (thickness.bottom_layers as usize) > i
                    || plan[layer].bottom_z() - plan[at(n)].bottom_z() < thickness.bottom - EPSILON_MM
            };
            let below = (0..i).rev().take_while(|&n| within(n));
            for n in below.clone() {
                narrow(&self.projected[at(n)].infill);
                shell.push(&self.projected[at(n)].bottom);
            }
            if below.count() == 0 && i > 0 {
                let grown = own.bottom.offset(thickness.outer_spacing);
                append(&mut anchors, &grown.intersection(self.islands[at(i - 1)].areas()));
            }
        }
        shell.push(&anchors);
        shell.retain(|area| !area.is_empty());
        let shell = if shell.is_empty() { MultiPolygon::new() } else { shell.merged() };
        (shell, infill)
    }

    /// Cuts the shell out of the infill of a region, without parts and gaps too narrow to print.
    fn regularize(
        &self,
        layer: LayerId,
        fill: &super::areas::Areas,
        shell: &MultiPolygon,
        infill: &MultiPolygon,
        spacing: f64,
    ) -> Option<super::areas::Areas> {
        let internal = (fill.of(Internal), (fill.of(Void), fill.of(InternalSolid)));
        let mut shell = shell.snug().intersection(&internal);
        append(&mut shell, &internal.difference(infill));
        if shell.is_empty() {
            return None;
        }
        append(&mut shell, fill.of(InternalSolid));

        let narrow_solid = 0.5 * 0.65 * spacing;
        let narrow_sparse = 0.5 * 1.2 * spacing;
        let overlap = 0.2 * spacing;
        let regular = shell
            .merged()
            .offset_twice(-narrow_solid, narrow_solid + narrow_sparse, Join::Square)
            .offset_with(overlap - narrow_sparse, Join::Square);
        let regular = self.without_specks(layer, &regular, &internal.closed(f64::from(EPSILON)), spacing);
        if regular.is_empty() {
            return None;
        }
        let mut out = fill.clone();
        out.set(InternalSolid, internal.intersection(&regular));
        out.set(Internal, fill.of(Internal).difference(&regular));
        out.set(Void, fill.of(Void).difference(&regular));
        Some(out)
    }

    /// Drops small pieces that do more harm than good, unless they fill an internal area, or what is left of one.
    fn without_specks(
        &self,
        layer: LayerId,
        shell: &MultiPolygon,
        internal: &MultiPolygon,
        spacing: f64,
    ) -> MultiPolygon {
        let mut inside_object = None;
        let mut is_inside_object = |piece: ExPolygonRef<'_>| {
            let body =
                inside_object.get_or_insert_with(|| match (self.islands.above(layer), layer.below()) {
                    (Some(above), Some(below)) => self.islands[below].areas().intersection(above.areas()),
                    _ => MultiPolygon::new(),
                });
            piece.difference(&*body).is_empty()
        };
        let mut out = MultiPolygon::new();
        for piece in shell.iter() {
            let small = piece.area() < spacing * 1.5 * UNITS_PER_MM
                || (piece.area() < spacing * 8.0 * UNITS_PER_MM && is_inside_object(piece));
            if small {
                let grown = piece.offset(spacing);
                let bounds = grown.bounds();
                let nearby: Vec<_> =
                    internal.rings().filter(|ring| ring.bounds().intersects(bounds)).collect();
                if nearby.difference(&grown).rings().count() >= nearby.len() {
                    continue;
                }
            }
            out.push(piece);
        }
        out
    }
}
