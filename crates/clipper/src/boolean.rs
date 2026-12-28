use i_overlay::core::fill_rule::FillRule as OverlayFill;
use i_overlay::core::overlay::{Overlay, ShapeType};
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::core::solver::Strategy;
use i_overlay::i_float::int::point::IntPoint;
use i_overlay::i_shape::flat::buffer::FlatContoursBuffer;
use rslicer_primitives::{MAX_COORD, Point, Rect};

use crate::offset::Scratch;
use crate::outline::{OutlineUnion, nest, push_tidy};
use crate::rings::{Regions, Rings};

/// Which winding numbers count as inside. Winding is positive inside counter-clockwise rings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FillRule {
    EvenOdd,
    #[default]
    NonZero,
    Positive,
    Negative,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BooleanOp {
    Union,
    Intersection,
    /// Subject minus clip.
    Difference,
    Xor,
}

/// Boolean operations and offsets, with scratch memory that is reused between calls.
///
/// Keep one per thread. Memory grown by an unusually large input is released after the call.
///
/// The arrangement of the input edges is computed by the `i_overlay` crate, with exact predicates. Offsets need it only
/// where outlines touch or run along each other, see `outline.rs`.
pub struct Clipper {
    pub(crate) overlay: Overlay<i32>,
    flat: FlatContoursBuffer<i32>,
    pub(crate) scratch: Scratch,
    pub(crate) outlines: OutlineUnion,
    pub(crate) added: usize,
}

/// Input size above which the memory of an arrangement is not kept for the next call.
///
/// It needs some 300 bytes for each point, and a layer with many small islands has 100 000 points and more. Every thread
/// meets such a layer sooner or later, so what is kept counts as often as there are cores. Up to this size that is 2 or
/// 3 MB each. Larger inputs take so long that getting the memory anew does not show.
pub const KEEP_POINTS: usize = 1 << 13;

/// The same for the memory of [`OutlineUnion`]. An outline that is grown a lot has far more crossings than points.
const KEEP_BYTES: usize = 1 << 21;

/// Input size from which crossings are looked for on a grid that is as fine as the edges are many.
///
/// `i_overlay` itself waits until 32 000 edges and uses a tree with 32 leaves until then, however many edges share one of them.
const GRID_POINTS: usize = 2000;

impl Default for Clipper {
    fn default() -> Self {
        Self::new()
    }
}

impl FillRule {
    #[inline]
    pub(crate) fn is_filled(self, winding: i32) -> bool {
        match self {
            Self::EvenOdd => winding & 1 != 0,
            Self::NonZero => winding != 0,
            Self::Positive => winding > 0,
            Self::Negative => winding < 0,
        }
    }

    fn to_overlay(self) -> OverlayFill {
        match self {
            Self::EvenOdd => OverlayFill::EvenOdd,
            Self::NonZero => OverlayFill::NonZero,
            Self::Positive => OverlayFill::Positive,
            Self::Negative => OverlayFill::Negative,
        }
    }
}

impl Clipper {
    pub fn new() -> Self {
        Self {
            overlay: arrangement(),
            flat: FlatContoursBuffer::default(),
            scratch: Scratch::default(),
            outlines: OutlineUnion::default(),
            added: 0,
        }
    }

    /// Combines two sets of rings and replaces the contents of `out` with the result.
    ///
    /// `fill` decides what each set covers on its own, before they are combined.
    ///
    /// Rings, and stretches of rings, that cannot affect the result because they lie outside the other set's bounds are
    /// skipped up front. Cutting a small part out of a big layer needs no clipping of the layer by the caller.
    pub fn boolean<'s, 'c, S, C, O>(
        &mut self,
        op: BooleanOp,
        fill: FillRule,
        subject: S,
        clip: C,
        out: &mut O,
    ) where
        S: IntoIterator<Item = &'s [Point], IntoIter: Clone>,
        C: IntoIterator<Item = &'c [Point], IntoIter: Clone>,
        O: Output,
    {
        let (subject, clip) = (subject.into_iter(), clip.into_iter());
        let is_empty = [covers_nothing(subject.clone()), covers_nothing(clip.clone())];
        match (op, is_empty) {
            (BooleanOp::Intersection, [true, _] | [_, true]) | (BooleanOp::Difference, [true, _]) => {
                return out.clear();
            }
            (_, [_, true]) => return self.union(fill, subject, out),
            (_, [true, _]) => return self.union(fill, clip, out),
            _ => {}
        }
        // Walls that go straight up have the same outline on many layers.
        if subject.clone().eq(clip.clone()) {
            return match op {
                BooleanOp::Union | BooleanOp::Intersection => self.union(fill, subject, out),
                BooleanOp::Difference | BooleanOp::Xor => out.clear(),
            };
        }
        // Winding is zero outside a ring's bounds, so whatever lies outside the other operand cannot matter.
        let subject_window = (op == BooleanOp::Intersection).then(|| bounds(clip.clone()));
        let clip_window =
            matches!(op, BooleanOp::Intersection | BooleanOp::Difference).then(|| bounds(subject.clone()));
        self.add_all(subject, subject_window);
        let second = self.outlines.raw.len();
        self.add_all(clip, clip_window);
        let (rule, is_inside): (_, fn(bool, bool) -> bool) = match op {
            BooleanOp::Union => (OverlayRule::Union, |a, b| a || b),
            BooleanOp::Intersection => (OverlayRule::Intersect, |a, b| a && b),
            BooleanOp::Difference => (OverlayRule::Difference, |a, b| a && !b),
            BooleanOp::Xor => (OverlayRule::Xor, |a, b| a != b),
        };
        self.combine(rule, fill, second, |[a, b]| is_inside(fill.is_filled(a), fill.is_filled(b)), out);
    }

