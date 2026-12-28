use std::ops::ControlFlow;

use crate::bvh::just_above_square;
use crate::{
    MultiPolygon, Path, Point, Rect, Ring, Segment, Vector,
    bvh::Bvh,
    ring::{RayCrossing, crossing},
    segments_intersect,
};

/// A static index over the segments of rings or paths, for distance, containment and crossing queries.
///
/// Segments are numbered in input order; [`SegmentTree::locate`] turns a number into (path, segment of path).
// Orca: serves the queries of EdgeGrid.cpp and AABBTreeLines.hpp.
#[derive(Clone, Debug)]
pub struct SegmentTree {
    bvh: Bvh<Rect>,
    /// In slot order, next to each other in memory when visited together.
    segments: Vec<Segment>,
    /// Number of the first segment of each path.
    path_starts: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NearestSegment {
    pub segment: usize,
    /// The nearest point, rounded to the grid.
    pub point: Point,
    /// Distance before rounding.
    pub distance: f64,
}

/// A place where a query segment meets an indexed one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crossing {
    pub segment: usize,
    pub point: Point,
}

impl SegmentTree {
    pub fn from_rings<'a>(rings: impl IntoIterator<Item = &'a Ring>) -> Self {
        Self::from_groups(rings.into_iter().map(Ring::segments))
    }

    pub fn from_paths<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Self {
        Self::from_groups(paths.into_iter().map(Path::segments))
    }

    /// Every segment is its own path.
    pub fn from_segments(segments: impl IntoIterator<Item = Segment>) -> Self {
        Self::from_groups(segments.into_iter().map(std::iter::once))
    }

    fn from_groups(groups: impl Iterator<Item: Iterator<Item = Segment>>) -> Self {
        let mut segments = Vec::new();
        let mut path_starts = Vec::new();
        for group in groups {
            path_starts.push(u32::try_from(segments.len()).expect("more than 4 billion segments"));
            segments.extend(group);
        }
        let bounds: Vec<Rect> = segments.iter().map(|s| s.bounds()).collect();
        let bvh = Bvh::build(&bounds);
        let segments = bvh.order().iter().map(|&i| segments[i as usize]).collect();
        Self { bvh, segments, path_starts }
    }

    pub fn len(&self) -> usize {
        self.segments.len()
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    pub fn bounds(&self) -> Rect {
        self.bvh.volume()
    }

    /// The path of a segment and its index in that path.
    pub fn locate(&self, segment: usize) -> (usize, usize) {
        let path = self.path_starts.partition_point(|&start| start as usize <= segment) - 1;
        (path, segment - self.path_starts[path] as usize)
    }

    pub fn nearest(&self, p: Point) -> Option<NearestSegment> {
        self.nearest_where(p, f64::INFINITY, |_| true)
    }

    /// The nearest segment no farther than `max_distance`.
    pub fn nearest_within(&self, p: Point, max_distance: f64) -> Option<NearestSegment> {
        self.nearest_where(p, max_distance, |_| true)
    }

    /// The nearest segment that `accept` allows, no farther than `max_distance`.
    pub fn nearest_where(
        &self,
        p: Point,
        max_distance: f64,
        accept: impl FnMut(usize) -> bool,
    ) -> Option<NearestSegment> {
        let (slot, distance_sq) = self.nearest_slot(p, max_distance, accept)?;
        Some(NearestSegment {
            segment: self.bvh.item(slot) as usize,
            point: self.segments[slot].closest_point(p),
            distance: distance_sq.sqrt(),
        })
    }

    /// The slot of the nearest segment and its squared distance.
    fn nearest_slot(
        &self,
        p: Point,
        max_distance: f64,
        mut accept: impl FnMut(usize) -> bool,
    ) -> Option<(usize, f64)> {
        let mut best: Option<(usize, f64)> = None;
        self.bvh.descend(
            just_above_square(max_distance),
            |rect| rect.distance_sq(p) as f64,
            |slot, limit| {
                let distance_sq = self.segments[slot].distance_sq(p);
                if distance_sq < limit && accept(self.bvh.item(slot) as usize) {
                    best = Some((slot, distance_sq));
                    distance_sq
                } else {
                    limit
                }
            },
        );
        best
    }

    /// Whether `p` is inside or on closed rings, under the even-odd rule. Exact.
    pub fn contains(&self, p: Point) -> bool {
        let mut inside = false;
        let touched = self.bvh.visit(
            |r| r.min.y <= p.y && p.y <= r.max.y && p.x <= r.max.x,
            |slot| {
                match crossing(self.segments[slot], p) {
                    RayCrossing::Touches => return ControlFlow::Break(()),
                    RayCrossing::Crosses => inside = !inside,
                    RayCrossing::Misses => {}
                }
                ControlFlow::Continue(())
            },
        );
        inside || touched.is_break()
    }

    /// Distance to the outline of closed rings, negative inside. Infinite when the tree is empty.
    pub fn signed_distance(&self, p: Point) -> f64 {
        let distance = self.nearest(p).map_or(f64::INFINITY, |n| n.distance);
        if self.contains(p) { -distance } else { distance }
    }

    /// The same as [`Self::signed_distance`] for the rings of a [`MultiPolygon`], which do not cross and have the area on
    /// their left.
    ///
    /// The straight way to the nearest edge crosses no other one, so the side of that edge tells whether `p` is inside. This
    /// does without a look at everything to the right of `p`, unless the nearest place is a corner.
    pub fn signed_distance_to_area(&self, p: Point) -> f64 {
        let Some((slot, distance_sq)) = self.nearest_slot(p, f64::INFINITY, |_| true) else {
            return f64::INFINITY;
        };
        let edge = self.segments[slot];
        let (along, to) = (edge.vector(), p - edge.a);
        let is_beside = (1..along.length_sq()).contains(&to.dot(along));
        let is_inside = match along.cross(to) {
            side if side != 0 && is_beside => side > 0,
            _ => self.contains(p),
        };
        let distance = distance_sq.sqrt();
        if is_inside { -distance } else { distance }
    }

    /// Calls `visit` with each segment whose bounds touch `rect`, until it breaks.
    pub fn visit_in_rect(
        &self,
        rect: Rect,
        mut visit: impl FnMut(usize, Segment) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        self.bvh.visit(
            |r| r.intersects(rect),
            |slot| {
                let segment = self.segments[slot];
                if segment.bounds().intersects(rect) {
                    visit(self.bvh.item(slot) as usize, segment)
                } else {
                    ControlFlow::Continue(())
                }
            },
        )
    }

    /// Calls `visit` with each segment that `query` meets, in no useful order.
    fn visit_meeting(
        &self,
        query: Segment,
        mut visit: impl FnMut(usize, Segment) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let bounds = query.bounds();
        self.bvh.visit(
            |r| r.intersects(bounds) && !strictly_beside(*r, query),
            |slot| {
                let s = self.segments[slot];
                if segments_intersect(query.a, query.b, s.a, s.b) {
                    visit(self.bvh.item(slot) as usize, s)
                } else {
                    ControlFlow::Continue(())
                }
            },
        )
    }

    /// Whether `query` meets any segment, touching included.
    pub fn intersects(&self, query: Segment) -> bool {
        self.visit_meeting(query, |_, _| ControlFlow::Break(())).is_break()
    }

    /// Where `query` meets the segments, in order along `query`. Passing through a shared corner reports both segments.
    pub fn crossings(&self, query: Segment) -> Vec<Crossing> {
        let mut found = Vec::new();
        let _ = self.visit_meeting(query, |segment, s| {
            found.extend(query.intersection(s).map(|point| Crossing { segment, point }));
            ControlFlow::Continue(())
        });
        let direction = query.vector();
        found.sort_unstable_by_key(|c| ((c.point - query.a).dot(direction), c.segment));
        found
    }

    /// Pairs of indexed segments that meet, except where they only join at a common end point.
    // Orca: IntersectionPoints.cpp, EdgeGrid.cpp::Grid::intersecting_edges
    pub fn self_intersections(&self) -> Vec<(usize, usize, Point)> {
        let mut found = Vec::new();
        for (slot, &s) in self.segments.iter().enumerate() {
            let i = self.bvh.item(slot) as usize;
            let _ = self.visit_meeting(s, |j, other| {
                if i < j && !only_joined(s, other) {
                    found.extend(s.intersection(other).map(|p| (i, j, p)));
                }
                ControlFlow::Continue(())
            });
        }
        found.sort_unstable();
        found
    }
}

