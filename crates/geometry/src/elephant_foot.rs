use std::f64::consts::PI;

use crate::{
    AreaOps, EPSILON, ExPolygon, ExPolygonRef, MultiPolygon, Point, Ring, Segment, SegmentTree,
    mm_to_units_f64, variable_offset,
};

/// Shrinks every area by `compensation` units where it is wide enough, to make up for the first layer being squeezed
/// outwards. Parts narrower than `min_width` keep their size, with a smooth transition.
// Orca: ElephantFootCompensation.cpp::elephant_foot_compensation
pub fn compensate_elephant_foot(areas: &MultiPolygon, min_width: f64, compensation: f64) -> MultiPolygon {
    let mut out = MultiPolygon::new();
    for area in areas.iter() {
        match compensated(area, min_width, compensation) {
            Some(shrunk) => out.push(shrunk.as_ref()),
            None => out.push(area),
        }
    }
    out
}

/// `None` where the area should stay as it is.
fn compensated(area: ExPolygonRef<'_>, min_width: f64, compensation: f64) -> Option<ExPolygon> {
    /// Distance between the points that get an offset of their own.
    const SPACING_MM: f64 = 0.5;

    let full_width = min_width + 2.0 * compensation;
    let size = area.bounds().size();
    let too_thin = (size.x.min(size.y) as f64) < full_width + f64::from(EPSILON);
    if compensation <= 0.0 || too_thin || area.area() < 5.0 * full_width * full_width {
        return None;
    }
    let simple = only(area.simplify(f64::from(EPSILON)))?;
    let spacing = mm_to_units_f64(SPACING_MM);
    let widths = WidthProbe::new(simple.as_ref(), full_width + 0.5 * min_width, 0.5 * PI * compensation);

    let mut resampled = MultiPolygon::new();
    let mut rings = Vec::new();
    let mut offsets = Vec::new();
    for (i, ring) in simple.rings().enumerate() {
        let samples = Samples::new(ring, spacing);
        let mut offset: Vec<f64> = (0..samples.points.len())
            .map(|k| match widths.at(i, &samples, k) {
                w if w < min_width => 0.0,
                w => -((w - min_width) / 2.0).min(compensation),
            })
            .collect();
        smooth(&samples.points, 0.8 * spacing, &mut offset);
        offsets.append(&mut offset);
        rings.push(samples.points);
    }
    resampled.push_rings(rings.iter().map(|points| Ring::new(points)));
    // Falling apart means that something went wrong; better a fat first layer than a missing part.
    only(variable_offset(resampled.get(0)?, &offsets, 2.0))
}

fn only(areas: MultiPolygon) -> Option<ExPolygon> {
    if areas.len() == 1 { areas.get(0).map(ExPolygonRef::to_owned) } else { None }
}

/// A ring with extra points on long edges.
struct Samples {
    points: Vec<Point>,
    /// Distance of each point along the ring.
    along: Vec<f64>,
}

impl Samples {
    fn new(ring: &Ring, spacing: f64) -> Self {
        let mut out = Self { points: Vec::new(), along: Vec::new() };
        let mut start = 0.0;
        for edge in ring.segments() {
            let length = edge.length();
            let parts = (length / spacing).ceil().max(1.0);
            for k in 0..parts as usize {
                let t = k as f64 / parts;
                out.points.push(edge.point_at(t));
                out.along.push(start + t * length);
            }
            start += length;
        }
        out
    }
}

/// Measures how wide an area is, seen from points of its outline.
struct WidthProbe<'a> {
    area: ExPolygonRef<'a>,
    tree: SegmentTree,
    /// For each ring, the distance along it to each of its points, and its whole length.
    along: Vec<(Vec<f64>, f64)>,
    max_width: f64,
    /// Points closer than this along the outline say nothing about the width.
    min_detour: f64,
}

impl<'a> WidthProbe<'a> {
    fn new(area: ExPolygonRef<'a>, max_width: f64, min_detour: f64) -> Self {
        let measure = |ring: &Ring| {
            let mut total = 0.0;
            let along = ring
                .segments()
                .map(|s| {
                    let start = total;
                    total += s.length();
                    start
                })
                .collect();
            (along, total)
        };
        Self {
            area,
            tree: SegmentTree::from_rings(area.rings()),
            along: area.rings().map(measure).collect(),
            max_width,
            min_detour,
        }
    }

    /// Distance to the nearest outline on the other side, at most `max_width`.
    ///
    /// Parts of the same ring count only when the way to them along the outline is so much longer than the direct one that
    /// there must be a neck in between, rather than a corner or a gentle bend.
    // Orca: ElephantFootCompensation.cpp::contour_distance2
    fn at(&self, ring: usize, samples: &Samples, k: usize) -> f64 {
        /// Part of the circle around the direct way that the detour must exceed.
        const BULGE: f64 = 0.6;

        let n = samples.points.len();
        let p = samples.points[k];
        let (before, after) = (samples.points[(k + n - 1) % n], samples.points[(k + 1) % n]);
        let inwards = (after - before).perp().as_f64();
        let outline = self.area.ring(ring);
        let (starts, total) = &self.along[ring];
        let accept = |segment: usize| {
            let (other, i) = self.tree.locate(segment);
            let edge = self.area.ring(other).segment(i);
            let t = edge.project(p);
            let foot = edge.a.as_f64() + edge.vector().as_f64() * t;
            let way = foot - p.as_f64();
            if inwards.dot(way) <= 0.0 {
                return false;
            }
            if other != ring {
                return true;
            }
            let detour = (starts[i] + t * edge.length() - samples.along[k]).abs();
            let detour = detour.min(total - detour);
            detour >= self.min_detour && detour > BULGE * PI * way.length() && sees(outline, i, t, p)
        };
        self.tree.nearest_where(p, self.max_width, accept).map_or(self.max_width, |n| n.distance)
    }
}

