use std::cell::Cell;

use rslicer_clipper::{
    BooleanOp, Cap, Clipper, FillRule, Join, KEEP_POINTS, Keep, PathClipper, Pieces, Regions, Rings,
};

use crate::{ExPolygon, ExPolygonRef, MultiPolygon, Path, Point, Polygon, Polyline, Ring};

/// Mitered corners up to three times the offset distance, the usual choice for areas.
// Orca: ClipperUtils.hpp DefaultJoinType, DefaultMiterLimit
pub const MITER: Join = Join::Miter { limit: 3.0 };
/// Arcs within 2.5 µm, below anything a printer resolves. Pass a coarser tolerance where detail does not matter.
///
/// Orca's default is far finer and makes hundreds of points per corner.
pub const ROUND: Join = Join::Round { tolerance: 250.0 };
/// Two outlines that should coincide can be this many units apart after rounding.
const ROUNDING_GAP: f64 = 2.0;

/// Something that covers an area, given by its outlines: counter-clockwise contours and clockwise holes.
///
/// Implemented for single rings and areas, [`MultiPolygon`], and slices and vectors of these. A pair covers what either
/// part covers. Everything in [`AreaOps`] works on all of them.
pub trait Area {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone;
}

impl Area for Ring {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone {
        std::iter::once(self)
    }
}

impl Area for Polygon {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone {
        std::iter::once(&**self)
    }
}

impl Area for ExPolygonRef<'_> {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone {
        self.rings()
    }
}

impl Area for ExPolygon {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone {
        self.rings()
    }
}

impl Area for MultiPolygon {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone {
        self.rings()
    }
}

impl<A: Area> Area for [A] {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone {
        self.iter().flat_map(A::outlines)
    }
}

impl<A: Area, const N: usize> Area for [A; N] {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone {
        self.iter().flat_map(A::outlines)
    }
}

impl<A: Area> Area for Vec<A> {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone {
        self.iter().flat_map(A::outlines)
    }
}

impl<A: Area + ?Sized> Area for &A {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone {
        (**self).outlines()
    }
}

impl<A: Area, B: Area> Area for (A, B) {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone {
        self.0.outlines().chain(self.1.outlines())
    }
}

/// Operations on areas. Distances are in units.
///
/// Results are clean: rings do not cross, contours are counter-clockwise and islands inside holes are areas of their own.
/// Overlapping inputs count as merged in every operation but the offsets, where merging them first gives a tidier result.
///
/// Each thread keeps its working memory between calls. Loops that also want to reuse the *result* use a [`Workspace`].
// Orca: ClipperUtils.cpp
pub trait AreaOps: Area {
    /// Resolves overlaps within the area itself.
    fn merged(&self) -> MultiPolygon {
        collect(|w, out| w.merge(self, FillRule::NonZero, out))
    }

    fn union(&self, other: &(impl Area + ?Sized)) -> MultiPolygon {
        collect(|w, out| w.boolean(BooleanOp::Union, self, other, out))
    }

    fn difference(&self, other: &(impl Area + ?Sized)) -> MultiPolygon {
        collect(|w, out| w.boolean(BooleanOp::Difference, self, other, out))
    }

    fn intersection(&self, other: &(impl Area + ?Sized)) -> MultiPolygon {
        collect(|w, out| w.boolean(BooleanOp::Intersection, self, other, out))
    }

    fn xor(&self, other: &(impl Area + ?Sized)) -> MultiPolygon {
        collect(|w, out| w.boolean(BooleanOp::Xor, self, other, out))
    }

    /// Grows, or with a negative distance shrinks, with [`MITER`] corners.
    fn offset(&self, distance: f64) -> MultiPolygon {
        self.offset_with(distance, MITER)
    }

    fn offset_with(&self, distance: f64, join: Join) -> MultiPolygon {
        collect(|w, out| w.offset(self, distance, join, out))
    }

    /// Two offsets in a row. The step between them is cheaper than in two calls.
    // Orca: ClipperUtils.cpp::offset2_ex
    fn offset_twice(&self, first: f64, second: f64, join: Join) -> MultiPolygon {
        collect(|w, out| w.offset_twice(self, first, second, join, out))
    }

