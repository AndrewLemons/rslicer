use rslicer_primitives::{Coord, Point, Rect, Vector};

use crate::boolean::{FillRule, clamped};

/// Cuts lines by a region.
///
/// Unlike a polygon boolean, each line is handled on its own: pieces come out in the order and direction of their source
/// line, crossing lines do not split each other, and every end says where on the source it lies. That is enough to carry
/// widths, heights or source ids over to the pieces, so points need no payload.
///
/// The region is indexed once and can then cut any number of lines. All decisions are exact; only the new end points are
/// rounded to the grid.
pub struct PathClipper {
    fill: FillRule,
    edges: Vec<Edge>,
    grid: Grid,
    scratch: Scratch,
}

/// Which part of a line to keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Keep {
    /// What lies in the interior of the region. Stretches along its boundary are not inside.
    Inside,
    /// The rest, including stretches along the boundary.
    Outside,
}

/// Pieces of clipped lines, in flat buffers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pieces {
    points: Vec<Point>,
    pieces: Vec<Piece>,
}

/// One connected piece of a source line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    /// Index of the source line in the call.
    pub path: u32,
    /// The piece is a whole closed line that was never cut. Its first point is not repeated.
    pub closed: bool,
    pub start: Cut,
    /// For a piece of a closed line that runs through the line's first point, `end` lies before `start`.
    pub end: Cut,
    first_point: u32,
    end_point: u32,
}

/// Where a piece begins or ends on its source line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut {
    /// The source segment, which runs from point `segment` to the next one.
    pub segment: u32,
    /// Position on that segment, from 0 to 1.
    pub t: f64,
    /// The ring of the region that made the cut, counted in the order given to [`PathClipper::new`]. `None` where the
    /// source line itself ends without touching a ring.
    pub ring: Option<u32>,
}

#[derive(Clone, Copy)]
struct Edge {
    a: Point,
    b: Point,
    ring: u32,
}

#[derive(Default)]
struct Scratch {
    /// Last query that saw each edge, so an edge in several cells is tested once.
    seen: Vec<u32>,
    query: u32,
    events: Vec<Event>,
}

/// A region edge that crosses the current segment.
#[derive(Clone, Copy)]
struct Event {
    t: f64,
    /// Change of the winding numbers beside the segment.
    delta: Sides,
    ring: u32,
}

/// Winding numbers immediately left and right of a segment. They differ exactly where it runs along region edges.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sides {
    left: i32,
    right: i32,
}

/// Buckets of edges on a uniform grid over the region's bounds, with about one cell per edge.
struct Grid {
    bounds: Rect,
    /// Cells are squares with a side of 2^shift units.
    shift: u32,
    columns: usize,
    rows: usize,
    /// `items[starts[c]..starts[c + 1]]` are the edges near cell `c`.
    starts: Vec<u32>,
    items: Vec<u32>,
}

impl Pieces {
    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// Each piece with its points.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Piece, &[Point])> + Clone {
        self.pieces.iter().map(|p| (p, &self.points[p.first_point as usize..p.end_point as usize]))
    }

    /// Empties the buffers, keeping their memory.
    pub fn clear(&mut self) {
        self.points.clear();
        self.pieces.clear();
    }

    fn begin(&mut self, path: u32, at: Point, start: Cut) {
        let first_point = self.points.len() as u32;
        self.points.push(at);
        self.pieces.push(Piece {
            path,
            closed: false,
            start,
            end: start,
            first_point,
            end_point: first_point,
        });
    }

    fn extend(&mut self, to: Point) {
        if self.points.last() != Some(&to) {
            self.points.push(to);
        }
    }

    fn end(&mut self, end: Cut) {
        let end_point = u32::try_from(self.points.len()).expect("more than 4 billion points");
        let piece = self.pieces.last_mut().expect("a piece was begun");
        piece.end = end;
        piece.end_point = end_point;
    }

    /// Joins the last piece to the piece at index `first`, which continues it across the first point of a closed line.
    fn join_seam(&mut self, first: usize) {
        if first + 1 == self.pieces.len() {
            self.points.pop();
            let piece = &mut self.pieces[first];
            piece.closed = true;
            piece.end_point -= 1;
            return;
        }
        let head = self.pieces.remove(first);
        let range = head.first_point as usize..head.end_point as usize;
        self.points.extend_from_within(range.start + 1..range.end);
        self.points.drain(range.clone());
        for piece in &mut self.pieces[first..] {
            piece.first_point -= range.len() as u32;
            piece.end_point -= range.len() as u32;
        }
        self.end(head.end);
    }
}

