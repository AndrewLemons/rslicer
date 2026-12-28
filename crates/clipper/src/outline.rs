//! Union of raw offset outlines.
//!
//! The outline of an offset layer crosses itself in few places, if any. Here the crossings are found on a grid, the
//! winding numbers follow from walking along the rings, and the boundary is traced from crossing to crossing. That takes
//! a fraction of the time of a general arrangement. In return it handles only crossings in general position: where an
//! edge touches a vertex or another edge runs along it, or where rounding a crossing to the grid would make the result
//! cross itself, it gives up and leaves the input to `i_overlay`.

use rslicer_primitives::{Point, Rect, cross3};

use crate::grid::{Edge, Grid, Seen};
use crate::rings::{Regions, Rings};

#[derive(Default)]
pub(crate) struct OutlineUnion {
    /// The input. Rings must have been through [`push_tidy`].
    pub raw: Rings,
    grid: Grid,
    seen: Seen,
    boxes: Vec<Rect>,
    /// In the order they are found, perhaps several times.
    unsorted: Vec<Pass>,
    /// In the order along the rings.
    passes: Vec<Pass>,
    /// `passes[starts[e]..starts[e + 1]]` are on edge `e`.
    starts: Vec<u32>,
    kept: Vec<Kept>,
    result: Rings,
    ring: Vec<Point>,
}

/// A ring of `raw` that is part of the boundary.
#[derive(Clone, Copy)]
struct Kept {
    /// Its leftmost point, and the lowest of these.
    point: Point,
    ring: u32,
    leftmost: u32,
    is_reversed: bool,
}

/// One of the two edges at a crossing.
#[derive(Clone, Copy, Default)]
struct Pass {
    edge: u32,
    other: u32,
    /// Where on `edge`, from 0 to 1.
    t: f64,
    /// Winding number to the right of the edge after the crossing. To the left it is one more.
    right: i32,
    /// By how much the crossing changes the winding numbers beside the edge, 1 or -1.
    change: i8,
    traced: bool,
}

/// Positions on an edge closer than this may be in the wrong order.
const SAME_POSITION: f64 = 1e-13;

/// Give up on looking for crossings after comparing this many pairs of edges.
const MOST_PAIRS: usize = 1 << 26;

/// Appends a ring without repeated points, points on straight edges and spikes without width. None of these affect
/// winding numbers.
pub(crate) fn push_tidy(ring: &mut [Point], out: &mut Rings) {
    let mut len = 0;
    for i in 0..ring.len() {
        let p = ring[i];
        while len > 0 && (ring[len - 1] == p || (len > 1 && cross3(ring[len - 2], ring[len - 1], p) == 0)) {
            len -= 1;
        }
        ring[len] = p;
        len += 1;
    }
    let mut start = 0;
    while len - start > 2 {
        let (first, last) = (ring[start], ring[len - 1]);
        if first == last || cross3(ring[len - 2], last, first) == 0 {
            len -= 1;
        } else if cross3(last, first, ring[start + 1]) == 0 {
            start += 1;
        } else {
            out.push(ring[start..len].iter().copied());
            return;
        }
    }
}

impl OutlineUnion {
    /// Bytes held for the next call.
    pub fn memory(&self) -> usize {
        fn of<T>(items: &Vec<T>) -> usize {
            items.capacity() * size_of::<T>()
        }
        of(&self.boxes)
            + of(&self.unsorted)
            + of(&self.passes)
            + of(&self.starts)
            + of(&self.kept)
            + of(&self.ring)
            + self.raw.memory()
            + self.result.memory()
            + self.grid.memory()
    }

    /// Finds what `raw` covers with a positive winding number. `None` if that takes a general arrangement.
    pub fn positive(&mut self) -> Option<&Rings> {
        self.result.clear();
        if self.raw.is_empty() || self.take_convex() {
            return Some(&self.result);
        }
        self.index(false);
        if !self.find_crossings(false, true) {
            return None;
        }
        if !self.order_passes() || !self.trace() {
            return None;
        }
        if !self.passes.is_empty() {
            self.index(true);
            if !self.find_crossings(true, false) {
                return None;
            }
        }
        Some(&self.result)
    }

