use std::ops::{Deref, DerefMut};

use crate::{
    Moments, Point, Polyline, Rect, Segment, Vector, cross3, path::closest_on, points::PointsExt,
    simplify::simplify_path_into,
};

/// A closed chain of points, borrowed. Dereferences to `[Point]`.
#[derive(Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Ring([Point]);

/// A closed chain of points. Counter-clockwise rings enclose area, clockwise rings are holes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Polygon {
    pub points: Vec<Point>,
}

/// Where a point lies relative to an area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    Inside,
    Boundary,
    Outside,
}

impl Ring {
    #[inline]
    pub fn new(points: &[Point]) -> &Self {
        // SAFETY: `Ring` is a transparent wrapper around `[Point]`.
        unsafe { &*(std::ptr::from_ref(points) as *const Self) }
    }

    #[inline]
    pub fn new_mut(points: &mut [Point]) -> &mut Self {
        // SAFETY: `Ring` is a transparent wrapper around `[Point]`.
        unsafe { &mut *(std::ptr::from_mut(points) as *mut Self) }
    }

    /// Edge `i` runs from point `i` to the next one; the last edge closes the ring.
    #[inline]
    pub fn segments(&self) -> impl ExactSizeIterator<Item = Segment> + Clone + '_ {
        (0..self.0.len()).map(|i| self.segment(i))
    }

    #[inline]
    pub fn segment(&self, i: usize) -> Segment {
        Segment::new(self.0[i], self.0[self.next(i)])
    }

    #[inline]
    pub fn next(&self, i: usize) -> usize {
        if i + 1 == self.0.len() { 0 } else { i + 1 }
    }

    #[inline]
    pub fn previous(&self, i: usize) -> usize {
        if i == 0 { self.0.len() - 1 } else { i - 1 }
    }

    pub fn length(&self) -> f64 {
        self.segments().map(Segment::length).sum()
    }

    pub fn bounds(&self) -> Rect {
        self.0.bounds()
    }

    /// Twice the signed area, exact. Positive when counter-clockwise.
    pub fn twice_area(&self) -> i128 {
        let Some((&origin, rest)) = self.0.split_first() else { return 0 };
        rest.windows(2).map(|w| cross3(origin, w[0], w[1]) as i128).sum()
    }

    /// Signed area in square units.
    pub fn area(&self) -> f64 {
        self.twice_area() as f64 * 0.5
    }

    #[inline]
    pub fn is_ccw(&self) -> bool {
        self.twice_area() > 0
    }

    /// Centre of mass, or `None` when the ring encloses nothing.
    pub fn centroid(&self) -> Option<Point> {
        Moments::of_ring(self).centroid().map(Point::from_f64)
    }

    /// Exact position of `p` under the even-odd rule.
    pub fn locate(&self, p: Point) -> Location {
        if self.0.len() < 3 {
            return Location::Outside;
        }
        let mut inside = false;
        for edge in self.segments() {
            match crossing(edge, p) {
                RayCrossing::Touches => return Location::Boundary,
                RayCrossing::Crosses => inside = !inside,
                RayCrossing::Misses => {}
            }
        }
        if inside { Location::Inside } else { Location::Outside }
    }

    /// Whether `p` is inside or on the boundary.
    pub fn contains(&self, p: Point) -> bool {
        self.locate(p) != Location::Outside
    }

    /// The nearest point on the outline and the index of its edge.
    pub fn closest_point(&self, p: Point) -> Option<(usize, Point)> {
        closest_on(self.segments(), p)
    }

    /// Whether no corner turns right. Collinear points are allowed.
    pub fn is_convex(&self) -> bool {
        self.0.len() >= 3
            && (0..self.0.len()).all(|i| self.turn(i).0.cross(self.turn(i).1) >= 0)
            && self.is_ccw()
    }

    /// Indices of the corners that turn left by more than `min_turn` radians: convex on a contour, concave on a hole.
    // Orca: Polygon.cpp::Polygon::convex_points
    pub fn left_turns(&self, min_turn: f64) -> impl Iterator<Item = usize> + '_ {
        self.turns(min_turn, 1)
    }

    /// Indices of the corners that turn right by more than `min_turn` radians: concave on a contour, convex on a hole.
    // Orca: Polygon.cpp::Polygon::concave_points
    pub fn right_turns(&self, min_turn: f64) -> impl Iterator<Item = usize> + '_ {
        self.turns(min_turn, -1)
    }

    fn turns(&self, min_turn: f64, side: i64) -> impl Iterator<Item = usize> + '_ {
        // An angle equal to the threshold up to rounding does not count.
        let min_turn = min_turn.max(0.0) + 1e-9;
        (0..self.0.len()).filter(move |&i| {
            let (incoming, outgoing) = self.turn(i);
            incoming.cross(outgoing).signum() == side && incoming.angle_to(outgoing).abs() > min_turn
        })
    }

    /// Edges into and out of corner `i`.
    fn turn(&self, i: usize) -> (Vector, Vector) {
        (self.0[i] - self.0[self.previous(i)], self.0[self.next(i)] - self.0[i])
    }

    /// The outline as an open path that starts and ends at point `i`.
    // Orca: Polygon.cpp::Polygon::split_at_index
    pub fn open_at(&self, i: usize) -> Polyline {
        let mut points = Vec::with_capacity(self.0.len() + 1);
        points.extend_from_slice(&self.0[i..]);
        points.extend_from_slice(&self.0[..=i]);
        Polyline { points }
    }

    /// Simplifies as an open path from the first point back to itself, so the first point always stays.
    ///
    /// The result may intersect itself or collapse; follow with a union where that matters.
    pub fn simplified(&self, tolerance: f64) -> Polygon {
        let mut points = Vec::new();
        self.simplify_into(tolerance, &mut points);
        Polygon { points }
    }

    /// [`Ring::simplified`] appending to `out`.
    pub fn simplify_into(&self, tolerance: f64, out: &mut Vec<Point>) {
        if self.0.is_empty() {
            return;
        }
        simplify_path_into(&self.open_at(0), tolerance, out);
        out.pop();
    }

    pub fn to_polygon(&self) -> Polygon {
        Polygon { points: self.0.to_vec() }
    }
}

