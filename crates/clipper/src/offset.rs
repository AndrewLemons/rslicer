use std::f64::consts::PI;

use rslicer_primitives::glam::DVec2;
use rslicer_primitives::{MAX_COORD, Point, Rect};
use rustc_hash::FxHashMap;

use crate::boolean::{Clipper, FillRule, Output, clamped};
use crate::outline::push_tidy;
use crate::rings::Regions;

/// How offset edges are joined around a convex corner. Lengths are in units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Join {
    /// Extends both edges to their crossing, unless that is further than `limit` × the offset distance from the corner;
    /// such corners are squared. Limits below 1 count as 1.
    Miter { limit: f64 },
    /// Cuts the corner off at exactly the offset distance.
    Square,
    /// An arc approximated by chords that deviate from it by at most about `tolerance`.
    /// Zero picks 1/500 of the distance.
    Round { tolerance: f64 },
}

/// How the ends of a stroked line look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cap {
    /// Ends at the line's end point.
    Butt,
    /// Extends beyond the end point by the radius.
    Square,
    /// A half circle, see [`Join::Round`] for the tolerance.
    Round { tolerance: f64 },
    /// No ends: the line is closed, and both of its sides are drawn.
    Closed,
}

/// Below this distance rounding would undo the offset.
const MIN_DISTANCE: f64 = 0.5;
/// Finer arcs than this vanish in rounding.
const MIN_TOLERANCE: f64 = 0.25;
const DEFAULT_TOLERANCE: f64 = 0.002;
/// Limits a circle to about 700 points, so that no combination of arguments takes unbounded memory.
const MIN_RELATIVE_TOLERANCE: f64 = 1e-5;
/// Reaches from any point to all others.
const MAX_DISTANCE: f64 = 4.0 * MAX_COORD as f64;

#[derive(Default)]
pub(crate) struct Scratch {
    pub(crate) ring: Vec<Point>,
    source: Vec<Point>,
    normals: Vec<DVec2>,
}

/// How finely to divide arcs of a fixed radius.
#[derive(Clone, Copy)]
struct Arc {
    steps_per_radian: f64,
    /// Turns with a greater cosine get a single vertex, where the edges cross.
    min_miter_cos: f64,
}

/// How far such a vertex may stick out, as a fraction of the tolerance. Chords err to the inside by up to the whole
/// tolerance, but corners of nearly smooth outlines would all err to the outside.
const MITER_SHARE: f64 = 0.125;

impl Arc {
    fn new(radius: f64, tolerance: f64) -> Self {
        let tolerance = if tolerance > 0.0 {
            tolerance.max(MIN_TOLERANCE).max(radius * MIN_RELATIVE_TOLERANCE)
        } else {
            radius * DEFAULT_TOLERANCE
        };
        let steps = (PI / (1.0 - (tolerance / radius).min(1.0)).acos()).min(radius * PI);
        let reach = 1.0 + MITER_SHARE * (tolerance / radius).min(1.0);
        Self { steps_per_radian: steps / (2.0 * PI), min_miter_cos: 2.0 / (reach * reach) - 1.0 }
    }

    /// Appends points from `center + from` turning by `angle`, without the last one.
    fn append(self, center: DVec2, mut from: DVec2, angle: f64, out: &mut Vec<Point>) {
        let steps = (self.steps_per_radian * angle.abs()).round().max(1.0);
        let step = DVec2::from_angle(angle / steps);
        out.push(clamped(Point::from_f64(center + from)));
        for _ in 1..steps as usize {
            from = step.rotate(from);
            out.push(clamped(Point::from_f64(center + from)));
        }
    }
}

/// Builds the raw outline of an offset ring: offset edges plus joins. It crosses itself wherever the offset swallows
/// detail, but every such false part has a winding number of zero or less, so a union under the positive fill rule
/// leaves exactly the offset region.
struct Outline<'a> {
    distance: f64,
    join: Join,
    /// A miter is allowed while the cosine of the turn exceeds this.
    min_miter_cos: f64,
    arc: Option<Arc>,
    out: &'a mut Vec<Point>,
}