    /// Whether edges of these rings cross each other more than `most` times. Resolving that takes some 1000 bytes for each
    /// crossing, and a few edges can have any number of them.
    pub fn crosses_more_than<'s>(
        &mut self,
        most: usize,
        rings: impl IntoIterator<Item = &'s [Point], IntoIter: Clone>,
    ) -> bool {
        let rings = rings.into_iter();
        let edges: usize = rings.clone().map(<[Point]>::len).sum();
        // Every edge can cross every other one.
        if edges < 2 || edges / 2 * edges.div_ceil(2) <= most {
            return false;
        }
        for ring in rings {
            self.scratch.ring.clear();
            self.scratch.ring.extend_from_slice(ring);
            push_tidy(&mut self.scratch.ring, &mut self.outlines.raw);
        }
        let count = self.outlines.count_crossings(most);
        self.reset_outlines();
        count > most
    }

    /// Resolves overlaps and self-intersections within one set of rings.
    pub fn union<'s, S, O>(&mut self, fill: FillRule, rings: S, out: &mut O)
    where
        S: IntoIterator<Item = &'s [Point]>,
        O: Output,
    {
        self.add_all(rings.into_iter(), None);
        let second = self.outlines.raw.len();
        self.combine(OverlayRule::Subject, fill, second, |[winding, _]| fill.is_filled(winding), out);
    }

    /// Adds what can matter within `window` to `outlines.raw`.
    fn add_all<'a>(&mut self, rings: impl Iterator<Item = &'a [Point]>, window: Option<Rect>) {
        let ring = &mut self.scratch.ring;
        for points in rings {
            ring.clear();
            let window = window.map(|window| (window, Rect::from_points(points.iter().copied())));
            match window {
                Some((window, bounds)) if !bounds.intersects(window) => continue,
                Some((window, bounds)) if !window.contains_rect(bounds) => {
                    clip_to_window(points, window, ring)
                }
                _ => ring.extend_from_slice(points),
            }
            ring.iter_mut().for_each(|p| *p = clamped(*p));
            push_tidy(ring, &mut self.outlines.raw);
        }
    }

    /// Combines the rings in `outlines.raw` before `second` with those from there on, and resets for the next operation.
    /// `rule` and `fill` say the same as `is_inside` does about the winding numbers of both.
    fn combine<O: Output>(
        &mut self,
        rule: OverlayRule,
        fill: FillRule,
        second: usize,
        is_inside: impl Fn([i32; 2]) -> bool,
        out: &mut O,
    ) {
        let points = self.outlines.raw.points().len();
        if self.outlines.without_crossings(second, is_inside).is_some_and(|rings| out.assign(rings)) {
            log_work(points);
        } else {
            for (i, ring) in self.outlines.raw.iter().enumerate() {
                let kind = if i < second { ShapeType::Subject } else { ShapeType::Clip };
                add_ring(&mut self.overlay, &mut self.added, ring, kind);
            }
            self.finish(rule, fill, out);
        }
        self.reset_outlines();
    }

    /// Unites the outlines in `outlines.raw` under the positive fill rule.
    pub(crate) fn finish_outlines<O: Output>(&mut self, out: &mut O) {
        log_work(self.outlines.raw.points().len());
        let done = self.outlines.positive().is_some_and(|rings| out.assign(rings));
        if !done {
            for ring in self.outlines.raw.iter() {
                add_ring(&mut self.overlay, &mut self.added, ring, ShapeType::Subject);
            }
            self.finish(OverlayRule::Subject, FillRule::Positive, out);
        }
        self.reset_outlines();
    }

    fn reset_outlines(&mut self) {
        self.outlines.raw.clear();
        if self.outlines.memory() > KEEP_BYTES {
            self.outlines = OutlineUnion::default();
        }
        if self.scratch.ring.capacity() > KEEP_POINTS {
            self.scratch = Scratch::default();
        }
    }

    /// Evaluates the rings added so far and resets for the next operation.
    pub(crate) fn finish<O: Output>(&mut self, rule: OverlayRule, fill: FillRule, out: &mut O) {
        log_work(self.added);
        self.overlay.solver.strategy = if self.added > GRID_POINTS { Strategy::Frag } else { Strategy::Auto };
        out.extract(&mut self.overlay, &mut self.flat, rule, fill);
        self.overlay.clear();
        if std::mem::take(&mut self.added) > KEEP_POINTS {
            self.overlay = arrangement();
            self.flat = FlatContoursBuffer::default();
            self.scratch = Scratch::default();
        }
    }
}

