//! Walls as closed lines, measured along their length.

use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{Point, Ring, Segment, SegmentTree};

use super::surface::Crossing;

/// Places on a wall closer than this are the same, in mm.
pub(super) const TOLERANCE: f64 = 1e-3;

/// Part of a wall, in mm from its first vertex. `end` is beyond the length if the part contains the first vertex.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Interval {
    pub begin: f64,
    pub end: f64,
}

impl Interval {
    pub fn length(self) -> f64 {
        self.end - self.begin
    }

    pub fn middle(self) -> f64 {
        0.5 * (self.begin + self.end)
    }
}

/// How much of a wall is in a zone.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Overlap {
    None,
    Parts(Vec<Interval>),
    Whole,
}

/// A counterclockwise wall.
pub(super) struct Outline {
    /// Without repeated ones.
    vertices: Vec<Point>,
    /// The same in mm.
    pub points: Vec<DVec2>,
    /// Distance from the first vertex to each, and the length of the whole.
    pub arc: Vec<f64>,
    pub was_clockwise: bool,
}

impl Outline {
    /// `None` if the points do not go around anything.
    pub fn new(chain: &[Point]) -> Option<Self> {
        let mut vertices = chain.to_vec();
        vertices.dedup();
        while vertices.len() > 1 && vertices.first() == vertices.last() {
            vertices.pop();
        }
        if vertices.len() < 2 {
            return None;
        }
        let was_clockwise = !Ring::new(&vertices).is_ccw();
        if was_clockwise {
            vertices.reverse();
        }
        let points: Vec<DVec2> = vertices.iter().map(|p| p.to_mm()).collect();
        let mut arc = vec![0.0];
        for i in 0..points.len() {
            arc.push(arc[i] + points[i].distance(points[(i + 1) % points.len()]));
        }
        Some(Self { vertices, points, arc, was_clockwise })
    }

    pub fn length(&self) -> f64 {
        self.arc[self.points.len()]
    }

    fn next(&self, i: usize) -> usize {
        if i + 1 == self.points.len() { 0 } else { i + 1 }
    }

    /// The place at a distance from the first vertex, which may be beyond the length.
    pub fn at(&self, s: f64) -> DVec2 {
        let s = s.rem_euclid(self.length());
        let i = self.arc.partition_point(|&a| a <= s).clamp(1, self.points.len()) - 1;
        self.points[i].lerp(self.points[self.next(i)], (s - self.arc[i]) / (self.arc[i + 1] - self.arc[i]))
    }

    /// The angle by which the wall turns to the left at each vertex, measured between places at least `arm` mm away.
    // Orca: SeamPlacer.cpp::calculate_polygon_angles_at_vertices
    pub fn angles(&self, arm: f64) -> Vec<f64> {
        let count = self.points.len();
        let length = |i: usize| self.arc[i + 1] - self.arc[i];
        let arm = arm.min(self.length());
        let (mut from, mut behind) = (0, 0.0);
        while behind < arm {
            from = (from + count - 1) % count;
            behind += length(from);
        }
        let (mut to, mut ahead) = (0, 0.0);
        (0..count)
            .map(|i| {
                while behind - length(from) > arm {
                    behind -= length(from);
                    from = self.next(from);
                }
                while ahead < arm {
                    ahead += length(to);
                    to = self.next(to);
                }
                let angle = (self.points[i] - self.points[from]).angle_to(self.points[to] - self.points[i]);
                behind += length(i);
                ahead -= length(i);
                if angle.is_finite() { angle } else { 0.0 }
            })
            .collect()
    }

    /// The parts with paint, whose ends are where the edge of the paint passes within `reach` mm of the wall. Empty if
    /// that does not tell for sure.
    // Orca: SeamPlacer.cpp::exact_painted_intervals
    pub fn painted(&self, crossings: &[Crossing], reach: f64) -> Vec<Interval> {
        let count = self.points.len();
        if count < 3 {
            return vec![];
        }
        // Where along the wall, and whether paint lies ahead.
        let mut ends: Vec<(f64, bool)> = vec![];
        for crossing in crossings {
            let (mut best, mut at) = (f64::INFINITY, (0, 0.0));
            for i in 0..count {
                let (a, way) = (self.points[i], self.points[self.next(i)] - self.points[i]);
                let t = ((crossing.at - a).dot(way) / way.length_squared()).clamp(0.0, 1.0);
                let distance = (a + way * t).distance_squared(crossing.at);
                if distance < best {
                    (best, at) = (distance, (i, t * (self.arc[i + 1] - self.arc[i])));
                }
            }
            if best > reach * reach {
                continue;
            }
            let (i, along) = at;
            let direction = |i: usize| (self.points[self.next(i)] - self.points[i]).normalize_or_zero();
            // At a corner, the wall goes in the mean direction of both sides.
            let tangent = if along < TOLERANCE {
                direction((i + count - 1) % count) + direction(i)
            } else if self.arc[i + 1] - self.arc[i] - along < TOLERANCE {
                direction(i) + direction(self.next(i))
            } else {
                direction(i)
            };
            let side = crossing.inward.dot(tangent);
            if side.abs() < 1e-6 {
                return vec![];
            }
            ends.push((self.arc[i] + along, side > 0.0));
        }
        ends.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let count = ends.len();
        if !count.is_multiple_of(2) || (0..count).any(|i| ends[i].1 == ends[(i + 1) % count].1) {
            return vec![];
        }
        let first = usize::from(count > 0 && !ends[0].1);
        (first..first + count)
            .step_by(2)
            .map(|i| {
                let (begin, end) = (ends[i % count].0, ends[(i + 1) % count].0);
                Interval { begin, end: if end < begin { end + self.length() } else { end } }
            })
            .collect()
    }