    /// Shrinks and grows back, which removes parts narrower than twice the distance.
    fn opened(&self, distance: f64) -> MultiPolygon {
        self.offset_twice(-distance, distance, MITER)
    }

    /// Grows and shrinks back, which closes gaps narrower than twice the distance.
    fn closed(&self, distance: f64) -> MultiPolygon {
        self.offset_twice(distance, -distance, MITER)
    }

    /// The merged area grown by 20 nm, enough to bridge the gaps that rounding leaves between outlines meant to coincide.
    ///
    /// Use it for the second operand of a difference or intersection whose first operand was cut along the same slanted
    /// edges earlier, to get no slivers; or to merge areas that were cut apart. Areas that share outlines point by point
    /// do not need it.
    // Orca: ClipperUtils.hpp ApplySafetyOffset, union_safety_offset_ex
    fn snug(&self) -> MultiPolygon {
        self.offset(ROUNDING_GAP)
    }

    /// Simplifies every outline by Douglas-Peucker and resolves the overlaps that can cause.
    // Orca: ExPolygon.cpp::ExPolygon::simplify
    fn simplify(&self, tolerance: f64) -> MultiPolygon {
        collect(|w, out| w.simplify(self, tolerance, out))
    }

    /// Whether the interiors meet. Areas that only touch do not overlap.
    // Orca: ExPolygon.cpp::overlaps
    fn overlaps(&self, other: &(impl Area + ?Sized)) -> bool {
        !self.intersection(other).is_empty()
    }

    /// Whether the path stays in the area. Running along the outline is allowed, with 20 nm of slack for rounding.
    ///
    /// To test many paths, prepare one with `area.snug().path_clipper()`.
    // Orca: ExPolygon.cpp::ExPolygon::contains(Polyline)
    fn contains_path(&self, path: &Path) -> bool {
        if let &[p] = &**path {
            return self.snug().contains(p);
        }
        let mut outside = Pieces::default();
        self.snug().path_clipper().clip_lines([&**path], Keep::Outside, &mut outside);
        outside.is_empty()
    }

    /// An index of the area for cutting paths. See [`crate::carry`] for taking widths and the like along.
    fn path_clipper(&self) -> PathClipper {
        PathClipper::new(FillRule::NonZero, self.outlines().map(points))
    }

    /// The parts of open paths inside or outside, in the order and direction of the paths.
    // Orca: ClipperUtils.cpp::intersection_pl, diff_pl
    fn clip_paths<'a>(&self, paths: impl IntoIterator<Item = &'a Path>, keep: Keep) -> Vec<Polyline> {
        let mut pieces = Pieces::default();
        self.path_clipper().clip_lines(paths.into_iter().map(|p| &**p), keep, &mut pieces);
        pieces.iter().map(|(_, points)| Polyline::from(points.to_vec())).collect()
    }

    /// The parts of closed outlines inside or outside. A ring that is not cut comes back with its first point repeated.
    fn clip_rings<'a>(&self, rings: impl IntoIterator<Item = &'a Ring>, keep: Keep) -> Vec<Polyline> {
        let mut pieces = Pieces::default();
        self.path_clipper().clip_loops(rings.into_iter().map(points), keep, &mut pieces);
        let to_polyline = |(piece, points): (&rslicer_clipper::Piece, &[Point])| {
            let closing = points.first().filter(|_| piece.closed);
            points.iter().chain(closing).copied().collect()
        };
        pieces.iter().map(to_polyline).collect()
    }
}

impl<A: Area + ?Sized> AreaOps for A {}

/// Covers everything within `radius` of the paths.
// Orca: ClipperUtils.cpp::offset(Polylines)
pub fn stroke<'a>(
    paths: impl IntoIterator<Item = &'a Path>,
    radius: f64,
    join: Join,
    cap: Cap,
) -> MultiPolygon {
    collect(|w, out| w.stroke(paths, radius, join, cap, out))
}