impl<'a> Outline<'a> {
    fn new(distance: f64, join: Join, out: &'a mut Vec<Point>) -> Self {
        let (min_miter_cos, arc) = match join {
            Join::Miter { limit } if limit > 1.0 => (2.0 / (limit * limit) - 1.0, None),
            Join::Round { tolerance } => (1.0, Some(Arc::new(distance.abs(), tolerance))),
            _ => (1.0, None),
        };
        Self { distance, join, min_miter_cos, arc, out }
    }

    fn push(&mut self, p: DVec2) {
        self.out.push(clamped(Point::from_f64(p)));
    }

    fn miter(&mut self, corner: DVec2, n0: DVec2, n1: DVec2, cos: f64) {
        self.push(corner + (n0 + n1) * (self.distance / (cos + 1.0)));
    }

    /// Orca: clipper.offset.cpp::OffsetConcaveCrossing and OffsetPoint
    ///
    /// `n0` and `n1` are the right-hand unit normals of the edges before and after the corner, and `short_edge_sq` the
    /// squared length of the shorter one.
    fn corner(&mut self, p: Point, n0: DVec2, n1: DVec2, short_edge_sq: i64) {
        let corner = p.as_f64();
        let d = self.distance;
        let sin = n0.perp_dot(n1).clamp(-1.0, 1.0);
        let cos = n0.dot(n1);

        if cos > -0.999 && sin * d < 0.0 {
            // Concave. Where the edges are long enough, the offset edges simply cross.
            let trimmed = (d * sin).abs() / (1.0 + cos);
            if 4.0 * trimmed * trimmed <= short_edge_sq as f64 {
                self.miter(corner, n0, n1, cos);
            } else {
                // Detouring through the corner turns whatever is wrong here into a negative loop.
                self.push(corner + n0 * d);
                self.out.push(p);
                self.push(corner + n1 * d);
            }
            return;
        }
        if let Some(arc) = self.arc {
            if cos > arc.min_miter_cos {
                self.miter(corner, n0, n1, cos);
            } else {
                // At a spike the sign of the sine is noise; convex corners always turn the way the offset goes.
                let angle = sin.atan2(cos).abs().copysign(d);
                arc.append(corner, n0 * d, angle, self.out);
                self.push(corner + n1 * d);
            }
        } else if cos > 0.999 || (matches!(self.join, Join::Miter { .. }) && cos > self.min_miter_cos) {
            self.miter(corner, n0, n1, cos);
        } else {
            // Cut by the line at distance `d` across the bisector.
            let (forward, back) = (direction(n0), -direction(n1));
            let bisector = (forward + back).normalize_or_zero();
            let overhang = (d.abs() - d * n0.dot(bisector)) / forward.dot(bisector);
            self.push(corner + n0 * d + forward * overhang);
            self.push(corner + n1 * d + back * overhang);
        }
    }

    /// Turns around at the end of a line; `n` is the normal of the arriving edge.
    fn cap(&mut self, p: Point, n: DVec2, cap: Cap) {
        let (end, side) = (p.as_f64(), n * self.distance);
        match cap {
            Cap::Round { tolerance } => {
                Arc::new(self.distance.abs(), tolerance).append(end, side, PI, self.out);
                self.push(end - side);
            }
            _ => {
                let beyond = if cap == Cap::Square { direction(n) * self.distance } else { DVec2::ZERO };
                self.push(end + side + beyond);
                self.push(end - side + beyond);
            }
        }
    }
}

/// The direction of an edge, from its right-hand normal.
fn direction(normal: DVec2) -> DVec2 {
    normal.perp()
}

/// Copies `path` without repeated points.
///
/// Orca also merges points closer than 0.5% of the distance. That can turn a narrow spike inside out, which then fails to
/// grow, and saves nothing here.
fn distinct(path: &[Point], closed: bool, out: &mut Vec<Point>) {
    out.clear();
    out.extend(path.iter().map(|&p| clamped(p)));
    out.dedup();
    while closed && out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
}

