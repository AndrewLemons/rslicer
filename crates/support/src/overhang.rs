//! Finds what needs support.
//!
//! Normal supports and trees look for the same things with slightly different measures. Layers are examined on their own
//! first; what depends on the layers below follows in a second pass over the results.

use rayon::prelude::*;
use rslicer_config::Step;
use rslicer_config::enums::SupportType;
use rslicer_geometry::{
    Area, AreaIndex, AreaOps, ExPolygon, ExPolygonRef, MultiPolygon, Point, Rect, SegmentTree, UNITS_PER_MM,
    Vector, mm_to_units_f64, units_to_mm,
};
use rslicer_print::{FlowRole, Job, LayerId, ObjectContext, RegionId, SliceError};

use crate::SupportInput;
use crate::bridges::{Lines, bridged};
use crate::params::is_tree;
use crate::util::{SQUARE, add, cut, tilt};

/// A part this long and wide stands by itself, in mm.
const STABLE_SIZE: f64 = 6.0;
/// Tips are held up to this height above where they start, in mm.
const TIP_HEIGHT: f64 = 16.0;
/// An overhang that reaches further than this from its base, in mm, is a cantilever.
const CANTILEVER: f64 = 3.0;
/// Corners of raised tree tips that hold enforced areas, in mm.
const ENFORCED_MARGIN: f64 = 0.8;

/// A thin part that starts in the air, and is too weak to be printed even where it does not lean.
#[derive(Clone, Debug)]
pub struct Tip {
    pub area: ExPolygon,
    /// Height above where it starts, in mm.
    pub height: f64,
}

/// What needs support on a layer, and why.
#[derive(Clone, Debug, Default)]
pub struct Overhangs {
    /// Leaning too far.
    pub areas: MultiPolygon,
    pub cantilevers: MultiPolygon,
    pub tips: Vec<Tip>,
    /// Asked for.
    pub enforced: MultiPolygon,
    /// What tips hang over.
    pub under_tips: MultiPolygon,
    /// Something was too small to support.
    pub dropped: bool,
}

/// How overhangs are measured. Lengths are in mm.
struct Measure {
    tree: bool,
    auto: bool,
    /// Width that parts and gaps are compared with.
    width: f64,
    /// Tangent of the angle above which overhangs hold themselves. `None` to go by the overlap of outer walls.
    slope: Option<f64>,
    /// For each region: width of the outer wall, how far it may reach over the layer below, width of bridging lines.
    regions: Vec<(f64, f64, f64)>,
    walls: usize,
    wall_spacing: f64,
    enforced_layers: usize,
    /// Bridges up to this length stay without support.
    bridge: f64,
    tilt: Option<[f64; 2]>,
}

impl Measure {
    fn new(object: &ObjectContext) -> Result<Self, SliceError> {
        let support = &object.config.support;
        let tree = is_tree(support.support_type);
        let angle = f64::from(support.support_threshold_angle);
        // One more makes the setting itself count as steep enough.
        let slope = match angle {
            a if a > 0.0 => Some(a + 1.0),
            _ if tree => Some(30.0),
            _ => None,
        };
        let layer = LayerId::from_index(object.plan.len().saturating_sub(1).min(1));
        let thick = object.config.surfaces.thick_bridges;
        let regions = object
            .region_ids()
            .map(|region| {
                let width = object.flow(region, FlowRole::OuterWall, layer)?.width();
                let overlap = support.support_threshold_overlap.over(width);
                let bridge = object.bridging_flow(region, FlowRole::InnerWall, layer, thick)?;
                Ok((width, width - overlap, bridge.width().max(bridge.spacing())))
            })
            .collect::<Result<Vec<_>, SliceError>>()?;
        let region = RegionId(0);
        let walls = usize::try_from(object.region(region).walls.wall_loops).unwrap_or(0);
        let wall_spacing = object.flow(region, FlowRole::InnerWall, layer)?.spacing();
        let nozzle = object.tools.nozzle(object.tools.filament(support.support_interface_filament)).diameter;
        let line_width = object.config.slicing.line_width;
        Ok(Self {
            tree,
            auto: matches!(support.support_type, SupportType::NormalAuto | SupportType::TreeAuto),
            width: FlowRole::Support.resolve_width(line_width, line_width, nozzle),
            slope: slope.map(|a: f64| a.min(89.0).to_radians().tan()),
            regions,
            walls,
            wall_spacing,
            enforced_layers: usize::try_from(support.enforce_support_layers).unwrap_or(0),
            bridge: match support.max_bridge_length {
                _ if support.bridge_no_support && !tree => f64::INFINITY,
                length if tree => length,
                _ => 0.0,
            },
            tilt: tilt(&object.print),
        })
    }

