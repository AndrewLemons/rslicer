use rayon::prelude::*;
use rslicer_geometry::{AreaOps, Point, SegmentTree, glam::DVec2, mm_to_units_f64};
use rslicer_print::SliceError;

use super::Organic;
use super::reach::Element;
use crate::util::into_area;

/// How often branches are smoothed at most. It ends earlier once none is too close to the object.
const ROUNDS: usize = 100;
/// Kept free next to branches, in mm.
const MARGIN: f64 = 0.1;
/// The most that a center moves at once, in mm, to get away from the object and to smooth the branch.
const LARGEST_PUSH: f64 = 0.5;
const LARGEST_PULL: f64 = 0.2;
/// Overlaps up to this, in mm, are not worth another round.
const TOLERANCE: f64 = 1e-4;

/// A cross section of a branch while it is smoothed. Lengths are in mm.
struct Bead {
    level: usize,
    index: usize,
    /// Beads above and below, counted over all levels.
    parents: std::ops::Range<usize>,
    child: Option<usize>,
    radius: f64,
    /// Ends of branches stay where they are.
    fixed: bool,
    /// Levels it could touch the object at.
    levels: std::ops::Range<usize>,
}

/// Where a bead is, and how far it can move before it has to be compared with the object again.
#[derive(Clone, Copy)]
struct Place {
    at: DVec2,
    checked: DVec2,
    free: f64,
}