impl Clipper {
    /// Grows (`distance > 0`) or shrinks (`distance < 0`) a region and replaces the contents of `out` with the result.
    ///
    /// Outer rings must be counter-clockwise and holes clockwise; a hole shrinks when the region grows. Several regions
    /// may be passed at once and merge where they come to overlap. Rings nested against this convention, such as a lone
    /// clockwise ring, contribute nothing.
    ///
    /// `distance` is in units. Non-finite distances give an empty result.
    pub fn offset<'a, S, O>(&mut self, rings: S, distance: f64, join: Join, out: &mut O)
    where
        S: IntoIterator<Item = &'a [Point]>,
        O: Output,
    {
        if distance.abs() < MIN_DISTANCE {
            return self.union(FillRule::Positive, rings, out);
        }
        if distance.is_finite() {
            let distance = distance.clamp(-MAX_DISTANCE, MAX_DISTANCE);
            let rings: Vec<&[Point]> = rings.into_iter().collect();
            if is_crowded(&rings, distance) {
                let mut nearly = Regions::default();
                self.offset(rings, distance / 2.0, join, &mut nearly);
                return self.offset(nearly.rings().iter(), distance / 2.0, join, out);
            }
            let Scratch { ring, source, normals } = &mut self.scratch;
            let mut outline = Outline::new(distance, join, ring);
            for ring in rings {
                distinct(ring, true, source);
                if source.len() < 3 || vanishes(source, distance) {
                    continue;
                }
                outline.out.clear();
                offset_ring(&mut outline, source, normals);
                push_tidy(outline.out, &mut self.outlines.raw);
            }
        }
        self.finish_outlines(out);
    }

    /// Covers everything within `radius` of the given lines, and replaces the contents of `out` with the result.
    ///
    /// Lines that are a single point become a circle when either the join or the cap is round, else a square.
    pub fn stroke<'a, S, O>(&mut self, paths: S, radius: f64, join: Join, cap: Cap, out: &mut O)
    where
        S: IntoIterator<Item = &'a [Point]>,
        O: Output,
    {
        if radius.is_finite() && radius >= MIN_DISTANCE {
            let radius = radius.min(MAX_DISTANCE);
            let Scratch { ring, source, normals } = &mut self.scratch;
            let mut outline = Outline::new(radius, join, ring);
            for path in paths {
                distinct(path, cap == Cap::Closed, source);
                outline.out.clear();
                match (source.len(), cap) {
                    (0, _) => continue,
                    (1, _) => dot(&mut outline, source[0], cap),
                    (3.., Cap::Closed) => {
                        offset_ring(&mut outline, source, normals);
                        push_tidy(outline.out, &mut self.outlines.raw);
                        outline.out.clear();
                        source.reverse();
                        offset_ring(&mut outline, source, normals);
                    }
                    _ => offset_line(&mut outline, source, cap, normals),
                }
                push_tidy(outline.out, &mut self.outlines.raw);
            }
        }
        self.finish_outlines(out);
    }
}

/// Whether outlines have so much detail within the distance that the crossings of the offset ones would fill the memory:
/// their number grows with the square of the distance. In two steps the detail has merged before most of that happens.
/// Corners can come out a little different then, which is why other outlines are done at once.
fn is_crowded(rings: &[&[Point]], distance: f64) -> bool {
    /// Pairs of corners close to each other. About as many edges cross.
    const MAX_PAIRS: u64 = 1 << 23;
    /// With up to this many corners per place, the work grows with their number alone.
    const DEEP: u64 = 8;
    let corners = rings.iter().map(|ring| ring.len() as u64).sum::<u64>();
    if corners.pow(2) <= MAX_PAIRS || distance.abs() < 4.0 * MIN_DISTANCE {
        return false;
    }
    // Those in the same square of this size are sure to meet.
    let cell = 2.0 * distance.abs();
    let place = |p: &Point| {
        let place = (p.as_f64() / cell).floor();
        (place.x as i32, place.y as i32)
    };
    let mut counts: FxHashMap<(i32, i32), u64> = FxHashMap::default();
    for ring in rings.iter().filter(|ring| !vanishes(ring, distance)) {
        // Corners that follow each other are mostly in the same place.
        for run in ring.chunk_by(|a, b| place(a) == place(b)) {
            *counts.entry(place(&run[0])).or_default() += run.len() as u64;
        }
    }
    let pairs: u64 = counts.values().map(|count| count * count).sum();
    pairs > MAX_PAIRS.max(DEEP * corners)
}

/// Twice the area, positive if the ring is counter-clockwise.
fn signed_area(ring: &[Point]) -> f64 {
    ring.windows(2).map(|w| (w[0] - ring[0]).cross(w[1] - ring[0]) as f64).sum()
}

