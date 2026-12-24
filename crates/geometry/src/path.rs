use std::ops::{Deref, DerefMut};

use crate::{Point, Rect, Segment, Vector, points::PointsExt, simplify_path};

/// An open chain of points, borrowed. Dereferences to `[Point]`.
#[derive(Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Path([Point]);

/// An open chain of points.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Polyline {
    pub points: Vec<Point>,
}

impl Path {
    #[inline]
    pub fn new(points: &[Point]) -> &Self {
        // SAFETY: `Path` is a transparent wrapper around `[Point]`.
        unsafe { &*(std::ptr::from_ref(points) as *const Self) }
    }

    #[inline]
    pub fn segments(&self) -> impl ExactSizeIterator<Item = Segment> + DoubleEndedIterator + Clone + '_ {
        self.0.windows(2).map(|w| Segment::new(w[0], w[1]))
    }

    pub fn length(&self) -> f64 {
        self.segments().map(Segment::length).sum()
    }

    pub fn bounds(&self) -> Rect {
        self.0.bounds()
    }

    /// Whether the path returns to its first point.
    pub fn is_closed(&self) -> bool {
        self.0.len() > 2 && self.0.first() == self.0.last()
    }

    /// The nearest point on the path and the index of its segment.
    pub fn closest_point(&self, p: Point) -> Option<(usize, Point)> {
        closest_on(self.segments(), p).or_else(|| self.0.first().map(|&only| (0, only)))
    }

    pub fn simplified(&self, tolerance: f64) -> Polyline {
        Polyline { points: simplify_path(&self.0, tolerance) }
    }

    /// Points spaced evenly along the path, starting at its first point. The remainder at the end is left out.
    // Orca: Polyline.cpp::Polyline::equally_spaced_points
    pub fn resampled(&self, spacing: f64) -> Polyline {
        let mut points: Vec<Point> = self.0.first().copied().into_iter().collect();
        if spacing > 0.0 {
            let mut until_next = spacing;
            for segment in self.segments() {
                let length = segment.length();
                let mut at = until_next;
                while at <= length {
                    points.push(segment.point_at(at / length));
                    at += spacing;
                }
                until_next = at - length;
            }
        }
        Polyline { points }
    }

    /// Splits at a distance along the path, inserting a point there. Out-of-range lengths give an empty side of one point.
    pub fn split_at_length(&self, length: f64) -> (Polyline, Polyline) {
        let mut remaining = length.max(0.0);
        for (i, segment) in self.segments().enumerate() {
            let segment_length = segment.length();
            if remaining <= segment_length && segment_length > 0.0 {
                return self.split_at(i, segment.point_at(remaining / segment_length));
            }
            remaining -= segment_length;
        }
        (self.to_polyline(), self.0.last().copied().into_iter().collect())
    }

    /// Splits at the point of the path nearest to `p`.
    pub fn split_near(&self, p: Point) -> (Polyline, Polyline) {
        match self.closest_point(p) {
            Some((segment, at)) => self.split_at(segment, at),
            None => Default::default(),
        }
    }

    /// Splits segment `segment` at a point on it; both halves contain the point.
    fn split_at(&self, segment: usize, at: Point) -> (Polyline, Polyline) {
        let (head, tail) = self.0.split_at((segment + 1).min(self.0.len()));
        let mut first = Vec::with_capacity(head.len() + 1);
        first.extend_from_slice(head);
        first.push(at);
        let mut second = Vec::with_capacity(tail.len() + 1);
        second.push(at);
        second.extend_from_slice(tail);
        first.dedup();
        second.dedup();
        (Polyline { points: first }, Polyline { points: second })
    }

    pub fn to_polyline(&self) -> Polyline {
        Polyline { points: self.0.to_vec() }
    }
}

/// First segment at the least distance from `p`, with the foot point.
pub(crate) fn closest_on(segments: impl Iterator<Item = Segment>, p: Point) -> Option<(usize, Point)> {
    let mut best = None;
    let mut best_sq = f64::INFINITY;
    for (i, segment) in segments.enumerate() {
        let distance_sq = segment.distance_sq(p);
        if distance_sq < best_sq {
            best_sq = distance_sq;
            best = Some((i, segment));
        }
    }
    best.map(|(i, segment)| (i, segment.closest_point(p)))
}

impl Polyline {
    pub const fn new(points: Vec<Point>) -> Self {
        Self { points }
    }

    /// Appends a point unless it repeats the last one.
    pub fn push_distinct(&mut self, p: Point) {
        if self.points.last() != Some(&p) {
            self.points.push(p);
        }
    }

    /// Appends a path, joining a shared end point.
    pub fn append(&mut self, path: &Path) {
        let skip = usize::from(!path.is_empty() && self.points.last() == path.first());
        self.points.extend_from_slice(&path[skip..]);
    }