    /// Finds what `raw` covers if no edges meet: every ring is either part of the boundary or not. `None` if some do.
    ///
    /// `is_inside` gets the winding numbers of the rings before `second`, and of those from there on.
    ///
    /// Rings come out in the order of `i_overlay`, so that it does not show which of the two has done it.
    pub fn without_crossings(
        &mut self,
        second: usize,
        is_inside: impl Fn([i32; 2]) -> bool,
    ) -> Option<&Rings> {
        self.result.clear();
        self.index(false);
        if !self.find_crossings(false, false) {
            return None;
        }
        let Self { raw, grid, seen, kept, result, .. } = self;
        kept.clear();
        for (i, ring) in raw.iter().enumerate() {
            let right = grid.windings_beside(seen, ring[0], ring[1] - ring[0], -1, second as u32);
            let mut left = right;
            left[usize::from(i >= second)] += 1;
            let (left, right) = (is_inside(left), is_inside(right));
            if left == right {
                continue;
            }
            let (leftmost, &point) =
                ring.iter().enumerate().min_by_key(|(_, p)| (p.x, p.y)).expect("rings have points");
            kept.push(Kept { point, ring: i as u32, leftmost: leftmost as u32, is_reversed: right });
        }
        kept.sort_unstable_by_key(|kept| (kept.point.x, kept.point.y));
        for kept in kept.iter() {
            let ring = raw.ring(kept.ring as usize);
            let at = kept.leftmost as usize;
            let is_hole = (double_area(ring) < 0.0) != kept.is_reversed;
            // Holes begin with the leftmost point, and others with the one before it.
            if kept.is_reversed {
                let start = if is_hole { at + 1 } else { (at + 1) % ring.len() + 1 };
                result.push(ring[..start].iter().rev().chain(ring[start..].iter().rev()).copied());
            } else {
                let start = if is_hole { at } else { (at + ring.len() - 1) % ring.len() };
                result.push(ring[start..].iter().chain(&ring[..start]).copied());
            }
        }
        Some(&self.result)
    }

    /// Fills `result` right away if all rings are convex and apart from each other, as they mostly are around small islands.
    /// There is nothing to unite then.
    fn take_convex(&mut self) -> bool {
        /// More rings than this are rarely all convex.
        const MOST: usize = 16;
        if self.raw.len() > MOST {
            return false;
        }
        self.boxes.clear();
        self.boxes.extend(self.raw.iter().map(|ring| Rect::from_points(ring.iter().copied())));
        let meets = |(i, a): (usize, &Rect)| self.boxes[..i].iter().any(|b| a.intersects(*b));
        if self.boxes.iter().enumerate().any(meets) {
            return false;
        }
        for ring in self.raw.iter() {
            match convexity(ring) {
                Some(Convexity::CounterClockwise) => self.result.push(ring.iter().copied()),
                // It has shrunk through itself, so its winding number is negative.
                Some(Convexity::Clockwise) => {}
                None => {
                    self.result.clear();
                    return false;
                }
            }
        }
        true
    }

    /// How many edges of `raw` cross others, without keeping what is found. Stops soon after `most`. Edges that only touch
    /// do not count, and long ones that cross at a small angle count more than once.
    pub fn count_crossings(&mut self, most: usize) -> usize {
        self.index(false);
        let sides = |a: Point, b: Point, p: Point, q: Point| {
            let (p, q) = (cross3(a, b, p), cross3(a, b, q));
            (p > 0 && q < 0) || (p < 0 && q > 0)
        };
        let (mut count, mut pairs) = (0, 0);
        for cell in 0..self.grid.cell_count() {
            let items = self.grid.cell(cell);
            for (k, &i) in items.iter().enumerate() {
                let (e, bounds) = (self.grid.edges[i as usize], self.boxes[i as usize]);
                for &j in &items[k + 1..] {
                    if bounds.intersects(self.boxes[j as usize]) {
                        let f = self.grid.edges[j as usize];
                        count += usize::from(sides(e.a, e.b, f.a, f.b) && sides(f.a, f.b, e.a, e.b));
                    }
                }
                pairs += items.len() - k;
                // Copies of the same body cross nowhere, however many pairs there are. A lattice has few pairs that do not.
                if count > most || pairs > MOST_PAIRS {
                    return count;
                }
            }
        }
        count
    }

