//! Where loops start and end.
//!
//! [`Seams::new`] looks at all outer walls of an object. Each vertex is a candidate, and paint and zones add more. A
//! candidate is good if it is out of sight, at a corner, and not on an overhang; paint and zones overrule that. Depending
//! on the settings, seams are then moved into smooth lines from layer to layer. Inner walls start next to the seam of the
//! outer wall around them.
//!
//! Orca: SeamPlacer.cpp, PreciseSeam.cpp, SeamContour.cpp

mod align;
mod candidates;
mod contours;
mod outline;
mod samples;
mod spline;
mod surface;

use rayon::prelude::*;
use rslicer_config::Step;
use rslicer_config::enums::SeamPosition;
use rslicer_geometry::glam::Vec2;
use rslicer_geometry::{Point, SegmentTree, UNITS_PER_MM};
pub use rslicer_print::Job;
use rslicer_print::{
    ChainBuf, ChainPoint, FlowRole, LayerId, ObjectContext, ObjectLayers, Role, SliceError, Toolpaths,
    Warning,
};

use candidates::{Collector, Judge, LayerCandidates, WallInfo, random_place};
use outline::Outline;
use surface::{Guides, Visibility, ZoneUse};
pub use surface::{Surface, SurfacePart, Zone, ZoneKind};

/// Walls may hang over by the height of the layer, that is by 45°.
const OVERHANG_SLOPE: f64 = 1.0;
/// Notches sharper than this have no inside to put a seam into. Cosine of half the angle.
const MIN_NOTCH: f64 = 0.05;

/// The seams of an object.
#[derive(Debug)]
pub struct Seams {
    layers: Vec<LayerSeams>,
    /// Inner walls start a line width further on each time.
    is_staggered: bool,
}

#[derive(Debug, Default)]
struct LayerSeams {
    /// The outer wall that each chain belongs to, or [`NO_WALL`].
    wall_of: Vec<u32>,
    choice: Choice,
}

#[derive(Debug)]
enum Choice {
    /// The seam of each outer wall.
    Fixed(Vec<Spot>),
    /// Depends on where the nozzle is.
    Nearest(LayerCandidates),
}

impl Default for Choice {
    fn default() -> Self {
        Self::Fixed(vec![])
    }
}

const NO_WALL: u32 = u32::MAX;

/// A place for a seam on an outer wall.
#[derive(Clone, Copy, Debug)]
struct Spot {
    at: Vec2,
    corner: Vec2,
    /// Of the corner, see [`candidates::Candidate::angle`].
    angle: f32,
    /// From the corner into a notch.
    inside: Vec2,
    overhang: f32,
}

/// A seam on a loop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub at: ChainPoint,
    /// How far in mm the wall reaches beyond the layer below there.
    pub overhang: f64,
}

