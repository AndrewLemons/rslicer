use glam::DVec2;

use crate::{Orientation, Point, Polygon, orient};

/// Convex hull, counter-clockwise from the lowest `(x, y)`, without collinear points.
///
/// Fewer than three points come back when the input is a point or a line.
pub fn convex_hull(points: impl IntoIterator<Item = Point>) -> Polygon {
    let mut sorted: Vec<Point> = points.into_iter().collect();
    sorted.sort_unstable();
    sorted.dedup();
    if sorted.len() < 3 {
        return Polygon { points: sorted };
    }
    // Andrew's monotone chain: the lower side left to right, then the upper side back.
    let mut hull: Vec<Point> = Vec::with_capacity(sorted.len().min(64) + 1);
    let mut extend = |chain: &mut dyn Iterator<Item = Point>, base: usize| {
        for p in chain {
            while hull.len() >= base + 2
                && orient(hull[hull.len() - 2], hull[hull.len() - 1], p) != Orientation::CounterClockwise
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
        hull.len()
    };
    let lower = extend(&mut sorted.iter().copied(), 0);
    extend(&mut sorted.iter().rev().copied(), lower);
    Polygon { points: hull }
}

/// A rectangle at any angle, in units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrientedRect {
    pub center: DVec2,
    /// Direction of the width in radians.
    pub angle: f64,
    pub width: f64,
    pub height: f64,
}

impl OrientedRect {
    pub fn area(&self) -> f64 {
        self.width * self.height
    }
}

/// The smallest rectangle around the points, or `None` unless they span an area.
// Orca: MinAreaBoundingBox.cpp
pub fn min_area_rect(points: impl IntoIterator<Item = Point>) -> Option<OrientedRect> {
    let hull = convex_hull(points);
    let n = hull.len();
    if n < 3 {
        return None;
    }
    // One side lies along a hull edge. As the edge turns, the three other supports only move forward.
    let (mut right, mut top, mut left) = (1, 1, 1);
    let mut best: Option<OrientedRect> = None;
    for i in 0..n {
        let origin = hull[i];
        let edge = hull.segment(i).vector();
        let along = |k: usize| edge.dot(hull[k % n] - origin);
        let across = |k: usize| edge.cross(hull[k % n] - origin);
        while along(right + 1) > along(right) {
            right += 1;
        }
        top = top.max(right);
        while across(top + 1) > across(top) {
            top += 1;
        }
        left = left.max(top);
        while along(left + 1) < along(left) {
            left += 1;
        }
        let length = edge.length();
        let (lo, hi) = (along(left) as f64 / length, along(right) as f64 / length);
        let height = across(top) as f64 / length;
        if best.is_none_or(|b| (hi - lo) * height < b.area()) {
            let u = edge.normalized();
            best = Some(OrientedRect {
                center: origin.as_f64() + u * ((lo + hi) / 2.0) + u.perp() * (height / 2.0),
                angle: edge.angle(),
                width: hi - lo,
                height,
            });
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rect, Rotation, points::PointsExt};

    // Orca: test_geometry.cpp "Convex polygon intersection", "Creating a convex hull".
    #[test]
    fn hull_drops_inner_and_collinear_points() {
        let points =
            [(0, 0), (50, 0), (100, 0), (100, 100), (50, 50), (0, 100), (0, 50), (0, 0)].map(Point::from);
        let hull = convex_hull(points);
        assert_eq!(hull.points, [(0, 0), (100, 0), (100, 100), (0, 100)].map(Point::from));
        assert!(hull.is_convex());
        assert_eq!(
            convex_hull([(0, 0), (5, 5), (9, 9)].map(Point::from)).points,
            [(0, 0), (9, 9)].map(Point::from)
        );
        assert!(convex_hull([]).is_empty());
    }

    #[test]
    fn smallest_rectangle_of_a_tilted_box() {
        for degrees in (0..180).step_by(7) {
            let angle = f64::from(degrees).to_radians();
            let mut p = Polygon::from(Rect::new(Point::ZERO, Point::new(3_000_000, 1_000_000)));
            p.densify(100_000.0);
            p.rotate(Rotation::new(angle));
            let r = min_area_rect(p.iter().copied()).unwrap();
            let (long, short) = (r.width.max(r.height), r.width.min(r.height));
            assert!((long - 3e6).abs() < 40.0 && (short - 1e6).abs() < 40.0, "{degrees}: {r:?}");
            let center = Rotation::new(angle).apply(DVec2::new(1.5e6, 0.5e6));
            assert!((r.center - center).length() < 40.0);
        }
        assert_eq!(min_area_rect([(0, 0), (9, 9)].map(Point::from)), None);
    }
}