    fn index(&mut self, result: bool) {
        let rings = if result { &self.result } else { &self.raw };
        let edges = &mut self.grid.edges;
        edges.clear();
        self.boxes.clear();
        for (i, ring) in rings.iter().enumerate() {
            let next = ring[1..].iter().chain(&ring[..1]);
            edges.extend(ring.iter().zip(next).map(|(&a, &b)| Edge { a, b, ring: i as u32 }));
        }
        self.boxes.extend(edges.iter().map(|e| Rect::new(e.a, e.b)));
        self.grid.build();
    }

    /// Fills `unsorted`, or returns false if edges touch in any other way, cross although they may not, or are too crowded
    /// to compare them all.
    fn find_crossings(&mut self, result: bool, may_cross: bool) -> bool {
        let ends = if result { self.result.ends() } else { self.raw.ends() };
        let (grid, boxes) = (&self.grid, &self.boxes);
        self.unsorted.clear();
        let mut pairs = 0;
        for cell in 0..grid.cell_count() {
            let items = grid.cell(cell);
            for (k, &i) in items.iter().enumerate() {
                let bounds = boxes[i as usize];
                for &j in &items[k + 1..] {
                    if !bounds.intersects(boxes[j as usize]) {
                        continue;
                    }
                    let (e, f) = (grid.edges[i as usize], grid.edges[j as usize]);
                    if e.ring == f.ring {
                        // Neighbors share a point and nothing else, see `push_tidy`. Indices ascend within a cell.
                        let start = if e.ring == 0 { 0 } else { ends[e.ring as usize - 1] };
                        if j == i + 1 || (i == start && j + 1 == ends[e.ring as usize]) {
                            continue;
                        }
                    }
                    let (de, df, between) = (e.b - e.a, f.b - f.a, f.a - e.a);
                    let (a, b) = (de.cross(between), de.cross(f.b - e.a));
                    if (a > 0 && b > 0) || (a < 0 && b < 0) {
                        continue;
                    }
                    // The same for the ends of `e` beside `f`.
                    let (c, d) = (between.cross(df), (f.a - e.b).cross(df));
                    if (c > 0 && d > 0) || (c < 0 && d < 0) {
                        continue;
                    }
                    if !may_cross || a == 0 || b == 0 || c == 0 || d == 0 {
                        return false;
                    }
                    let den = de.cross(df) as f64;
                    // An edge heading to the left of the other gets one more winding number on both sides.
                    let change = if den > 0.0 { 1 } else { -1 };
                    let pass =
                        Pass { edge: i, other: j, t: c as f64 / den, change: -change, ..Pass::default() };
                    self.unsorted.push(pass);
                    self.unsorted.push(Pass { edge: j, other: i, t: -a as f64 / den, change, ..pass });
                }
                pairs += items.len() - k;
                if pairs > MOST_PAIRS {
                    return false;
                }
            }
        }
        true
    }

    /// Lines up the crossings along the rings.
    fn order_passes(&mut self) -> bool {
        let Self { unsorted, passes, starts, grid, .. } = self;
        passes.clear();
        starts.clear();
        starts.resize(grid.edges.len() + 1, 0);
        if unsorted.is_empty() {
            return true;
        }
        // Counting sort by edge, as in `Grid::build`.
        unsorted.iter().for_each(|p| starts[p.edge as usize] += 1);
        let mut total = 0;
        for s in starts.iter_mut() {
            total += *s;
            *s = total;
        }
        passes.resize(unsorted.len(), Pass::default());
        for pass in unsorted.iter() {
            let at = &mut starts[pass.edge as usize];
            *at -= 1;
            passes[*at as usize] = *pass;
        }
        // Then along each edge. Edges that meet in several cells are listed several times.
        let mut kept = 0;
        let mut begin = 0;
        for edge in 0..grid.edges.len() {
            let end = starts[edge + 1] as usize;
            passes[begin..end].sort_unstable_by(|x, y| x.t.total_cmp(&y.t).then(x.other.cmp(&y.other)));
            starts[edge] = kept as u32;
            for i in begin..end {
                let pass = passes[i];
                if kept > starts[edge] as usize {
                    let previous = &passes[kept - 1];
                    if previous.other == pass.other {
                        continue;
                    }
                    if pass.t - previous.t < SAME_POSITION {
                        return false;
                    }
                }
                passes[kept] = pass;
                kept += 1;
            }
            begin = end;
        }
        starts[grid.edges.len()] = kept as u32;
        passes.truncate(kept);
        true
    }