/// Merges loops under the even-odd rule and orders them for printing from the outside in: every loop comes before the loops
/// it contains, and neighbours follow each other. All come out counter-clockwise.
// Orca: ClipperUtils.cpp::union_pt_chained_outside_in
pub fn loops_outside_in(loops: &(impl Area + ?Sized)) -> Vec<Polygon> {
    const TOP: usize = usize::MAX;
    let merged = collect(|w, out| w.merge(loops, FillRule::EvenOdd, out));
    let rings: Vec<&Ring> = merged.rings().collect();
    let first_ring: Vec<usize> = merged
        .iter()
        .scan(0, |next, area| {
            let first = *next;
            *next += area.ring_count();
            Some(first)
        })
        .collect();
    let boxes = crate::RectIndex::new(rings.iter().map(|r| r.bounds()).collect());
    let bounds = boxes.boxes();
    let encloses = |hole: usize, inner: usize| {
        let on_boundary = |p: &&Point| rings[hole].locate(**p) == crate::Location::Boundary;
        bounds[hole].contains_rect(bounds[inner])
            && rings[inner].iter().find(|p| !on_boundary(p)).is_some_and(|&p| rings[hole].contains(p))
    };
    // A hole lies in the contour of its area, a contour in the smallest hole around it.
    let mut parents = vec![TOP; rings.len()];
    let is_contour = |ring: usize| first_ring.binary_search(&ring).is_ok();
    for (area, &first) in merged.iter().zip(&first_ring) {
        parents[first + 1..first + area.ring_count()].fill(first);
        let corner = bounds[first].min;
        let near = boxes.near(crate::Rect::new(corner, corner)).into_iter();
        let around = near.filter(|&h| !is_contour(h) && encloses(h, first));
        let smallest = around.min_by_key(|&h| rings[h].twice_area().abs());
        parents[first] = smallest.unwrap_or(TOP);
    }
    let mut children = vec![Vec::new(); rings.len()];
    let mut top = Vec::new();
    for (ring, &parent) in parents.iter().enumerate() {
        if parent == TOP { top.push(ring) } else { children[parent].push(ring) }
    }
    let ordered = |level: &[usize]| {
        let starts: Vec<Point> = level.iter().map(|&r| rings[r][0]).collect();
        crate::order_points(&starts, None).into_iter().rev().map(|i| level[i]).collect::<Vec<_>>()
    };
    let mut stack = ordered(&top);
    let mut out = Vec::with_capacity(rings.len());
    while let Some(ring) = stack.pop() {
        let mut polygon = rings[ring].to_polygon();
        polygon.make_ccw();
        out.push(polygon);
        stack.extend(ordered(&children[ring]));
    }
    out
}

/// Working memory for area operations, with results written to a buffer of the caller.
///
/// The methods of [`AreaOps`] use one per thread and return new buffers, which suits most code.
#[derive(Default)]
pub struct Workspace {
    clipper: Clipper,
    regions: Regions,
    rings: Rings,
    points: Vec<Point>,
}

impl Workspace {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces `out` with the area that `fill` selects from the outlines.
    pub fn merge(&mut self, area: &(impl Area + ?Sized), fill: FillRule, out: &mut MultiPolygon) {
        self.clipper.union(fill, area.outlines().map(points), &mut self.regions);
        out.replace_with(&self.regions);
    }

    pub fn boolean(
        &mut self,
        op: BooleanOp,
        a: &(impl Area + ?Sized),
        b: &(impl Area + ?Sized),
        out: &mut MultiPolygon,
    ) {
        let (a, b) = (a.outlines().map(points), b.outlines().map(points));
        self.clipper.boolean(op, FillRule::NonZero, a, b, &mut self.regions);
        out.replace_with(&self.regions);
    }

    pub fn offset(&mut self, area: &(impl Area + ?Sized), distance: f64, join: Join, out: &mut MultiPolygon) {
        let Self { clipper, regions, rings, .. } = self;
        offset(clipper, area, distance, join, rings, regions);
        out.replace_with(regions);
    }

    /// [`Workspace::offset`] into plain rings, for when it does not matter which hole belongs where.
    pub(crate) fn offset_rings(
        &mut self,
        area: &(impl Area + ?Sized),
        distance: f64,
        join: Join,
        out: &mut Rings,
    ) {
        offset(&mut self.clipper, area, distance, join, &mut self.rings, out);
    }