/// Most of the time for a print goes into arrangements and indices of outlines. Whoever adds up their sizes sees how work
/// grows with a model, without a clock.
pub(crate) fn log_work(points: usize) {
    tracing::trace!(target: "rslicer_clipper::work", points);
}

fn arrangement() -> Overlay<i32> {
    let mut overlay = Overlay::new(0);
    // Holes that touch their outer ring stay holes.
    overlay.options.ogc = true;
    overlay
}

pub(crate) fn add_ring(overlay: &mut Overlay<i32>, added: &mut usize, ring: &[Point], kind: ShapeType) {
    if ring.len() < 3 {
        return;
    }
    *added += ring.len();
    overlay.add_path_iter(ring.iter().map(|&p| clamped(p)).map(|p| IntPoint::new(p.x, p.y)), kind);
}

/// Products of coordinate differences are exact only up to `MAX_COORD`.
#[inline]
pub(crate) fn clamped(p: Point) -> Point {
    Point::new(p.x.clamp(-MAX_COORD, MAX_COORD), p.y.clamp(-MAX_COORD, MAX_COORD))
}

fn covers_nothing<'a>(mut rings: impl Iterator<Item = &'a [Point]>) -> bool {
    rings.all(|ring| ring.len() < 3)
}

fn bounds<'a>(rings: impl Iterator<Item = &'a [Point]>) -> Rect {
    rings.fold(Rect::EMPTY, |b, ring| b.union(Rect::from_points(ring.iter().copied())))
}

/// Drops vertices far from `window` without changing the winding number of any point in it.
///
/// A vertex may go when it and both its neighbors lie beyond the same side of the window: the shortcut then stays beyond
/// that side too. Orca: ClipperUtils.cpp::clip_clipper_polygon_with_subject_bbox
fn clip_to_window(ring: &[Point], window: Rect, out: &mut Vec<Point>) {
    let side = |p: Point| {
        (p.x < window.min.x) as u8
            | (((p.x > window.max.x) as u8) << 1)
            | (((p.y < window.min.y) as u8) << 2)
            | (((p.y > window.max.y) as u8) << 3)
    };
    let (Some(&first), Some(&last)) = (ring.first(), ring.last()) else { return };
    // Always kept, since its predecessor may be dropped.
    out.push(first);
    let mut prev = side(first);
    let mut current = side(*ring.get(1).unwrap_or(&last));
    for i in 1..ring.len() {
        let next = side(if i + 1 == ring.len() { first } else { ring[i + 1] });
        if prev & current & next == 0 {
            out.push(ring[i]);
            prev = current;
        }
        current = next;
    }
}

mod sealed {
    use super::{FillRule, FlatContoursBuffer, Overlay, OverlayRule};
    use crate::rings::Rings;

    pub trait Extract {
        fn extract(
            &mut self,
            overlay: &mut Overlay<i32>,
            flat: &mut FlatContoursBuffer<i32>,
            rule: OverlayRule,
            fill: FillRule,
        );

        fn clear(&mut self);

        /// Takes over finished rings that do not touch. Returns false if they are inconsistent.
        fn assign(&mut self, rings: &Rings) -> bool;
    }
}

/// Where results can go: [`Rings`] or [`Regions`].
///
/// `Rings` is a little cheaper, since holes need not be matched to outers. In it, a hole that touches its outer ring may be
/// part of that ring; in `Regions` it is always a hole.
pub trait Output: sealed::Extract {}

impl Output for Rings {}
impl Output for Regions {}

impl sealed::Extract for Rings {
    fn clear(&mut self) {
        Self::clear(self);
    }