    /// The parts within areas.
    // Orca: PreciseSeam.cpp::extract_perimeter_segments
    pub fn overlap(&self, areas: &SegmentTree) -> Overlap {
        if areas.is_empty() || self.points.len() < 3 {
            return Overlap::None;
        }
        let mut parts: Vec<Interval> = vec![];
        for i in 0..self.vertices.len() {
            let (a, b) = (self.vertices[i], self.vertices[self.next(i)]);
            let mut cuts = vec![self.arc[i]];
            for crossing in areas.crossings(Segment::new(a, b)) {
                cuts.push(self.arc[i] + self.points[i].distance(crossing.point.to_mm()));
            }
            cuts.push(self.arc[i + 1]);
            for cut in cuts.windows(2).filter(|c| c[1] > c[0]) {
                let middle = Point::from_mm(self.at(0.5 * (cut[0] + cut[1])));
                if !areas.contains(middle) {
                    continue;
                }
                match parts.last_mut() {
                    Some(last) if cut[0] - last.end < TOLERANCE => last.end = cut[1],
                    _ => parts.push(Interval { begin: cut[0], end: cut[1] }),
                }
            }
        }
        let length = self.length();
        if let [first, .., last] = parts[..]
            && first.begin + length - last.end < TOLERANCE
        {
            let last = parts.len() - 1;
            parts[last].end = first.end + length;
            parts.remove(0);
        }
        // A wall that only touches a zone is not in it.
        parts.retain(|p| p.length() >= TOLERANCE);
        match parts[..] {
            [] => Overlap::None,
            [part] if length - part.length() < TOLERANCE => Overlap::Whole,
            _ => Overlap::Parts(parts),
        }
    }

    /// Whether a place is in one of the parts, ends included.
    pub fn is_in(&self, s: f64, parts: &[Interval]) -> bool {
        let is_in = |s: f64, p: &Interval| s >= p.begin - TOLERANCE && s <= p.end + TOLERANCE;
        parts.iter().any(|p| is_in(s, p) || is_in(s + self.length(), p))
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{MultiPolygon, Rect};

    use super::*;

    fn square() -> Outline {
        let points = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 0.0)];
        Outline::new(&points.map(|p| Point::from_mm(p.into()))).unwrap()
    }

    fn area(min: (f64, f64), max: (f64, f64)) -> SegmentTree {
        let rect = Rect::new(Point::from_mm(min.into()), Point::from_mm(max.into()));
        let areas: MultiPolygon = rslicer_geometry::ExPolygon::new(rect.into()).into();
        SegmentTree::from_rings(areas.rings())
    }

    #[test]
    fn corners_turn_left() {
        let outline = square();
        assert_eq!((outline.length(), outline.points.len()), (40.0, 4));
        assert!(outline.angles(0.4).iter().all(|a| (a - std::f64::consts::FRAC_PI_2).abs() < 1e-9));
        assert_eq!(outline.at(45.0), DVec2::new(5.0, 0.0));
    }

    #[test]
    fn zones_cut_walls() {
        let outline = square();
        assert_eq!(outline.overlap(&area((20.0, 0.0), (30.0, 5.0))), Overlap::None);
        assert_eq!(outline.overlap(&area((-1.0, -1.0), (11.0, 11.0))), Overlap::Whole);
        // Around the first vertex.
        let parts = outline.overlap(&area((-1.0, -1.0), (2.0, 3.0)));
        assert_eq!(parts, Overlap::Parts(vec![Interval { begin: 37.0, end: 42.0 }]));
        let parts = outline.overlap(&area((4.0, -1.0), (6.0, 11.0)));
        let expected = [(4.0, 6.0), (24.0, 26.0)].map(|(begin, end)| Interval { begin, end });
        assert_eq!(parts, Overlap::Parts(expected.to_vec()));
        assert!(outline.is_in(1.0, &[Interval { begin: 37.0, end: 42.0 }]));
    }

    #[test]
    fn paint_ends_where_its_edge_is() {
        let outline = square();
        let crossing = |x: f64, inward: f64| Crossing { at: DVec2::new(x, 0.1), inward: DVec2::X * inward };
        let parts = outline.painted(&[crossing(7.0, -1.0), crossing(2.0, 1.0)], 0.4);
        assert_eq!(parts, [Interval { begin: 2.0, end: 7.0 }]);
        let parts = outline.painted(&[crossing(7.0, 1.0), crossing(2.0, -1.0)], 0.4);
        assert_eq!(parts, [Interval { begin: 7.0, end: 42.0 }]);
        assert!(outline.painted(&[crossing(7.0, -1.0)], 0.4).is_empty());
        assert!(outline.painted(&[crossing(7.0, 1.0), crossing(2.0, 1.0)], 0.4).is_empty());
    }
}