/// Whether a ring is so narrow that its offset leaves nothing. Its outline would only fold over itself.
fn vanishes(ring: &[Point], distance: f64) -> bool {
    let size = Rect::from_points(ring.iter().copied()).size();
    if size.x.min(size.y) as f64 >= 2.0 * distance.abs() - 2.0 {
        return false;
    }
    signed_area(ring) * distance < 0.0
}

fn normal(a: Point, b: Point) -> DVec2 {
    -(b - a).normalized().perp()
}

/// `ring` must have no repeated points.
fn offset_ring(outline: &mut Outline, ring: &[Point], normals: &mut Vec<DVec2>) {
    let next = |i: usize| ring[if i + 1 == ring.len() { 0 } else { i + 1 }];
    normals.clear();
    normals.extend((0..ring.len()).map(|i| normal(ring[i], next(i))));
    let mut k = ring.len() - 1;
    for j in 0..ring.len() {
        let short = ring[k].distance_sq(ring[j]).min(ring[j].distance_sq(next(j)));
        outline.corner(ring[j], normals[k], normals[j], short);
        k = j;
    }
}

/// Walks up one side of the line and down the other. `line` has at least two points, none repeated.
fn offset_line(outline: &mut Outline, line: &[Point], cap: Cap, normals: &mut Vec<DVec2>) {
    // A closed line of two points is a line there and back, whose turns are joins.
    let cap = match (cap, outline.join) {
        (Cap::Closed, Join::Round { tolerance }) => Cap::Round { tolerance },
        (Cap::Closed, _) => Cap::Square,
        _ => cap,
    };
    normals.clear();
    normals.extend(line.windows(2).map(|e| normal(e[0], e[1])));
    let last = line.len() - 1;
    let short = |i: usize| line[i - 1].distance_sq(line[i]).min(line[i].distance_sq(line[i + 1]));
    for i in 1..last {
        outline.corner(line[i], normals[i - 1], normals[i], short(i));
    }
    outline.cap(line[last], normals[last - 1], cap);
    for i in (1..last).rev() {
        outline.corner(line[i], -normals[i], -normals[i - 1], short(i));
    }
    outline.cap(line[0], -normals[0], cap);
}

fn dot(outline: &mut Outline, p: Point, cap: Cap) {
    let r = outline.distance;
    let tolerance = match (cap, outline.join) {
        (Cap::Round { tolerance }, _) | (_, Join::Round { tolerance }) => Some(tolerance),
        _ => None,
    };
    let center = p.as_f64();
    if let Some(tolerance) = tolerance {
        Arc::new(r, tolerance).append(center, DVec2::new(r, 0.0), 2.0 * PI, outline.out);
    } else {
        for corner in [DVec2::new(-r, -r), DVec2::new(r, -r), DVec2::new(r, r), DVec2::new(-r, r)] {
            outline.push(center + corner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dots(count: i32, pitch: i32) -> Vec<Vec<Point>> {
        let dot = |i: i32| {
            let (x, y) = (i % count * pitch, i / count * pitch);
            [(0, 0), (6, 0), (6, 6), (0, 6)].map(|(a, b)| Point::new(x + a, y + b)).to_vec()
        };
        (0..count * count).map(dot).collect()
    }

    #[test]
    fn dots_that_all_grow_into_each_other_are_merged_on_the_way() {
        let (count, pitch, distance) = (40, 20, 5000.0);
        let dots = dots(count, pitch);
        let rings: Vec<&[Point]> = dots.iter().map(Vec::as_slice).collect();
        assert!(is_crowded(&rings, distance));
        // Not when they are far apart, nor when they shrink.
        assert!(!is_crowded(&rings, 5.0) && !is_crowded(&rings, -distance));

        let mut out = Regions::default();
        Clipper::new().offset(rings, distance, Join::Miter { limit: 3.0 }, &mut out);
        assert_eq!(out.rings().len(), 1);
        let bounds = Rect::from_points(out.rings().points().iter().copied());
        let end = (count - 1) * pitch + 6 + 5000;
        // Both steps round.
        for (is, wanted) in
            [(bounds.min.x, -5000), (bounds.min.y, -5000), (bounds.max.x, end), (bounds.max.y, end)]
        {
            assert!((is - wanted).abs() <= 2, "{bounds:?}");
        }
    }
}
