//! Makes seams of layers on top of each other form smooth lines.

use std::cell::RefCell;
use std::ops::Range;

use rayon::prelude::*;
use rslicer_config::enums::SeamPosition;
use rslicer_geometry::glam::{DVec2, DVec3, Vec2};
use rslicer_geometry::{DisjointSets, Point, Rect, RectIndex, UNITS_PER_MM};
use rslicer_print::{Job, SliceError};
use rustc_hash::FxHashMap;

use super::candidates::{Judge, Kind, LayerCandidates, PAINT_STEP, SHARP, angle_penalty};
use super::contours::{Contours, LayerIndex};
use super::spline::Spline;

// Orca: SeamPlacer.hpp
/// How far the next seam may be, in line widths.
const REACH: f32 = 4.0;
/// Fewer seams than this are not worth aligning.
const MIN_LAYERS: usize = 6;
/// Length in mm of a piece of the curve through the seams.
const PIECE: f64 = 4.0;
/// Corners in painted parts pull seams from the first of these angles on, and most from the second.
const SOFT_CORNER: Range<f32> = 15.0 / 180.0 * std::f32::consts::PI..30.0 / 180.0 * std::f32::consts::PI;

/// A layer and one of its candidates.
type Place = (usize, usize);

/// Where the seam of a wall is, and the candidate next to it.
pub(super) type Chosen = (usize, Vec2);

/// Walls that see each other's seams, or are connected by others that do.
///
/// A line goes on to a wall of the next layer that has a candidate within reach. So walls that are farther apart than that
/// never meet, and their seams can be aligned at the same time.
struct Groups {
    /// The group of each wall of each layer, and its number within the group.
    slots: Vec<Vec<Slot>>,
    /// Number of walls in each group.
    sizes: Vec<usize>,
}

#[derive(Clone, Copy)]
struct Slot {
    group: u32,
    index: u32,
}

impl Groups {
    fn new(layers: &[LayerCandidates]) -> Self {
        let widths = layers.iter().flat_map(|l| &l.walls).map(|w| w.width);
        // One reach for all is simple, and too large a one only makes groups larger. Rounding must not make it smaller.
        let reach = f64::from(REACH * widths.fold(0.0, f32::max)) * UNITS_PER_MM + 2.0;
        let of_wall = |layer: &LayerCandidates, wall: usize| {
            Rect::from_points(layer.of(wall).iter().map(|c| Point::from_mm(c.at.as_dvec2())))
        };
        let boxes: Vec<RectIndex> = layers
            .par_iter()
            .map(|l| RectIndex::new((0..l.walls.len()).map(|w| of_wall(l, w)).collect()))
            .collect();
        let near: Vec<Vec<(usize, usize)>> = boxes
            .par_windows(2)
            .map(|pair| {
                let of = |(wall, bounds): (usize, &Rect)| {
                    pair[0].near(bounds.inflated(reach)).into_iter().map(move |below| (below, wall))
                };
                pair[1].boxes().iter().enumerate().flat_map(of).collect()
            })
            .collect();
        let starts: Vec<usize> = layers
            .iter()
            .scan(0, |count, layer| Some(std::mem::replace(count, *count + layer.walls.len())))
            .collect();
        let mut sets = DisjointSets::new(layers.iter().map(|l| l.walls.len()).sum());
        for (starts, near) in starts.windows(2).zip(near) {
            for (below, wall) in near {
                sets.join(starts[0] + below, starts[1] + wall);
            }
        }
        let (groups, count) = sets.groups();
        let mut sizes = vec![0; count];
        let mut slot = |&group: &u32| {
            let size = &mut sizes[group as usize];
            *size += 1;
            Slot { group, index: *size as u32 - 1 }
        };
        let of_layer = |(layer, &start): (&LayerCandidates, &usize)| {
            groups[start..start + layer.walls.len()].iter().map(&mut slot).collect()
        };
        let slots = layers.iter().zip(&starts).map(of_layer).collect();
        Self { slots, sizes }
    }
}

