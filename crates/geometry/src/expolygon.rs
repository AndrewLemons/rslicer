use crate::{Location, Moments, Point, Polygon, Rect, Ring, Vector, path::closest_on, points::PointsExt};

/// An area with holes: one counter-clockwise contour and any number of clockwise holes.
///
/// All rings live in one buffer, so an area without holes is a single allocation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ExPolygon {
    points: Vec<Point>,
    /// Index of the first point of each hole.
    hole_starts: Vec<u32>,
}

/// A borrowed [`ExPolygon`], also handed out by [`MultiPolygon`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExPolygonRef<'a> {
    points: &'a [Point],
    hole_starts: &'a [u32],
}

/// Many areas in three flat buffers. This is the form to store per layer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct MultiPolygon {
    points: Vec<Point>,
    /// Hole starts relative to the first point of their area.
    hole_starts: Vec<u32>,
    /// Ends of each area in `points` and `hole_starts`.
    ends: Vec<(u32, u32)>,
}

fn index(i: usize) -> u32 {
    u32::try_from(i).expect("more than 4 billion points")
}

impl<'a> ExPolygonRef<'a> {
    #[inline]
    pub fn contour(self) -> &'a Ring {
        let end = self.hole_starts.first().map_or(self.points.len(), |&s| s as usize);
        Ring::new(&self.points[..end])
    }

    pub fn holes(self) -> impl ExactSizeIterator<Item = &'a Ring> + Clone {
        (0..self.hole_starts.len()).map(move |i| self.ring(i + 1))
    }

    /// The contour, then the holes.
    pub fn rings(self) -> impl ExactSizeIterator<Item = &'a Ring> + Clone {
        (0..self.ring_count()).map(move |i| self.ring(i))
    }

    #[inline]
    pub fn ring_count(self) -> usize {
        self.hole_starts.len() + 1
    }

    /// Ring 0 is the contour.
    pub fn ring(self, i: usize) -> &'a Ring {
        let start = if i == 0 { 0 } else { self.hole_starts[i - 1] as usize };
        let end = self.hole_starts.get(i).map_or(self.points.len(), |&s| s as usize);
        Ring::new(&self.points[start..end])
    }

    /// Points of all rings in ring order.
    #[inline]
    pub fn points(self) -> &'a [Point] {
        self.points
    }

    /// Start of each hole in [`ExPolygonRef::points`].
    #[inline]
    pub fn hole_starts(self) -> &'a [u32] {
        self.hole_starts
    }

    #[inline]
    pub fn is_empty(self) -> bool {
        self.points.is_empty()
    }

    /// Area of the contour less the holes, in square units.
    pub fn area(self) -> f64 {
        self.rings().map(Ring::twice_area).sum::<i128>() as f64 * 0.5
    }

    pub fn moments(self) -> Moments {
        Moments::of_rings(self.rings())
    }

    pub fn bounds(self) -> Rect {
        self.contour().bounds()
    }

    /// Exact position of `p`. The outline of a hole is boundary.
    pub fn locate(self, p: Point) -> Location {
        match self.contour().locate(p) {
            Location::Inside => {}
            other => return other,
        }
        for hole in self.holes() {
            match hole.locate(p) {
                Location::Inside => return Location::Outside,
                Location::Boundary => return Location::Boundary,
                Location::Outside => {}
            }
        }
        Location::Inside
    }

    /// Whether `p` is inside or on the boundary.
    pub fn contains(self, p: Point) -> bool {
        self.locate(p) != Location::Outside
    }

    /// The nearest point on any outline.
    pub fn closest_point(self, p: Point) -> Option<Point> {
        closest_on(self.rings().flat_map(Ring::segments), p).map(|(_, at)| at)
    }

    pub fn to_owned(self) -> ExPolygon {
        ExPolygon { points: self.points.to_vec(), hole_starts: self.hole_starts.to_vec() }
    }
}

impl ExPolygon {
    pub fn new(contour: Polygon) -> Self {
        Self { points: contour.points, hole_starts: Vec::new() }
    }

