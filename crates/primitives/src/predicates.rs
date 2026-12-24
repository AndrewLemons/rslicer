use crate::point::Point;

/// The turn made by three points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    CounterClockwise,
    Clockwise,
    Collinear,
}

/// Twice the signed area of triangle `abc`; positive when counter-clockwise. Exact.
#[inline]
pub fn cross3(a: Point, b: Point, c: Point) -> i64 {
    (b - a).cross(c - a)
}

/// Exact orientation of three points.
#[inline]
pub fn orient(a: Point, b: Point, c: Point) -> Orientation {
    match cross3(a, b, c) {
        0 => Orientation::Collinear,
        d if d > 0 => Orientation::CounterClockwise,
        _ => Orientation::Clockwise,
    }
}

/// Whether two closed segments share at least one point. Exact, including touching ends and collinear overlap.
pub fn segments_intersect(a0: Point, a1: Point, b0: Point, b1: Point) -> bool {
    // Bounds first: it rejects most pairs and makes the orientation test sufficient for collinear ones.
    if a0.max(a1).x < b0.min(b1).x
        || b0.max(b1).x < a0.min(a1).x
        || a0.max(a1).y < b0.min(b1).y
        || b0.max(b1).y < a0.min(a1).y
    {
        return false;
    }
    cross3(a0, a1, b0).signum() * cross3(a0, a1, b1).signum() <= 0
        && cross3(b0, b1, a0).signum() * cross3(b0, b1, a1).signum() <= 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: i32, y: i32) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn orients() {
        assert_eq!(orient(p(0, 0), p(10, 0), p(5, 1)), Orientation::CounterClockwise);
        assert_eq!(orient(p(0, 0), p(10, 0), p(5, -1)), Orientation::Clockwise);
        assert_eq!(orient(p(0, 0), p(10, 0), p(50, 0)), Orientation::Collinear);
        // One unit off a 20 m diagonal still registers.
        let m = crate::MAX_COORD;
        assert_eq!(orient(p(-m, -m), p(m, m), p(0, 1)), Orientation::CounterClockwise);
    }

    #[test]
    fn segment_intersection_cases() {
        assert!(segments_intersect(p(0, 0), p(10, 10), p(0, 10), p(10, 0)));
        assert!(segments_intersect(p(0, 0), p(10, 0), p(10, 0), p(20, 5)), "shared end");
        assert!(segments_intersect(p(0, 0), p(10, 0), p(5, 0), p(5, 9)), "T junction");
        assert!(segments_intersect(p(0, 0), p(10, 0), p(5, 0), p(20, 0)), "collinear overlap");
        assert!(!segments_intersect(p(0, 0), p(10, 0), p(11, 0), p(20, 0)), "collinear apart");
        assert!(!segments_intersect(p(0, 0), p(10, 10), p(1, 0), p(11, 10)), "parallel");
        assert!(!segments_intersect(p(0, 0), p(10, 10), p(8, 0), p(9, 7)), "bounds overlap only");
    }
}