    pub fn offset_twice(
        &mut self,
        area: &(impl Area + ?Sized),
        first: f64,
        second: f64,
        join: Join,
        out: &mut MultiPolygon,
    ) {
        let mut between = Rings::default();
        let Self { clipper, regions, rings, .. } = self;
        offset(clipper, area, first, join, rings, &mut between);
        clipper.offset(between.iter(), second, checked(join, second), regions);
        out.replace_with(regions);
    }

    pub fn stroke<'a>(
        &mut self,
        paths: impl IntoIterator<Item = &'a Path>,
        radius: f64,
        join: Join,
        cap: Cap,
        out: &mut MultiPolygon,
    ) {
        let paths = paths.into_iter().map(|p| &**p);
        self.clipper.stroke(paths, radius, checked(join, radius), cap, &mut self.regions);
        out.replace_with(&self.regions);
    }

    /// Whether the last operation was so large that its buffers should not wait for the next one.
    fn is_outgrown(&self) -> bool {
        let sizes = [self.regions.rings().points().len(), self.rings.points().len(), self.points.len()];
        sizes.into_iter().any(|size| size > KEEP_POINTS)
    }

    pub fn simplify(&mut self, area: &(impl Area + ?Sized), tolerance: f64, out: &mut MultiPolygon) {
        self.rings.clear();
        for ring in area.outlines() {
            self.points.clear();
            ring.simplify_into(tolerance, &mut self.points);
            self.rings.push(self.points.iter().copied());
        }
        self.clipper.union(FillRule::NonZero, self.rings.iter(), &mut self.regions);
        out.replace_with(&self.regions);
    }
}

fn points(ring: &Ring) -> &[Point] {
    ring
}

/// The clipper trusts orientation: a lone clockwise ring would be a hole in nothing. Here it can only mean a contour drawn
/// backwards, so such input is turned around in `turned`.
fn offset(
    clipper: &mut Clipper,
    area: &(impl Area + ?Sized),
    distance: f64,
    join: Join,
    turned: &mut Rings,
    out: &mut impl rslicer_clipper::Output,
) {
    let join = checked(join, distance);
    if area.outlines().any(Ring::is_ccw) {
        clipper.offset(area.outlines().map(points), distance, join, out);
    } else {
        turned.clear();
        area.outlines().for_each(|ring| turned.push(ring.iter().rev().copied()));
        clipper.offset(turned.iter(), distance, join, out);
    }
}

/// Applies the rules every offset follows.
///
/// A miter limit below 2 would cut right angles, and an arc tolerance near the radius makes triangles of circles.
// Orca: ClipperUtils.cpp::c2_offset_setup
fn checked(join: Join, distance: f64) -> Join {
    match join {
        Join::Miter { limit } => Join::Miter { limit: limit.max(2.0) },
        Join::Square => Join::Square,
        Join::Round { tolerance } => Join::Round { tolerance: tolerance.min(distance.abs() * 0.25) },
    }
}

thread_local! {
    static WORKSPACE: Cell<Option<Box<Workspace>>> = const { Cell::new(None) };
}

/// The union of clean areas that may overlap each other many times over, or `None` if outlines cross more than `most`
/// times at any step.
///
/// Halves are merged first. What lies deep inside of others is gone early then, whereas all outlines at once cross each
/// other as often as there are pairs of areas.
pub fn merge_all(areas: &[&MultiPolygon], most: usize) -> Option<MultiPolygon> {
    fn merge(workspace: &mut Workspace, areas: &[&MultiPolygon], most: usize) -> Option<MultiPolygon> {
        match areas {
            [] => Some(MultiPolygon::new()),
            [area] => Some((*area).clone()),
            _ => {
                let (left, right) = areas.split_at(areas.len() / 2);
                let halves = [merge(workspace, left, most)?, merge(workspace, right, most)?];
                let mut out = MultiPolygon::new();
                let rings = halves.outlines().map(points);
                if workspace.clipper.crosses_more_than(most, rings) {
                    return None;
                }
                workspace.merge(&halves, FillRule::NonZero, &mut out);
                Some(out)
            }
        }
    }
    merge(&mut Workspace::new(), areas, most)
}