/// Aligns the seams of one group of walls.
struct Aligner<'a> {
    layers: &'a [LayerCandidates],
    /// Heights of the layers in mm.
    heights: &'a [f32],
    judge: Judge,
    contours: Contours<'a>,
    /// The best candidate for each wall.
    best: &'a [Vec<usize>],
    groups: &'a Groups,
    /// By number in the group.
    placed: Vec<Option<Chosen>>,
    /// Where lines went on since the last seams were placed. Those that look for a longer one mostly take the same way.
    steps: RefCell<FxHashMap<(Place, bool, u32), Option<Place>>>,
    nozzle: f32,
}

/// Aligns the seams, given the best candidate of each wall. Walls whose seam does not become a part of a line are left out.
// Orca: SeamPlacer.cpp::SeamPlacer::align_seam_points
pub(super) fn align(
    job: &Job,
    layers: &[LayerCandidates],
    heights: &[f32],
    judge: Judge,
    best: &[Vec<usize>],
    nozzle: f64,
) -> Result<Vec<Vec<Option<Chosen>>>, SliceError> {
    align_groups(job, layers, heights, judge, best, nozzle, &Groups::new(layers))
}

fn align_groups(
    job: &Job,
    layers: &[LayerCandidates],
    heights: &[f32],
    judge: Judge,
    best: &[Vec<usize>],
    nozzle: f64,
    groups: &Groups,
) -> Result<Vec<Vec<Option<Chosen>>>, SliceError> {
    let mut seams: Vec<Place> =
        best.iter().enumerate().flat_map(|(l, b)| b.iter().map(move |&c| (l, c))).collect();
    // Not a strict order, so sorting must not rely on it: compare what the judge looks at, one after the other.
    seams.sort_by(|a, b| {
        let [a, b] = [a, b].map(|p| &layers[p.0].candidates[p.1]);
        match (judge.is_better(a, b, Vec2::ZERO), judge.is_better(b, a, Vec2::ZERO)) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => std::cmp::Ordering::Equal,
        }
    });
    let mut lists: Vec<Vec<Place>> = groups.sizes.iter().map(|&size| Vec::with_capacity(size)).collect();
    for seam in seams {
        let wall = layers[seam.0].candidates[seam.1].wall as usize;
        lists[groups.slots[seam.0][wall].group as usize].push(seam);
    }
    let indices = LayerIndex::of(layers);
    let work = |seams: Vec<Place>| {
        let aligner = Aligner {
            layers,
            heights,
            judge,
            contours: Contours::new(layers, &indices, nozzle),
            best,
            groups,
            placed: vec![None; seams.len()],
            steps: RefCell::default(),
            nozzle: nozzle as f32,
        };
        aligner.align(job, seams)
    };
    let placed = lists.into_par_iter().with_max_len(1).map(work).collect::<Result<Vec<_>, SliceError>>()?;
    let of = |slot: &Slot| placed[slot.group as usize][slot.index as usize];
    Ok(groups.slots.iter().map(|walls| walls.iter().map(of).collect()).collect())
}