/// How an edge meets the horizontal ray from a point towards +x. Counting crossings gives the even-odd rule.
pub(crate) enum RayCrossing {
    Misses,
    Crosses,
    Touches,
}

#[inline]
pub(crate) fn crossing(edge: Segment, p: Point) -> RayCrossing {
    let Segment { a, b } = edge;
    if a.y == p.y && b.y == p.y {
        let between = a.x.min(b.x) <= p.x && p.x <= a.x.max(b.x);
        return if between { RayCrossing::Touches } else { RayCrossing::Misses };
    }
    // Half-open in y, so a vertex on the ray counts for exactly one of its edges.
    let straddles = (a.y > p.y) != (b.y > p.y);
    if !straddles {
        return if p == a || p == b { RayCrossing::Touches } else { RayCrossing::Misses };
    }
    let side = cross3(a, b, p);
    if side == 0 {
        RayCrossing::Touches
    } else if (side > 0) == (b.y > a.y) {
        RayCrossing::Crosses
    } else {
        RayCrossing::Misses
    }
}

impl Polygon {
    pub const fn new(points: Vec<Point>) -> Self {
        Self { points }
    }

    pub fn make_ccw(&mut self) {
        if self.twice_area() < 0 {
            self.points.reverse();
        }
    }

    pub fn make_cw(&mut self) {
        if self.twice_area() > 0 {
            self.points.reverse();
        }
    }

    /// Whether there are enough points to enclose an area.
    pub fn is_valid(&self) -> bool {
        self.points.len() >= 3
    }

    /// Removes repeated neighbouring points, across the seam too.
    pub fn remove_duplicates(&mut self) {
        self.points.dedup();
        while self.points.len() > 1 && self.points.first() == self.points.last() {
            self.points.pop();
        }
    }

    /// Removes repeated points and spikes: corners where the outline turns straight back on itself.
    // Orca: Polygon.cpp::remove_sticks
    pub fn remove_spikes(&mut self) {
        let is_spike = |a: Point, b: Point, c: Point| {
            let (v, w) = (b - a, c - b);
            v.is_zero() || w.is_zero() || (v.cross(w) == 0 && v.dot(w) < 0)
        };
        let mut kept = 0;
        for i in 0..self.points.len() {
            let p = self.points[i];
            // Removing one spike can expose another beneath it.
            while (kept >= 2 && is_spike(self.points[kept - 2], self.points[kept - 1], p))
                || (kept == 1 && self.points[0] == p)
            {
                kept -= 1;
            }
            self.points[kept] = p;
            kept += 1;
        }
        self.points.truncate(kept);
        let mut start = 0;
        while let ring @ [first, second, .., before, last] = &self.points[start..]
            && ring.len() >= 3
        {
            if is_spike(*before, *last, *first) {
                self.points.pop();
            } else if is_spike(*last, *first, *second) {
                start += 1;
            } else {
                break;
            }
        }
        self.points.drain(..start);
        if self.points.len() < 3 {
            self.points.clear();
        }
    }