impl PathClipper {
    /// Prepares a region for clipping. Rings may overlap and self-intersect; `fill` decides what is inside.
    pub fn new<'a>(fill: FillRule, rings: impl IntoIterator<Item = &'a [Point]>) -> Self {
        let mut edges = Vec::new();
        for (i, ring) in rings.into_iter().enumerate() {
            let Some(&last) = ring.last() else { continue };
            let mut a = clamped(last);
            for &b in ring {
                let b = clamped(b);
                if a != b {
                    edges.push(Edge { a, b, ring: i as u32 });
                }
                a = b;
            }
        }
        let grid = Grid::new(&edges);
        let scratch = Scratch { seen: vec![0; edges.len()], ..Scratch::default() };
        Self { fill, edges, grid, scratch }
    }

    /// Clips open lines and replaces the contents of `out` with the pieces.
    pub fn clip_lines<'a>(
        &mut self,
        lines: impl IntoIterator<Item = &'a [Point]>,
        keep: Keep,
        out: &mut Pieces,
    ) {
        out.clear();
        for (i, line) in lines.into_iter().enumerate() {
            self.clip(i as u32, line, false, keep, out);
        }
    }

    /// Clips closed lines, given without repeating the first point, and replaces the contents of `out` with the pieces.
    pub fn clip_loops<'a>(
        &mut self,
        loops: impl IntoIterator<Item = &'a [Point]>,
        keep: Keep,
        out: &mut Pieces,
    ) {
        out.clear();
        for (i, line) in loops.into_iter().enumerate() {
            self.clip(i as u32, line, true, keep, out);
        }
    }

    fn clip(&mut self, path: u32, line: &[Point], closed: bool, keep: Keep, out: &mut Pieces) {
        let segments = if closed { line.len() } else { line.len().saturating_sub(1) };
        let first_piece = out.len();
        let mut is_open = false;
        // Winding at the current vertex, if no edge passes through it.
        let mut winding: Option<i32> = None;
        // The ring touched at the current vertex, or `None` if not known yet.
        let mut touched: Option<Option<u32>> = None;
        let mut last_cut = Cut { segment: 0, t: 0.0, ring: None };

        for segment in 0..segments {
            let a = clamped(line[segment]);
            let b = clamped(line[if segment + 1 == line.len() { 0 } else { segment + 1 }]);
            if a == b {
                continue;
            }
            let mut sides = match winding {
                Some(w) => Sides { left: w, right: w },
                None => {
                    Sides { left: self.winding_beside(a, b - a, 1), right: self.winding_beside(a, b - a, -1) }
                }
            };
            let touched_at_b = self.scratch.find_crossings(&self.grid, &self.edges, a, b);

            let cut = |t: f64, ring: Option<u32>| Cut { segment: segment as u32, t, ring };
            let mut from = (a, cut(0.0, None));
            let mut events = self.scratch.events.as_slice();
            loop {
                // The stretch from `from` to the next crossing.
                let to = match events.first() {
                    Some(e) => (a.lerp(b, e.t), cut(e.t, Some(e.ring))),
                    None => (b, cut(1.0, touched_at_b)),
                };
                // Stretches that vanish in rounding neither make a piece nor interrupt one.
                if from.0 != to.0 {
                    let inside = self.fill.is_filled(sides.left) && self.fill.is_filled(sides.right);
                    if inside == (keep == Keep::Inside) {
                        if !is_open {
                            is_open = true;
                            let mut start = from.1;
                            if start.t == 0.0 {
                                start.ring = touched.unwrap_or_else(|| ring_at(&self.grid, &self.edges, a));
                            }
                            out.begin(path, from.0, start);
                        }
                    } else if is_open {
                        is_open = false;
                        out.extend(from.0);
                        out.end(if from.1.t == 0.0 { last_cut } else { from.1 });
                    }
                }
                let Some(first) = events.first() else {
                    last_cut = to.1;
                    break;
                };
                from = to;
                while let Some(e) = events.first().filter(|e| e.t == first.t) {
                    sides.left += e.delta.left;
                    sides.right += e.delta.right;
                    events = &events[1..];
                }
            }
            if is_open {
                out.extend(b);
            }
            touched = Some(touched_at_b);
            winding = if touched_at_b.is_none() { Some(sides.left) } else { None };
        }

        if is_open {
            out.end(last_cut);
            let runs_through_seam = out.pieces.get(first_piece).is_some_and(|p| {
                let first = p.first_point as usize;
                Some(&out.points[first]) == out.points.last() && out.points.len() > first + 1
            });
            if closed && runs_through_seam && starts_loop(line, out.pieces[first_piece].start.segment) {
                out.join_seam(first_piece);
            }
        }
    }

    /// Winding number next to `p`: a step in direction `d`, then an infinitely smaller one to its left (`side` = 1) or
    /// right (-1). Exact, by casting a ray towards +x from that symbolic point.
    fn winding_beside(&mut self, p: Point, d: Vector, side: i64) -> i32 {
        let grid = &self.grid;
        if self.edges.is_empty()
            || p.y < grid.bounds.min.y
            || p.y > grid.bounds.max.y
            || p.x > grid.bounds.max.x
        {
            return 0;
        }
        let n = d.perp() * side;
        let rises = if d.y != 0 { d.y > 0 } else { n.y > 0 };
        let above = |c: Coord| c > p.y || (c == p.y && !rises);
        let row = grid.row(p.y);
        let mut winding = 0;
        let query = self.scratch.next_query();
        for column in grid.column(p.x)..grid.columns {
            for &i in grid.cell(row * grid.columns + column) {
                let e = self.edges[i as usize];
                if above(e.a.y) == above(e.b.y)
                    || std::mem::replace(&mut self.scratch.seen[i as usize], query) == query
                {
                    continue;
                }
                let along = e.b - e.a;
                let mut turn = along.cross(p - e.a);
                if turn == 0 {
                    turn = along.cross(d);
                }
                if turn == 0 {
                    turn = along.cross(n);
                }
                let upward = above(e.b.y);
                if upward == (turn > 0) {
                    winding += if upward { 1 } else { -1 };
                }
            }
        }
        winding
    }
}