    /// The first ring is the contour. Orientation is taken as given.
    pub fn from_rings<'a>(rings: impl IntoIterator<Item = &'a Ring>) -> Self {
        let mut rings = rings.into_iter();
        let mut out = rings.next().map(|contour| Self::new(contour.to_polygon())).unwrap_or_default();
        rings.for_each(|hole| out.push_hole(hole));
        out
    }

    pub fn push_hole(&mut self, hole: &Ring) {
        self.hole_starts.push(index(self.points.len()));
        self.points.extend_from_slice(hole);
    }

    #[inline]
    pub fn as_ref(&self) -> ExPolygonRef<'_> {
        ExPolygonRef { points: &self.points, hole_starts: &self.hole_starts }
    }

    #[inline]
    pub fn contour(&self) -> &Ring {
        self.as_ref().contour()
    }

    pub fn holes(&self) -> impl ExactSizeIterator<Item = &Ring> + Clone {
        self.as_ref().holes()
    }

    pub fn rings(&self) -> impl ExactSizeIterator<Item = &Ring> + Clone {
        self.as_ref().rings()
    }

    /// All points, for transforms through [`PointsExt`]. After mirroring call [`ExPolygon::fix_orientation`].
    pub fn points_mut(&mut self) -> &mut [Point] {
        &mut self.points
    }

    /// Turns the contour counter-clockwise and the holes clockwise.
    pub fn fix_orientation(&mut self) {
        let mut start = 0;
        for i in 0..=self.hole_starts.len() {
            let end = self.hole_starts.get(i).map_or(self.points.len(), |&s| s as usize);
            let ring = Ring::new_mut(&mut self.points[start..end]);
            if ring.is_ccw() != (i == 0) {
                ring.reverse();
            }
            start = end;
        }
    }

    pub fn area(&self) -> f64 {
        self.as_ref().area()
    }

    pub fn bounds(&self) -> Rect {
        self.as_ref().bounds()
    }

    pub fn contains(&self, p: Point) -> bool {
        self.as_ref().contains(p)
    }

    /// Drops holes smaller than `min_area` square units.
    pub fn without_small_holes(&self, min_area: f64) -> Self {
        Self::from_rings(
            self.rings().enumerate().filter(|(i, r)| *i == 0 || r.area().abs() >= min_area).map(|(_, r)| r),
        )
    }
}

impl MultiPolygon {
    pub const fn new() -> Self {
        Self { points: Vec::new(), hole_starts: Vec::new(), ends: Vec::new() }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    pub fn clear(&mut self) {
        self.points.clear();
        self.hole_starts.clear();
        self.ends.clear();
    }

    /// Releases spare capacity, for results that are kept.
    pub fn shrink_to_fit(&mut self) {
        self.points.shrink_to_fit();
        self.hole_starts.shrink_to_fit();
        self.ends.shrink_to_fit();
    }

    pub fn get(&self, i: usize) -> Option<ExPolygonRef<'_>> {
        let &(point_end, hole_end) = self.ends.get(i)?;
        let (point_start, hole_start) = if i == 0 { (0, 0) } else { self.ends[i - 1] };
        Some(ExPolygonRef {
            points: &self.points[point_start as usize..point_end as usize],
            hole_starts: &self.hole_starts[hole_start as usize..hole_end as usize],
        })
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = ExPolygonRef<'_>> + DoubleEndedIterator + Clone {
        (0..self.len()).map(|i| self.get(i).expect("index in range"))
    }

    /// Every ring of every area.
    pub fn rings(&self) -> impl Iterator<Item = &Ring> + Clone {
        self.iter().flat_map(ExPolygonRef::rings)
    }

    pub fn push(&mut self, area: ExPolygonRef<'_>) {
        self.points.extend_from_slice(area.points);
        self.hole_starts.extend_from_slice(area.hole_starts);
        self.close_area();
    }

    /// Appends an area from its contour followed by its holes.
    pub fn push_rings<'a>(&mut self, rings: impl IntoIterator<Item = &'a Ring>) {
        let start = self.points.len();
        let before = self.hole_starts.len();
        for (i, ring) in rings.into_iter().enumerate() {
            if i > 0 {
                self.hole_starts.push(index(self.points.len() - start));
            }
            self.points.extend_from_slice(ring);
        }
        if self.points.len() > start || self.hole_starts.len() > before {
            self.close_area();
        }
    }

    /// Takes over the result of a clipper operation, keeping the buffers.
    pub(crate) fn replace_with(&mut self, regions: &rslicer_clipper::Regions) {
        self.clear();
        let rings = regions.rings();
        self.points.extend_from_slice(rings.points());
        let mut first_ring = 0;
        let mut start = 0;
        for &end_ring in regions.ends() {
            let ends = &rings.ends()[first_ring..end_ring as usize];
            let (&end, holes) = ends.split_last().expect("a region has a contour");
            self.hole_starts.extend(holes.iter().map(|&hole| hole - start));
            self.ends.push((end, index(self.hole_starts.len())));
            (first_ring, start) = (end_ring as usize, end);
        }
    }

    fn close_area(&mut self) {
        self.ends.push((index(self.points.len()), index(self.hole_starts.len())));
    }

    /// All points, for transforms through [`PointsExt`].
    pub fn points_mut(&mut self) -> &mut [Point] {
        &mut self.points
    }

    pub fn points(&self) -> &[Point] {
        &self.points
    }

    /// Finds the area, ring and position in the ring of an index into [`MultiPolygon::points`].
    // Orca: ExPolygonsIndex.cpp::ExPolygonsIndices::cvt
    pub fn locate_index(&self, point: usize) -> Option<(usize, usize, usize)> {
        let area = self.ends.partition_point(|&(end, _)| end as usize <= point);
        let found = self.get(area)?;
        let in_area = point - if area == 0 { 0 } else { self.ends[area - 1].0 as usize };
        let ring = found.hole_starts.partition_point(|&start| start as usize <= in_area);
        let start = if ring == 0 { 0 } else { found.hole_starts[ring - 1] as usize };
        Some((area, ring, in_area - start))
    }

    /// Total area in square units.
    pub fn area(&self) -> f64 {
        self.iter().map(ExPolygonRef::area).sum()
    }

    pub fn moments(&self) -> Moments {
        Moments::of_rings(self.rings())
    }

    pub fn bounds(&self) -> Rect {
        self.points.bounds()
    }

    pub fn contains(&self, p: Point) -> bool {
        self.iter().any(|area| area.contains(p))
    }

    pub fn translate(&mut self, by: Vector) {
        self.points.translate(by);
    }

    /// Drops areas and holes smaller than `min_area` square units.
    // Orca: ExPolygon.cpp::remove_small_and_small_holes
    pub fn without_small(&self, min_area: f64) -> Self {
        let mut out = Self::new();
        for area in self.iter().filter(|a| a.area() >= min_area) {
            out.push_rings(
                area.rings()
                    .enumerate()
                    .filter(|(i, r)| *i == 0 || r.area().abs() >= min_area)
                    .map(|(_, r)| r),
            );
        }
        out
    }
}