    fn bridge_lines(&self, region: usize) -> Lines {
        let (wall, _, width) = self.regions[region];
        Lines {
            width,
            longest: self.bridge,
            walls: self.walls,
            first_wall: wall / 2.0,
            spacing: self.wall_spacing,
        }
    }

    /// How far, in units, a region may reach over a layer of `height` mm.
    fn reach(&self, region: usize, height: f64) -> f64 {
        UNITS_PER_MM * self.slope.map_or(self.regions[region].1, |slope| height / slope)
    }
}

/// What part of a layer stands on: the one below, moved if the bed is tilted.
fn base(measure: &Measure, lower: &MultiPolygon, height: f64) -> MultiPolygon {
    let mut lower = lower.clone();
    if let Some([x, y]) = measure.tilt {
        lower.translate(Vector::from_mm([x * height, y * height].into()));
    }
    lower
}

/// Finds the overhangs of all layers. With a raft, those of the first layer are the whole of it.
// Orca: SupportMaterial.cpp::detect_overhangs and top_contact_layers, TreeSupport.cpp::TreeSupport::detect_overhangs. The
// reference turns part of this off for layers with many overhangs, or when it takes long.
pub fn detect(
    job: &Job,
    object: &ObjectContext,
    input: &SupportInput,
    covered: &[MultiPolygon],
) -> Result<Vec<Overhangs>, SliceError> {
    let measure = &Measure::new(object)?;
    // Trees do not see parts too thin to print.
    let printable: Vec<MultiPolygon> = if measure.tree {
        let width = mm_to_units_f64(measure.width);
        let filter = |id: LayerId| {
            let islands = input.islands[id].areas();
            Ok(islands.intersection(&islands.offset_twice(-0.5 * width, width, rslicer_geometry::MITER)))
        };
        job.par_layers(Step::Support, object.plan.len(), filter)?.into_vec()
    } else {
        Vec::new()
    };
    let solid = |layer: usize| if measure.tree { &printable[layer] } else { input.island(layer) };

    let mut layers = job
        .par_layers(Step::Support, object.plan.len(), |id| {
            Ok(match id.below() {
                None => on_the_bed(measure, object, solid(0)),
                Some(_) if measure.tree => {
                    tree_overhangs(measure, object, id.index(), solid(id.index()), solid(id.index() - 1))
                }
                Some(_) => normal_overhangs(measure, object, input, id.index(), covered),
            })
        })?
        .into_vec();
    if measure.auto {
        extend_tips(measure, object, solid, &mut layers, input);
    }
    job.check()?;
    if object.config.support.support_remove_small_overhang && (measure.auto || !measure.tree) {
        drop_small(measure, &mut layers);
    }
    if measure.tree {
        let finish = |(layer, found): (usize, &mut Overhangs)| {
            job.check()?;
            let lower = layer.checked_sub(1).map(solid);
            finish_tree(measure, object, input, layer, solid(layer), lower, found);
            Ok::<_, SliceError>(())
        };
        layers.par_iter_mut().enumerate().try_for_each(finish)?;
    }
    Ok(layers)
}

fn on_the_bed(measure: &Measure, object: &ObjectContext, islands: &MultiPolygon) -> Overhangs {
    let stable = mm_to_units_f64(STABLE_SIZE);
    let height = object.plan.layers()[0].height;
    let tips = islands
        .iter()
        .filter(|i| {
            let size = i.bounds().size().as_f64();
            size.x <= stable || size.y <= stable
        })
        .map(|i| Tip { area: i.to_owned(), height })
        .collect();
    // On a raft, all of the first layer needs support.
    let areas = if measure.tree { MultiPolygon::new() } else { islands.clone() };
    Overhangs { areas, tips, ..Overhangs::default() }
}