    /// Removes points closer than `tolerance` to the line between their neighbours.
    // Orca: Polygon.cpp::remove_collinear
    pub fn remove_collinear(&mut self, tolerance: f64) {
        let tolerance_sq = tolerance * tolerance;
        let mut kept: Vec<Point> = Vec::with_capacity(self.points.len());
        // Start at an extreme corner, which cannot be collinear.
        let Some(start) = (0..self.points.len()).min_by_key(|&i| self.points[i]) else { return };
        let n = self.points.len();
        for k in 0..=n {
            let p = self.points[(start + k) % n];
            while let [.., a, b] = kept[..]
                && Segment::new(a, p).distance_sq(b) < tolerance_sq
            {
                kept.pop();
            }
            kept.push(p);
        }
        kept.pop();
        if kept.len() < 3 {
            kept.clear();
        }
        self.points = kept;
    }

    pub fn simplify(&mut self, tolerance: f64) {
        *self = self.simplified(tolerance);
    }

    /// Inserts points so that no edge is longer than `max_length`.
    pub fn densify(&mut self, max_length: f64) {
        let mut points = Vec::with_capacity(self.points.len());
        for edge in self.segments() {
            let parts = (edge.length() / max_length).ceil().max(1.0) as u32;
            points.extend((0..parts).map(|i| edge.point_at(f64::from(i) / f64::from(parts))));
        }
        self.points = points;
    }

    /// A regular polygon inscribed in a circle around the origin.
    // Orca: Polygon.cpp::make_circle_num_segments
    pub fn regular(radius: f64, sides: usize) -> Self {
        let step = std::f64::consts::TAU / sides as f64;
        (0..sides).map(|i| Point::from_f64(glam::DVec2::from_angle(step * i as f64) * radius)).collect()
    }

    /// A circle approximated to within `error` units.
    // Orca: Polygon.cpp::make_circle
    pub fn circle(radius: f64, error: f64) -> Self {
        let step = 2.0 * (1.0 - (error / radius).min(1.0)).acos();
        Self::regular(radius, ((std::f64::consts::TAU / step).ceil() as usize).max(3))
    }
}

impl Deref for Ring {
    type Target = [Point];
    #[inline]
    fn deref(&self) -> &[Point] {
        &self.0
    }
}

impl DerefMut for Ring {
    #[inline]
    fn deref_mut(&mut self) -> &mut [Point] {
        &mut self.0
    }
}

impl Deref for Polygon {
    type Target = Ring;
    #[inline]
    fn deref(&self) -> &Ring {
        Ring::new(&self.points)
    }
}

impl DerefMut for Polygon {
    #[inline]
    fn deref_mut(&mut self) -> &mut Ring {
        Ring::new_mut(&mut self.points)
    }
}

impl<'a> From<&'a [Point]> for &'a Ring {
    fn from(points: &'a [Point]) -> Self {
        Ring::new(points)
    }
}

impl From<Vec<Point>> for Polygon {
    fn from(points: Vec<Point>) -> Self {
        Self { points }
    }
}

impl From<Rect> for Polygon {
    fn from(rect: Rect) -> Self {
        Self { points: rect.corners().to_vec() }
    }
}

impl FromIterator<Point> for Polygon {
    fn from_iter<I: IntoIterator<Item = Point>>(points: I) -> Self {
        Self { points: points.into_iter().collect() }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_3};

    use super::*;

    fn poly(coords: &[(i32, i32)]) -> Polygon {
        coords.iter().map(|&c| Point::from(c)).collect()
    }

    // Orca: test_polygon.cpp "Converted Perl tests".
    #[test]
    fn square() {
        let ccw = poly(&[(100, 100), (200, 100), (200, 200), (100, 200)]);
        let mut cw = ccw.clone();
        cw.reverse();
        assert!(ccw.is_ccw() && !cw.is_ccw());
        assert_eq!((ccw.area(), cw.area()), (10_000.0, -10_000.0));
        assert_eq!(ccw.length(), 400.0);
        assert_eq!(ccw.centroid(), Some(Point::new(150, 150)));
        assert_eq!(cw.centroid(), Some(Point::new(150, 150)));
        assert!(ccw.is_convex() && !cw.is_convex());
        assert_eq!(
            ccw.open_at(2),
            [(200, 200), (100, 200), (100, 100), (200, 100), (200, 200)]
                .map(Point::from)
                .into_iter()
                .collect()
        );
        cw.make_ccw();
        assert!(cw.is_ccw());
        assert_eq!(poly(&[(0, 0), (5, 5)]).centroid(), None);
    }