/// Whether only repeats of the first point come before segment `start`.
fn starts_loop(line: &[Point], start: u32) -> bool {
    line[..start as usize].iter().all(|p| *p == line[start as usize])
}

fn on_edge(e: &Edge, p: Point) -> bool {
    Rect::new(e.a, e.b).contains(p) && (e.b - e.a).cross(p - e.a) == 0
}

fn ring_at(grid: &Grid, edges: &[Edge], p: Point) -> Option<u32> {
    if !grid.bounds.contains(p) {
        return None;
    }
    let cell = grid.row(p.y) * grid.columns + grid.column(p.x);
    grid.cell(cell).iter().map(|&i| &edges[i as usize]).find(|e| on_edge(e, p)).map(|e| e.ring)
}

impl Scratch {
    fn next_query(&mut self) -> u32 {
        if self.query == u32::MAX {
            self.seen.fill(0);
            self.query = 0;
        }
        self.query += 1;
        self.query
    }

    /// Collects the edges that cross the open segment `ab`, sorted along it. Returns a ring that passes through `b`.
    ///
    /// Crossings are counted for two copies of the segment shifted infinitely little to its left and right. An edge that
    /// ends on the segment then crosses one copy or neither, and an edge along the segment crosses none, so touching and
    /// overlapping need no special cases.
    fn find_crossings(&mut self, grid: &Grid, edges: &[Edge], a: Point, b: Point) -> Option<u32> {
        self.events.clear();
        let query = self.next_query();
        let d = b - a;
        let bounds = Rect::new(a, b);
        let mut touched_at_b = None;
        grid.visit(a, b, |cell| {
            for &i in grid.cell(cell) {
                if std::mem::replace(&mut self.seen[i as usize], query) == query {
                    continue;
                }
                let e = &edges[i as usize];
                if !bounds.intersects(Rect::new(e.a, e.b)) {
                    continue;
                }
                let (side_a, side_b) = (d.cross(e.a - a), d.cross(e.b - a));
                if (side_a > 0 && side_b > 0) || (side_a < 0 && side_b < 0) {
                    continue;
                }
                if touched_at_b.is_none() && on_edge(e, b) {
                    touched_at_b = Some(e.ring);
                }
                // An edge that heads to the left has the lower winding number ahead of it.
                let delta = Sides {
                    left: (side_a > 0) as i32 - (side_b > 0) as i32,
                    right: (side_a >= 0) as i32 - (side_b >= 0) as i32,
                };
                if delta == Sides::default() {
                    continue;
                }
                let along = e.b - e.a;
                let (num, den) = ((e.a - a).cross(along), d.cross(along));
                let (num, den) = if den < 0 { (-num, -den) } else { (num, den) };
                if num > 0 && num < den {
                    self.events.push(Event { t: num as f64 / den as f64, delta, ring: e.ring });
                }
            }
        });
        self.events.sort_unstable_by(|x, y| x.t.total_cmp(&y.t).then(x.ring.cmp(&y.ring)));
        touched_at_b
    }
}