impl Seams {
    /// Finds seams for an object, whose walls and islands must be there.
    // Orca: SeamPlacer.cpp::SeamPlacer::init
    pub fn new(
        job: &Job,
        context: &ObjectContext,
        layers: &ObjectLayers,
        surface: &Surface<'_>,
    ) -> Result<Self, SliceError> {
        let is_staggered = context.config.seam.staggered_inner;
        let Some(walls) = &layers.walls else { return Ok(Self { layers: vec![], is_staggered }) };
        let mode = context.config.seam.position;
        let judge = Judge { mode };
        let heights: Vec<f32> = context.plan.layers().iter().map(|l| l.slice_z as f32).collect();
        let sees = matches!(mode, SeamPosition::Aligned | SeamPosition::AlignedBack | SeamPosition::Nearest);
        let (guides, visibility) = rayon::join(
            || Guides::new(job, surface, &heights),
            || sees.then(|| Visibility::new(job, surface, mode == SeamPosition::AlignedBack)).transpose(),
        );
        let (guides, visibility) = (guides?, visibility?);
        let outlines = layers.islands.as_ref();
        let outline_of = |layer: LayerId| {
            let islands = outlines.and_then(|i| i.get(layer))?;
            Some(SegmentTree::from_rings(islands.areas().rings()))
        };
        let gathered = job.par_layers(Step::Gcode, walls.len().min(heights.len()), |id| {
            let height = context.plan[id].height;
            let (mut layer, wall_of) = gather(context, &walls[id], &guides, id, heights[id.index()])?;
            let below = id.below().and_then(outline_of);
            // Walls between regions are inside.
            let regions = walls[id].groups().map(|g| g.info().region);
            let first = regions.clone().next();
            let around = regions.into_iter().any(|r| Some(r) != first).then(|| outline_of(id)).flatten();
            let LayerCandidates { candidates, walls, .. } = &mut layer;
            for c in candidates {
                let width = f64::from(walls[c.wall as usize].width);
                let at = Point::from_mm(c.at.as_dvec2());
                let distance_to = |tree: &SegmentTree| tree.signed_distance_to_area(at) / UNITS_PER_MM;
                if let Some(below) = &below {
                    let distance = distance_to(below);
                    c.overhang = (distance + 0.65 * width - OVERHANG_SLOPE * height).max(0.0) as f32;
                    c.unsupported = (distance + 0.4 * width) as f32;
                }
                if let Some(around) = &around {
                    c.depth = (distance_to(around) + 0.65 * width) as f32;
                }
                if let Some(visibility) = &visibility {
                    c.visibility = visibility.at(c.at.extend(heights[id.index()]));
                }
            }
            Ok((layer, wall_of))
        })?;
        let (all, wall_of): (Vec<LayerCandidates>, Vec<Vec<u32>>) = gathered.into_vec().into_iter().unzip();
        for (i, zone) in surface.zones.iter().enumerate() {
            let mut used = ZoneUse::default();
            all.iter().for_each(|layer| used.add(layer.zones[i]));
            for trouble in used.troubles() {
                job.warn(Warning::SeamZone { object: context.id, name: zone.name.into(), trouble });
            }
        }
        let choices: Vec<Choice> = if mode == SeamPosition::Nearest {
            all.into_iter().map(Choice::Nearest).collect()
        } else {
            let nozzle = context.tools.nozzles().iter().map(|n| n.diameter).fold(0.0, f64::max);
            choose(job, &all, &heights, judge, nozzle)?
        };
        let layers = choices.into_iter().zip(wall_of).map(|(choice, wall_of)| LayerSeams { wall_of, choice });
        Ok(Self { layers: layers.collect(), is_staggered })
    }

    /// The seam for the loop in `buf`, wall `chain` of a layer. `from` is where the nozzle is.
    // Orca: SeamPlacer.cpp::SeamPlacer::place_seam
    pub fn place(&self, layer: LayerId, chain: usize, buf: &ChainBuf, from: Point) -> Option<Placement> {
        let layer = self.layers.get(layer.index())?;
        let wall = *layer.wall_of.get(chain).filter(|w| **w != NO_WALL)? as usize;
        let spot = match &layer.choice {
            Choice::Fixed(spots) => *spots.get(wall)?,
            Choice::Nearest(candidates) => {
                let judge = Judge { mode: SeamPosition::Nearest };
                let near = from.to_mm().as_vec2();
                let best = candidates.walls.get(wall)?.fixed;
                let best = best.unwrap_or_else(|| judge.best(candidates, wall, near));
                Spot::new(candidates, best, candidates.candidates[best].at)
            }
        };
        let mut at = buf.nearest(Point::from_mm(spot.at.as_dvec2()), true)?;
        if buf.chain().path_at(0).role() == Role::InnerWall {
            at = self.beside(&spot, buf)?;
        }
        Some(Placement { at, overhang: f64::from(spot.overhang) })
    }

    /// The start of an inner wall next to the seam of the outer one.
    fn beside(&self, spot: &Spot, buf: &ChainBuf) -> Option<ChainPoint> {
        let seam = spot.at.as_dvec2();
        let mut at = buf.nearest(Point::from_mm(seam), false)?;
        let mut depth = at.point.to_mm().distance(seam);
        let bend = f64::from(spot.angle / 2.0).cos();
        let is_at_corner = f64::from(spot.at.distance_squared(spot.corner)) < depth;
        if is_at_corner && spot.angle < -1e-4 && bend > MIN_NOTCH {
            // The inner wall has the same notch, farther in.
            depth *= std::f64::consts::SQRT_2 / bend;
            let into = spot.corner.as_dvec2() + spot.inside.as_dvec2() * depth;
            at = buf.nearest(Point::from_mm(into), false)?;
        } else {
            depth *= bend / std::f64::consts::SQRT_2;
        }
        if !self.is_staggered {
            return Some(at);
        }
        let chain = buf.chain();
        let mut first_segment = 0;
        let width = chain.paths().find_map(|path| {
            first_segment += path.points().len() - 1;
            (first_segment > at.segment).then(|| f64::from(path.style().width))
        });
        let points = chain.points();
        let before: f64 = points[..=at.segment].windows(2).map(|w| w[0].distance(w[1])).sum();
        let before = before + points[at.segment].distance(at.point);
        let further = depth.max(width.unwrap_or(0.0)) * UNITS_PER_MM;
        buf.at_length((before + further) % chain.length())
    }
}