    #[test]
    fn locates_exactly() {
        let ring = poly(&[(0, 0), (100, 0), (50, 50), (100, 100), (0, 100)]);
        assert_eq!(ring.locate(Point::new(20, 50)), Location::Inside);
        assert_eq!(ring.locate(Point::new(-1, 50)), Location::Outside);
        assert_eq!(ring.locate(Point::new(60, 50)), Location::Outside);
        assert_eq!(ring.locate(Point::new(-5, 0)), Location::Outside, "level with a horizontal edge");
        assert_eq!(ring.locate(Point::new(-5, 100)), Location::Outside);
        for p in [(0, 0), (50, 50), (75, 25), (50, 0), (0, 40), (100, 100)] {
            assert_eq!(ring.locate(p.into()), Location::Boundary, "{p:?}");
        }
    }

    #[test]
    fn location_matches_brute_force_on_a_grid() {
        // Inside iff the winding of exact cross products says so; the ring is convex.
        let ring = poly(&[(0, -7), (9, -3), (8, 6), (-2, 9), (-8, 1)]);
        for x in -10..=10 {
            for y in -10..=10 {
                let p = Point::new(x, y);
                let sides: Vec<i64> = ring.segments().map(|s| cross3(s.a, s.b, p)).collect();
                let expected = if sides.iter().any(|&s| s < 0) {
                    Location::Outside
                } else if sides.contains(&0) {
                    Location::Boundary
                } else {
                    Location::Inside
                };
                assert_eq!(ring.locate(p), expected, "{p:?}");
            }
        }
    }

    // Orca: test_polygon.cpp convex and concave points.
    #[test]
    fn finds_corners() {
        let l = poly(&[(0, 0), (200, 0), (200, 100), (100, 100), (100, 200), (0, 200), (0, 100)]);
        assert_eq!(l.left_turns(0.0).collect::<Vec<_>>(), [0, 1, 2, 4, 5]);
        assert_eq!(l.right_turns(0.0).collect::<Vec<_>>(), [3]);
        assert_eq!(l.left_turns(FRAC_PI_3).count(), 5);
        assert_eq!(l.left_turns(FRAC_PI_2).count(), 0, "a right angle is not larger than a right angle");
    }

    // Orca: test_polygon.cpp "Remove collinear points from Polygon", remove_sticks.
    #[test]
    fn cleans_up() {
        let mut p = poly(&[(50, 0), (100, 0), (100, 1), (100, 100), (0, 100), (0, 50), (0, 0)]);
        p.remove_collinear(0.5);
        assert_eq!(p, poly(&[(0, 0), (100, 0), (100, 100), (0, 100)]));
        p.remove_collinear(1000.0);
        assert!(p.is_empty());

        let square = [(0, 0), (100, 0), (100, 100), (0, 100)];
        let mut spiky =
            poly(&[(0, 0), (150, 0), (120, 0), (130, 0), (100, 0), (100, 0), (100, 100), (0, 100), (0, 170)]);
        spiky.remove_spikes();
        assert_eq!(spiky, poly(&square));
        let mut at_seam = poly(&[(-20, 0), (0, 0), (100, 0), (100, 100), (0, 100), (0, 0)]);
        at_seam.remove_spikes();
        assert_eq!(at_seam.area(), 10_000.0);
        assert_eq!(at_seam.len(), 4);
        let mut line = poly(&[(0, 0), (10, 0), (5, 0)]);
        line.remove_spikes();
        assert!(line.is_empty());
        let mut repeated = poly(&[(0, 0), (0, 0), (9, 0), (9, 9), (9, 9), (0, 0)]);
        repeated.remove_duplicates();
        assert_eq!(repeated, poly(&[(0, 0), (9, 0), (9, 9)]));
    }

    #[test]
    fn simplifies_and_densifies() {
        let mut p = poly(&[(0, 0), (50, 1), (100, 0), (100, 100), (0, 100)]);
        p.simplify(2.0);
        assert_eq!(p, poly(&[(0, 0), (100, 0), (100, 100), (0, 100)]));
        p.densify(50.0);
        assert_eq!(p.len(), 8);
        assert_eq!(p.area(), 10_000.0);
        assert!(Polygon::default().simplified(1.0).is_empty());
    }

    #[test]
    fn circles_respect_the_error() {
        let circle = Polygon::circle(100_000.0, 500.0);
        for edge in circle.segments() {
            assert!(edge.midpoint().distance(Point::ZERO) >= 99_498.0);
        }
        assert!(circle.is_convex());
    }
}