fn tree_overhangs(
    measure: &Measure,
    object: &ObjectContext,
    layer: usize,
    islands: &MultiPolygon,
    lower: &MultiPolygon,
) -> Overhangs {
    if !measure.auto && layer > measure.enforced_layers {
        return Overhangs::default();
    }
    let height = object.plan.layers()[layer - 1].height;
    let width = mm_to_units_f64(measure.width);
    let reach = if layer < measure.enforced_layers { -0.15 * width } else { measure.reach(0, height) };
    let base = base(measure, lower, height);
    let held = base.offset_with(reach, SQUARE);
    let areas = islands.difference(&held);
    let mut found = Overhangs::default();
    if measure.auto {
        let lower = AreaIndex::new(lower);
        for island in islands.iter() {
            if !near(island, &lower, 0.1 * width) && !island.offset(-0.1 * width).is_empty() {
                found.tips.push(Tip { area: island.to_owned(), height: 0.0 });
            }
        }
    }
    if !areas.is_empty() {
        let anchor = held.offset((width - reach).max(0.0) + mm_to_units_f64(0.1));
        found.cantilevers = cantilevers(&areas, &anchor);
    }
    found.areas = areas;
    found
}

fn normal_overhangs(
    measure: &Measure,
    object: &ObjectContext,
    input: &SupportInput,
    layer: usize,
    covered: &[MultiPolygon],
) -> Overhangs {
    let height = object.plan.layers()[layer - 1].height;
    let lower = input.island(layer - 1);
    let base = base(measure, lower, height);
    let outlines = &input.outlines[LayerId::from_index(layer)];
    let blocker = input.blocker(layer).map(grown_blocker);
    let expansion = mm_to_units_f64(object.config.support.support_expansion);
    let mut found = Overhangs::default();
    let mut farthest: f64 = 0.0;
    for (region, area) in outlines.regions() {
        if area.is_empty() {
            continue;
        }
        let (width, ..) = measure.regions[region.index()];
        let width = mm_to_units_f64(width);
        let everything = layer < measure.enforced_layers;
        let reach = if everything { 0.0 } else { measure.reach(region.index(), height) };
        farthest = farthest.max(reach);
        let mut areas = MultiPolygon::new();
        if reach == 0.0 {
            areas = area.difference(&base);
            cut_covered(&mut areas, covered, layer);
        } else if measure.auto {
            areas = area.difference(&base.offset_with(reach, SQUARE));
            cut_covered(&mut areas, covered, layer);
            if !areas.is_empty() {
                // Give back what the slope took, to get columns that are thick enough.
                areas = areas.offset_with(reach, SQUARE).intersection(&area).difference(&base);
            }
            floating_tips(
                &area,
                lower,
                width,
                object.plan.layers()[layer].height,
                &mut found.tips,
                &mut areas,
            );
        }
        if let Some(blocker) = &blocker {
            cut(&mut areas, blocker);
        }
        if areas.is_empty() {
            continue;
        }
        if measure.bridge > 0.0 {
            cut(&mut areas, &bridged(&area, lower, measure.bridge_lines(region.index())).snug());
        }
        if areas.offset(-0.1 * width).is_empty() {
            continue;
        }
        if expansion != 0.0 {
            areas = areas.offset_with(expansion, SQUARE);
        }
        add(&mut found.areas, areas);
    }
    if let Some(blocker) = &blocker {
        block_tips(&mut found.tips, blocker);
    }
    if !found.areas.is_empty() {
        let width = mm_to_units_f64(measure.regions[0].0);
        found.cantilevers =
            cantilevers(&found.areas, &lower.offset(width.max(farthest) + mm_to_units_f64(0.1)));
    }
    found
}

/// Painted blockers are strips as wide as one layer covers, which would leave slivers between them.
pub fn grown_blocker(blocker: &MultiPolygon) -> MultiPolygon {
    blocker.offset(mm_to_units_f64(0.1))
}

fn block_tips(tips: &mut Vec<Tip>, blocker: &MultiPolygon) {
    let split = |tip: Tip| {
        let rest = tip.area.difference(blocker);
        rest.iter().map(|part| Tip { area: part.to_owned(), height: tip.height }).collect::<Vec<_>>()
    };
    *tips = std::mem::take(tips).into_iter().flat_map(split).collect();
}