impl Spot {
    fn new(layer: &LayerCandidates, index: usize, at: Vec2) -> Self {
        let (wall, all) = (layer.wall_of(index), &layer.candidates);
        let c = &all[index];
        let away = |i: usize| (c.at - all[i].at).normalize_or_zero();
        let inside = 0.5 * (away(wall.previous(index)) + away(wall.next(index)));
        Self { at, corner: c.at, angle: c.angle, inside, overhang: c.unsupported }
    }
}

/// Finds the outer walls of a layer, and which of them each chain belongs to.
// Orca: SeamPlacer.cpp::extract_perimeter_polygons, SeamPlacer::gather_seam_candidates
fn gather(
    context: &ObjectContext,
    walls: &Toolpaths,
    guides: &Guides,
    id: LayerId,
    z: f32,
) -> Result<(LayerCandidates, Vec<u32>), SliceError> {
    let mut collector = Collector::new(guides, id.index(), f64::from(z));
    let mut wall_of = vec![NO_WALL; walls.chain_count()];
    let mut count = 0;
    for unit in walls.units() {
        let Some(first) = unit.clone().next().map(|g| walls.group_at(g)) else { continue };
        // Lines that fill gaps between walls have no seam, and would draw those of the walls beside them.
        if first.roles().contains(Role::GapFill) {
            continue;
        }
        let region = first.info().region;
        let width = context.flow(region, FlowRole::OuterWall, id)?.width();
        let arm = context.tools.nozzle(context.filament(region, FlowRole::OuterWall)).diameter;
        let chains: Vec<usize> = unit.flat_map(|g| walls.group_at(g).chain_range()).collect();
        let is_outer = |c: &usize| {
            let chain = walls.chain_at(*c);
            chain.roles().contains(Role::OuterWall) || chain.is_closed() && chain.info().inset == 0
        };
        let has_outer = chains.iter().any(is_outer);
        for c in chains.into_iter().filter(|c| !has_outer || is_outer(c)) {
            let chain = walls.chain_at(c);
            let Some(outline) = Outline::new(chain.points()) else { continue };
            let is_hole = chain.is_closed().then(|| chain.info().hole);
            collector.add(&outline, &WallInfo { is_hole, width, arm });
            wall_of[c] = count;
            count += 1;
        }
    }
    let layer = collector.finish();
    for (c, wall) in wall_of.iter_mut().enumerate().filter(|(_, w)| **w == NO_WALL) {
        let chain = walls.chain_at(c);
        if !chain.is_closed() {
            continue;
        }
        // Where walls meet, a single point can be nearest to the wrong one, so two in a row have to agree.
        for p in chain.points() {
            let near = p.to_mm().as_vec2();
            let Some((nearest, _)) = layer.tree.nearest(near) else { break };
            let found = layer.candidates[nearest].wall;
            if *wall == found {
                break;
            }
            *wall = found;
        }
    }
    Ok((layer, wall_of))
}

/// Chooses a seam for each wall.
fn choose(
    job: &Job,
    layers: &[LayerCandidates],
    heights: &[f32],
    judge: Judge,
    nozzle: f64,
) -> Result<Vec<Choice>, SliceError> {
    let is_random = judge.mode == SeamPosition::Random;
    let best: Vec<Vec<usize>> = layers
        .par_iter()
        .map(|l| (0..l.walls.len()).map(|w| judge.best(l, w, Vec2::ZERO)).collect())
        .collect();
    let placed = match is_random {
        true => vec![],
        false => align::align(job, layers, heights, judge, &best, nozzle)?,
    };
    let choose = |l: usize, w: usize| {
        let layer = &layers[l];
        let (index, at) = if let Some(fixed) = layer.walls[w].fixed {
            (fixed, layer.candidates[fixed].at)
        } else if is_random {
            random_place(layer, w, heights[l])
        } else {
            placed[l][w].unwrap_or((best[l][w], layer.candidates[best[l][w]].at))
        };
        Spot::new(layer, index, at)
    };
    let of_layer = |l: usize| Choice::Fixed((0..layers[l].walls.len()).map(|w| choose(l, w)).collect());
    Ok((0..layers.len()).map(of_layer).collect())
}