impl From<&MultiPolygon> for SegmentTree {
    fn from(areas: &MultiPolygon) -> Self {
        Self::from_rings(areas.rings())
    }
}

/// Whether the whole rectangle lies on one side of the line through `s`.
fn strictly_beside(rect: Rect, s: Segment) -> bool {
    let v = s.vector();
    let sides = rect.corners().map(|c| v.cross(c - s.a).signum());
    sides == [1; 4] || sides == [-1; 4]
}

/// Whether two meeting segments share an end point and nothing else.
fn only_joined(s: Segment, t: Segment) -> bool {
    let arms: Option<(Vector, Vector)> = if s.a == t.a {
        Some((s.b - s.a, t.b - t.a))
    } else if s.a == t.b {
        Some((s.b - s.a, t.a - t.b))
    } else if s.b == t.a {
        Some((s.a - s.b, t.b - t.a))
    } else if s.b == t.b {
        Some((s.a - s.b, t.a - t.b))
    } else {
        None
    };
    // They also overlap when both arms leave the joint in the same direction.
    arms.is_some_and(|(v, w)| v.cross(w) != 0 || v.dot(w) <= 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AreaOps, Polygon, Polyline};

    /// Small deterministic generator for test data.
    pub(crate) struct Rng(pub u64);

    impl Rng {
        pub fn below(&mut self, n: i32) -> i32 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) % n as u64) as i32
        }

        pub fn point(&mut self, n: i32) -> Point {
            Point::new(self.below(n), self.below(n))
        }
    }

    fn random_segments(n: usize) -> (Vec<Segment>, SegmentTree, Rng) {
        let mut rng = Rng(7);
        let segments: Vec<Segment> = (0..n)
            .map(|_| {
                let a = rng.point(1000);
                Segment::new(a, a + (rng.point(80) - Point::new(40, 40)))
            })
            .collect();
        let tree = SegmentTree::from_segments(segments.iter().copied());
        (segments, tree, rng)
    }

    #[test]
    fn queries_match_brute_force() {
        for n in [1, 4, 5, 33, 500] {
            let (segments, tree, mut rng) = random_segments(n);
            for _ in 0..200 {
                let p = rng.point(1000);
                let expected = segments.iter().map(|s| s.distance_sq(p)).fold(f64::INFINITY, f64::min).sqrt();
                let found = tree.nearest(p).unwrap();
                assert_eq!(found.distance, expected);
                assert_eq!(segments[found.segment].distance_sq(p).sqrt(), expected);
                assert_eq!(tree.nearest_within(p, expected), Some(found));
                assert_eq!(tree.nearest_within(p, expected * 0.99).is_some(), expected == 0.0);
                let other = tree.nearest_where(p, f64::INFINITY, |i| i != found.segment);
                assert_eq!(other.is_some(), n > 1);

                let query = Segment::new(p, rng.point(1000));
                let mut expected: Vec<usize> =
                    (0..n).filter(|&i| query.intersection(segments[i]).is_some()).collect();
                let crossings = tree.crossings(query);
                assert!(crossings.is_sorted_by_key(|c| (c.point - query.a).dot(query.vector())));
                let mut got: Vec<usize> = crossings.iter().map(|c| c.segment).collect();
                got.sort_unstable();
                expected.sort_unstable();
                assert_eq!(got, expected);
                assert_eq!(tree.intersects(query), !expected.is_empty());
            }
        }
    }

    // Orca: test_edge_grid.cpp and test_aabbindirect.cpp signed distance of a square.
    #[test]
    fn containment_and_sign() {
        let outer = Polygon::circle(100_000.0, 10.0);
        let hole = Polygon::from(Rect::new(Point::new(-1000, -1000), Point::new(1000, 1000)));
        let tree = SegmentTree::from_rings([&*outer, &*hole]);
        assert!(tree.signed_distance(Point::ZERO) == 1000.0);
        assert!(tree.signed_distance(Point::new(3000, 0)) == -2000.0);
        assert!(tree.signed_distance(Point::new(200_000, 0)) > 99_999.0);
        let mut rng = Rng(3);
        for _ in 0..2000 {
            let p = rng.point(220_000) - Vector::new(110_000, 110_000);
            assert_eq!(tree.contains(p), outer.contains(p) && hole.locate(p) != crate::Location::Inside);
        }
        assert_eq!(tree.locate(outer.len() + 2), (1, 2));
        assert_eq!(tree.locate(0), (0, 0));
    }

    #[test]
    fn the_nearest_edge_tells_the_side() {
        let mut rng = Rng(11);
        for _ in 0..40 {
            // Triangles that overlap make islands and holes with sharp corners, which may touch.
            let mut triangle = || Polygon::new((0..3).map(|_| rng.point(120)).collect());
            let (some, others): (Vec<_>, Vec<_>) = (0..16).map(|_| (triangle(), triangle())).unzip();
            let area = some.union(&others.intersection(&some)).difference(&others[..8]);
            let tree = SegmentTree::from(&area);
            for x in -5..125 {
                for y in -5..125 {
                    let p = Point::new(x, y);
                    assert_eq!(tree.signed_distance_to_area(p), tree.signed_distance(p), "{p:?} in {area:?}");
                }
            }
        }
        let empty = SegmentTree::from(&MultiPolygon::new());
        assert_eq!(empty.signed_distance_to_area(Point::ZERO), f64::INFINITY);
    }

    #[test]
    fn finds_self_intersections() {
        let bow =
            Polygon::from(vec![Point::new(0, 0), Point::new(10, 10), Point::new(10, 0), Point::new(0, 10)]);
        assert_eq!(SegmentTree::from_rings([&*bow]).self_intersections(), [(0, 2, Point::new(5, 5))]);
        let square = Polygon::from(Rect::new(Point::ZERO, Point::new(10, 10)));
        assert!(SegmentTree::from_rings([&*square]).self_intersections().is_empty());
        let folded = Polyline::from(vec![Point::new(0, 0), Point::new(10, 0), Point::new(5, 0)]);
        assert_eq!(SegmentTree::from_paths([&*folded]).self_intersections().len(), 1);
    }

    #[test]
    fn empty_tree() {
        let tree = SegmentTree::from_segments([]);
        assert_eq!(tree.nearest(Point::ZERO), None);
        assert!(!tree.contains(Point::ZERO) && tree.bounds().is_empty());
        assert_eq!(tree.signed_distance(Point::ZERO), f64::INFINITY);
    }
}
