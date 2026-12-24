use bytemuck::{Pod, Zeroable};
use glam::DVec2;

use crate::{Point, Rect, Vector, cross3, segments_intersect};

/// A directed straight line between two points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
#[repr(C)]
pub struct Segment {
    pub a: Point,
    pub b: Point,
}

impl Segment {
    #[inline]
    pub const fn new(a: Point, b: Point) -> Self {
        Self { a, b }
    }

    #[inline]
    pub fn vector(self) -> Vector {
        self.b - self.a
    }

    #[inline]
    pub fn length(self) -> f64 {
        self.vector().length()
    }

    #[inline]
    pub fn reversed(self) -> Self {
        Self::new(self.b, self.a)
    }

    #[inline]
    pub fn midpoint(self) -> Point {
        self.a.midpoint(self.b)
    }

    #[inline]
    pub fn point_at(self, t: f64) -> Point {
        self.a.lerp(self.b, t)
    }

    #[inline]
    pub fn bounds(self) -> Rect {
        Rect::new(self.a, self.b)
    }

    /// Parameter in 0..=1 of the point of the segment nearest to `p`.
    #[inline]
    pub fn project(self, p: Point) -> f64 {
        let v = self.vector();
        let dot = (p - self.a).dot(v);
        if dot <= 0 {
            return 0.0;
        }
        let length_sq = v.length_sq();
        if dot >= length_sq { 1.0 } else { dot as f64 / length_sq as f64 }
    }

    #[inline]
    pub fn closest_point(self, p: Point) -> Point {
        self.point_at(self.project(p))
    }

    /// Squared distance from `p`, not rounded to the grid.
    #[inline]
    pub fn distance_sq(self, p: Point) -> f64 {
        let (v, w) = (self.vector(), p - self.a);
        let dot = w.dot(v);
        if dot <= 0 {
            return w.length_sq() as f64;
        }
        let length_sq = v.length_sq();
        if dot >= length_sq {
            return p.distance_sq(self.b) as f64;
        }
        let cross = v.cross(w) as f64;
        cross * cross / length_sq as f64
    }

    /// Distance from `p` to the infinite line, or to the point if the segment has no length.
    pub fn line_distance(self, p: Point) -> f64 {
        let (v, w) = (self.vector(), p - self.a);
        if v.is_zero() { w.length() } else { v.cross(w).unsigned_abs() as f64 / v.length() }
    }

    /// The point two segments share. Whether they meet is decided exactly; collinear segments give an end point inside
    /// the overlap.
    pub fn intersection(self, other: Self) -> Option<Point> {
        if !segments_intersect(self.a, self.b, other.a, other.b) {
            return None;
        }
        if let Some(t) = self.line_parameter(other) {
            return Some(self.point_at(t.clamp(0.0, 1.0)));
        }
        let bounds = self.bounds();
        // Parallel and touching: at least one of the four ends lies on both.
        [other.a, other.b].into_iter().find(|&p| bounds.contains(p)).or(Some(self.a))
    }

    /// Where the infinite lines cross, unless they are parallel.
    pub fn line_intersection(self, other: Self) -> Option<DVec2> {
        self.line_parameter(other).map(|t| self.a.as_f64() + self.vector().as_f64() * t)
    }

    fn line_parameter(self, other: Self) -> Option<f64> {
        let (v, w) = (self.vector(), other.vector());
        let denominator = v.cross(w);
        (denominator != 0).then(|| (other.a - self.a).cross(w) as f64 / denominator as f64)
    }

    /// Whether the directions differ by less than `radians`, ignoring which way each segment points.
    pub fn is_parallel(self, other: Self, radians: f64) -> bool {
        let (v, w) = (self.vector().as_f64(), other.vector().as_f64());
        v.perp_dot(w).abs() <= radians.sin() * v.length() * w.length()
    }