/// With support on the bed only, nothing above the object can be supported.
fn cut_covered(areas: &mut MultiPolygon, covered: &[MultiPolygon], layer: usize) {
    if let Some(covered) = covered.get(layer) {
        cut(areas, covered);
    }
}

fn floating_tips(
    area: &impl Area,
    lower: &MultiPolygon,
    width: f64,
    height: f64,
    tips: &mut Vec<Tip>,
    overhangs: &mut MultiPolygon,
) {
    let area = area.merged();
    let lower = AreaIndex::new(lower);
    let mut floating = MultiPolygon::new();
    for island in area.iter() {
        if near(island, &lower, 0.5 * width)
            || island.area() >= mm_to_units_f64(STABLE_SIZE).powi(2)
            || island.offset(-0.5 * width).is_empty()
        {
            continue;
        }
        tips.push(Tip { area: island.to_owned(), height });
        floating.extend(island.offset(0.05 * width).iter());
    }
    // All at once: a layer can have thousands of them.
    if !floating.is_empty() {
        add(overhangs, floating.merged());
    }
}

/// Whether `area` grown by `distance` meets `other`.
fn near(area: ExPolygonRef, other: &AreaIndex<&MultiPolygon>, distance: f64) -> bool {
    let nearby = other.near(area.bounds(), distance + 1.0);
    if nearby.is_empty() {
        return false;
    }
    // Most islands stand on the layer below with their first point.
    nearby.contains(area.contour()[0]) || area.offset(distance).overlaps(&nearby)
}

fn cantilevers(areas: &MultiPolygon, anchor: &MultiPolygon) -> MultiPolygon {
    let far = mm_to_units_f64(CANTILEVER);
    let reaches_out = |area: &ExPolygonRef| {
        let size = area.bounds().size().as_f64();
        if size.length() <= far {
            return false;
        }
        let edge = area.intersection(anchor);
        if edge.is_empty() {
            return false;
        }
        let edge = SegmentTree::from(&edge);
        area.contour().iter().any(|&p| edge.nearest_within(p, far).is_none())
    };
    areas.iter().filter(reaches_out).collect()
}

/// A part above a tip is still a tip if it does not get much larger.
fn extend_tips<'a>(
    measure: &Measure,
    object: &ObjectContext,
    solid: impl Fn(usize) -> &'a MultiPolygon,
    layers: &mut [Overhangs],
    input: &SupportInput,
) {
    let stable = mm_to_units_f64(STABLE_SIZE);
    let growth = mm_to_units_f64(5.0);
    let first = if measure.tree || object.slicing.raft.is_some() { 1 } else { 2 };
    for layer in first..layers.len() {
        let (below, above) = layers.split_at_mut(layer);
        let (below, found) = (&below[layer - 1].tips, &mut above[0]);
        if below.is_empty() {
            continue;
        }
        let bounds: Vec<Rect> = below.iter().map(|t| t.area.bounds()).collect();
        let tips_bounds = bounds.iter().fold(Rect::EMPTY, |all, b| all.union(*b));
        let tips = AreaIndex::new(below.iter().map(|t| t.area.as_ref()).collect::<MultiPolygon>());
        let mut added = MultiPolygon::new();
        let height = object.plan.layers()[layer].height;
        for island in solid(layer).iter() {
            if !island.bounds().intersects(tips_bounds) {
                continue;
            }
            let tips = tips.within(island.bounds());
            if tips.is_empty() {
                continue;
            }
            let held = island.intersection(&tips);
            if held.is_empty() {
                continue;
            }
            let size = held.bounds().size().as_f64();
            if size.x > stable && size.y > stable {
                continue;
            }
            let close = below.iter().zip(&bounds).filter(|(_, b)| b.intersects(island.bounds()));
            let under = close.map(|(t, _)| t).find(|t| t.area.overlaps(&island));
            let height = height + under.map_or(0.0, |t| t.height);
            let new = island.difference(&tips);
            let (new_size, old_size) = (new.bounds().size().as_f64(), tips_bounds.size().as_f64());
            let grows = new_size.x - old_size.x > growth && new_size.y - old_size.y > growth;
            if height > TIP_HEIGHT || grows || !new.offset(-5.0 * mm_to_units_f64(measure.width)).is_empty() {
                continue;
            }
            found.tips.push(Tip { area: island.to_owned(), height });
            if !measure.tree {
                let mut over = island.difference(input.island(layer - 1));
                if let Some(blocker) = input.blocker(layer) {
                    cut(&mut over, &grown_blocker(blocker));
                }
                added.extend(over.iter());
            }
        }
        if !added.is_empty() {
            add(&mut found.areas, added.merged());
        }
    }
}