/// Whether `p` lies on the inner side of the outline at position `t` of edge `i`.
fn sees(ring: &Ring, i: usize, t: f64, p: Point) -> bool {
    let left = |s: Segment| crate::cross3(s.a, s.b, p) > 0;
    let corner = match t {
        0.0 => i,
        1.0 => ring.next(i),
        _ => return left(ring.segment(i)),
    };
    let (before, after) = (ring.segment(ring.previous(corner)), ring.segment(corner));
    if before.vector().cross(after.vector()) > 0 {
        left(before) && left(after)
    } else {
        left(before) || left(after)
    }
}

/// Evens out offsets along the ring, only ever towards less compensation.
// Orca: ElephantFootCompensation.cpp::smooth_compensation_banded
fn smooth(points: &[Point], band: f64, offsets: &mut Vec<f64>) {
    const PASSES: usize = 3;
    const STRENGTH: f64 = 0.3;

    let n = points.len();
    let mut out = offsets.clone();
    for _ in 0..PASSES {
        // The value at distance `band` along the ring, or at the next point if that is farther.
        let value = |from: usize, step: usize| {
            let mut at = from;
            let mut walked = 0.0;
            loop {
                let next = (at + step) % n;
                let length = points[at].distance(points[next]);
                if walked + length >= band && at != from {
                    let t = (band - walked) / length;
                    return offsets[at] + (offsets[next] - offsets[at]) * t;
                }
                if walked + length >= band || next == from {
                    return offsets[if next == from { at } else { next }];
                }
                walked += length;
                at = next;
            }
        };
        for i in 0..n {
            let around = value(i, n - 1) + value(i, 1);
            out[i] = offsets[i].max(offsets[i] * (1.0 - STRENGTH) + 0.5 * STRENGTH * around);
        }
        std::mem::swap(offsets, &mut out);
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec2;

    use super::*;
    use crate::{Polygon, Rect, UNITS_PER_MM};

    const MM: f64 = UNITS_PER_MM;
    /// Width plus spacing of a 0.42 mm line in 0.2 mm layers.
    const MIN_WIDTH: f64 = 0.797 * MM;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Polygon {
        Rect::new(Point::from_mm(DVec2::new(x0, y0)), Point::from_mm(DVec2::new(x1, y1))).into()
    }

    fn compensate(area: ExPolygon, compensation: f64) -> (MultiPolygon, MultiPolygon) {
        let input: MultiPolygon = area.into();
        let output = compensate_elephant_foot(&input, MIN_WIDTH, compensation * MM);
        assert!(output.difference(&input.snug()).is_empty(), "never grows");
        (input, output)
    }

    // Orca: test_elephant_foot_compensation.cpp
    #[test]
    fn large_box_shrinks_everywhere() {
        let (_, out) = compensate(ExPolygon::new(rect(0.0, 0.0, 50.0, 50.0)), 0.21);
        assert!((out.area() / MM.powi(2) - 49.58f64.powi(2)).abs() < 0.05, "{}", out.area() / MM.powi(2));
    }

    #[test]
    fn tiny_area_keeps_its_size() {
        let (input, out) = compensate(ExPolygon::new(rect(0.0, 0.0, 2.0, 2.0)), 0.2);
        assert_eq!(input, out);
        let (input, out) = compensate(ExPolygon::new(rect(0.0, 0.0, 50.0, 0.9)), 0.2);
        assert_eq!(input, out);
    }

    #[test]
    fn thin_ring_loses_only_what_it_can_spare() {
        let ring = |inner: f64| {
            let mut area = ExPolygon::new(Polygon::circle(20.0 * MM, 200.0));
            let mut hole = Polygon::circle(inner * MM, 200.0);
            hole.reverse();
            area.push_hole(&hole);
            compensate(area, 0.25)
        };
        // 1 mm wide: 0.2 mm to spare, half of it on each side.
        let (input, out) = ring(19.0);
        let lost = (input.area() - out.area()) / input.area();
        assert!((lost - 0.203).abs() < 0.02, "{lost}");
        let (input, out) = ring(19.3);
        assert!((input.area() - out.area()) / input.area() < 1e-3);
    }

    #[test]
    fn narrow_parts_stay_on_a_wide_body() {
        let body = rect(0.0, 0.0, 30.0, 30.0).union(&rect(29.0, 10.0, 45.0, 10.7));
        let (_, out) = compensate(body.get(0).unwrap().to_owned(), 0.25);
        // Only the tip moves back: seen from there the part is long, not narrow.
        let tail = out.intersection(&rect(35.0, 0.0, 50.0, 20.0));
        assert!((tail.area() / MM.powi(2) - 0.7 * 9.75).abs() < 0.05, "{}", tail.area() / MM.powi(2));
        assert_eq!(out.bounds().min.x, 25_000);
    }

    #[test]
    fn walls_near_holes() {
        let mut area = ExPolygon::new(rect(0.0, 0.0, 20.0, 20.0));
        let mut hole = rect(0.6, 5.0, 10.0, 15.0);
        hole.reverse();
        area.push_hole(&hole);
        let (_, out) = compensate(area, 0.25);
        assert_eq!((out.len(), out.get(0).unwrap().holes().len()), (1, 1));
        assert!(out.contains(Point::from_mm(DVec2::new(0.02, 10.0))), "the thin wall is untouched");
        assert!(!out.contains(Point::from_mm(DVec2::new(19.8, 10.0))));
    }
}
