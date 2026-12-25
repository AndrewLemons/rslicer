//! Where the centers of branches cannot be, for every radius and level.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::OnceLock;

use rayon::prelude::*;
use rslicer_geometry::{AreaIndex, AreaOps, Join, MultiPolygon, Rect, mm_to_units_f64};
use rslicer_print::SliceError;

use super::{FINE, Organic, RESOLUTION};
use crate::util::clipped;

/// Up to this radius in mm there is a step for about every other one. Above, steps grow by this factor.
const COARSE: f64 = 1.5;
const FACTOR: f64 = 1.5;
/// Branches are moved through this many levels at a time. Only what these need is kept.
pub const BLOCK: usize = 24;
/// Coarse, as it is only used for shifts of much less than a mm.
const ARC: Join = Join::Round { tolerance: 2000.0 };
const CUT: Join = Join::Miter { limit: CUT_LIMIT };
const CUT_LIMIT: f64 = 2.0;

/// Which ways a branch has to be able to go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pace {
    /// At the preferred angle, and not through holes the branch does not fit through at its full radius.
    Slow,
    /// At the steepest angle, and not through such holes either.
    Safe,
    /// At the steepest angle.
    Fast,
}

const PACES: [Pace; 3] = [Pace::Slow, Pace::Safe, Pace::Fast];

/// By pace, areas that a branch has to stay out of to get to the bed, or to a place on the object where it can stand.
type Ways = [MultiPolygon; 3];
/// The same, ready to be asked about places.
type Indexed = [AreaIndex; 3];

/// For one radius at one level.
struct Fields {
    /// Too close to the object.
    collision: AreaIndex,
    to_bed: Indexed,
    to_object: Indexed,
}

/// All levels of one radius, worked out from the bottom up.
struct Column {
    /// The highest level a branch can have this radius at.
    highest: usize,
    /// For every block, what is needed to go on from its lowest level.
    marks: Vec<[Ways; 2]>,
    window: OnceLock<Vec<Fields>>,
}

pub struct Obstacles<'a> {
    organic: &'a Organic<'a>,
    /// Radii that branches are rounded up to, narrow gap not included.
    radii: Vec<f64>,
    columns: Vec<Column>,
    /// The block in use.
    block: usize,
    /// How far below a block tips can reach.
    margin: usize,
}