/// Drops overhangs that stay small over all layers they span, unless they are tips or cantilevers.
// Orca: SupportMaterial.cpp::OverhangCluster, the same in TreeSupport.cpp::TreeSupport::detect_overhangs
fn drop_small(measure: &Measure, layers: &mut [Overhangs]) {
    struct Part {
        layer: usize,
        index: usize,
        grown: MultiPolygon,
        bounds: Rect,
    }
    struct Group {
        members: Vec<usize>,
        highest: usize,
        /// First member on the highest layer, and on the one below.
        latest: [usize; 2],
        bounds: Rect,
    }
    let width = mm_to_units_f64(measure.width);
    let parts: Vec<Vec<Part>> = layers
        .par_iter()
        .enumerate()
        .map(|(layer, found)| {
            let part = |(index, area): (usize, ExPolygonRef)| {
                let grown = area.offset(width);
                Part { layer, index, bounds: grown.bounds(), grown }
            };
            found.areas.iter().enumerate().map(part).collect()
        })
        .collect();
    // An overhang joins the first group it is next to, seen from above, if that has something on the layer below. For
    // trees, it has to be next to just that.
    let all: Vec<Part> = parts.into_iter().flatten().collect();
    let mut groups: Vec<Group> = Vec::new();
    let mut active: Vec<usize> = Vec::new();
    for (i, part) in all.iter().enumerate() {
        active.retain(|&g| groups[g].highest + 1 >= part.layer);
        let meets = |other: &usize| {
            let other = &all[*other];
            other.bounds.intersects(part.bounds) && part.grown.overlaps(&other.grown)
        };
        // The latest members are the most likely to be close.
        let is_near = |g: &&usize| {
            let group = &groups[**g];
            if measure.tree {
                return part.bounds.intersects(group.bounds)
                    && group.latest.iter().map(|&i| &all[i]).any(|below| {
                        let area = layers[below.layer].areas.get(below.index).expect("parts point at areas");
                        below.layer + 1 == part.layer && part.grown.overlaps(&area)
                    });
            }
            group.bounds.intersects(part.bounds) && group.members.iter().rev().any(meets)
        };
        if let Some(&g) = active.iter().find(is_near) {
            let group = &mut groups[g];
            group.members.push(i);
            if group.highest < part.layer {
                group.latest = [i, group.latest[0]];
            }
            group.highest = part.layer;
            group.bounds = group.bounds.union(part.bounds);
        } else {
            active.push(groups.len());
            groups.push(Group { members: vec![i], highest: part.layer, latest: [i; 2], bounds: part.bounds });
        }
    }
    let is_small = |group: &&Group| {
        let members = &group.members;
        let grown: Vec<&MultiPolygon> = members.iter().map(|&i| &all[i].grown).collect();
        // Large overhangs are common, and their outer bounds tell without looking at the shape.
        let merged = if measure.tree {
            // Only what joins a group is grown, so an overhang alone has to be large enough by itself.
            let first = &all[members[0]];
            let own = layers[first.layer].areas.get(first.index).expect("parts point at areas");
            grown[1..].iter().flat_map(|a| a.iter()).chain([own]).collect::<Vec<_>>().merged()
        } else {
            grown.merged()
        };
        let core = merged.offset(-width).bounds().size().as_f64();
        if core.x >= 2.0 * width && core.y >= 2.0 * width {
            return false;
        }
        !members.iter().any(|&i| {
            let found = &layers[all[i].layer];
            let area = found.areas.get(all[i].index).expect("parts point at areas");
            found.tips.iter().any(|t| t.area.overlaps(&merged)) || area.overlaps(&found.cantilevers)
        })
    };
    let small: Vec<usize> =
        groups.par_iter().filter(is_small).flat_map_iter(|g| g.members.iter().copied()).collect();
    let mut dropped = vec![Vec::new(); layers.len()];
    for i in small {
        dropped[all[i].layer].push(all[i].index);
    }
    for (found, mut dropped) in layers.iter_mut().zip(dropped).filter(|(_, d)| !d.is_empty()) {
        dropped.sort_unstable();
        found.dropped = true;
        let kept = found.areas.iter().enumerate().filter(|(i, _)| dropped.binary_search(i).is_err());
        found.areas = kept.map(|(_, a)| a).collect();
    }
}

