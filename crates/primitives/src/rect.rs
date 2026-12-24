use crate::point::{Point, Vector};
use crate::units::{Coord, round_to_coord};

/// An axis-aligned rectangle with closed borders.
///
/// The empty rectangle is inverted, so it is the neutral element of [`Rect::union`] and touches nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rect {
    pub min: Point,
    pub max: Point,
}

impl Default for Rect {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl Rect {
    pub const EMPTY: Self =
        Self { min: Point::new(Coord::MAX, Coord::MAX), max: Point::new(Coord::MIN, Coord::MIN) };

    /// The rectangle spanned by two opposite corners, in any order.
    #[inline]
    pub fn new(a: Point, b: Point) -> Self {
        Self { min: a.min(b), max: a.max(b) }
    }

    pub fn from_points(points: impl IntoIterator<Item = Point>) -> Self {
        points.into_iter().fold(Self::EMPTY, Self::including)
    }

    /// True when no point was added. A single point or a line is not empty; see [`Rect::has_area`].
    #[inline]
    pub fn is_empty(self) -> bool {
        self.min.x > self.max.x || self.min.y > self.max.y
    }

    #[inline]
    pub fn has_area(self) -> bool {
        self.min.x < self.max.x && self.min.y < self.max.y
    }

    /// Width and height; zero when empty.
    #[inline]
    pub fn size(self) -> Vector {
        if self.is_empty() { Vector::ZERO } else { self.max - self.min }
    }

    #[inline]
    pub fn center(self) -> Point {
        self.min.midpoint(self.max)
    }

    #[must_use]
    #[inline]
    pub fn including(self, p: Point) -> Self {
        Self { min: self.min.min(p), max: self.max.max(p) }
    }

    #[must_use]
    #[inline]
    pub fn union(self, other: Self) -> Self {
        Self { min: self.min.min(other.min), max: self.max.max(other.max) }
    }

    /// The common part, empty when the rectangles are apart.
    #[must_use]
    #[inline]
    pub fn intersection(self, other: Self) -> Self {
        let r = Self { min: self.min.max(other.min), max: self.max.min(other.max) };
        if r.is_empty() { Self::EMPTY } else { r }
    }

    /// Grown on every side by `delta` units; shrinks when negative, down to empty.
    #[must_use]
    pub fn inflated(self, delta: f64) -> Self {
        if self.is_empty() {
            return self;
        }
        let grow = |c: Coord, d: f64| round_to_coord(c as f64 + d);
        let r = Self {
            min: Point::new(grow(self.min.x, -delta), grow(self.min.y, -delta)),
            max: Point::new(grow(self.max.x, delta), grow(self.max.y, delta)),
        };
        if r.is_empty() { Self::EMPTY } else { r }
    }

    #[must_use]
    pub fn translated(self, v: Vector) -> Self {
        if self.is_empty() { self } else { Self { min: self.min + v, max: self.max + v } }
    }

    #[inline]
    pub fn contains(self, p: Point) -> bool {
        self.min.x <= p.x && p.x <= self.max.x && self.min.y <= p.y && p.y <= self.max.y
    }

    #[inline]
    pub fn contains_rect(self, other: Self) -> bool {
        other.is_empty() || (self.contains(other.min) && self.contains(other.max))
    }

    /// Whether the rectangles share a point, borders included.
    #[inline]
    pub fn intersects(self, other: Self) -> bool {
        self.min.x <= other.max.x
            && other.min.x <= self.max.x
            && self.min.y <= other.max.y
            && other.min.y <= self.max.y
    }

    /// Squared distance to the nearest point of the rectangle; zero inside.
    #[inline]
    pub fn distance_sq(self, p: Point) -> i64 {
        debug_assert!(!self.is_empty());
        let gap = |c: Coord, lo: Coord, hi: Coord| (lo as i64 - c as i64).max(c as i64 - hi as i64).max(0);
        Vector::new(gap(p.x, self.min.x, self.max.x), gap(p.y, self.min.y, self.max.y)).length_sq()
    }

    /// Corners, counter-clockwise from the minimum.
    pub fn corners(self) -> [Point; 4] {
        [self.min, Point::new(self.max.x, self.min.y), self.max, Point::new(self.min.x, self.max.y)]
    }
}

impl FromIterator<Point> for Rect {
    fn from_iter<I: IntoIterator<Item = Point>>(points: I) -> Self {
        Self::from_points(points)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_neutral() {
        let r = Rect::new(Point::new(5, 9), Point::new(-1, 2));
        assert_eq!(r.min, Point::new(-1, 2));
        assert_eq!(Rect::EMPTY.union(r), r);
        assert!(!Rect::EMPTY.intersects(r));
        assert!(Rect::EMPTY.inflated(10.0).is_empty());
        assert_eq!(Rect::EMPTY.size(), Vector::ZERO);
        assert!(r.inflated(-10.0).is_empty());
    }

    #[test]
    fn distance_and_containment() {
        let r = Rect::new(Point::ZERO, Point::new(10, 10));
        assert_eq!(r.distance_sq(Point::new(13, 14)), 25);
        assert_eq!(r.distance_sq(Point::new(10, 3)), 0);
        assert!(r.contains(Point::new(10, 10)));
        assert!(r.intersects(Rect::new(Point::new(10, 10), Point::new(20, 20))));
        assert!(r.intersection(Rect::new(Point::new(11, 0), Point::new(20, 20))).is_empty());
    }
}