impl From<Polygon> for ExPolygon {
    fn from(contour: Polygon) -> Self {
        Self::new(contour)
    }
}

impl<'a> From<&'a ExPolygon> for ExPolygonRef<'a> {
    fn from(p: &'a ExPolygon) -> Self {
        p.as_ref()
    }
}

impl From<ExPolygon> for MultiPolygon {
    fn from(p: ExPolygon) -> Self {
        let ends = vec![(index(p.points.len()), index(p.hole_starts.len()))];
        Self { points: p.points, hole_starts: p.hole_starts, ends }
    }
}

impl<'a, T: Into<ExPolygonRef<'a>>> FromIterator<T> for MultiPolygon {
    fn from_iter<I: IntoIterator<Item = T>>(areas: I) -> Self {
        let mut out = Self::new();
        out.extend(areas);
        out
    }
}

impl<'a, T: Into<ExPolygonRef<'a>>> Extend<T> for MultiPolygon {
    fn extend<I: IntoIterator<Item = T>>(&mut self, areas: I) {
        areas.into_iter().for_each(|area| self.push(area.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rotation;

    fn square(from: i32, to: i32) -> Polygon {
        Polygon::from(Rect::new(Point::new(from, from), Point::new(to, to)))
    }

    fn frame() -> ExPolygon {
        let mut hole = square(40, 60);
        hole.reverse();
        let mut frame = ExPolygon::new(square(0, 100));
        frame.push_hole(&hole);
        frame
    }

    // Orca: test_polygon.cpp / fff ExPolygon Perl conversions.
    #[test]
    fn areas_and_containment() {
        let f = frame();
        assert_eq!(f.area(), 9600.0);
        assert_eq!((f.contour().len(), f.holes().len()), (4, 1));
        assert!(f.contains(Point::new(20, 20)));
        assert!(f.contains(Point::new(40, 50)), "the outline of a hole belongs to the area");
        assert_eq!(f.as_ref().locate(Point::new(40, 50)), Location::Boundary);
        assert!(!f.contains(Point::new(50, 50)));
        assert_eq!(f.as_ref().closest_point(Point::new(50, 42)), Some(Point::new(50, 40)));
        assert_eq!(f.without_small_holes(500.0).area(), 10_000.0);
    }

    #[test]
    fn transforms_keep_orientation_rules() {
        let mut f = frame();
        f.points_mut().rotate(Rotation::new(1.0));
        assert!(f.contour().is_ccw() && f.holes().all(|h| !h.is_ccw()));
        f.points_mut().mirror_x(7);
        assert!(!f.contour().is_ccw());
        f.fix_orientation();
        assert!(f.contour().is_ccw() && f.holes().all(|h| !h.is_ccw()));
    }

    #[test]
    fn flat_storage_round_trips() {
        let areas = [ExPolygon::new(square(-50, -40)), frame(), frame()];
        let mut multi: MultiPolygon = areas.iter().collect();
        assert_eq!(multi.len(), 3);
        for (flat, owned) in multi.iter().zip(&areas) {
            assert_eq!(flat, owned.as_ref());
        }
        assert_eq!(multi.rings().count(), 5);
        assert_eq!(multi.locate_index(3), Some((0, 0, 3)));
        assert_eq!(multi.locate_index(4), Some((1, 0, 0)));
        assert_eq!(multi.locate_index(9), Some((1, 1, 1)));
        assert_eq!(multi.locate_index(12), Some((2, 0, 0)));
        assert_eq!(multi.locate_index(20), None);
        let large = multi.without_small(200.0);
        assert_eq!((large.len(), large.area()), (2, 19_200.0));
        multi.push_rings(std::iter::empty());
        assert_eq!(multi.len(), 3);
        multi.translate(Vector::new(5, 5));
        assert!(multi.contains(Point::new(-44, -44)));
    }
}
