//! Sets of cells in a grid, as runs along the columns. Large solid sets take little memory that way, and growing them takes
//! time with the distance instead of its cube.

use rayon::prelude::*;

/// Neighbouring cells in a column, both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Run {
    pub column: i32,
    pub from: i32,
    pub to: i32,
}

/// Cells of one level. The runs ascend and do not touch each other.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layer(Vec<Run>);

/// Cells of all levels from the bed up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cells(Vec<Layer>);

impl Layer {
    pub fn new(mut runs: Vec<Run>) -> Self {
        runs.sort_unstable();
        runs.dedup_by(|next, last| {
            let touches = next.column == last.column && next.from <= last.to.saturating_add(1);
            if touches {
                last.to = last.to.max(next.to);
            }
            touches
        });
        runs.shrink_to_fit();
        Self(runs)
    }

    pub fn runs(&self) -> &[Run] {
        &self.0
    }

    pub fn into_runs(self) -> Vec<Run> {
        self.0
    }

    fn with(&self, other: &Self) -> Self {
        Self::new([&*self.0, &*other.0].concat())
    }

    fn common(&self, other: &Self) -> Self {
        let mut out = Vec::new();
        let (mut a, mut b) = (self.0.iter().peekable(), other.0.iter().peekable());
        while let (Some(&&x), Some(&&y)) = (a.peek(), b.peek()) {
            let (from, to) = (x.from.max(y.from), x.to.min(y.to));
            if x.column == y.column && from <= to {
                out.push(Run { column: x.column, from, to });
            }
            // The one that ends first cannot meet any more.
            if (x.column, x.to) < (y.column, y.to) {
                a.next()
            } else {
                b.next()
            };
        }
        Self(out)
    }

    fn without(&self, other: &Self) -> Self {
        let mut out = Vec::new();
        let mut holes = other.0.iter().peekable();
        for &Run { column, mut from, to } in &self.0 {
            while holes.next_if(|h| (h.column, h.to) < (column, from)).is_some() {}
            // A hole can reach into the next run too, so it stays.
            while let Some(&&hole) = holes.peek()
                && hole.column == column
                && hole.from <= to
            {
                if hole.from > from {
                    out.push(Run { column, from, to: hole.from - 1 });
                }
                from = hole.to + 1;
                if hole.to >= to {
                    break;
                }
                holes.next();
            }
            if from <= to {
                out.push(Run { column, from, to });
            }
        }
        Self(out)
    }

    /// The same cells with columns and rows exchanged.
    pub fn turned(&self) -> Self {
        let cells = |run: &Run| {
            let Run { column, from, to } = *run;
            (from..=to).map(move |row| Run { column: row, from: column, to: column })
        };
        Self::new(self.0.iter().flat_map(cells).collect())
    }
}

impl Cells {
    /// Those of as many levels from the bed up.
    pub fn levels(&self, count: usize) -> &[Layer] {
        &self.0[..count.min(self.0.len())]
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|layer| layer.0.is_empty())
    }

    pub fn common(&self, other: &Self) -> Self {
        Self(self.0.par_iter().zip(&other.0).map(|(a, b)| a.common(b)).collect())
    }

    pub fn without(&self, other: &Self) -> Self {
        Self(self.0.par_iter().zip(&other.0).map(|(a, b)| a.without(b)).collect())
    }
}

/// The cells around one, as a diamond in the plane and a block in height.
// Orca: VoxelUtils.cpp::DilationKernel
pub struct Kernel {
    size: usize,
    /// The first and the last row for each column.
    columns: Vec<Run>,
}

impl Kernel {
    pub fn new(size: usize) -> Self {
        let whole = size as i64;
        let (start, end) = (-(whole / 2), whole - whole / 2);
        // The share of the way from the middle to the rim, in whole numbers.
        let share = |v: i64| whole.pow(3) * v / if v < 0 { start } else { (end - 1).max(1) };
        let is_inside = |x: i64, y: i64| share(x) + share(y) <= whole.pow(3);
        let column = |x: i64| {
            let from = (start..=0).find(|&y| is_inside(x, y))?;
            let to = (0..end).rev().find(|&y| is_inside(x, y))?;
            Some(Run { column: x as i32, from: from as i32, to: to as i32 })
        };
        Self { size, columns: (start..end).filter_map(column).collect() }
    }

