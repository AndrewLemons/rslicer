//! Finds which walls of the next layer continue a wall, so that aligned seams do not jump to another one nearby.
//!
//! Orca: SeamContour.cpp

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::rc::Rc;

use rayon::prelude::*;
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{Point, Rect, Segment, SegmentTree};

use super::candidates::LayerCandidates;

/// Outlines that differ by less than this many nozzle diameters on all sides may be the same.
const BOUNDS: f64 = 1.25;
/// Parts of the width of a line.
const NOISE: f64 = 0.125;
const CLEARLY_CLOSER: f64 = 0.25;
/// Degrees.
const CLEARLY_STRAIGHTER: f64 = 5.0;
/// Cosine of the angle by which a wall may turn from one layer to the next.
const SAME_DIRECTION: f64 = 0.5;

/// Among more walls than this within reach, none is the clear continuation. Each of them would be compared with as many.
const CROWD: usize = 16;

/// Answers that are remembered. Neighboring seams ask again soon or not at all.
const MOST_KNOWN: usize = 1 << 17;

/// Walls to look for seams on, or none if any will do.
type Matches = Rc<[u32]>;

pub(super) struct Contours<'a> {
    layers: &'a [LayerCandidates],
    indices: &'a [LayerIndex],
    /// Largest nozzle diameter in mm.
    nozzle: f64,
    known: RefCell<BTreeMap<(u32, u32, bool, u32), Matches>>,
    #[cfg(test)]
    visited: std::cell::Cell<usize>,
}

/// Finds what is near a place on a layer. Rough layers have thousands of walls, and all of them ask.
///
/// The trees round to units, so they are only asked for a little more than what is needed.
pub(super) struct LayerIndex {
    /// Of each wall.
    bounds: Vec<[DVec2; 2]>,
    /// The diagonals of the bounds.
    walls: SegmentTree,
    /// From each candidate to the next one on its wall.
    sides: SegmentTree,
}

/// The nearest place on a wall.
#[derive(Clone, Copy)]
struct Foot {
    at: DVec2,
    distance: f64,
}

/// What came out of a search.
enum Found {
    Walls(Vec<u32>),
    /// There are lines nearby that do not go around anything, or too many walls, so nothing is known.
    Unclear,
}

fn gap([min, max]: [DVec2; 2], p: DVec2) -> f64 {
    ((min - p).max(DVec2::ZERO) + (p - max).max(DVec2::ZERO)).length()
}

fn around(p: DVec2, reach: f64) -> Rect {
    Rect::new(Point::from_mm(p - reach), Point::from_mm(p + reach)).inflated(2.0)
}

impl LayerIndex {
    /// For all layers, which every [`Contours`] can share.
    pub fn of(layers: &[LayerCandidates]) -> Vec<Self> {
        layers.par_iter().map(Self::new).collect()
    }

    fn new(layer: &LayerCandidates) -> Self {
        let of_wall = |wall: usize| {
            let start = [DVec2::INFINITY, DVec2::NEG_INFINITY];
            layer.of(wall).iter().map(|c| c.at.as_dvec2()).fold(start, |[a, b], p| [a.min(p), b.max(p)])
        };
        let bounds: Vec<_> = (0..layer.walls.len()).map(of_wall).collect();
        let segment = |a: DVec2, b: DVec2| Segment { a: Point::from_mm(a), b: Point::from_mm(b) };
        let sides = (0..layer.candidates.len()).map(|i| side(layer, i));
        Self {
            walls: SegmentTree::from_segments(bounds.iter().map(|&[min, max]| segment(min, max))),
            sides: SegmentTree::from_segments(sides.map(|(a, b)| segment(a, b))),
            bounds,
        }
    }
}

/// The nearest place to `p` between two others.
fn foot(a: DVec2, b: DVec2, p: DVec2) -> DVec2 {
    let way = b - a;
    let length_sq = way.length_squared();
    let t = if length_sq > 0.0 { ((p - a).dot(way) / length_sq).clamp(0.0, 1.0) } else { 0.0 };
    a + way * t
}

/// From a candidate to the next one.
fn side(layer: &LayerCandidates, i: usize) -> (DVec2, DVec2) {
    let end = layer.wall_of(i).next(i);
    (layer.candidates[i].at.as_dvec2(), layer.candidates[end].at.as_dvec2())
}

impl<'a> Contours<'a> {
    pub fn new(layers: &'a [LayerCandidates], indices: &'a [LayerIndex], nozzle: f64) -> Self {
        Self {
            layers,
            indices,
            nozzle,
            known: RefCell::default(),
            #[cfg(test)]
            visited: Default::default(),
        }
    }