/// Runs an operation in the workspace of this thread.
///
/// The workspace is taken out for the duration, so an [`Area`] that itself computes something while being read is fine.
pub(crate) fn collect(run: impl FnOnce(&mut Workspace, &mut MultiPolygon)) -> MultiPolygon {
    let mut workspace = WORKSPACE.take().unwrap_or_default();
    let mut out = MultiPolygon::new();
    run(&mut workspace, &mut out);
    if !workspace.is_outgrown() && out.points().len() <= KEEP_POINTS {
        WORKSPACE.set(Some(workspace));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rect, units_to_mm};

    const MM: i32 = 100_000;

    #[test]
    fn many_overlapping_areas_are_merged_or_refused() {
        let squares: Vec<MultiPolygon> = (0..50).map(|i| square(i, i, 10).merged()).collect();
        let all: Vec<&MultiPolygon> = squares.iter().collect();
        assert_eq!(merge_all(&all, 1000).map(|a| a.area()), Some(squares.merged().area()));
        // A lattice, whose outline has a piece for each pair of bars.
        let bar = |i: i32, turned: bool| {
            let (min, size) = (Point::new(0, i * MM), Point::new(100 * MM, MM / 2));
            let [min, size] = [min, size].map(|p| if turned { Point::new(p.y, p.x) } else { p });
            Polygon::from(Rect::new(min, min + (size - Point::new(0, 0)))).merged()
        };
        let bars: Vec<MultiPolygon> =
            [false, true].iter().flat_map(|t| (0..100).map(|i| bar(i, *t))).collect();
        let all: Vec<&MultiPolygon> = bars.iter().collect();
        assert!(merge_all(&all, 1000).is_none());
        assert_eq!(merge_all(&all, 100_000).map(|a| a.len()), Some(1));
    }

    fn square(x: i32, y: i32, size: i32) -> Polygon {
        Rect::new(Point::new(x * MM, y * MM), Point::new((x + size) * MM, (y + size) * MM)).into()
    }

    fn frame() -> ExPolygon {
        let mut hole = square(4, 4, 2);
        hole.reverse();
        let mut frame = ExPolygon::new(square(0, 0, 10));
        frame.push_hole(&hole);
        frame
    }

    fn mm2(area: f64) -> f64 {
        area / f64::from(MM).powi(2)
    }

    #[test]
    fn booleans() {
        let (a, b) = (square(0, 0, 10), square(5, 0, 10));
        assert_eq!(mm2(a.union(&b).area()), 150.0);
        assert_eq!(mm2(a.difference(&b).area()), 50.0);
        assert_eq!(mm2(a.intersection(&b).area()), 50.0);
        assert_eq!(mm2(a.xor(&b).area()), 100.0);
        assert_eq!(mm2((&a, &b).merged().area()), 150.0);
        assert_eq!(mm2([a, b].merged().area()), 150.0);
        let holed = square(0, 0, 10).difference(&square(4, 4, 2));
        assert_eq!((holed.len(), holed.get(0).unwrap().holes().len()), (1, 1));
        assert_eq!(mm2(frame().union(&square(4, 4, 2)).area()), 100.0);
        assert!(MultiPolygon::new().union(&MultiPolygon::new()).is_empty());
    }

    // Orca: test_clipper_utils.cpp offset, offset2, closing and opening of a square with a hole.
    #[test]
    fn offsets() {
        let d = f64::from(MM);
        assert_eq!(mm2(frame().offset(d).area()), 144.0);
        assert_eq!(mm2(frame().offset(0.5 * d).area()), 121.0 - 1.0);
        assert_eq!(mm2(frame().offset(-d).area()), 64.0 - 16.0);
        assert_eq!(mm2(frame().closed(1.1 * d).area()), 100.0);
        assert_eq!(mm2(frame().opened(d).area()), 96.0);
        assert!(frame().opened(2.1 * d).is_empty());
        // Right angles stay sharp even when a lower limit is asked for.
        assert_eq!(mm2(square(0, 0, 10).offset_with(d, Join::Miter { limit: 1.0 }).area()), 144.0);
        let round = mm2(square(0, 0, 10).offset_with(d, ROUND).area());
        assert!((round - (140.0 + std::f64::consts::PI)).abs() < 0.02, "{round}");
    }

    #[test]
    fn backwards_contours_are_still_areas() {
        let mut ring = square(0, 0, 10);
        ring.reverse();
        assert_eq!(mm2(ring.offset(f64::from(MM)).area()), 144.0);
        assert_eq!(mm2(ring.offset(f64::from(-MM)).area()), 64.0);
        assert_eq!(mm2(ring.difference(&square(0, 0, 5)).area()), 75.0);
    }

    #[test]
    fn snug_leaves_no_slivers() {
        // Cut a square by a slanted line, then remove one part from the whole.
        let whole = square(0, 0, 10);
        let blade =
            Polygon::from(vec![Point::new(0, 0), Point::new(1_000_000, 333_333), Point::new(0, 777_777)]);
        let part = whole.intersection(&blade).get(0).unwrap().to_owned();
        let mut refined = part.contour().to_polygon();
        refined.densify(10_000.0);
        let rest = part.difference(&refined.snug());
        assert!(rest.is_empty(), "{rest:?}");
        let halves = [square(0, 0, 5), {
            let mut p = square(5, 0, 5);
            p.iter_mut().for_each(|p| p.x += 2);
            p
        }];
        assert_eq!((halves.merged().len(), halves.snug().len()), (2, 1));
    }

    #[test]
    fn overlap_needs_common_interior() {
        assert!(square(0, 0, 10).overlaps(&square(9, 9, 10)));
        assert!(square(0, 0, 10).overlaps(&square(4, 4, 1)));
        assert!(!square(0, 0, 10).overlaps(&square(10, 0, 10)));
        assert!(!frame().overlaps(&square(4, 4, 2)));
    }

    #[test]
    fn paths() {
        let across: Polyline =
            [(-5, 5), (15, 5)].map(|(x, y)| Point::new(x * MM, y * MM)).into_iter().collect();
        let inside = frame().clip_paths([&*across], Keep::Inside);
        let lengths: Vec<f64> = inside.iter().map(|p| units_to_mm(p[0].x) - p.length() / 1e5).collect();
        assert_eq!(lengths, [-4.0, 2.0]);
        assert_eq!(frame().clip_paths([&*across], Keep::Outside).len(), 3);
        assert!(!frame().contains_path(&across));
        assert!(square(-5, -5, 20).contains_path(&across));
        assert!(frame().contains_path(&frame().contour().open_at(0)));
        assert!(!frame().contains_path(Path::new(&[Point::new(5 * MM, 5 * MM)])));
        let whole = frame().clip_rings([&*square(1, 1, 8)], Keep::Inside);
        assert_eq!((whole.len(), whole[0].is_closed()), (1, true));
        let cap = Cap::Round { tolerance: 100.0 };
        let covered = mm2(stroke([&*across], f64::from(MM), ROUND, cap).area());
        assert!((covered - (40.0 + std::f64::consts::PI)).abs() < 0.02);
    }

    #[test]
    fn simplified_outlines_are_valid() {
        // The notch keeps its tip while the dent under it goes, so the outlines would cross.
        let points = [(0, 0), (100, 0), (100, 50), (52, 3), (50, -3), (48, 3), (0, 50)];
        let area: Polygon = points.iter().map(|&(x, y)| Point::new(x * 1000, y * 1000)).collect();
        for tolerance in [0.0, 1000.0, 4000.0, 10_000.0] {
            let simple = area.simplify(tolerance);
            assert!(crate::SegmentTree::from(&simple).self_intersections().is_empty());
        }
    }

    #[test]
    fn loops_from_the_outside_in() {
        let nested = [square(4, 4, 2), square(0, 0, 10), square(2, 2, 6), square(20, 0, 5), square(21, 1, 1)];
        let sizes: Vec<f64> = loops_outside_in(&nested).iter().map(|p| mm2(p.area())).collect();
        let place = |size: f64| sizes.iter().position(|&s| s == size).unwrap();
        assert_eq!(sizes.len(), 5);
        assert!(place(100.0) < place(36.0) && place(36.0) < place(4.0) && place(25.0) < place(1.0));
    }
}