    /// Cuts `distance` units off the end. Clears the path when it is not longer than that.
    // Orca: Polyline.cpp::Polyline::clip_end
    pub fn clip_end(&mut self, distance: f64) {
        let mut remaining = distance;
        while remaining > 0.0 {
            let Some(last) = self.points.pop() else { return };
            let Some(&previous) = self.points.last() else { return };
            let length = last.distance(previous);
            if length > remaining {
                self.push_distinct(last.lerp(previous, remaining / length));
                return;
            }
            remaining -= length;
            if remaining <= 0.0 && self.points.len() == 1 {
                self.points.clear();
            }
        }
    }

    pub fn clip_start(&mut self, distance: f64) {
        self.points.reverse();
        self.clip_end(distance);
        self.points.reverse();
    }

    /// Lengthens the last segment by moving the end point outwards. Needs two distinct points at the end.
    pub fn extend_end(&mut self, distance: f64) {
        if let [.., a, b] = self.points.as_mut_slice() {
            *b += (*b - *a).with_length(distance);
        }
    }

    pub fn extend_start(&mut self, distance: f64) {
        if let [a, b, ..] = self.points.as_mut_slice() {
            *a += (*a - *b).with_length(distance);
        }
    }

    pub fn simplify(&mut self, tolerance: f64) {
        self.points = simplify_path(&self.points, tolerance);
    }

    pub fn translated(mut self, by: Vector) -> Self {
        self.translate(by);
        self
    }
}

impl Deref for Path {
    type Target = [Point];
    #[inline]
    fn deref(&self) -> &[Point] {
        &self.0
    }
}

impl DerefMut for Path {
    #[inline]
    fn deref_mut(&mut self) -> &mut [Point] {
        &mut self.0
    }
}

impl Deref for Polyline {
    type Target = Path;
    #[inline]
    fn deref(&self) -> &Path {
        Path::new(&self.points)
    }
}

impl DerefMut for Polyline {
    #[inline]
    fn deref_mut(&mut self) -> &mut Path {
        // SAFETY: `Path` is a transparent wrapper around `[Point]`.
        unsafe { &mut *(std::ptr::from_mut(self.points.as_mut_slice()) as *mut Path) }
    }
}

impl<'a> From<&'a [Point]> for &'a Path {
    fn from(points: &'a [Point]) -> Self {
        Path::new(points)
    }
}

impl From<Vec<Point>> for Polyline {
    fn from(points: Vec<Point>) -> Self {
        Self { points }
    }
}

impl From<Segment> for Polyline {
    fn from(s: Segment) -> Self {
        Self { points: vec![s.a, s.b] }
    }
}

impl FromIterator<Point> for Polyline {
    fn from_iter<I: IntoIterator<Item = Point>>(points: I) -> Self {
        Self { points: points.into_iter().collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(coords: &[(i32, i32)]) -> Polyline {
        coords.iter().map(|&c| Point::from(c)).collect()
    }

    // Orca: test_geometry.cpp / fff_print polyline clipping cases.
    #[test]
    fn clips_and_extends() {
        let mut p = line(&[(0, 0), (100, 0), (100, 50)]);
        p.clip_end(80.0);
        assert_eq!(p, line(&[(0, 0), (70, 0)]));
        p.clip_start(20.0);
        assert_eq!(p, line(&[(20, 0), (70, 0)]));
        p.extend_end(30.0);
        p.extend_start(20.0);
        assert_eq!(p, line(&[(0, 0), (100, 0)]));
        for distance in [100.0, 100.5] {
            let mut gone = p.clone();
            gone.clip_end(distance);
            assert!(gone.is_empty(), "{gone:?}");
        }
        p.clip_end(0.0);
        assert_eq!(p.length(), 100.0);
    }

    #[test]
    fn resamples_across_corners() {
        let p = line(&[(0, 0), (100, 0), (100, 100)]);
        assert_eq!(p.resampled(60.0), line(&[(0, 0), (60, 0), (100, 20), (100, 80)]));
        assert_eq!(p.resampled(100.0), line(&[(0, 0), (100, 0), (100, 100)]));
    }

    #[test]
    fn splits() {
        let p = line(&[(0, 0), (100, 0), (100, 100)]);
        assert_eq!(
            p.split_at_length(150.0),
            (line(&[(0, 0), (100, 0), (100, 50)]), line(&[(100, 50), (100, 100)]))
        );
        assert_eq!(p.split_at_length(100.0), (line(&[(0, 0), (100, 0)]), line(&[(100, 0), (100, 100)])));
        assert_eq!(p.split_at_length(0.0), (line(&[(0, 0)]), p.clone()));
        assert_eq!(p.split_at_length(999.0), (p.clone(), line(&[(100, 100)])));
        assert_eq!(p.split_near(Point::new(40, 9)).0, line(&[(0, 0), (40, 0)]));
    }

    #[test]
    fn appends_without_repeating_the_joint() {
        let mut p = line(&[(0, 0), (1, 0)]);
        p.append(&line(&[(1, 0), (2, 0)]));
        p.append(&line(&[(5, 0)]));
        p.append(&Polyline::default());
        assert_eq!(p, line(&[(0, 0), (1, 0), (2, 0), (5, 0)]));
    }
}