    fn index(&self, layer: usize) -> &LayerIndex {
        &self.indices[layer]
    }

    /// Calls `visit` with at least all sides that touch `place`, by their first candidate.
    fn visit_sides(&self, layer: usize, place: Rect, mut visit: impl FnMut(usize, DVec2, DVec2)) {
        let _ = self.index(layer).sides.visit_in_rect(place, |i, _| {
            #[cfg(test)]
            self.visited.update(|n| n + 1);
            let (a, b) = side(&self.layers[layer], i);
            visit(i, a, b);
            ControlFlow::Continue(())
        });
    }

    /// The walls that go on from a candidate on the layer above or below. If there are none, all walls will do.
    // Orca: SeamContour.cpp::Resolver::resolve
    pub fn next(&self, layer: usize, candidate: usize, up: bool, radius: f64) -> Matches {
        let key = (layer as u32, candidate as u32, up, (radius as f32).to_bits());
        if let Some(known) = self.known.borrow().get(&key) {
            return known.clone();
        }
        let c = &self.layers[layer].candidates[candidate];
        let wall = c.wall as usize;
        let info = &self.layers[layer].walls[wall];
        let is_known = info.is_loop && info.len() >= 3;
        let found = is_known.then(|| self.search(layer, wall, c.at.as_dvec2(), up, radius, true));
        let matches: Matches = match found {
            Some(Found::Walls(walls)) => walls.into(),
            _ => [].into(),
        };
        let mut all = self.known.borrow_mut();
        if all.len() == MOST_KNOWN {
            all.clear();
        }
        all.insert(key, matches.clone());
        matches
    }

    /// Walls whose bounds are near a place, in their order.
    fn near(&self, layer: usize, p: DVec2, reach: f64) -> Vec<usize> {
        let index = self.index(layer);
        let mut found = vec![];
        let _ = index.walls.visit_in_rect(around(p, reach), |wall, _| {
            let [min, max] = index.bounds[wall];
            if (p + reach).cmpge(min).all() && (p - reach).cmple(max).all() {
                found.push(wall);
            }
            ControlFlow::Continue(())
        });
        found.sort_unstable();
        found
    }

    fn is_on(&self, layer: usize, wall: usize, side: usize) -> bool {
        self.layers[layer].candidates[side].wall as usize == wall
    }

    /// Outside of the material, at a place on a wall. Corners have two.
    fn normals(&self, layer: usize, wall: usize, p: DVec2) -> Vec<DVec2> {
        const TOUCHES: f64 = 1e-5;
        let sign = if self.layers[layer].walls[wall].is_hole { -1.0 } else { 1.0 };
        let mut normals = vec![];
        self.visit_sides(layer, around(p, TOUCHES), |i, a, b| {
            if self.is_on(layer, wall, i) && a != b && foot(a, b, p).distance(p) <= TOUCHES {
                normals.push((a - b).perp().normalize() * sign);
            }
        });
        normals
    }

    /// The nearest place on a wall within `reach`, only where it looks in a similar direction as `normals`, if given.
    fn closest(
        &self,
        layer: usize,
        wall: usize,
        p: DVec2,
        reach: f64,
        normals: Option<&[DVec2]>,
    ) -> Option<Foot> {
        let sign = if self.layers[layer].walls[wall].is_hole { -1.0 } else { 1.0 };
        let mut best: Option<(Foot, usize)> = None;
        self.visit_sides(layer, around(p, reach), |i, a, b| {
            if !self.is_on(layer, wall, i) {
                return;
            }
            let way = b - a;
            let length_sq = way.length_squared();
            if let Some(normals) = normals {
                let normal = -way.perp().normalize_or_zero() * sign;
                if length_sq <= 1e-18 || !normals.iter().any(|n| n.dot(normal) >= SAME_DIRECTION) {
                    return;
                }
            }
            let at = foot(a, b, p);
            let distance = at.distance(p);
            // Of those at the same distance the first one counts.
            if distance <= reach && best.is_none_or(|(b, first)| (distance, i) < (b.distance, first)) {
                best = Some((Foot { at, distance }, i));
            }
        });
        best.map(|(foot, _)| foot)
    }

    fn is_solid(&self, layer: usize, p: DVec2) -> bool {
        let all = &self.layers[layer];
        let mut ray = around(p, 0.0);
        ray.max.x = ray.max.x.max(self.index(layer).sides.bounds().max.x);
        let mut inside = false;
        self.visit_sides(layer, ray, |i, a, b| {
            let is_crossed =
                (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y);
            inside ^= is_crossed && all.wall_of(i).is_loop;
        });
        inside
    }

