use std::collections::HashMap;

use rayon::prelude::*;
use rslicer_geometry::{AreaOps, Join, MultiPolygon, Point, mm_to_units_f64};
use rslicer_print::SliceError;

use super::obstacles::{BLOCK, Obstacles, Pace};
use super::tips::{Roofs, Route, Tip, circle};
use super::{Organic, RESOLUTION, TINY};
use crate::util::{cut_near, into_area};

/// Areas have to overlap by twice this, in mm, to be worth merging.
const LEAST_OVERLAP: f64 = 0.025;
/// Radius of the area that a branch begins with, in mm.
const START: f64 = 0.01;
/// How much thicker a branch on the object may get, in mm, by taking up one that could have gone to the bed.
const OBJECT_GROWTH: f64 = 0.5;
/// Branches on the object that are lower than this, in mm, are more trouble than help.
const LEAST_HEIGHT: f64 = 1.0;
const ARC: Join = Join::Round { tolerance: 500.0 };

/// A way for a branch to go on by one level.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Attempt {
    pace: Pace,
    /// At the steepest angle, not the preferred one.
    fast: bool,
    widen: bool,
    /// With the narrower gap to the object.
    narrow: bool,
    moves: bool,
    /// Ignores that the branch may not fit, as it would be lost otherwise.
    forced: bool,
}

impl Attempt {
    const SLOW: Self =
        Self { pace: Pace::Slow, fast: false, widen: true, narrow: false, moves: true, forced: false };
    const SAFE: Self = Self { pace: Pace::Safe, fast: true, ..Self::SLOW };
    const FAST: Self = Self { pace: Pace::Fast, ..Self::SAFE };
}

/// What is known about a branch at one level.
// Orca: TreeSupport3D.hpp::SupportElementState
#[derive(Clone, Copy, Debug)]
pub struct State {
    /// Level of its highest tip.
    pub top: usize,
    /// Near where it should go: the last place it was held to.
    aim: Point,
    /// Levels below the highest tip.
    pub depth: usize,
    /// Over how many levels it could widen, counting what it has left free around it.
    widened: usize,
    /// Extra levels of widening for the foot. Not a whole number after merging.
    foot: f64,
    /// How much it has gained from branches to the bed, in mm, if it stands on the object.
    object_growth: f64,
    /// Until this depth it should go straight down.
    hold: usize,
    pub to_bed: bool,
    /// There is a place to stand below.
    pub to_ledge: bool,
    /// It still needs the narrower gap.
    narrow: bool,
    pub carries_roof: bool,
    /// It has passed all narrow holes.
    safe: bool,
    last: Attempt,
    /// How many more levels are to be made dense, and how many dense ones are above.
    roof_left: usize,
    pub roof_depth: usize,
}

impl State {
    pub fn aim(&self) -> Point {
        self.aim
    }

    pub fn is_roof(&self) -> bool {
        self.roof_left > 0
    }

    // Orca: SupportElementState::propagate_down
    fn below(&self) -> Self {
        let roof = usize::from(self.is_roof());
        Self {
            depth: self.depth + 1,
            roof_left: self.roof_left - roof,
            roof_depth: self.roof_depth + roof,
            ..*self
        }
    }
}

/// A branch at one level.
#[derive(Debug)]
pub struct Element {
    pub state: State,
    /// Where its center can be.
    pub area: MultiPolygon,
    /// Indices in the level above. More than one where branches meet, none at tips.
    pub parents: Vec<u32>,
    /// Index in the level below.
    pub child: Option<u32>,
    /// Its center, once that is chosen.
    pub point: Option<Point>,
}

impl Element {
    // Orca: TreeSupport3D.cpp::RichInterfacePlacer::add_point_as_influence_area
    pub fn tip(organic: &Organic, tip: &Tip) -> Self {
        let (to_bed, to_ledge, safe) = match tip.route {
            Route::Bed { safe } => (true, true, safe),
            Route::Ledge { safe } => (false, true, safe),
            Route::Anywhere => (false, false, false),
        };
        let narrow = organic.gap > organic.narrow_gap;
        let recovers = organic.widens_tips();
        Self {
            state: State {
                top: tip.level,
                aim: tip.point,
                depth: 0,
                widened: 0,
                foot: 0.0,
                object_growth: 0.0,
                hold: tip.hold,
                to_bed,
                to_ledge,
                narrow,
                carries_roof: tip.under_roof > 0,
                safe,
                last: Attempt::SAFE,
                roof_left: if recovers { tip.hold } else { 0 },
                roof_depth: tip.under_roof,
            },
            area: circle(tip.point, START).merged(),
            parents: Vec::new(),
            child: None,
            point: Some(tip.point),
        }
    }
}

