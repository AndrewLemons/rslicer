//! Cutting small pieces out of large areas.

use std::borrow::Borrow;
use std::ops::{ControlFlow, Range};

use crate::bvh::Bvh;
use crate::{MultiPolygon, Point, Rect, Ring, UNITS_PER_MM};

/// Neighbouring points of a ring that share a box.
const BLOCK: usize = 16;
/// Rings with fewer points are copied as a whole.
const SMALL: usize = 64;
/// Edges that replace what is far away stay at least this much outside of what was asked for, so that what is grown by a
/// line or two is the same.
const SLACK: f64 = 2.0 * UNITS_PER_MM;

/// Finds what of an area lies near a place, in a time that does not depend on the size of the area.
///
/// A rough layer has thousands of islands, and holes in them. Whoever asks for each island what is above it and looks at all
/// of the layer above takes a time that grows with the square of the size of the model.
#[derive(Clone, Debug)]
pub struct AreaIndex<A = MultiPolygon> {
    area: A,
    rings: Vec<RingBoxes>,
    tree: Bvh<Rect>,
}

#[derive(Clone, Debug)]
struct RingBoxes {
    /// Of all points of the area.
    points: Range<u32>,
    /// The area it belongs to.
    part: u32,
    bounds: Rect,
    /// Of all edges that begin in each block, and of pairs of blocks, pairs of pairs and so on, in the order in which
    /// [`RingBoxes::clip`] visits them. Empty for small rings.
    boxes: Vec<Rect>,
}

impl Default for AreaIndex {
    fn default() -> Self {
        Self::new(MultiPolygon::new())
    }
}

impl<A: Borrow<MultiPolygon>> AreaIndex<A> {
    pub fn new(area: A) -> Self {
        let mut start = 0;
        let mut rings: Vec<RingBoxes> = Vec::new();
        for (part, area) in (0u32..).zip(area.borrow().iter()) {
            for ring in area.rings() {
                rings.push(RingBoxes::new(ring, start, part));
                start += ring.len() as u32;
            }
        }
        let bounds: Vec<Rect> = rings.iter().map(|r| r.bounds).collect();
        Self { area, rings, tree: Bvh::build(&bounds) }
    }

    pub fn area(&self) -> &MultiPolygon {
        self.area.borrow()
    }

    pub fn into_area(self) -> A {
        self.area
    }

    /// What of the area lies within `margin` of a place, and a little more. Edges there are those of the area, and the winding
    /// number of any point is the same. Farther away other edges may close the outlines, and even cross each other.
    pub fn near(&self, place: Rect, margin: f64) -> MultiPolygon {
        if place.is_empty() {
            return MultiPolygon::new();
        }
        let place = place.inflated(margin.max(0.0));
        self.clip(place, place.inflated(SLACK))
    }

    /// The same for the place alone, which is enough to cut something in it.
    pub fn within(&self, place: Rect) -> MultiPolygon {
        if place.is_empty() { MultiPolygon::new() } else { self.clip(place, place) }
    }

    /// Whether a point is in the area or on its outline.
    pub fn contains(&self, p: Point) -> bool {
        self.within(Rect::new(p, p)).contains(p)
    }

    /// The rings that meet a place, with shortcuts outside of a window around it.
    fn clip(&self, place: Rect, window: Rect) -> MultiPolygon {
        let mut out = MultiPolygon::new();
        let mut found: Vec<u32> = Vec::new();
        let _ = self.tree.visit(
            |bounds| bounds.intersects(place),
            |slot| {
                let ring = self.tree.item(slot);
                if self.rings[ring as usize].bounds.intersects(place) {
                    found.push(ring);
                }
                ControlFlow::Continue(())
            },
        );
        // Contours come before their holes, which can only be near if the contour is.
        found.sort_unstable();
        let all = self.area().points();
        let mut points = Vec::new();
        let mut ends = Vec::new();
        for part in found.chunk_by(|&a, &b| self.rings[a as usize].part == self.rings[b as usize].part) {
            points.clear();
            ends.clear();
            for &ring in part {
                let ring = &self.rings[ring as usize];
                ring.clip(&all[ring.points.start as usize..ring.points.end as usize], window, &mut points);
                ends.push(points.len());
            }
            let starts = std::iter::once(0).chain(ends.iter().copied());
            out.push_rings(starts.zip(&ends).map(|(start, &end)| Ring::new(&points[start..end])));
        }
        out
    }
}

impl RingBoxes {
    fn new(ring: &Ring, start: u32, part: u32) -> Self {
        let points = start..start + ring.len() as u32;
        let mut out = Self { points, part, bounds: ring.bounds(), boxes: Vec::new() };
        if ring.len() >= SMALL {
            let blocks = ring.len().div_ceil(BLOCK);
            out.boxes.reserve(2 * blocks);
            out.build(ring, 0..blocks);
        }
        out
    }