    fn is_near_wall(&self, layer: usize, p: DVec2, noise: f64) -> bool {
        let mut found = false;
        self.visit_sides(layer, around(p, noise), |_, a, b| found |= foot(a, b, p).distance(p) <= noise);
        found
    }

    /// Finds walls that continue `wall` at `p`. With `both_ways`, `wall` must continue them as well.
    // Orca: SeamContour.cpp::Resolver::select
    fn search(&self, layer: usize, wall: usize, p: DVec2, up: bool, radius: f64, both_ways: bool) -> Found {
        let target = match up {
            true => layer + 1,
            false => layer.wrapping_sub(1),
        };
        if target >= self.layers.len() {
            return Found::Walls(vec![]);
        }
        let source = &self.layers[layer].walls[wall];
        let next = &self.layers[target].walls;
        let bounds = self.nozzle * BOUNDS;
        let noise = f64::from(source.width) * NOISE;
        let reach = radius.max(bounds).max(noise);
        let candidates = self.near(target, p, reach);
        let bounds_of = &self.index(target).bounds;
        if self.near(layer, p, reach).iter().any(|&w| !self.layers[layer].walls[w].is_loop)
            || candidates.iter().any(|&w| !next[w].is_loop)
        {
            return Found::Unclear;
        }
        let loops = || candidates.iter().copied().filter(|&w| next[w].len() >= 3);
        let nearby: Vec<usize> = loops().filter(|&w| gap(bounds_of[w], p) <= radius).collect();
        if nearby.len() > CROWD {
            return Found::Unclear;
        }
        let [min, max] = self.index(layer).bounds[wall];
        let is_same = |w: &usize| {
            let [a, b] = bounds_of[*w];
            let change = (a - min).abs().max((b - max).abs()).max_element();
            next[*w].is_hole == source.is_hole && change <= bounds
        };
        let same: Vec<usize> = loops().filter(is_same).collect();
        let normals = self.normals(layer, wall, p);
        // Where a hole turns into an outside, only the nearest place counts, as the other side could look right too.
        let foot_on = |w: usize, reach: f64| {
            self.closest(target, w, p, reach, (next[w].is_hole == source.is_hole).then_some(&normals[..]))
        };
        let agreement = |w: usize, foot: Foot| {
            let other = self.normals(target, w, foot.at);
            let pairs = normals.iter().flat_map(|a| other.iter().map(|b| a.dot(*b)));
            pairs.fold(-1.0, f64::max)
        };
        let continues = |w: usize, foot: Foot| {
            if !both_ways {
                return Some(true);
            }
            match self.search(target, w, foot.at, !up, radius, false) {
                Found::Walls(back) => Some(back.contains(&(wall as u32))),
                Found::Unclear => None,
            }
        };
        if let [only] = same[..] {
            let fits = |w: usize| foot_on(w, noise).filter(|&foot| agreement(w, foot) >= SAME_DIRECTION);
            if let Some(foot) = fits(only) {
                let mut others = nearby.iter().filter(|&&w| w != only && gap(bounds_of[w], p) <= noise);
                if !others.any(|&w| fits(w).is_some()) {
                    match continues(only, foot) {
                        Some(true) => return Found::Walls(vec![only as u32]),
                        Some(false) => (),
                        None => return Found::Unclear,
                    }
                }
            }
        }
        let mut found: Vec<(usize, f64, f64)> = vec![];
        for &w in &nearby {
            let Some(foot) = foot_on(w, radius) else { continue };
            let agreement = agreement(w, foot);
            if agreement < SAME_DIRECTION {
                continue;
            }
            // Between the two walls there must be material on one layer only.
            let is_apart = |t: &f64| {
                let probe = p.lerp(foot.at, *t);
                self.is_solid(layer, probe) == self.is_solid(target, probe)
                    && !self.is_near_wall(layer, probe, noise)
                    && !self.is_near_wall(target, probe, noise)
            };
            if foot.distance > noise && [0.25, 0.5, 0.75].iter().any(is_apart) {
                continue;
            }
            match continues(w, foot) {
                Some(true) => found.push((w, foot.distance, agreement.clamp(-1.0, 1.0).acos().to_degrees())),
                Some(false) => (),
                None => return Found::Unclear,
            }
        }
        let closer = (f64::from(source.width) * CLEARLY_CLOSER).max(1e-6);
        let is_beaten = |a: &&(usize, f64, f64)| {
            !found.iter().any(|b| b.1 + closer <= a.1 && b.2 + CLEARLY_STRAIGHTER <= a.2)
        };
        Found::Walls(found.iter().filter(is_beaten).map(|f| f.0 as u32).collect())
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::KdTree;
    use rslicer_geometry::glam::Vec2;

    use super::*;
    use crate::seam::candidates::{Candidate, Kind, Wall};

    /// `side * side` islands of uneven shape, 3 mm apart, every third one with a hole.
    fn layer(side: usize, shift: f32) -> LayerCandidates {
        let (mut walls, mut candidates) = (Vec::new(), Vec::new());
        for i in 0..side * side {
            let middle = Vec2::new((i % side) as f32, (i / side) as f32) * 3.0;
            for is_hole in [false, true].into_iter().take(1 + usize::from(i % 3 == 0)) {
                let count = 5 + i % 7;
                let start = candidates.len();
                for corner in 0..count {
                    let corner = if is_hole { count - corner } else { corner };
                    let uneven = ((i * 31 + corner * 17) % 11) as f32 / 11.0;
                    let radius = if is_hole { 0.4 } else { 0.9 + 0.6 * uneven } + shift * uneven;
                    let turn = corner as f32 / count as f32 * std::f32::consts::TAU;
                    candidates.push(Candidate {
                        at: middle + Vec2::from_angle(turn) * radius,
                        visibility: 0.0,
                        overhang: 0.0,
                        unsupported: 0.0,
                        depth: 0.0,
                        angle: 0.0,
                        kind: Kind::Neutral,
                        is_central: false,
                        wall: walls.len() as u32,
                    });
                }
                walls.push(Wall {
                    start,
                    end: candidates.len(),
                    is_hole,
                    is_loop: true,
                    width: 0.45,
                    exact_enforced: false,
                    exact_blocked: false,
                    fixed: None,
                });
            }
        }
        let tree = KdTree::new(candidates.iter().map(|c| c.at));
        LayerCandidates { walls, candidates, tree, zones: Vec::new() }
    }

    #[test]
    fn the_index_finds_what_a_look_at_all_walls_finds() {
        let layers = [layer(6, 0.0)];
        let indices = LayerIndex::of(&layers);
        let contours = Contours::new(&layers, &indices, 0.4);
        let all = &layers[0];
        let sides_of = |wall: usize| (all.walls[wall].start..all.walls[wall].end).map(|i| side(all, i));
        for i in 0..900 {
            let p = DVec2::new((i % 30) as f64, (i / 30) as f64) * 0.63 - 1.7;
            let (mut inside, mut is_close) = (false, false);
            let mut near = Vec::new();
            for wall in 0..all.walls.len() {
                let feet = sides_of(wall).map(|(a, b)| foot(a, b, p).distance(p));
                let least = feet.fold(f64::INFINITY, f64::min);
                let found = contours.closest(0, wall, p, 1.5, None).map(|f| f.distance);
                assert_eq!(found, Some(least).filter(|&d| d <= 1.5), "{p} {wall}");
                is_close |= least <= 0.1;
                let crossed = |(a, b): &(DVec2, DVec2)| {
                    (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y)
                };
                inside ^= sides_of(wall).filter(crossed).count() % 2 == 1;
                let points = || all.of(wall).iter().map(|c| c.at.as_dvec2());
                let min = points().reduce(DVec2::min).unwrap();
                let max = points().reduce(DVec2::max).unwrap();
                if (p + 0.7).cmpge(min).all() && (p - 0.7).cmple(max).all() {
                    near.push(wall);
                }
            }
            assert_eq!(contours.is_solid(0, p), inside, "{p}");
            assert_eq!(contours.is_near_wall(0, p, 0.1), is_close, "{p}");
            assert_eq!(contours.near(0, p, 0.7), near, "{p}");
        }
    }

    #[test]
    fn a_wall_is_not_compared_with_all_others() {
        let visited = |side: usize| {
            let layers = [layer(side, 0.0), layer(side, 0.1)];
            let indices = LayerIndex::of(&layers);
            let contours = Contours::new(&layers, &indices, 0.4);
            let count = layers[0].candidates.len();
            let found = (0..count).filter(|&i| !contours.next(0, i, true, 1.0).is_empty()).count();
            assert!(found > count / 2, "{found} of {count}");
            contours.visited.get() as f64 / count as f64
        };
        let (few, many) = (visited(8), visited(32));
        // A look to the side passes the walls of a row, but not all of them.
        assert!(many < 3.0 * few, "{few} and {many} sides for each place, with 16 times as many walls");
    }
}