impl Grid {
    fn new(edges: &[Edge]) -> Self {
        let bounds: Rect = edges.iter().flat_map(|e| [e.a, e.b]).collect();
        let size = bounds.size();
        let mut shift = 0;
        let cells = |shift: u32| ((size.x >> shift) + 1) as u128 * ((size.y >> shift) + 1) as u128;
        while cells(shift) > edges.len().max(1) as u128 {
            shift += 1;
        }
        let (columns, rows) = (((size.x >> shift) + 1) as usize, ((size.y >> shift) + 1) as usize);
        let mut grid =
            Self { bounds, shift, columns, rows, starts: vec![0; columns * rows + 1], items: Vec::new() };

        // Counting sort: count per cell, turn counts into ends, then fill each cell backwards.
        let mut starts = std::mem::take(&mut grid.starts);
        for e in edges {
            grid.visit(e.a, e.b, |c| starts[c] += 1);
        }
        let mut total = 0u32;
        for s in &mut starts {
            total = total.checked_add(*s).expect("region too large to index");
            *s = total;
        }
        let mut items = vec![0; total as usize];
        for (i, e) in edges.iter().enumerate().rev() {
            grid.visit(e.a, e.b, |c| {
                starts[c] -= 1;
                items[starts[c] as usize] = i as u32;
            });
        }
        grid.starts = starts;
        grid.items = items;
        grid
    }

    #[inline]
    fn cell(&self, c: usize) -> &[u32] {
        &self.items[self.starts[c] as usize..self.starts[c + 1] as usize]
    }

    #[inline]
    fn column(&self, x: Coord) -> usize {
        ((x as i64 - self.bounds.min.x as i64).max(0) >> self.shift).min(self.columns as i64 - 1) as usize
    }

    #[inline]
    fn row(&self, y: Coord) -> usize {
        ((y as i64 - self.bounds.min.y as i64).max(0) >> self.shift).min(self.rows as i64 - 1) as usize
    }

    /// Calls `f` once for every cell the segment passes through or comes within a unit of.
    fn visit(&self, a: Point, b: Point, mut f: impl FnMut(usize)) {
        let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
        let bounds = self.bounds;
        if b.y < bounds.min.y
            || a.y > bounds.max.y
            || a.x.max(b.x) < bounds.min.x
            || a.x.min(b.x) > bounds.max.x
        {
            return;
        }
        let (low, high) = (a.x.min(b.x), a.x.max(b.x));
        let (first, last) = (self.row(a.y), self.row(b.y));
        if first == last {
            let base = first * self.columns;
            (self.column(low)..=self.column(high)).for_each(|c| f(base + c));
            return;
        }
        let slope = (b.x as f64 - a.x as f64) / (b.y as f64 - a.y as f64);
        let x_at = |y: i64| a.x as f64 + (y - a.y as i64) as f64 * slope;
        for row in first..=last {
            let bottom = bounds.min.y as i64 + ((row as i64) << self.shift);
            let x0 = x_at(bottom.max(a.y as i64));
            let x1 = x_at((bottom + (1 << self.shift)).min(b.y as i64));
            // The casts saturate, and a unit of slack covers the rounding.
            let from = ((x0.min(x1) - 1.0).floor() as Coord).max(low);
            let to = ((x0.max(x1) + 1.0).ceil() as Coord).min(high);
            if to < bounds.min.x || from > bounds.max.x {
                continue;
            }
            let base = row * self.columns;
            (self.column(from)..=self.column(to)).for_each(|c| f(base + c));
        }
    }
}
