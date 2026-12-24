//! Finds which walls of the next layer continue a wall, so that aligned seams do not jump to another one nearby.
//!
//! Orca: SeamContour.cpp

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use rslicer_geometry::glam::DVec2;

use super::candidates::{Candidate, LayerCandidates};

/// Outlines that differ by less than this many nozzle diameters on all sides may be the same.
const BOUNDS: f64 = 1.25;
/// Parts of the width of a line.
const NOISE: f64 = 0.125;
const CLEARLY_CLOSER: f64 = 0.25;
/// Degrees.
const CLEARLY_STRAIGHTER: f64 = 5.0;
/// Cosine of the angle by which a wall may turn from one layer to the next.
const SAME_DIRECTION: f64 = 0.5;

/// Walls to look for seams on, or none if any will do.
type Matches = Rc<[u32]>;

pub(super) struct Contours<'a> {
    layers: &'a [LayerCandidates],
    /// Of each wall.
    bounds: Vec<Vec<[DVec2; 2]>>,
    /// Largest nozzle diameter in mm.
    nozzle: f64,
    known: RefCell<BTreeMap<(u32, u32, bool, u32), Matches>>,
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
    /// There are lines nearby that do not go around anything, so nothing is known.
    Unclear,
}

fn gap([min, max]: [DVec2; 2], p: DVec2) -> f64 {
    ((min - p).max(DVec2::ZERO) + (p - max).max(DVec2::ZERO)).length()
}

fn sides(wall: &[Candidate]) -> impl Iterator<Item = (DVec2, DVec2)> + '_ {
    let ends = wall.iter().cycle().skip(1);
    wall.iter().zip(ends).map(|(a, b)| (a.at.as_dvec2(), b.at.as_dvec2()))
}

impl<'a> Contours<'a> {
    pub fn new(layers: &'a [LayerCandidates], nozzle: f64) -> Self {
        let of_wall = |wall: &[Candidate]| {
            let start = [DVec2::INFINITY, DVec2::NEG_INFINITY];
            wall.iter().map(|c| c.at.as_dvec2()).fold(start, |[a, b], p| [a.min(p), b.max(p)])
        };
        let of_layer = |l: &LayerCandidates| (0..l.walls.len()).map(|w| of_wall(l.of(w))).collect();
        Self { layers, bounds: layers.iter().map(of_layer).collect(), nozzle, known: RefCell::default() }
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
        self.known.borrow_mut().insert(key, matches.clone());
        matches
    }

    fn near(&self, layer: usize, p: DVec2, reach: f64) -> impl Iterator<Item = usize> + '_ {
        let bounds = self.bounds[layer].iter().enumerate();
        bounds
            .filter(move |(_, [min, max])| (p + reach).cmpge(*min).all() && (p - reach).cmple(*max).all())
            .map(|(i, _)| i)
    }

    /// Outside of the material, at a place on a wall. Corners have two.
    fn normals(&self, layer: usize, wall: usize, p: DVec2) -> Vec<DVec2> {
        let sign = if self.layers[layer].walls[wall].is_hole { -1.0 } else { 1.0 };
        let is_at = |(a, b): &(DVec2, DVec2)| {
            let way = *b - *a;
            let t = ((p - *a).dot(way) / way.length_squared()).clamp(0.0, 1.0);
            (*a + way * t).distance(p) <= 1e-5
        };
        let sides = sides(self.layers[layer].of(wall)).filter(|(a, b)| a != b);
        sides.filter(is_at).map(|(a, b)| (a - b).perp().normalize() * sign).collect()
    }

    /// The nearest place on a wall, only where it looks in a similar direction as `normals`, if given.
    fn closest(&self, layer: usize, wall: usize, p: DVec2, normals: Option<&[DVec2]>) -> Foot {
        let sign = if self.layers[layer].walls[wall].is_hole { -1.0 } else { 1.0 };
        let mut best = Foot { at: DVec2::ZERO, distance: f64::INFINITY };
        for (a, b) in sides(self.layers[layer].of(wall)) {
            let way = b - a;
            let length_sq = way.length_squared();
            if let Some(normals) = normals {
                let normal = -way.perp().normalize_or_zero() * sign;
                if length_sq <= 1e-18 || !normals.iter().any(|n| n.dot(normal) >= SAME_DIRECTION) {
                    continue;
                }
            }
            let t = if length_sq > 0.0 { ((p - a).dot(way) / length_sq).clamp(0.0, 1.0) } else { 0.0 };
            let at = a + way * t;
            let distance = at.distance(p);
            if distance < best.distance {
                best = Foot { at, distance };
            }
        }
        best
    }

    fn is_solid(&self, layer: usize, p: DVec2) -> bool {
        let crossed = |wall: usize| {
            let sides = sides(self.layers[layer].of(wall));
            sides
                .filter(|(a, b)| {
                    (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y)
                })
                .count()
        };
        let loops = self.near(layer, p, 0.0).filter(|&w| self.layers[layer].walls[w].is_loop);
        loops.map(crossed).sum::<usize>() % 2 == 1
    }

    fn is_near_wall(&self, layer: usize, p: DVec2, noise: f64) -> bool {
        self.near(layer, p, noise).any(|w| self.closest(layer, w, p, None).distance <= noise)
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
        let candidates: Vec<usize> = self.near(target, p, reach).collect();
        if self.near(layer, p, reach).any(|w| !self.layers[layer].walls[w].is_loop)
            || candidates.iter().any(|&w| !next[w].is_loop)
        {
            return Found::Unclear;
        }
        let loops = || candidates.iter().copied().filter(|&w| next[w].len() >= 3);
        let nearby: Vec<usize> = loops().filter(|&w| gap(self.bounds[target][w], p) <= radius).collect();
        let [min, max] = self.bounds[layer][wall];
        let is_same = |w: &usize| {
            let [a, b] = self.bounds[target][*w];
            let change = (a - min).abs().max((b - max).abs()).max_element();
            next[*w].is_hole == source.is_hole && change <= bounds
        };
        let same: Vec<usize> = loops().filter(is_same).collect();
        let normals = self.normals(layer, wall, p);
        // Where a hole turns into an outside, only the nearest place counts, as the other side could look right too.
        let foot_on = |w: usize| {
            self.closest(target, w, p, (next[w].is_hole == source.is_hole).then_some(&normals[..]))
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
            let fits = |w: usize| {
                let foot = foot_on(w);
                (foot.distance <= noise && agreement(w, foot) >= SAME_DIRECTION).then_some(foot)
            };
            if let Some(foot) = fits(only) {
                let mut others =
                    nearby.iter().filter(|&&w| w != only && gap(self.bounds[target][w], p) <= noise);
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
            let foot = foot_on(w);
            if foot.distance > radius {
                continue;
            }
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