impl Organic<'_> {
    /// The object with the gaps that support leaves around, below and above it, `radius` mm wider. Not `exact` is enough to
    /// plan with, and much faster.
    // Orca: TreeModelVolumes.cpp::TreeModelVolumes::calculateCollision
    pub fn collision(&self, radius: f64, level: usize, exact: bool) -> MultiPolygon {
        self.collision_in(radius, level, exact, None)
    }

    /// Only right in a place, for which there is no need to look at the whole object.
    pub fn collision_near(&self, radius: f64, level: usize, exact: bool, place: Rect) -> MultiPolygon {
        self.collision_in(radius, level, exact, Some(place))
    }

    fn collision_in(&self, radius: f64, level: usize, exact: bool, place: Option<Rect>) -> MultiPolygon {
        let gap = self.narrow_gap;
        // Corners of what is cut reach out twice as far.
        let margin = mm_to_units_f64(CUT_LIMIT * (radius + gap));
        let place = place.map(|place| (place, margin));
        let at = |level: usize| self.outline(level, exact, place).filter(|o| !o.is_empty());
        let beside: Vec<Cow<'_, MultiPolygon>> =
            (level.saturating_sub(self.levels_below)..=level).filter_map(at).collect();
        let grown = |areas: &[Cow<'_, MultiPolygon>], by: f64| {
            let areas: Vec<&MultiPolygon> = areas.iter().map(|a| &**a).collect();
            areas.offset_with(mm_to_units_f64(by), CUT)
        };
        let mut parts = Vec::new();
        if !beside.is_empty() {
            parts.push(grown(&beside, radius + gap));
        }
        for i in 1..=self.levels_above {
            // The gap narrows towards the overhang.
            let near = if self.levels_above == 1 { 0.5 } else { i as f64 };
            if let Some(above) = at(level + i) {
                parts.push(grown(&[above], radius + gap - near * gap / self.levels_above as f64));
            }
        }
        let blocker = level.checked_sub(self.raft).and_then(|l| self.input.blocker(l));
        parts.extend(blocker.map(|b| match place {
            Some((place, margin)) => {
                clipped(b, place.inflated(margin)).offset_with(mm_to_units_f64(radius), CUT)
            }
            None => b.offset_with(mm_to_units_f64(radius), CUT),
        }));
        parts.simplify(mm_to_units_f64(if exact { FINE } else { RESOLUTION }))
    }

    /// Where a branch of this radius can stand on the object.
    // Orca: TreeModelVolumes.cpp::TreeModelVolumes::calculatePlaceables
    pub fn standing(&self, radius: f64, level: usize) -> MultiPolygon {
        self.standing_in(radius, level, None)
    }

    /// Only right in a place, for which there is no need to look at the whole object.
    pub fn standing_near(&self, radius: f64, level: usize, place: Rect) -> MultiPolygon {
        self.standing_in(radius, level, Some(place))
    }

    fn standing_in(&self, radius: f64, level: usize, place: Option<Rect>) -> MultiPolygon {
        let exact = radius == 0.0;
        let shrink = if exact { 0.0 } else { radius + self.narrow_gap };
        let place = place.map(|place| place.inflated(mm_to_units_f64(CUT_LIMIT * shrink)));
        let around = place.map(|place| (place, mm_to_units_f64(CUT_LIMIT * self.narrow_gap)));
        let below = level.checked_sub(self.levels_below + 1).and_then(|l| self.outline(l, exact, around));
        let Some(below) = below.filter(|b| !b.is_empty()) else { return MultiPolygon::new() };
        // Wider than the object, so that branches also stand on slopes.
        let wide = below.offset(mm_to_units_f64(self.narrow_gap));
        let flat = wide.difference(&self.collision_in(0.0, level, exact, place));
        if exact { flat } else { flat.offset_with(-mm_to_units_f64(shrink), CUT) }
    }
}

impl<'a> Obstacles<'a> {
    /// Prepares for branches at `highest` and below.
    pub fn new(organic: &'a Organic<'a>, highest: usize) -> Result<Self, SliceError> {
        let delta = organic.gap - organic.narrow_gap;
        let largest = organic.radius(highest, 0.0).max(organic.foot_radius(0)) + delta + organic.foot_growth;
        let radii = steps(organic.tip_radius, organic.branch_radius + delta, largest);
        // Branches only get thicker downwards.
        let level_of = |radius: f64| {
            let from_tip = (0..=highest).rev().find(|&l| organic.radius(highest - l, 1.0) + delta >= radius);
            let from_foot = (0..=highest).rev().find(|&l| organic.foot_radius(l) + delta >= radius);
            from_tip.max(from_foot).unwrap_or(0)
        };
        let levels_of: Vec<usize> = (0..radii.len())
            .map(|i| match i.checked_sub(1) {
                Some(smaller) => (level_of(radii[smaller]) + 1).min(highest),
                None => highest,
            })
            .collect();
        let margin = organic.params.top.layers + 2;
        let mut obstacles = Self { organic, radii, columns: Vec::new(), block: 0, margin };
        obstacles.columns = levels_of
            .into_par_iter()
            .enumerate()
            .map(|(step, highest)| {
                let mut marks = vec![[Ways::default(), Ways::default()]];
                for block in 1..=highest / BLOCK {
                    organic.job.check()?;
                    let levels = obstacles.lowest(block - 1)..obstacles.lowest(block);
                    let below = &marks[block - 1];
                    let next = match obstacles.climb(step, levels, below).pop() {
                        Some(last) => {
                            [last.to_bed, last.to_object].map(|ways| ways.map(AreaIndex::into_area))
                        }
                        None => below.clone(),
                    };
                    marks.push(next);
                }
                Ok(Column { highest, marks, window: OnceLock::new() })
            })
            .collect::<Result<_, SliceError>>()?;
        Ok(obstacles)
    }

