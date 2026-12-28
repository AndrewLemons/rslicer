use rslicer_primitives::{Coord, Point, Rect, Vector};

/// An edge of a ring.
#[derive(Clone, Copy)]
pub(crate) struct Edge {
    pub a: Point,
    pub b: Point,
    pub ring: u32,
}

/// Edges in buckets on a uniform grid over their bounds, with about one cell per edge.
#[derive(Default)]
pub(crate) struct Grid {
    pub edges: Vec<Edge>,
    pub bounds: Rect,
    /// Cells are squares with a side of 2^shift units.
    shift: u32,
    columns: usize,
    rows: usize,
    /// `items[starts[c]..starts[c + 1]]` are the edges near cell `c`.
    starts: Vec<u32>,
    items: Vec<u32>,
}

/// Remembers which edges a query has seen, so an edge in several cells is handled once.
#[derive(Default)]
pub(crate) struct Seen {
    last: Vec<u32>,
    query: u32,
}

impl Seen {
    /// Starts a new query over `edges` edges.
    pub fn begin(&mut self, edges: usize) {
        if self.last.len() < edges {
            self.last.resize(edges, 0);
        }
        if self.query == u32::MAX {
            self.last.fill(0);
            self.query = 0;
        }
        self.query += 1;
    }

    /// Whether this is the first time the current query sees `edge`.
    #[inline]
    pub fn is_new(&mut self, edge: u32) -> bool {
        std::mem::replace(&mut self.last[edge as usize], self.query) != self.query
    }
}

impl Grid {
    /// Bytes held for the next build.
    pub fn memory(&self) -> usize {
        self.edges.capacity() * size_of::<Edge>()
            + (self.starts.capacity() + self.items.capacity()) * size_of::<u32>()
    }

    /// Indexes `self.edges`.
    pub fn build(&mut self) {
        let edges = std::mem::take(&mut self.edges);
        self.bounds = edges.iter().flat_map(|e| [e.a, e.b]).collect();
        let size = self.bounds.size();
        self.shift = 0;
        let cells = |shift: u32| ((size.x >> shift) + 1) as u128 * ((size.y >> shift) + 1) as u128;
        while cells(self.shift) > edges.len().max(1) as u128 {
            self.shift += 1;
        }
        self.columns = ((size.x >> self.shift) + 1) as usize;
        self.rows = ((size.y >> self.shift) + 1) as usize;

        // Counting sort: count per cell, turn counts into ends, then fill each cell backward.
        let mut starts = std::mem::take(&mut self.starts);
        starts.clear();
        starts.resize(self.columns * self.rows + 1, 0);
        for e in &edges {
            self.visit(e.a, e.b, |c| starts[c] += 1);
        }
        let mut total = 0u32;
        for s in &mut starts {
            total = total.checked_add(*s).expect("region too large to index");
            *s = total;
        }
        let mut items = std::mem::take(&mut self.items);
        items.clear();
        items.resize(total as usize, 0);
        for (i, e) in edges.iter().enumerate().rev() {
            self.visit(e.a, e.b, |c| {
                starts[c] -= 1;
                items[starts[c] as usize] = i as u32;
            });
        }
        self.starts = starts;
        self.items = items;
        self.edges = edges;
    }

    pub fn cell_count(&self) -> usize {
        self.columns * self.rows
    }

    /// The cell a point within the bounds lies in.
    pub fn cell_at(&self, p: Point) -> usize {
        self.row(p.y) * self.columns + self.column(p.x)
    }

    #[inline]
    pub fn cell(&self, c: usize) -> &[u32] {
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
    pub fn visit(&self, a: Point, b: Point, mut f: impl FnMut(usize)) {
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

    /// Winding number next to `p`: a step in direction `d`, then an infinitely smaller one to its left (`side` = 1) or
    /// right (-1). Exact, by casting a ray toward +x from that symbolic point.
    pub fn winding_beside(&self, seen: &mut Seen, p: Point, d: Vector, side: i64) -> i32 {
        self.windings_beside(seen, p, d, side, u32::MAX)[0]
    }

    /// [`winding_beside`](Self::winding_beside) for the rings before `second`, and for those from there on.
    pub fn windings_beside(&self, seen: &mut Seen, p: Point, d: Vector, side: i64, second: u32) -> [i32; 2] {
        if self.edges.is_empty()
            || p.y < self.bounds.min.y
            || p.y > self.bounds.max.y
            || p.x > self.bounds.max.x
        {
            return [0; 2];
        }
        let n = d.perp() * side;
        let rises = if d.y != 0 { d.y > 0 } else { n.y > 0 };
        let above = |c: Coord| c > p.y || (c == p.y && !rises);
        let row = self.row(p.y);
        let mut windings = [0; 2];
        seen.begin(self.edges.len());
        for column in self.column(p.x)..self.columns {
            for &i in self.cell(row * self.columns + column) {
                let e = &self.edges[i as usize];
                if above(e.a.y) == above(e.b.y) || !seen.is_new(i) {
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
                    windings[usize::from(e.ring >= second)] += if upward { 1 } else { -1 };
                }
            }
        }
        windings
    }
}