    /// The cells around those given. The first level given is the one below the bed, which the result lacks.
    pub fn dilate(&self, levels: Vec<Layer>) -> Cells {
        let count = levels.len();
        let near = |layer: Layer| {
            let mut out = Vec::new();
            for kernel in &self.columns {
                out.extend(layer.0.iter().map(|run| Run {
                    column: run.column + kernel.column,
                    from: run.from + kernel.from,
                    to: run.to + kernel.to,
                }));
                // Most of them overlap.
                if out.len() > 1 << 16 {
                    out = Layer::new(out).0;
                }
            }
            Layer::new(out)
        };
        let flat: Vec<Layer> = levels.into_par_iter().map(near).collect();
        // Every level gets those of `size` levels around it. Twice as many at each step need few steps.
        let (below, above) = ((self.size - 1) - self.size / 2, self.size / 2);
        let mut blocks: Vec<Layer> = Vec::with_capacity(below + count);
        // `blocks[i]` has as many levels as `height` from `i - below` on.
        blocks.resize(below, Layer::default());
        blocks.extend(flat);
        let join = |blocks: &[Layer], step: usize| -> Vec<Layer> {
            let from = |i: usize| match blocks.get(i + step) {
                Some(upper) => blocks[i].with(upper),
                None => blocks[i].clone(),
            };
            (0..blocks.len()).into_par_iter().map(from).collect()
        };
        debug_assert_eq!(below + above + 1, self.size);
        let mut height = 1;
        while height < self.size {
            let step = height.min(self.size - height);
            blocks = join(&blocks, step);
            height += step;
        }
        blocks.truncate(count);
        Cells(blocks.into_iter().skip(1).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Cell = [i32; 3];

    /// Cell by cell, as in the reference.
    fn plain_kernel(size: i32) -> Vec<Cell> {
        let (start, end) = (-(size / 2), size - size / 2);
        let share = |v: i32| size.pow(3) * v / if v < 0 { start } else { (end - 1).max(1) };
        let mut out = Vec::new();
        for x in start..end {
            for y in start..end {
                if share(x) + share(y) <= size.pow(3) {
                    out.extend((start..end).map(|z| [x, y, z]));
                }
            }
        }
        out
    }

    fn single(cells: &[Cell], level: i32) -> Layer {
        let on_level = cells.iter().filter(|c| c[2] == level);
        Layer::new(on_level.map(|c| Run { column: c[0], from: c[1], to: c[1] }).collect())
    }

    fn some_cells(seed: u32, count: usize) -> Vec<Cell> {
        let mut state = seed;
        let mut next = |below: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 16) % below) as i32
        };
        (0..count).map(|_| [next(12) - 6, next(12) - 6, next(9) - 1]).collect()
    }

    #[test]
    fn kernels_are_diamonds() {
        let count = |size| Kernel::new(size).columns.iter().map(|r| r.to - r.from + 1).sum::<i32>();
        // Of 2 by 2 the far corner is left out, of 3 by 3 all corners.
        assert_eq!([count(1), count(2), count(3)], [1, 3, 5]);
    }

    #[test]
    fn cells_grow_as_with_a_list_of_their_neighbours() {
        for size in 1..=9 {
            let cells = some_cells(size, 40);
            let kernel = plain_kernel(size as i32);
            let mut plain = Vec::new();
            for c in &cells {
                plain.extend(kernel.iter().map(|k| [c[0] + k[0], c[1] + k[1], c[2] + k[2]]));
            }
            let grown = Kernel::new(size as usize).dilate((-1..8).map(|z| single(&cells, z)).collect());
            let wanted: Vec<Layer> = (0..8).map(|z| single(&plain, z)).collect();
            assert_eq!(grown.0, wanted, "size {size}");
        }
    }

    #[test]
    fn sets_are_cut() {
        for seed in 0..20 {
            let (a, b) = (some_cells(seed, 400), some_cells(seed + 100, 300));
            for level in 0..8 {
                let (x, y) = (single(&a, level), single(&b, level));
                let is_in_b = |c: &&Cell| b.contains(c);
                let common: Vec<Cell> = a.iter().filter(is_in_b).copied().collect();
                let rest: Vec<Cell> = a.iter().filter(|c| !is_in_b(c)).copied().collect();
                assert_eq!(x.common(&y), single(&common, level));
                assert_eq!(x.without(&y), single(&rest, level));
                assert_eq!(x.turned().turned(), x);
            }
        }
    }

    #[test]
    fn large_distances_are_cheap() {
        let start = std::time::Instant::now();
        let levels = vec![Layer::new(vec![Run { column: 0, from: 0, to: 0 }]); 50];
        let grown = Kernel::new(1000).dilate(levels);
        assert_eq!(grown.0.len(), 49);
        assert!(grown.0.iter().all(|layer| layer.0.len() == 1000));
        assert!(start.elapsed().as_secs() < 5);
    }
}