    fn lowest(&self, block: usize) -> usize {
        (block * BLOCK).saturating_sub(self.margin)
    }

    /// Gets ready for the levels of a block, which are `block * BLOCK + 1` and up. Radii of `narrowest` to `widest` mm are
    /// worked out now, others when first asked for.
    pub fn load(&mut self, block: usize, narrowest: f64, widest: f64) {
        self.block = block;
        for column in &mut self.columns {
            column.window = OnceLock::new();
        }
        let steps = self.step(narrowest)..=self.step_with_gap(widest, false);
        steps.into_par_iter().for_each(|step| {
            self.window(step);
        });
    }

    /// Index of the radius that stands for this one.
    fn step(&self, radius: f64) -> usize {
        self.radii.partition_point(|&r| r < radius - 1e-6).min(self.radii.len() - 1)
    }

    fn step_with_gap(&self, radius: f64, narrow: bool) -> usize {
        self.step(if narrow { radius } else { radius + self.organic.gap - self.organic.narrow_gap })
    }

    /// The largest radius that counts as this one.
    pub fn round_up(&self, radius: f64, narrow: bool) -> f64 {
        let delta = if narrow { 0.0 } else { self.organic.gap - self.organic.narrow_gap };
        self.radii[self.step(radius + delta)] - delta
    }

    fn window(&self, step: usize) -> &[Fields] {
        let column = &self.columns[step];
        if let Some(window) = column.window.get() {
            return window;
        }
        // Not inside of `get_or_init`: while this waits for other threads, it can come here again from another task.
        let lowest = self.lowest(self.block);
        let highest = ((self.block + 1) * BLOCK).min(column.highest.max(lowest));
        let mark = self.block.min(column.marks.len() - 1);
        let first = self.lowest(mark);
        let mut fields = self.climb(step, first..highest + 1, &column.marks[mark]);
        fields.drain(..lowest - first);
        column.window.get_or_init(|| fields)
    }

    fn fields(&self, step: usize, level: usize) -> &Fields {
        let window = self.window(step);
        // Above its highest level nothing should have this radius, but rounding may ask for one more.
        &window[(level - self.lowest(self.block)).min(window.len() - 1)]
    }

    pub fn collision(&self, radius: f64, level: usize, narrow: bool) -> &AreaIndex {
        &self.fields(self.step_with_gap(radius, narrow), level).collision
    }

    /// What to stay out of to get to the bed, or else to a place on the object.
    pub fn avoid(&self, radius: f64, level: usize, pace: Pace, to_bed: bool, narrow: bool) -> &AreaIndex {
        let step = self.step_with_gap(radius, narrow);
        let fields = self.fields(step, level);
        // Wider branches do not fit through any hole that counts as one.
        let pace = if pace == Pace::Safe && !self.is_thin(step) { Pace::Fast } else { pace };
        let ways = if to_bed { &fields.to_bed } else { &fields.to_object };
        &ways[pace as usize]
    }

    /// Whether a branch of this radius is not at its full one yet.
    fn is_thin(&self, step: usize) -> bool {
        step < self.step(self.organic.branch_radius)
    }