impl Aligner<'_> {
    /// Takes the seams from the best to the worst.
    fn align(mut self, job: &Job, seams: Vec<Place>) -> Result<Vec<Option<Chosen>>, SliceError> {
        for seam in seams {
            while !self.is_placed(seam) {
                job.check()?;
                let mut line = self.line_through(seam);
                let step = 1 + line.len() / 20;
                let mut i = 0;
                while i < line.len() {
                    let (layer, candidate) = line[i];
                    let wall = self.layers[layer].candidates[candidate].wall as usize;
                    let other = self.line_through((layer, self.best[layer][wall]));
                    if other.len() > line.len() {
                        line = other;
                    }
                    i += step;
                }
                if line.len() < MIN_LAYERS {
                    break;
                }
                line.sort_unstable();
                self.straighten(&line);
                self.steps.get_mut().clear();
            }
        }
        Ok(self.placed)
    }

    fn slot(&self, (layer, candidate): Place) -> usize {
        let wall = self.layers[layer].candidates[candidate].wall as usize;
        self.groups.slots[layer][wall].index as usize
    }

    fn is_placed(&self, place: Place) -> bool {
        self.placed[self.slot(place)].is_some()
    }

    /// Follows a seam upward and downward.
    // Orca: SeamPlacer.cpp::SeamPlacer::find_seam_string
    fn line_through(&self, start: Place) -> Vec<Place> {
        let reach = REACH * self.layers[start.0].wall_of(start.1).width;
        let mut line = vec![start];
        for up in [true, false] {
            let mut last = start;
            while let Some(next) = self.next(last, up, reach) {
                line.push(next);
                last = next;
            }
        }
        line
    }

    fn next(&self, from: Place, up: bool, reach: f32) -> Option<Place> {
        let key = (from, up, reach.to_bits());
        if let Some(known) = self.steps.borrow().get(&key) {
            return *known;
        }
        let next = self.find_next(from, up, reach);
        self.steps.borrow_mut().insert(key, next);
        next
    }

    // Orca: SeamPlacer.cpp::SeamPlacer::find_next_seam_in_layer
    fn find_next(&self, from: Place, up: bool, reach: f32) -> Option<Place> {
        let target = if up { from.0 + 1 } else { from.0.checked_sub(1)? };
        let layer = self.layers.get(target)?;
        let walls = self.contours.next(from.0, from.1, up, f64::from(reach));
        let at = self.layers[from.0].candidates[from.1].at;
        let all = &layer.candidates;
        let mut found: Option<(usize, usize, f64)> = None;
        layer.tree.within(at, f64::from(reach), |i, distance| {
            let is_free = !self.is_placed((target, i));
            if !is_free || !walls.is_empty() && !walls.contains(&all[i].wall) {
                return;
            }
            let (best, nearest, nearest_distance) = found.get_or_insert((i, i, distance));
            if self.judge.is_better(&all[i], &all[*best], at) {
                *best = i;
            }
            if (distance, i) < (*nearest_distance, *nearest) {
                (*nearest, *nearest_distance) = (i, distance);
            }
        });
        let (best, nearest, _) = found?;
        let wall = all[nearest].wall as usize;
        let chosen = self.best[target][wall];
        let seam = &all[chosen];
        if seam.is_central && seam.at.distance(at) < 3.0 * reach {
            return Some((target, chosen));
        }
        [nearest, best]
            .into_iter()
            .find(|&i| self.judge.is_good_enough(&all[i], seam, layer.wall_of(i).width))
            .map(|i| (target, i))
    }

    /// Puts a curve through the seams and moves them there, except at corners.
    fn straighten(&mut self, line: &[Place]) {
        let candidate = |p: &Place| &self.layers[p.0].candidates[p.1];
        let position = |p: &Place| candidate(p).at.as_dvec2().extend(f64::from(self.heights[p.0]));
        let mut length = 0.0;
        let mut values: Vec<(f64, DVec2, f64)> = vec![];
        for (i, place) in line.iter().enumerate() {
            let c = candidate(place);
            let at = position(place);
            let bend = match (i.checked_sub(1).map(|i| position(&line[i])), line.get(i + 1).map(position)) {
                (Some(before), Some(after)) => DVec3::angle_between(at - before, after - at) as f32,
                _ => 0.0,
            };
            let mut weight = 1.0 / (0.1 + angle_penalty(c.angle));
            // Where the seam wanders more than the wall turns, it needs a stiffer curve.
            let mut influence = if bend > 2.0 * c.angle.abs() { -0.8 } else { 1.0 };
            if c.kind == Kind::Enforced {
                influence = 1.0;
                weight += 3.0;
            }
            if i > 0 {
                length += influence * position(&line[i - 1]).distance(at);
            }
            values.push((at.z, at.truncate(), f64::from(weight)));
        }
        if self.judge.mode == SeamPosition::Back {
            length *= 0.3;
        }
        let curve = Spline::fit(&values, ((length.max(0.0) / PIECE) as usize).max(1));
        for &(layer, index) in line {
            let candidates = &self.layers[layer];
            let c = &candidates.candidates[index];
            let mut hold = (c.angle.abs() / SHARP).powi(3).min(1.0);
            if hold < 1.0 && c.kind == Kind::Enforced {
                let width = candidates.wall_of(index).width.max(self.nozzle);
                hold = hold.max(0.4 * corner_influence(candidates, index, width, 2.0 * width));
            }
            let at = if hold >= 1.0 {
                c.at
            } else {
                let target = c.at.lerp(curve.at(f64::from(self.heights[layer])).as_vec2(), 1.0 - hold);
                place_on_wall(candidates, index, target)
            };
            let slot = self.slot((layer, index));
            self.placed[slot] = Some((index, at));
        }
    }
}

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// How much corners near a candidate hold the seam, from 0 to 1. They count fully up to `full` mm, and not at all from
/// `end` mm on.
// Orca: SeamPlacer.cpp::enforced_corner_influence
fn corner_influence(layer: &LayerCandidates, index: usize, full: f32, end: f32) -> f32 {
    let wall = layer.wall_of(index);
    let all = &layer.candidates;
    let influence = |i: usize, distance: f32| {
        let corner = (all[i].angle.abs() - SOFT_CORNER.start) / (SOFT_CORNER.end - SOFT_CORNER.start);
        smoothstep(corner) * (1.0 - smoothstep((distance - full) / (end - full)))
    };
    let mut most = influence(index, 0.0);
    for forward in [false, true] {
        let (mut i, mut distance) = (index, 0.0);
        for _ in 1..wall.len() {
            let next = if forward { wall.next(i) } else { wall.previous(i) };
            distance += all[i].at.distance(all[next].at);
            if distance >= end || most >= 1.0 {
                break;
            }
            most = most.max(influence(next, distance));
            i = next;
        }
    }
    most
}