    /// Follows the boundary: edges with nothing to their right and a winding number of 1 to their left. At a crossing it
    /// always changes over to the other edge.
    fn trace(&mut self) -> bool {
        let Self { raw, grid, seen, passes, starts, result, .. } = self;
        let mut first_edge = 0;
        for (i, ring) in raw.iter().enumerate() {
            let edges = first_edge..raw.ends()[i] as usize;
            first_edge = edges.end;
            let on_ring = &mut passes[starts[edges.start] as usize..starts[edges.end] as usize];
            let is_whole = on_ring.is_empty();
            let start = grid.winding_beside(seen, ring[0], ring[1] - ring[0], -1);
            let mut right = start;
            for pass in on_ring {
                right += pass.change as i32;
                pass.right = right;
            }
            debug_assert_eq!(right, start);
            if is_whole && start == 0 {
                result.push(ring.iter().copied());
            }
        }
        for i in 0..self.passes.len() {
            if self.passes[i].right != 0 || self.passes[i].traced {
                continue;
            }
            self.ring.clear();
            let mut at = i;
            while !self.passes[at].traced {
                at = self.follow(at);
            }
            if at != i {
                return false;
            }
            // Rounding can turn slivers inside out.
            if width(&self.ring) > 1.0 {
                push_tidy(&mut self.ring, &mut self.result);
            }
        }
        true
    }

    /// Copies the points from a pass to the next one on the same ring. Returns the other pass there.
    fn follow(&mut self, at: usize) -> usize {
        let pass = &mut self.passes[at];
        pass.traced = true;
        let Pass { edge, t, .. } = *pass;
        let Edge { a, b, ring } = self.grid.edges[edge as usize];
        self.ring.push(a.lerp(b, t));

        let end = self.raw.ends()[ring as usize];
        let start = if ring == 0 { 0 } else { self.raw.ends()[ring as usize - 1] };
        let mut next = at + 1;
        if next == self.starts[end as usize] as usize {
            next = self.starts[start as usize] as usize;
        }
        let last = self.passes[next].edge;
        let points = self.raw.points();
        if next <= at || last != edge {
            if last > edge {
                self.ring.extend_from_slice(&points[edge as usize + 1..=last as usize]);
            } else {
                self.ring.extend_from_slice(&points[edge as usize + 1..end as usize]);
                self.ring.extend_from_slice(&points[start as usize..=last as usize]);
            }
        }
        let Pass { edge, other, .. } = self.passes[next];
        let first = self.starts[other as usize] as usize;
        let on_other = &self.passes[first..self.starts[other as usize + 1] as usize];
        first + on_other.iter().position(|p| p.other == edge).expect("crossings are listed on both edges")
    }
}

#[derive(Debug, PartialEq)]
enum Convexity {
    CounterClockwise,
    Clockwise,
}