/// A branch on the way to the next level, which may still merge with others.
struct Moving {
    state: State,
    parents: Vec<u32>,
    area: MultiPolygon,
    /// Parts of the area from where it can get to the bed, and to the object. Both are empty if it must not merge.
    to_bed: MultiPolygon,
    to_object: MultiPolygon,
}

impl Organic<'_> {
    /// Radius that is kept free for a branch.
    pub fn free_radius(&self, state: &State) -> f64 {
        self.radius(state.widened, state.foot)
    }

    /// Radius of the branch as drawn. It widens even without the room for it, and is cut then.
    // Orca: TreeSupport3D.hpp::getEffectiveDTT
    pub fn drawn_radius(&self, state: &State) -> f64 {
        let widened =
            if state.widened < self.tip_levels { state.depth.min(self.tip_levels) } else { state.widened };
        self.radius(widened, state.foot)
    }

    pub fn least_depth_on_object(&self) -> usize {
        (LEAST_HEIGHT / self.object.slicing.layer_height).ceil() as usize
    }

    /// Goes down from all overhangs and returns every branch at every level.
    // Orca: TreeSupport3D.cpp::create_layer_pathing
    pub fn reach(
        &self,
        obstacles: &mut Obstacles,
        overhangs: &[MultiPolygon],
        roofs: &mut Roofs,
    ) -> Result<Vec<Vec<Element>>, SliceError> {
        let highest = overhangs.iter().rposition(|o| !o.is_empty()).unwrap_or(0);
        let count = highest.saturating_sub(self.levels_above).max(1);
        let mut branches: Vec<Vec<Element>> = (0..count).map(|_| Vec::new()).collect();

        // Merging takes most of the time, and there is little to merge between close levels.
        let height = self.object.slicing.layer_height;
        let rarest = (5.0 / (self.lean * height).max(0.1))
            .min(1.0 / (self.slow_lean * height).max(0.02))
            .min(3.0 / height)
            .max(1.0) as usize;
        let (mut every, mut since) = (1, usize::MAX / 2);
        let mut had_tips = false;
        for block in (0..=(count - 1) / BLOCK).rev() {
            let top = ((block + 1) * BLOCK).min(count - 1);
            let radii = branches[top].iter().map(|e| self.free_radius(&e.state));
            let widest = radii.fold(self.tip_radius, f64::max);
            let widest = (widest + BLOCK as f64 * self.growth)
                .max(self.foot_radius(block * BLOCK))
                .max(self.radius(BLOCK, 0.0));
            obstacles.load(block, self.tip_radius, widest);
            self.tips(block, obstacles, overhangs, roofs, &mut branches)?;
            for level in (block * BLOCK + 1..=top).rev() {
                self.job.check()?;
                let (lower, upper) = branches.split_at_mut(level);
                let (below, here) = (&mut lower[level - 1], &mut upper[0]);
                if here.is_empty() {
                    continue;
                }
                if had_tips {
                    every = 1;
                }
                since += 1;
                let merging = had_tips || since >= every;
                let moved: Vec<Option<Moving>> = here
                    .par_iter()
                    .enumerate()
                    .map(|(i, element)| self.go_down(obstacles, element, i as u32, level, merging))
                    .collect();
                for (element, moved) in here.iter_mut().zip(&moved) {
                    if moved.is_none() {
                        // It ends here, so the place is not chosen yet.
                        element.point = None;
                        element.state.to_ledge = false;
                    }
                }
                let mut moved: Vec<Moving> = moved.into_iter().flatten().collect();
                let brings_tips = !below.is_empty();
                if merging {
                    let before = moved.len();
                    moved = self.merge(obstacles, moved, level - 1);
                    if moved.len() == before && !had_tips {
                        every = (every + 1).min(rarest);
                    }
                    since = 0;
                }
                had_tips = brings_tips;
                below.extend(moved.into_iter().map(|m| Element {
                    // A branch that does not move is held to the place of the one above.
                    point: match m.parents.as_slice() {
                        &[parent] if !m.state.last.moves => here[parent as usize].point,
                        _ => None,
                    },
                    state: m.state,
                    area: m.area,
                    parents: m.parents,
                    child: None,
                }));
            }
        }
        for level in 1..branches.len() {
            let (lower, upper) = branches.split_at_mut(level);
            for (i, element) in lower[level - 1].iter().enumerate() {
                for &parent in &element.parents {
                    upper[0][parent as usize].child = Some(i as u32);
                }
            }
        }
        Ok(branches)
    }

    /// The ways to try for the next level, the best first.
    // Orca: TreeSupport3D.cpp::increase_areas_one_layer
    fn attempts(&self, state: &State, here: &Element, level: usize, merging: bool) -> Vec<Attempt> {
        let mut out: Vec<Attempt> = Vec::with_capacity(12);
        let mut add = |attempt: Attempt| {
            if !out.contains(&attempt) {
                out.push(attempt);
            }
        };
        let last = state.last;
        if state.depth < state.hold && state.safe {
            add(Attempt { moves: false, ..Attempt::SLOW });
        }
        // What was best for the last level likely is again.
        if last.moves
            && !last.forced
            && state.safe
            && !merging
            && (last.fast || last.pace == Pace::Slow)
            && (state.depth >= self.tip_levels || !last.fast)
        {
            add(Attempt { widen: true, narrow: false, ..last });
            add(Attempt { widen: false, narrow: false, ..last });
        }
        if state.safe {
            add(Attempt::SLOW);
            add(Attempt { widen: false, ..Attempt::SLOW });
            if state.depth < self.tip_levels {
                add(Attempt { fast: false, ..Attempt::SAFE });
            }
            add(Attempt::SAFE);
        } else {
            // See if the hole is passed. Tips ignore holes for a while, as most are none for a branch this thin.
            add(Attempt { moves: false, ..Attempt::SLOW });
            if state.depth < self.tip_levels.div_ceil(2) {
                add(Attempt { moves: false, fast: false, ..Attempt::FAST });
            }
            add(Attempt { moves: false, ..Attempt::SAFE });
        }
        add(Attempt { widen: false, ..Attempt::SAFE });
        if !state.safe {
            add(Attempt { widen: false, ..Attempt::FAST });
        }
        if state.narrow {
            out = out.into_iter().flat_map(|a| [a, Attempt { narrow: true, ..a }]).collect();
        }
        // On the object it is normal that there is no way on at some point.
        let stands =
            || self.standing_near(self.free_radius(state), level, here.area.bounds()).overlaps(&here.area);
        if state.to_bed || state.to_ledge && !stands() {
            out.push(Attempt { widen: false, forced: true, narrow: state.narrow, ..Attempt::FAST });
        }
        out
    }

    /// Moves a branch from `level` to the one below.
    fn go_down(
        &self,
        obstacles: &Obstacles,
        here: &Element,
        index: u32,
        level: usize,
        merging: bool,
    ) -> Option<Moving> {
        let old = &here.state;
        let state = old.below();
        let height = self.levels[level].height();
        let radius = self.free_radius(old);
        let same = |to: f64| obstacles.round_up(radius, old.narrow) == obstacles.round_up(to, old.narrow);
        let steep = self.lean * height;
        // The sides should not lean more than the limit. Where a branch widens its center can move further.
        let (mut extra, mut extra_slow) = (0.0, 0.0);
        let wider = self.radius(old.widened + 1, old.foot);
        if same(wider) || wider < self.branch_radius {
            extra += wider - radius;
        } else {
            extra_slow += (wider - radius).min(steep - self.slow_lean * height);
        }
        let foot = self.foot_radius(level - 1);
        if foot > 0.0 && foot < wider {
            if same(self.radius(old.widened + 1, old.foot + 1.0)) {
                extra += self.foot_growth;
            } else {
                extra_slow += self.foot_growth.min(steep - self.slow_lean * height - extra_slow).max(0.0);
            }
        }
        let fast = steep + extra;
        let slow = (self.slow_lean * height + extra + extra_slow).min(fast);
        let mut grown: [Option<MultiPolygon>; 2] = [None, None];
        for attempt in self.attempts(&state, here, level, merging) {
            let area = match attempt {
                Attempt { moves: false, .. } => &here.area,
                Attempt { forced: true, .. } => {
                    grown[1] = Some(self.widen(obstacles, here, level, fast * 1.5));
                    grown[1].as_ref()?
                }
                Attempt { fast: is_fast, .. } => grown[usize::from(is_fast)].get_or_insert_with(|| {
                    self.widen(obstacles, here, level, if is_fast { fast } else { slow })
                }),
            };
            if let Some(mut moving) = self.attempt(obstacles, &state, attempt, area, level - 1, merging) {
                moving.parents = vec![index];
                return Some(moving);
            }
        }
        None
    }

    /// Everything `by` mm around, without crossing the object.
    // Orca: TreeSupport3D.cpp::safe_offset_inc
    fn widen(&self, obstacles: &Obstacles, here: &Element, level: usize, by: f64) -> MultiPolygon {
        let radius = self.free_radius(&here.state);
        let steps = (by / (1.9 * (radius + self.narrow_gap))).ceil().max(1.0);
        let step = |area: &MultiPolygon| {
            area.offset_with(mm_to_units_f64(by / steps), ARC).simplify(mm_to_units_f64(RESOLUTION / 2.0))
        };
        let mut area = step(&here.area);
        for _ in 1..steps as usize {
            area = step(&cut_near(&area, obstacles.collision(radius, level, here.state.narrow)));
        }
        area
    }

    // Orca: TreeSupport3D.cpp::increase_single_area
    fn attempt(
        &self,
        obstacles: &Obstacles,
        from: &State,
        attempt: Attempt,
        area: &MultiPolygon,
        level: usize,
        merging: bool,
    ) -> Option<Moving> {
        let Attempt { pace, narrow, .. } = attempt;
        let mut state = *from;
        state.widened += usize::from(attempt.widen);
        let to_bed = |radius| cut_near(area, obstacles.avoid(radius, level, pace, true, narrow));
        let to_ledge = |radius| cut_near(area, obstacles.avoid(radius, level, pace, false, narrow));
        let anywhere = |radius| cut_near(area, obstacles.collision(radius, level, narrow));
        let exists = |area: &MultiPolygon| area.area() > TINY;

        let mut radius = self.free_radius(&state);
        let mut bed = MultiPolygon::new();
        let mut object = MultiPolygon::new();
        if merging || state.to_bed {
            bed = to_bed(radius);
            state.to_bed |= exists(&bed);
        }
        if !self.on_bed_only && (merging || !state.to_bed) {
            if merging || state.to_ledge {
                object = to_ledge(radius);
            }
            if !state.to_ledge {
                if merging && exists(&object) {
                    state.to_ledge = true;
                } else {
                    object = anywhere(radius);
                }
            }
        }
        if !exists(if state.to_bed { &bed } else { &object }) {
            return None;
        }
        if attempt.widen {
            let before = obstacles.round_up(radius, narrow);
            let fits = |to: f64| {
                obstacles.round_up(to, narrow) <= before
                    || exists(&if state.to_bed {
                        to_bed(to)
                    } else if state.to_ledge {
                        to_ledge(to)
                    } else {
                        anywhere(to)
                    })
            };
            // Tips that had no room to widen catch up.
            let drawn = self.drawn_radius(&state);
            if radius < self.branch_radius && radius < drawn {
                let target = drawn.min(self.branch_radius);
                let mut room = before;
                while room < target {
                    let next = obstacles.round_up(room + 1e-3, narrow);
                    if next <= room || !fits(next) {
                        break;
                    }
                    room = next;
                }
                while state.widened + 1 < state.depth
                    && self.radius(state.widened + 1, state.foot) <= room.min(drawn) + 1e-9
                {
                    state.widened += 1;
                }
                radius = self.free_radius(&state);
            }
            let faster = (self.foot_growth - self.growth).max(0.0);
            let drawn = self.drawn_radius(&state);
            if state.to_bed && faster > 0.0 && drawn >= self.branch_radius {
                let foot = ((self.foot_radius(level) - drawn) / faster).min(1.0);
                if foot > 0.0 && fits(self.radius(state.widened, state.foot + foot)) {
                    state.foot += foot;
                    radius = self.free_radius(&state);
                }
            }
            if obstacles.round_up(radius, narrow) != before {
                if state.to_bed {
                    bed = to_bed(radius);
                }
                if !self.on_bed_only && (!state.to_bed || merging) {
                    object = if state.to_ledge { to_ledge(radius) } else { anywhere(radius) };
                }
                if !exists(if state.to_bed { &bed } else { &object }) {
                    return None;
                }
            }
        }
        state.last = attempt;
        state.safe = pace != Pace::Fast;
        state.narrow &= narrow;
        if attempt.moves {
            state.hold = 0;
        }
        // A branch that has to get away from the object first should not merge.
        let bypass = !attempt.moves || narrow && state.depth < self.tip_levels;
        let area = cut_near(area, obstacles.collision(radius, level, state.narrow));
        if bypass || !merging {
            (bed, object) = (MultiPolygon::new(), MultiPolygon::new());
        }
        let area = if exists(&area) { area } else { return None };
        Some(Moving { state, parents: Vec::new(), area, to_bed: bed, to_object: object })
    }

    /// Merges branches whose areas meet, neighbours first. If far ones came first, all trees would lean towards a single
    /// one, and too few trunks would be left that reach the bed from high up and so get thick.
    // Orca: TreeSupport3D.cpp::merge_influence_areas
    fn merge(&self, obstacles: &Obstacles, moving: Vec<Moving>, level: usize) -> Vec<Moving> {
        let bounds: Vec<_> = moving
            .iter()
            .map(|m| {
                if m.to_bed.is_empty() {
                    m.to_object.bounds()
                } else {
                    m.to_bed.bounds().union(m.to_object.bounds())
                }
            })
            .collect();
        let radii: Vec<f64> = moving.iter().map(|m| self.drawn_radius(&m.state)).collect();
        let widest = mm_to_units_f64(radii.iter().copied().fold(0.0, f64::max));
        let mut by_x: Vec<usize> = (0..moving.len()).filter(|&i| !bounds[i].is_empty()).collect();
        by_x.sort_by_key(|&i| (bounds[i].min.x, i));
        let mut pairs: Vec<(i64, usize, usize)> = Vec::new();
        for (n, &i) in by_x.iter().enumerate() {
            let limit = f64::from(bounds[i].max.x) + widest;
            for &j in by_x[n + 1..].iter().take_while(|&&j| f64::from(bounds[j].min.x) <= limit) {
                let wider = mm_to_units_f64((radii[i] - radii[j]).abs());
                if bounds[i].inflated(wider).intersects(bounds[j]) {
                    let distance = moving[i].state.aim.distance_sq(moving[j].state.aim);
                    pairs.push((distance, i.min(j), i.max(j)));
                }
            }
        }
        if pairs.is_empty() {
            return moving;
        }
        pairs.par_sort_unstable();
        // Areas only get smaller by merging, so pairs that do not meet now never will at this level.
        let merged: Vec<(usize, usize, Moving)> = pairs
            .into_par_iter()
            .filter_map(|(_, i, j)| Some((i, j, self.merge_two(obstacles, &moving[i], &moving[j], level)?)))
            .collect();
        let mut into: HashMap<usize, usize> = HashMap::new();
        let mut moving: Vec<Option<Moving>> = moving.into_iter().map(Some).collect();
        for (i, j, both) in merged {
            let last = |mut i: usize| {
                while let Some(&next) = into.get(&i) {
                    i = next;
                }
                i
            };
            let (a, b) = (last(i), last(j));
            if a == b {
                continue;
            }
            let both = if (a, b) == (i, j) {
                Some(both)
            } else {
                match (&moving[a], &moving[b]) {
                    (Some(a), Some(b)) => self.merge_two(obstacles, a, b, level),
                    _ => None,
                }
            };
            if let Some(both) = both {
                (moving[a], moving[b]) = (None, None);
                into.insert(a, moving.len());
                into.insert(b, moving.len());
                moving.push(Some(both));
            }
        }
        moving.into_iter().flatten().collect()
    }

    /// `None` if the branches cannot become one here.
    // Orca: TreeSupport3D.cpp::merge_influence_areas_two_elements
    fn merge_two(&self, obstacles: &Obstacles, a: &Moving, b: &Moving, level: usize) -> Option<Moving> {
        if a.state.to_ledge != b.state.to_ledge || a.state.narrow != b.state.narrow {
            return None;
        }
        let bigger_first = self.free_radius(&a.state) >= self.free_radius(&b.state);
        let (big, small) = if bigger_first { (a, b) } else { (b, a) };
        if !big.state.safe && small.state.safe {
            return None;
        }
        let both_to_bed = a.state.to_bed && b.state.to_bed;
        let (drawn, thinner) = (self.drawn_radius(&big.state), self.drawn_radius(&small.state));
        let mut object_growth = a.state.object_growth.max(b.state.object_growth);
        if !both_to_bed {
            if a.state.to_bed != b.state.to_bed {
                let (bed, object) = if a.state.to_bed { (a, b) } else { (b, a) };
                let gain = self.drawn_radius(&bed.state) - self.drawn_radius(&object.state);
                if gain > 0.0 {
                    object_growth = object.state.object_growth + gain;
                    if object_growth > OBJECT_GROWTH {
                        return None;
                    }
                }
            }
            // Until it is known that a branch on the object is high enough to be drawn.
            let carry = a.state.carries_roof || b.state.carries_roof;
            if !carry && a.state.depth.max(b.state.depth) < self.least_depth_on_object() {
                return None;
            }
        }
        // The bigger branch takes up the smaller one wherever that is inside of it, which needs no common center.
        let delta = (drawn - thinner).abs();
        let radius = self.free_radius(&small.state);
        let meet = |small: &MultiPolygon, big: &MultiPolygon| {
            if small.is_empty() || big.is_empty() {
                return MultiPolygon::new();
            }
            if delta < 1e-3 {
                return small.intersection(big);
            }
            let collision = obstacles.collision(radius, level, a.state.narrow);
            let steps = (delta / (2.0 * (self.gap + radius))).ceil().max(1.0);
            let mut area = cut_near(&small.offset_with(mm_to_units_f64(delta / steps), ARC), collision);
            for _ in 1..steps as usize {
                area = cut_near(&area.offset_with(mm_to_units_f64(delta / steps), ARC), collision);
            }
            area.intersection(big)
        };
        let common = if both_to_bed {
            meet(&small.to_bed, &big.to_bed)
        } else {
            meet(&small.to_object, &big.to_object)
        };
        if common.area() <= TINY || common.offset(-mm_to_units_f64(LEAST_OVERLAP)).area() <= TINY {
            return None;
        }
        let (first, second) = (&a.state, &b.state);
        let higher = if first.top >= second.top { first } else { second };
        let mut state = State {
            aim: into_area(&common, higher.aim),
            depth: first.depth.max(second.depth),
            widened: first.widened.max(second.widened),
            foot: 0.0,
            object_growth,
            hold: first.hold.max(second.hold),
            to_bed: both_to_bed,
            carries_roof: first.carries_roof || second.carries_roof,
            safe: first.safe || second.safe,
            last: Attempt {
                pace: first.last.pace.min(second.last.pace),
                fast: first.last.fast && second.last.fast,
                ..Attempt::SLOW
            },
            roof_left: first.roof_left.max(second.roof_left),
            roof_depth: first.roof_depth.max(second.roof_depth),
            ..*higher
        };
        // Whatever the bigger foot had gained stays.
        let faster = (self.foot_growth - self.growth).max(0.0);
        if faster > 0.0 {
            let bigger = self.free_radius(first).max(self.free_radius(second));
            state.foot = (bigger - self.free_radius(&state)).max(0.0) / faster;
        }
        let area = meet(&small.area, &big.area).union(&common);
        let to_object = match both_to_bed {
            true if self.on_bed_only => MultiPolygon::new(),
            true => meet(&small.to_object, &big.to_object),
            false => common.clone(),
        };
        Some(Moving {
            state,
            parents: a.parents.iter().chain(&b.parents).copied().collect(),
            area,
            to_bed: if both_to_bed { common } else { MultiPolygon::new() },
            to_object,
        })
    }
}