    fn build(&mut self, ring: &[Point], blocks: Range<usize>) -> Rect {
        let at = self.boxes.len();
        self.boxes.push(Rect::EMPTY);
        let bounds = match halves(&blocks) {
            Some([low, high]) => self.build(ring, low).union(self.build(ring, high)),
            None => {
                let points = points_of(&blocks, ring.len());
                let next = if points.end == ring.len() { 0 } else { points.end };
                Rect::from_points(ring[points].iter().copied().chain([ring[next]]))
            }
        };
        self.boxes[at] = bounds;
        bounds
    }

    /// Appends the ring, with shortcuts beside the window.
    fn clip(&self, ring: &[Point], window: Rect, out: &mut Vec<Point>) {
        if self.boxes.is_empty() || window.contains_rect(self.bounds) {
            out.extend_from_slice(ring);
        } else {
            self.clip_blocks(ring, 0..ring.len().div_ceil(BLOCK), 0, window, out);
        }
    }

    fn clip_blocks(
        &self,
        ring: &[Point],
        blocks: Range<usize>,
        at: usize,
        window: Rect,
        out: &mut Vec<Point>,
    ) {
        let b = self.boxes[at];
        let points = points_of(&blocks, ring.len());
        // All on one side of the window, where it can as well be straight: that changes no winding number in the window.
        if b.max.x < window.min.x
            || b.min.x > window.max.x
            || b.max.y < window.min.y
            || b.min.y > window.max.y
        {
            out.push(ring[points.start]);
        } else if let Some([low, high]) = halves(&blocks) {
            let skipped = 2 * low.len();
            self.clip_blocks(ring, low, at + 1, window, out);
            self.clip_blocks(ring, high, at + skipped, window, out);
        } else {
            out.extend_from_slice(&ring[points]);
        }
    }
}

fn points_of(blocks: &Range<usize>, count: usize) -> Range<usize> {
    blocks.start * BLOCK..(blocks.end * BLOCK).min(count)
}

/// A tree over `n` blocks has `2 * n - 1` nodes, however they are divided.
fn halves(blocks: &Range<usize>) -> Option<[Range<usize>; 2]> {
    let middle = blocks.start + blocks.len() / 2;
    (blocks.len() > 1).then_some([blocks.start..middle, middle..blocks.end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AreaOps, Polygon, Vector};

    /// A jagged ring around the origin.
    fn star(count: i32, size: f64) -> Polygon {
        let at = |i: i32| {
            let angle = std::f64::consts::TAU * f64::from(i) / f64::from(count);
            let radius = size * (1.0 + 0.2 * f64::from(i * 7919 % 101) / 101.0);
            Point::from_f64(glam::DVec2::from_angle(angle) * radius)
        };
        Polygon::new((0..count).map(at).collect::<Vec<_>>())
    }

    /// A star with a hole in which there are islands, and others beside it.
    fn rough() -> MultiPolygon {
        let mm = UNITS_PER_MM;
        let mut islands: Vec<Polygon> = Vec::new();
        for i in 0..400i64 {
            let mut island = star(9 + i as i32 % 5, 0.4 * mm);
            let place = Vector::new((i % 20 - 10) * 500_000, (i / 20 - 10) * 500_000);
            island.iter_mut().for_each(|p| *p += place);
            islands.push(island);
        }
        let ring = star(3001, 40.0 * mm).difference(&star(1501, 25.0 * mm));
        ring.union(&islands)
    }

    #[test]
    fn nothing_near_the_place_changes() {
        let area = rough();
        let index = AreaIndex::new(&area);
        let mm = |x: f64| (x * UNITS_PER_MM) as i32;
        for (x, y) in
            [(0.0, 0.0), (24.0, 9.0), (35.0, 1.0), (-39.0, -20.0), (47.0, 3.0), (90.0, 0.0), (10.0, -31.0)]
        {
            for size in [0.1, 3.0, 20.0, 200.0] {
                let place =
                    Rect::new(Point::new(mm(x - size), mm(y - size)), Point::new(mm(x + size), mm(y + size)));
                let near = index.near(place, 0.0);
                let window = Polygon::from(place);
                assert_eq!(near.intersection(&window), area.intersection(&window), "{x} {y} {size}");
                // As walls and fill do it.
                let grown = |area: &MultiPolygon| area.offset(0.4 * UNITS_PER_MM).intersection(&window);
                assert_eq!(grown(&near), grown(&area), "{x} {y} {size}");
            }
        }
    }

    #[test]
    fn a_small_place_needs_few_points() {
        let count = |points: i32| {
            let area = star(points, 40.0 * UNITS_PER_MM).merged();
            let place = Rect::new(Point::new(0, 0), Point::new(1000, 1000));
            AreaIndex::new(&area).near(place, 0.0).points().len()
        };
        assert!(count(100_000) < 60, "{}", count(100_000));
    }
}