    fn extract(
        &mut self,
        overlay: &mut Overlay<i32>,
        flat: &mut FlatContoursBuffer<i32>,
        rule: OverlayRule,
        fill: FillRule,
    ) {
        self.clear();
        overlay.overlay_into(rule, fill.to_overlay(), flat);
        for range in &flat.ranges {
            self.push(flat.points[range.clone()].iter().map(|p| Point::new(p.x, p.y)));
        }
    }

    fn assign(&mut self, rings: &Rings) -> bool {
        self.clone_from(rings);
        true
    }
}

impl sealed::Extract for Regions {
    fn clear(&mut self) {
        Self::clear(self);
    }

    fn extract(
        &mut self,
        overlay: &mut Overlay<i32>,
        _flat: &mut FlatContoursBuffer<i32>,
        rule: OverlayRule,
        fill: FillRule,
    ) {
        self.clear();
        for shape in overlay.overlay(rule, fill.to_overlay()) {
            for contour in shape {
                self.push_ring(contour.iter().map(|p| Point::new(p.x, p.y)));
            }
            self.finish_region();
        }
    }

    fn assign(&mut self, rings: &Rings) -> bool {
        nest(rings, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Join;

    #[test]
    fn window_keeps_winding_inside() {
        let window = Rect::new(Point::new(0, 0), Point::new(10, 10));
        let ring: Vec<Point> =
            [(5, 5), (50, 5), (60, 7), (70, 90), (50, 80), (5, 70), (-9, 60), (-20, 5), (-9, 4)]
                .map(Point::from)
                .to_vec();
        let mut out = Vec::new();
        clip_to_window(&ring, window, &mut out);
        assert!(out.len() < ring.len(), "{out:?}");
        let mut clipper = Clipper::new();
        let (mut a, mut b) = (Rings::default(), Rings::default());
        let corners = window.corners();
        clipper.union(FillRule::NonZero, [&ring[..]], &mut a);
        clipper.boolean(BooleanOp::Intersection, FillRule::NonZero, a.iter(), [&corners[..]], &mut b);
        clipper.boolean(BooleanOp::Intersection, FillRule::NonZero, [&out[..]], [&corners[..]], &mut a);
        assert_eq!(a, b);
    }

    #[test]
    fn many_crossings_do_not_stay_in_memory() {
        // Slanted triangles that grow over a dozen of their neighbors each.
        let triangle = |i: i32| {
            let (x, y) = (i % 60 * 1000 + i * 7 % 13, i / 60 * 1000 + i * 5 % 11);
            [(x, y), (x + 501, y + 37), (x + 203, y + 604)].map(Point::from)
        };
        let triangles: Vec<_> = (0..3600).map(triangle).collect();
        let mut clipper = Clipper::new();
        let mut out = Rings::default();
        clipper.offset(triangles[..100].iter().map(|t| &t[..]), 300.0, Join::Square, &mut out);
        let usual = clipper.outlines.memory();
        assert!(usual > 0 && usual <= KEEP_BYTES);
        clipper.offset(triangles.iter().map(|t| &t[..]), 4000.0, Join::Square, &mut out);
        assert!(!out.is_empty());
        assert!(clipper.outlines.memory() <= KEEP_BYTES);
    }

    /// An operation on the rings before `second` and those from there on, without a look at whether edges cross.
    fn general<O: Output + Default>(
        clipper: &mut Clipper,
        rule: OverlayRule,
        fill: FillRule,
        rings: &[Vec<Point>],
        second: usize,
    ) -> O {
        let mut out = O::default();
        for (i, ring) in rings.iter().enumerate() {
            let kind = if i < second { ShapeType::Subject } else { ShapeType::Clip };
            add_ring(&mut clipper.overlay, &mut clipper.added, ring, kind);
        }
        clipper.finish(rule, fill, &mut out);
        out
    }

    #[test]
    fn areas_without_crossings_come_out_as_from_the_general_way() {
        let mut seed = 3u64;
        let mut random = |most: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % most
        };
        let mut clipper = Clipper::new();
        let mut taken = 0;
        for _ in 0..4000 {
            let mut corner = |reach: usize| Point::new(random(reach) as i32, random(reach) as i32);
            let triangles: Vec<Vec<Point>> = (0..12)
                .map(|_| {
                    let at = corner(1000).to_vector();
                    (0..3).map(|_| corner(500) + at).collect()
                })
                .collect();
            let touching: Rings =
                general(&mut clipper, OverlayRule::Subject, FillRule::EvenOdd, &triangles, triangles.len());
            let mut clean = Rings::default();
            // Now holes and islands do not touch what is around them.
            clipper.offset(touching.iter(), -3.0, Join::Miter { limit: 2.0 }, &mut clean);
            let mut rings: Vec<Vec<Point>> = clean.iter().map(<[Point]>::to_vec).collect();
            for ring in &mut rings {
                let start = random(ring.len());
                ring.rotate_left(start);
                if random(4) == 0 {
                    ring.reverse();
                }
                if random(4) == 0 {
                    let (a, b) = (ring[0], ring[1]);
                    ring.insert(1, a);
                    // On the edge if that is possible.
                    ring.insert(2, a.midpoint(b));
                }
            }
            if !rings.is_empty() {
                let first = random(rings.len());
                rings.rotate_left(first);
            }
            let (all, second) = (rings.len(), random(rings.len() + 1));
            let slices = || rings.iter().map(Vec::as_slice);
            for fill in [FillRule::EvenOdd, FillRule::NonZero, FillRule::Positive, FillRule::Negative] {
                clipper.add_all(slices(), None);
                taken += usize::from(clipper.outlines.without_crossings(all, |_| true).is_some());
                clipper.reset_outlines();

                let (mut flat, mut regions) = (Rings::default(), Regions::default());
                clipper.union(fill, slices(), &mut flat);
                clipper.union(fill, slices(), &mut regions);
                let rule = OverlayRule::Subject;
                assert_eq!(flat, general(&mut clipper, rule, fill, &rings, all), "{fill:?} {rings:?}");
                assert_eq!(regions, general(&mut clipper, rule, fill, &rings, all), "{fill:?} {rings:?}");

                for (op, rule) in [
                    (BooleanOp::Union, OverlayRule::Union),
                    (BooleanOp::Intersection, OverlayRule::Intersect),
                    (BooleanOp::Difference, OverlayRule::Difference),
                    (BooleanOp::Xor, OverlayRule::Xor),
                ] {
                    let (a, b) = (slices().take(second), slices().skip(second));
                    clipper.boolean(op, fill, a, b, &mut regions);
                    let expected: Regions = general(&mut clipper, rule, fill, &rings, second);
                    assert_eq!(regions, expected, "{op:?} {fill:?} {second} {rings:?}");
                }
            }
        }
        assert!(taken > 2000, "{taken}");
    }

    #[test]
    fn an_area_and_itself() {
        let ring = |points: [(i32, i32); 4]| points.map(Point::from);
        // A square with a hole, across which another one lies.
        let rings = [
            ring([(0, 0), (90, 0), (90, 90), (0, 90)]),
            ring([(20, 20), (20, 70), (70, 70), (70, 20)]),
            ring([(50, 50), (120, 50), (120, 60), (50, 60)]),
        ];
        let slices = || rings.iter().map(|r| &r[..]);
        let mut clipper = Clipper::new();
        for (op, rule) in [
            (BooleanOp::Union, OverlayRule::Union),
            (BooleanOp::Intersection, OverlayRule::Intersect),
            (BooleanOp::Difference, OverlayRule::Difference),
            (BooleanOp::Xor, OverlayRule::Xor),
        ] {
            for fill in [FillRule::EvenOdd, FillRule::NonZero, FillRule::Positive, FillRule::Negative] {
                let mut area = Regions::default();
                clipper.boolean(op, fill, slices(), slices(), &mut area);
                let twice: Vec<Vec<Point>> = slices().chain(slices()).map(<[Point]>::to_vec).collect();
                let expected: Regions = general(&mut clipper, rule, fill, &twice, rings.len());
                assert_eq!(area, expected, "{op:?} {fill:?}");
            }
        }
    }

    #[test]
    fn nothing_on_one_side_leaves_the_other() {
        let square = [(0, 0), (9, 0), (9, 9), (0, 9)].map(Point::from);
        let (some, none): (&[&[Point]], &[&[Point]]) = (&[&square], &[]);
        let mut clipper = Clipper::new();
        let mut area = |op, a: &[&[Point]], b: &[&[Point]]| {
            let mut out = Rings::default();
            out.push(square);
            clipper.boolean(op, FillRule::NonZero, a.iter().copied(), b.iter().copied(), &mut out);
            out.len()
        };
        for (op, without_b, without_a) in [
            (BooleanOp::Union, 1, 1),
            (BooleanOp::Xor, 1, 1),
            (BooleanOp::Difference, 1, 0),
            (BooleanOp::Intersection, 0, 0),
        ] {
            assert_eq!((area(op, some, none), area(op, none, some)), (without_b, without_a), "{op:?}");
            assert_eq!(area(op, none, none), 0);
        }
    }
}