fn finish_tree(
    measure: &Measure,
    object: &ObjectContext,
    input: &SupportInput,
    layer: usize,
    islands: &MultiPolygon,
    lower: Option<&MultiPolygon>,
    found: &mut Overhangs,
) {
    // Tips get a branch where they start, and more on the way up while they widen.
    match lower {
        None => found.under_tips = found.tips.iter().map(|t| t.area.as_ref()).collect(),
        Some(lower) if !found.tips.is_empty() => {
            let lower = lower.offset(mm_to_units_f64(0.0125));
            let branching = found.tips.iter().filter(|t| (t.height * 10.0) as i32 % 5 == 0);
            let tips: MultiPolygon = branching.map(|t| t.area.as_ref()).collect();
            found.under_tips = tips.difference(&lower);
        }
        Some(_) => {}
    }
    if let Some(blocker) = input.blocker(layer) {
        let blocker = grown_blocker(blocker);
        for areas in [&mut found.areas, &mut found.cantilevers, &mut found.under_tips] {
            cut(areas, &blocker);
        }
    }
    if object.config.support.support_critical_regions_only && measure.auto {
        found.areas = found.cantilevers.clone();
    }
    let Some(lower) = lower else { return };
    if measure.bridge > 0.0 && !found.areas.is_empty() {
        cut(&mut found.areas, &bridged(islands, input.island(layer - 1), measure.bridge_lines(0)).snug());
    }
    if let Some(enforcer) = input.enforcer(layer) {
        let enforced = islands.difference(lower).intersection(enforcer);
        if !enforced.is_empty() {
            // Steep walls have only a sliver of overhang, less than a tip.
            found.enforced = enforced.offset(mm_to_units_f64(ENFORCED_MARGIN)).difference(lower);
        }
    }
}

/// Whether the object has parts that will fail without support, for a warning.
// Orca: PrintObject.cpp::PrintObject::is_support_necessary
pub fn is_needed(
    job: &Job,
    object: &ObjectContext,
    input: &SupportInput,
) -> Result<Option<rslicer_print::SupportReason>, SliceError> {
    use rslicer_print::SupportReason::{FloatingCantilevers, FloatingRegions};
    let mut measure = Measure::new(object)?;
    measure.tree = true;
    measure.auto = true;
    measure.slope.get_or_insert(30.0_f64.to_radians().tan());
    let measure = &measure;
    let width = mm_to_units_f64(measure.width);
    let far = 6.0;
    let found = job.par_layers(Step::Support, object.plan.len(), |id| {
        let Some(below) = id.below() else { return Ok((false, false)) };
        let printable = |id: LayerId| {
            input.islands[id].areas().offset_twice(-0.5 * width, width, rslicer_geometry::MITER)
        };
        let (islands, lower) = (printable(id), printable(below));
        let found = tree_overhangs(measure, object, id.index(), &islands, &lower);
        let reach = |area: ExPolygonRef| {
            let base = SegmentTree::from(&lower);
            let distance = |p: &Point| base.nearest(*p).map_or(0.0, |n| units_to_mm(n.distance));
            area.contour().iter().map(distance).fold(0.0, f64::max) > far
        };
        Ok((!found.tips.is_empty(), found.cantilevers.iter().any(reach)))
    })?;
    Ok(if found.as_slice().iter().any(|f| f.0) {
        Some(FloatingRegions)
    } else {
        found.as_slice().iter().any(|f| f.1).then_some(FloatingCantilevers)
    })
}