    /// Works out consecutive levels, given what is below the first.
    // Orca: TreeModelVolumes.cpp::TreeModelVolumes::calculateAvoidance and calculateCollisionHolefree
    fn climb(&self, step: usize, levels: Range<usize>, below: &[Ways; 2]) -> Vec<Fields> {
        struct Solid {
            collision: MultiPolygon,
            /// With all holes filled that a full branch does not fit into. `None` for full branches.
            filled: Option<MultiPolygon>,
            standing: MultiPolygon,
        }
        let organic = self.organic;
        let radius = self.radii[step];
        let full = self.radii[self.step(organic.branch_radius)];
        let resolution = mm_to_units_f64(RESOLUTION);
        let solids: Vec<Solid> = levels
            .clone()
            .into_par_iter()
            .map(|level| Solid {
                collision: organic.collision(radius, level, false),
                filled: self.is_thin(step).then(|| {
                    let filled = organic.collision(full, level, false);
                    filled.offset_with(mm_to_units_f64(radius - full), ARC).simplify(resolution)
                }),
                standing: if organic.on_bed_only {
                    MultiPolygon::new()
                } else {
                    organic.standing(radius, level)
                },
            })
            .collect();
        // Every level depends on the one below, but the ways do not depend on each other.
        let way = |i: usize| -> Vec<MultiPolygon> {
            let (to_object, pace) = (i >= 3, PACES[i % 3]);
            if to_object && organic.on_bed_only || pace == Pace::Safe && !self.is_thin(step) {
                return vec![MultiPolygon::new(); solids.len()];
            }
            let lean = if pace == Pace::Slow { organic.slow_lean } else { organic.lean };
            let mut out: Vec<MultiPolygon> = Vec::with_capacity(solids.len());
            for (level, solid) in levels.clone().zip(&solids) {
                if level == 0 {
                    out.push(solid.collision.clone());
                    continue;
                }
                let walls = match &solid.filled {
                    Some(filled) if pace != Pace::Fast => filled,
                    _ => &solid.collision,
                };
                let shift = lean * organic.levels[level].height();
                // Larger steps would leave gaps that branches can slip through.
                let steps = (shift / (1.9 * radius.max(organic.narrow_gap))).ceil().max(1.0);
                let mut area: Option<MultiPolygon> = None;
                for _ in 0..steps as usize {
                    let from = area.as_ref().or(out.last()).unwrap_or(&below[i / 3][i % 3]);
                    let shrunk = from.offset_with(-mm_to_units_f64(shift / steps), ARC);
                    area = Some(if shrunk.is_empty() { walls.clone() } else { shrunk.union(walls) });
                }
                let mut area = area.unwrap_or_default();
                if to_object && !solid.standing.is_empty() {
                    area = area.difference(&solid.standing);
                }
                out.push(area.simplify(resolution));
            }
            out
        };
        let ways: Vec<Vec<MultiPolygon>> = (0..6).into_par_iter().map(way).collect();
        let mut ways = ways.into_iter().map(Vec::into_iter);
        let mut next = || ways.next().into_iter().flatten();
        let to_bed = next().zip(next()).zip(next());
        let to_object = next().zip(next()).zip(next());
        solids
            .into_iter()
            .zip(to_bed.zip(to_object))
            .map(|(solid, (((a, b), c), ((d, e), f)))| Fields {
                collision: AreaIndex::new(solid.collision),
                to_bed: [a, b, c].map(AreaIndex::new),
                to_object: [d, e, f].map(AreaIndex::new),
            })
            .collect()
    }
}

/// Radii from that of a tip up to `largest`. `full` is one of them, so that branches do not count as wider than they are.
// Orca: TreeModelVolumes.cpp::TreeModelVolumes::ceilRadius
fn steps(tip: f64, full: f64, largest: f64) -> Vec<f64> {
    let mut out = vec![tip];
    let mut radius = tip;
    while radius < largest {
        radius = if radius < COARSE - 1e-6 {
            let left = COARSE - radius;
            radius + left / (left / 0.6).ceil()
        } else {
            radius * FACTOR
        };
        out.push(radius);
    }
    out.push(full);
    out.sort_by(f64::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() < 0.02);
    out
}