    /// The part inside `rect`, or `None` when there is none.
    pub fn clipped(self, rect: Rect) -> Option<Self> {
        if rect.is_empty() {
            return None;
        }
        let v = self.vector();
        let (from_min, to_max) = (self.a - rect.min, rect.max - self.a);
        let (mut enter, mut exit) = (0.0f64, 1.0f64);
        // Liang-Barsky: `p` is the speed out of a border, `q` the distance to it.
        for (p, q) in [(-v.x, from_min.x), (v.x, to_max.x), (-v.y, from_min.y), (v.y, to_max.y)] {
            if p == 0 {
                if q < 0 {
                    return None;
                }
            } else {
                let t = q as f64 / p as f64;
                if p < 0 { enter = enter.max(t) } else { exit = exit.min(t) }
            }
        }
        (enter <= exit).then(|| Self::new(self.point_at(enter), self.point_at(exit)))
    }

    /// Exact test for `p` on the closed segment.
    #[inline]
    pub fn contains(self, p: Point) -> bool {
        self.bounds().contains(p) && cross3(self.a, self.b, p) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(ax: i32, ay: i32, bx: i32, by: i32) -> Segment {
        Segment::new(Point::new(ax, ay), Point::new(bx, by))
    }

    #[test]
    fn projects_and_measures() {
        let line = s(0, 0, 100, 0);
        assert_eq!(line.closest_point(Point::new(30, 40)), Point::new(30, 0));
        assert_eq!(line.distance_sq(Point::new(30, 40)), 1600.0);
        assert_eq!(line.distance_sq(Point::new(-3, 4)), 25.0);
        assert_eq!(line.distance_sq(Point::new(103, 4)), 25.0);
        assert_eq!(line.line_distance(Point::new(-300, -7)), 7.0);
        assert_eq!(s(5, 5, 5, 5).distance_sq(Point::new(8, 9)), 25.0);
        assert_eq!(s(5, 5, 5, 5).line_distance(Point::new(8, 9)), 5.0);
    }

    #[test]
    fn intersects() {
        assert_eq!(s(0, 0, 10, 10).intersection(s(0, 10, 10, 0)), Some(Point::new(5, 5)));
        assert_eq!(s(0, 0, 10, 0).intersection(s(4, 0, 4, 9)), Some(Point::new(4, 0)));
        assert_eq!(s(0, 0, 10, 0).intersection(s(6, 0, 20, 0)), Some(Point::new(6, 0)));
        assert_eq!(s(4, 0, 6, 0).intersection(s(0, 0, 20, 0)), Some(Point::new(4, 0)));
        assert_eq!(s(0, 0, 10, 0).intersection(s(0, 1, 10, 1)), None);
        assert_eq!(s(0, 0, 1, 1).line_intersection(s(0, 10, 1, 9)), Some(DVec2::new(5.0, 5.0)));
    }

    // Orca: test_geometry.cpp "Line::parallel_to", "Line::clip_with_bbox".
    #[test]
    fn parallel_ignores_direction() {
        let line = s(100_000, 0, 0, 0);
        assert!(line.is_parallel(s(200_000, 0, 0, 0), 1e-4));
        assert!(line.is_parallel(s(0, 5, 100_000, 5), 1e-4));
        assert!(!line.is_parallel(s(0, 0, 100_000, 100), 1e-4));
    }

    #[test]
    fn clips_to_a_rectangle() {
        let rect = Rect::new(Point::ZERO, Point::new(100, 100));
        assert_eq!(s(-50, 50, 150, 50).clipped(rect), Some(s(0, 50, 100, 50)));
        assert_eq!(s(10, 10, 20, 20).clipped(rect), Some(s(10, 10, 20, 20)));
        assert_eq!(s(-50, 0, 0, -50).clipped(rect), None);
        assert_eq!(s(-10, -5, -10, 50).clipped(rect), None);
        assert_eq!(s(0, 0, 10, 10).clipped(Rect::EMPTY), None);
    }
}