/// Which way a convex ring goes around, or `None` for others. The ring must have been through [`push_tidy`].
///
/// All turns to the same side are not enough, since a ring that goes around twice has them as well. It also changes between up
/// and down more than twice.
fn convexity(ring: &[Point]) -> Option<Convexity> {
    let goes_up = |a: Point, b: Point| (b.y, b.x) > (a.y, a.x);
    let (mut a, mut b) = (ring[ring.len() - 2], ring[ring.len() - 1]);
    let is_left = cross3(a, b, ring[0]) > 0;
    let mut changes = 0;
    for &c in ring {
        let turn = cross3(a, b, c);
        if turn == 0 || (turn > 0) != is_left {
            return None;
        }
        changes += u32::from(goes_up(a, b) != goes_up(b, c));
        (a, b) = (b, c);
    }
    (changes == 2).then_some(if is_left { Convexity::CounterClockwise } else { Convexity::Clockwise })
}

/// Twice the signed area, relative to the first point to keep the numbers small.
fn double_area(ring: &[Point]) -> f64 {
    ring.windows(2).map(|w| (w[0] - ring[0]).cross(w[1] - ring[0]) as f64).sum()
}

/// About the average width of a narrow ring.
fn width(ring: &[Point]) -> f64 {
    let length: f64 = ring.windows(2).map(|w| (w[1] - w[0]).length()).sum();
    double_area(ring).abs() / length.max(1.0)
}

/// Whether a ring that does not touch `p` goes around it.
fn contains(ring: &[Point], p: Point) -> bool {
    let mut inside = false;
    let mut a = ring[ring.len() - 1];
    for &b in ring {
        if (a.y > p.y) != (b.y > p.y) && (cross3(a, b, p) > 0) == (b.y > a.y) {
            inside = !inside;
        }
        a = b;
    }
    inside
}

/// Which rings can be around a place, so that holes need not be compared with all of them. Both lists ascend.
struct Places {
    bounds: Rect,
    /// Number of squares on each side.
    side: usize,
    /// Rings that reach into few squares, for each of these.
    small: Vec<Vec<u32>>,
    large: Vec<u32>,
}

impl Places {
    fn new(rings: &[(usize, Rect)]) -> Self {
        let bounds = rings.iter().fold(Rect::EMPTY, |all, ring| all.union(ring.1));
        let side = (rings.len() as f64).sqrt().ceil().min(1024.0) as usize;
        let mut this = Self { bounds, side, small: vec![Vec::new(); side * side], large: Vec::new() };
        for (k, (_, ring)) in rings.iter().enumerate() {
            let ([x0, y0], [x1, y1]) = (this.square(ring.min), this.square(ring.max));
            if (x1 - x0 + 1) * (y1 - y0 + 1) > 16 {
                this.large.push(k as u32);
                continue;
            }
            for y in y0..=y1 {
                (x0..=x1).for_each(|x| this.small[y * side + x].push(k as u32));
            }
        }
        this
    }

    fn square(&self, p: Point) -> [usize; 2] {
        let size = self.bounds.size();
        let index = |at: i64, size: i64| {
            ((at as f64 / (size as f64 + 1.0) * self.side as f64).max(0.0) as usize).min(self.side - 1)
        };
        let Point { x, y } = self.bounds.min;
        [index(i64::from(p.x) - i64::from(x), size.x), index(i64::from(p.y) - i64::from(y), size.y)]
    }

    fn small_at(&self, p: Point) -> &[u32] {
        let [x, y] = self.square(p);
        &self.small[y * self.side + x]
    }
}