/// The place on the wall of a candidate that `target` is straight in front of. It stays among candidates of its kind, or
/// at least out of what is blocked.
// Orca: SeamPlacer.cpp::place_on_loop
fn place_on_wall(layer: &LayerCandidates, index: usize, target: Vec2) -> Vec2 {
    let wall = layer.wall_of(index);
    let all = &layer.candidates;
    if wall.len() < 2 {
        return all[index].at;
    }
    let at = |i: usize| all[i].at.as_dvec2();
    let step = |i: usize, forward: bool| if forward { wall.next(i) } else { wall.previous(i) };
    let normal = |a: usize, b: usize| (at(b) - at(a)).perp().normalize_or_zero();
    let corner_normal = |i: usize| {
        let distinct = |forward: bool| {
            let mut j = step(i, forward);
            while j != i && at(j) == at(i) {
                j = step(j, forward);
            }
            j
        };
        (normal(distinct(false), i) + normal(i, distinct(true))).normalize_or_zero()
    };

    // Turns the direction from one corner to the next, and looks where it meets the target.
    let target = target.as_dvec2();
    let (mut best, mut best_distance, mut best_at) = (None, f64::INFINITY, 0.0);
    // Going both ways at once finds the nearest places early, so that others need not be looked at closely.
    let (mut walked, mut cursor) = ([0.0, 0.0], [index, index]);
    for _ in 0..wall.len() {
        let forward = walked[1] <= walked[0];
        let i = cursor[usize::from(forward)];
        let j = step(i, forward);
        let (a, b) = if forward { (i, j) } else { (j, i) };
        let way = at(b) - at(a);
        let length = way.length();
        let to = target - at(a);
        let nearest = if length > 0.0 { (to.dot(way) / (length * length)).clamp(0.0, 1.0) } else { 0.0 };
        if length > 0.0 && (to - way * nearest).length_squared() < best_distance {
            let (mut from, mut until) = (corner_normal(a), corner_normal(b));
            if from == DVec2::ZERO || until == DVec2::ZERO {
                from = normal(a, b);
                until = from;
            }
            let turn = until - from;
            let c = [to.perp_dot(from), to.perp_dot(turn) - way.perp_dot(from), -way.perp_dot(turn)];
            for u in roots(c, nearest).into_iter().flatten().filter(|u| (0.0..=1.0).contains(u)) {
                let distance = (to - way * u).length_squared();
                if distance < best_distance {
                    best_distance = distance;
                    best = Some(at(a) + way * u);
                    let along = walked[usize::from(forward)] + if forward { u } else { 1.0 - u } * length;
                    best_at = if forward { along } else { -along };
                }
            }
        }
        walked[usize::from(forward)] += length;
        cursor[usize::from(forward)] = j;
    }
    let Some(best) = best else { return all[index].at };
    let around = walked[0] + walked[1];
    let ahead = if best_at < 0.0 { around + best_at } else { best_at };
    let limits = [false, true].map(|forward| limit(layer, index, forward));
    let result = match limits {
        [Some((behind, a)), Some((front, b))] if ahead > front && around - ahead > behind => {
            if b.distance_squared(best) <= a.distance_squared(best) { b } else { a }
        }
        _ => best,
    };
    result.as_vec2()
}