impl Organic<'_> {
    /// Chooses a center for every branch at every level, from the bottom up. Drops branches that cannot stand.
    // Orca: TreeSupport3D.cpp::create_nodes_from_area
    pub fn place(&self, branches: &mut [Vec<Element>]) {
        for level in 0..branches.len() {
            for i in 0..branches[level].len() {
                let element = &branches[level][i];
                let state = &element.state;
                // What stands above stays only if what it stands on is there.
                let held = match element.child {
                    _ if level == 0 => {
                        let point = into_area(&element.area, element.state.aim());
                        branches[level][i].point = Some(point);
                        true
                    }
                    Some(child) if branches[level - 1][child as usize].point.is_some() => {
                        if element.point.is_none() {
                            let below = branches[level - 1][child as usize].point.expect("checked above");
                            branches[level][i].point = Some(into_area(&element.area, below));
                        }
                        true
                    }
                    // The branch ends here, or what was below has been dropped.
                    _ => {
                        let too_low = state.depth < self.least_depth_on_object() && !state.carries_roof;
                        if state.to_bed || too_low || state.top == level {
                            branches[level][i].point = None;
                            false
                        } else {
                            self.stand(branches, level, i)
                        }
                    }
                };
                if !held {
                    branches[level][i].point = None;
                }
            }
        }
    }

    /// Finds the place on the object for the end of a branch. If that is higher up, the rest below is dropped and the branch
    /// ends there. Returns whether it ends at this level.
    // Orca: TreeSupport3D.cpp::set_to_model_contact_to_model_gracious
    fn stand(&self, branches: &mut [Vec<Element>], level: usize, index: usize) -> bool {
        let (mut l, mut i) = (level, index);
        let mut best = None;
        loop {
            let element = &branches[l][i];
            let standing = self.standing_near(self.free_radius(&element.state), l, element.area.bounds());
            let place = element.area.intersection(&standing);
            if !place.is_empty() {
                best = Some((l, i, into_area(&place, element.state.aim())));
            } else if best.is_some() || !element.state.to_ledge {
                break;
            }
            match element.parents.as_slice() {
                &[parent] if l + 1 < branches.len() => (l, i) = (l + 1, parent as usize),
                _ => break,
            }
        }
        // Otherwise it ends on whatever is below.
        let (l, i, point) = best.unwrap_or_else(|| {
            (level, index, into_area(&branches[level][index].area, branches[level][index].state.aim()))
        });
        let element = &mut branches[l][i];
        element.point = Some(point);
        element.state.to_ledge = best.is_some();
        element.child = None;
        l == level
    }

    /// Moves centers away from the object and straightens the branches.
    // Orca: TreeSupport3D.cpp::organic_smooth_branches_avoid_collisions
    pub fn smooth(&self, branches: &mut [Vec<Element>]) -> Result<(), SliceError> {
        let mut first = vec![0];
        for elements in branches.iter() {
            first.push(first[first.len() - 1] + elements.len());
        }
        let object: Vec<SegmentTree> = (0..self.levels.len().min(branches.len()))
            .into_par_iter()
            .map(|level| SegmentTree::from(&self.collision(0.0, level, true)))
            .collect();
        self.job.check()?;

        // Which beads are above each one, in one list.
        let mut above: Vec<usize> = Vec::new();
        let mut beads: Vec<Bead> = Vec::with_capacity(first[branches.len()]);
        let mut places: Vec<Place> = Vec::with_capacity(beads.capacity());
        for (level, elements) in branches.iter().enumerate() {
            for (index, element) in elements.iter().enumerate() {
                let start = above.len();
                if element.point.is_some() {
                    let there = |&p: &u32| branches[level + 1][p as usize].point.is_some();
                    let parents = element.parents.iter().filter(|p| there(p));
                    above.extend(parents.map(|&p| first[level + 1] + p as usize));
                }
                let child =
                    element.child.map(|c| c as usize).filter(|&c| branches[level - 1][c].point.is_some());
                let radius = self.drawn_radius(&element.state);
                let z = self.levels[level].print_z;
                beads.push(Bead {
                    level,
                    index,
                    parents: start..above.len(),
                    child: child.map(|c| first[level - 1] + c),
                    radius,
                    fixed: element.point.is_none() || start == above.len() || child.is_none() && level > 0,
                    levels: self.levels.partition_point(|l| l.print_z <= z - radius)
                        ..self.levels.partition_point(|l| l.print_z < z + radius).min(object.len()),
                });
                let at = element.point.map_or(DVec2::ZERO, Point::to_mm);
                places.push(Place { at, checked: at, free: 0.0 });
            }
        }
        // Branches cannot hit what is below their foot or above their tip.
        let mut foot: Vec<usize> = Vec::with_capacity(beads.len());
        for bead in &mut beads {
            foot.push(bead.child.map_or(bead.level, |c| foot[c]));
            bead.levels.start = bead.levels.start.max(foot[foot.len() - 1]);
        }
        let mut tip = vec![0; beads.len()];
        for (i, bead) in beads.iter_mut().enumerate().rev() {
            tip[i] = above[bead.parents.clone()].iter().map(|&p| tip[p]).min().unwrap_or(bead.level);
            bead.levels.end = bead.levels.end.min(tip[i] + 1);
        }

        let slow = |level: usize| self.slow_lean * self.levels[level].height();
        // Keeps `to` within reach of another bead, unless it is further away already.
        let tie = |to: DVec2, now: DVec2, other: DVec2, reach: f64| {
            let reach = reach.max(now.distance(other));
            let distance = to.distance(other);
            if distance > reach { other + (to - other) * (reach / distance) } else { to }
        };
        for _ in 0..ROUNDS {
            self.job.check()?;
            let before = places.clone();
            let pushed: usize = places
                .par_iter_mut()
                .zip(&beads)
                .with_min_len(256)
                .map(|(place, bead)| {
                    if bead.fixed {
                        return 0;
                    }
                    let mut at = place.at;
                    let above = &above[bead.parents.clone()];
                    let limit = |to: DVec2, now: DVec2| {
                        let mut to = to;
                        if let Some(child) = bead.child {
                            let reach = (beads[child].radius - bead.radius).max(0.0) + slow(bead.level);
                            to = tie(to, now, before[child].at, reach);
                        }
                        for &p in above {
                            let reach = (bead.radius - beads[p].radius).max(0.0) + slow(bead.level + 1);
                            to = tie(to, now, before[p].at, reach);
                        }
                        to
                    };
                    let mut pushed = 0;
                    if at.distance(place.checked) >= place.free {
                        let (depth, from) = self.overlap(&object, bead, at);
                        place.checked = at;
                        place.free = (-depth).max(0.0);
                        if depth > 0.0 {
                            pushed = usize::from(depth > TOLERANCE);
                            let push = (depth + MARGIN).min(LARGEST_PUSH);
                            let way = (at - from).normalize_or_zero();
                            at = limit(at + way * push, at);
                        }
                    }
                    let mut sum: DVec2 = above.iter().map(|&p| before[p].at).sum();
                    let mut weight = above.len() as f64;
                    if let Some(child) = bead.child {
                        sum += before[child].at * weight;
                        weight *= 2.0;
                    }
                    let pull = (sum / weight - at) * 0.5;
                    if pull != DVec2::ZERO {
                        at = limit(at + pull.clamp_length_max(LARGEST_PULL), at);
                    }
                    place.at = at;
                    pushed
                })
                .sum();
            if pushed == 0 {
                break;
            }
        }
        for (bead, place) in beads.iter().zip(&places).filter(|b| !b.0.fixed) {
            branches[bead.level][bead.index].point = Some(Point::from_mm(place.at));
        }
        Ok(())
    }

    /// How deep the sphere around a bead reaches into the object, or minus the distance if it does not, and the point of the
    /// object that is the reason.
    fn overlap(&self, object: &[SegmentTree], bead: &Bead, at: DVec2) -> (f64, DVec2) {
        /// Distances above this, in mm, do not have to be known.
        const FAR: f64 = 1.0;
        let center = Point::from_mm(at);
        let z = self.levels[bead.level].print_z;
        let (mut deepest, mut from) = (-FAR, at);
        for level in bead.levels.clone() {
            let up = self.levels[level].print_z - z;
            let square = bead.radius * bead.radius - up * up;
            if square <= 0.0 {
                continue;
            }
            let radius = square.sqrt();
            // Only what is deeper than what was found before matters.
            if let Some(near) = object[level].nearest_within(center, mm_to_units_f64(radius - deepest)) {
                let depth = radius - near.distance / rslicer_geometry::UNITS_PER_MM;
                if depth > deepest {
                    (deepest, from) = (depth, near.point.to_mm());
                }
            }
        }
        (deepest, from)
    }
}