/// Matches holes to outer rings. The rings must not touch. Returns false if a hole is not inside any ring.
pub(crate) fn nest(rings: &Rings, out: &mut Regions) -> bool {
    out.clear();
    let areas: Vec<f64> = rings.iter().map(double_area).collect();
    let holes = areas.iter().filter(|a| **a < 0.0).count();
    if holes == 0 || holes + 1 == rings.len() {
        // The usual cases: nothing to match, or a single outer ring.
        let outers = (0..rings.len()).filter(|&i| areas[i] > 0.0);
        for i in outers {
            out.push_ring(rings.ring(i).iter().copied());
            if holes > 0 {
                (0..rings.len())
                    .filter(|&i| areas[i] < 0.0)
                    .for_each(|i| out.push_ring(rings.ring(i).iter().copied()));
            }
            out.finish_region();
        }
        return true;
    }
    let mut outers: Vec<(usize, Rect)> = (0..rings.len())
        .filter(|&i| areas[i] > 0.0)
        .map(|i| (i, Rect::from_points(rings.ring(i).iter().copied())))
        .collect();
    // The smallest ring around a hole is its outer ring.
    outers.sort_by(|x, y| areas[x.0].total_cmp(&areas[y.0]));
    let places = Places::new(&outers);
    let mut owned: Vec<(usize, usize)> = Vec::with_capacity(holes);
    for hole in (0..rings.len()).filter(|&i| areas[i] < 0.0) {
        let p = rings.ring(hole)[0];
        let around = |&k: &u32| {
            let (i, bounds) = outers[k as usize];
            bounds.contains(p) && contains(rings.ring(i), p)
        };
        let small = places.small_at(p).iter().copied().find(around);
        let large = places.large.iter().copied().take_while(|k| small.is_none_or(|s| *k < s)).find(around);
        let Some(outer) = large.or(small) else { return false };
        owned.push((outers[outer as usize].0, hole));
    }
    owned.sort_unstable();
    let mut owned = owned.into_iter().peekable();
    for i in (0..rings.len()).filter(|&i| areas[i] > 0.0) {
        out.push_ring(rings.ring(i).iter().copied());
        while let Some((_, hole)) = owned.next_if(|o| o.0 == i) {
            out.push_ring(rings.ring(hole).iter().copied());
        }
        out.finish_region();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(points: &[(i32, i32)]) -> Vec<Point> {
        points.iter().copied().map(Point::from).collect()
    }

    #[test]
    fn convex_rings_go_around_once() {
        let square = [(0, 0), (9, 0), (9, 9), (0, 9)];
        let mut back = square;
        back.reverse();
        assert_eq!(convexity(&ring(&square)), Some(Convexity::CounterClockwise));
        assert_eq!(convexity(&ring(&back)), Some(Convexity::Clockwise));
        assert_eq!(convexity(&ring(&[(0, 0), (9, 1), (3, 5)])), Some(Convexity::CounterClockwise));
        // A dent, a bow tie, and a star that turns left everywhere but goes around twice.
        assert_eq!(convexity(&ring(&[(0, 0), (9, 0), (5, 2), (4, 9)])), None);
        assert_eq!(convexity(&ring(&[(0, 0), (9, 9), (9, 0), (0, 8)])), None);
        assert_eq!(convexity(&ring(&[(0, 10), (-6, -8), (10, 3), (-10, 3), (6, -8)])), None);
    }

    /// One long edge makes the cells so large that all others share a few of them.
    #[test]
    fn crowded_edges_are_not_all_compared() {
        let comb = |teeth: i32| {
            let top = (0..teeth).rev().flat_map(|i| [(4 * i + 2, 9), (4 * i, 1)]);
            let mut points = ring(&[(0, -9), (1 << 28, -9)]);
            points.extend(top.map(Point::from));
            let mut union = OutlineUnion::default();
            push_tidy(&mut points, &mut union.raw);
            union.index(false);
            union
        };
        assert!(comb(1000).find_crossings(false, false));
        assert!(!comb(20_000).find_crossings(false, false));
    }

    #[test]
    fn convex_rings_come_out_as_from_the_long_way() {
        let mut seed = 7u64;
        let mut random = |most: i32| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as i32 % most
        };
        let mut taken = 0;
        for _ in 0..20_000 {
            let mut union = OutlineUnion::default();
            for _ in 0..=random(3) {
                let (x, y, size) = (random(300), random(300), 5 + random(100));
                let mut points: Vec<Point> =
                    (0..3 + random(4)).map(|_| Point::new(x + random(size), y + random(size))).collect();
                push_tidy(&mut points, &mut union.raw);
            }
            if union.raw.is_empty() || !union.take_convex() {
                continue;
            }
            taken += 1;
            let short = union.result.clone();
            union.result.clear();
            union.index(false);
            assert!(union.find_crossings(false, true) && union.order_passes() && union.trace());
            assert_eq!(union.result, short, "{:?}", union.raw);
        }
        assert!(taken > 1000, "{taken}");
    }
}