/// Solutions of `c₀ + c₁·u + c₂·u² = 0`. If everything is one, that is `any`.
fn roots([c0, c1, c2]: [f64; 3], any: f64) -> [Option<f64>; 2] {
    const ZERO: f64 = 1e-12;
    if c2.abs() < ZERO {
        let single = if c1.abs() >= ZERO { Some(-c0 / c1) } else { (c0.abs() < ZERO).then_some(any) };
        return [single, None];
    }
    let discriminant = c1 * c1 - 4.0 * c2 * c0;
    if discriminant < 0.0 {
        return [None, None];
    }
    [-1.0, 1.0].map(|sign| Some((-c1 + sign * discriminant.sqrt()) / (2.0 * c2)))
}

/// How far in mm the seam may move from a candidate in one direction, and the place there.
fn limit(layer: &LayerCandidates, index: usize, forward: bool) -> Option<(f64, DVec2)> {
    let wall = layer.wall_of(index);
    let all = &layer.candidates;
    let kind = all[index].kind;
    let at = |i: usize| all[i].at.as_dvec2();
    let mut distance = 0.0;
    let mut extra = if kind == Kind::Enforced && !wall.exact_enforced { PAINT_STEP } else { 0.0 };
    let mut is_inside = true;
    let mut i = index;
    for _ in 0..wall.len() {
        let next = if forward { wall.next(i) } else { wall.previous(i) };
        let other = all[next].kind;
        is_inside &= match kind {
            Kind::Enforced => other == Kind::Enforced,
            Kind::Neutral => other != Kind::Blocked,
            Kind::Blocked => true,
        };
        if !is_inside && (kind != Kind::Enforced || other == Kind::Blocked) {
            return Some((distance, at(i)));
        }
        let length = at(i).distance(at(next));
        if !is_inside {
            if extra < length {
                return Some((distance + extra, at(i).lerp(at(next), extra / length)));
            }
            extra -= length;
        }
        distance += length;
        i = next;
    }
    None
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::KdTree;

    use super::*;
    use crate::seam::candidates::{Candidate, Wall};

    const WIDTH: f32 = 0.45;
    const SIDES: usize = 14;

    /// A layer with a ring around each of some places, whose corners are as good as chance has it.
    fn layer(places: &[(Vec2, f32)], random: &mut impl FnMut() -> f32) -> LayerCandidates {
        let (mut walls, mut candidates) = (Vec::new(), Vec::new());
        for &(middle, radius) in places {
            let start = candidates.len();
            for corner in 0..SIDES {
                let turn = corner as f32 / SIDES as f32 * std::f32::consts::TAU;
                let kinds = [Kind::Blocked, Kind::Enforced, Kind::Neutral];
                candidates.push(Candidate {
                    at: middle + Vec2::from_angle(turn) * radius,
                    visibility: random(),
                    overhang: (random() - 0.8).max(0.0),
                    unsupported: 0.0,
                    depth: 0.0,
                    angle: random() * 2.0 - 1.0,
                    kind: kinds[((random() * 40.0) as usize).min(2)],
                    is_central: random() > 0.99,
                    wall: walls.len() as u32,
                });
            }
            walls.push(Wall {
                start,
                end: candidates.len(),
                is_hole: false,
                is_loop: true,
                width: WIDTH,
                exact_enforced: false,
                exact_blocked: false,
                fixed: None,
            });
        }
        let tree = KdTree::new(candidates.iter().map(|c| c.at));
        LayerCandidates { walls, candidates, tree, zones: Vec::new() }
    }

    /// All walls in one group, as if they could all see each other.
    fn together(layers: &[LayerCandidates]) -> Groups {
        let mut index = 0..;
        let mut slot = |_: &Wall| Slot { group: 0, index: index.next().unwrap() };
        let slots: Vec<Vec<Slot>> = layers.iter().map(|l| l.walls.iter().map(&mut slot).collect()).collect();
        Groups { sizes: vec![slots.iter().map(Vec::len).sum()], slots }
    }

    #[test]
    fn groups_align_as_if_all_were_one() {
        let mut seed = 5u32;
        let mut random = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32
        };
        let reach = REACH * WIDTH;
        let apart = |gap: f32| vec![(Vec2::ZERO, 2.0), (Vec2::new(4.0 + gap, 0.0), 2.0)];
        let field: Vec<(Vec2, f32)> =
            (0..49).map(|i| (Vec2::new((i % 7) as f32, (i / 7) as f32) * 5.0, 1.5)).collect();
        // What stands where on each layer, and the number of groups.
        type Places<'a> = Box<dyn Fn(usize) -> Vec<(Vec2, f32)> + 'a>;
        let shapes: [(Places, usize); 5] = [
            (Box::new(|_| field.clone()), 49),
            (Box::new(|_| apart(reach - 0.01)), 1),
            (Box::new(|_| apart(reach + 0.01)), 2),
            // Two bodies that become one, and two that lean toward each other.
            (Box::new(|l| if l < 25 { apart(3.0) } else { vec![(Vec2::new(3.5, 0.0), 5.5)] }), 1),
            (Box::new(|l| apart(4.0 - l as f32 * 0.08)), 1),
        ];
        for (shape, (places, count)) in shapes.iter().enumerate() {
            let layers: Vec<LayerCandidates> = (0..40).map(|l| layer(&places(l), &mut random)).collect();
            let heights: Vec<f32> = (0..40).map(|l| l as f32 * 0.2).collect();
            let groups = Groups::new(&layers);
            assert_eq!(groups.sizes.len(), *count, "shape {shape}");
            for mode in [SeamPosition::Aligned, SeamPosition::Back] {
                let judge = Judge { mode };
                let best_of = |l: &LayerCandidates| {
                    (0..l.walls.len()).map(|w| judge.best(l, w, Vec2::ZERO)).collect::<Vec<_>>()
                };
                let best: Vec<Vec<usize>> = layers.iter().map(best_of).collect();
                let align = |groups: &Groups| {
                    align_groups(&Job::default(), &layers, &heights, judge, &best, 0.4, groups).unwrap()
                };
                let found = align(&groups);
                assert!(found.iter().flatten().flatten().count() > 20, "shape {shape}");
                assert_eq!(found, align(&together(&layers)), "shape {shape}");
            }
        }
    }
}
