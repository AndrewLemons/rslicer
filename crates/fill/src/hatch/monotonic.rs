//! Lines printed strictly from one side to the other, so that a surface reflects light evenly.
//!
//! Neighbouring lines form [`Block`]s that can be printed in one zigzag. A block has to wait for all blocks to its left. An
//! ant colony looks for the order and the starting corners with the least travel.

use std::collections::HashMap;

use rslicer_geometry::{Point, Vector};

use super::{HIGH, Hatch, LOW, NONE, Outlines, Side, end_hatch_line};
use crate::lines::Lines;
use crate::random::Random;
use crate::scan::Scan;

/// Strokes on one line that are joined along the outline, printed as one.
struct Run {
    first: u32,
    last: u32,
    /// The runs it touches on the next lines, from the lowest to the highest.
    beside: [Option<(u32, u32)>; 2],
}

/// Runs on successive lines, where each touches only the one before and after.
struct Block {
    runs: Vec<u32>,
    /// Length of the joints when starting at the bottom left or at the top left, less that of the better of the two.
    lengths: [f32; 2],
    waits_for: Vec<u32>,
    next: Vec<u32>,
}

impl Block {
    /// Whether the last run ends at the top, for a block started at the top or not.
    fn ends_high(&self, starts_high: bool) -> bool {
        starts_high != (self.runs.len() % 2 == 1)
    }
}

/// A block and whether to start at its top.
type Visit = (u32, bool);

/// What [`Hatch::walk`] comes across.
enum Move {
    /// Starts a line at the outer end of a stroke.
    Start(u32, usize),
    /// Goes to the inner end of a stroke.
    Reach(u32, usize),
    /// Follows the outline from the end of a stroke to the next stroke on the same line.
    Around(u32, Side),
    /// Follows the outline to the next line.
    Turn(u32, Side),
    /// Finishes the line at the outer end of a stroke.
    Finish(u32, usize),
}

impl Hatch {
    // Orca: FillRectilinear.cpp::fill_surface_by_lines with monotonic_infill
    pub fn monotonic(&mut self, outlines: &Outlines, scan: Scan, connect: bool, out: &mut Lines) {
        self.cut(outlines, scan, connect, true);
        let runs = self.runs();
        let mut blocks = blocks(&runs);
        if blocks.is_empty() {
            return;
        }
        for block in &mut blocks {
            let lengths = [false, true].map(|high| self.joints(&runs, block, high));
            let best = lengths[0].min(lengths[1]);
            block.lengths = lengths.map(|l| l - best);
        }
        let order = Colony::new(self, &runs, &blocks).order();
        self.emit(&runs, &blocks, &order, out);
    }

    // Orca: FillRectilinear.cpp::end_of_vertical_run, left_overlap, right_overlap
    fn runs(&self) -> Vec<Run> {
        let mut runs: Vec<Run> = Vec::new();
        let mut run_of = Vec::with_capacity(self.strokes.len());
        for stroke in 0..self.strokes.len() as u32 {
            let joined = self.connect && stroke > 0 && self.along(stroke, LOW).is_some();
            match runs.last_mut().filter(|_| joined) {
                Some(run) => run.last = stroke,
                None => runs.push(Run { first: stroke, last: stroke, beside: [None; 2] }),
            }
            run_of.push(runs.len() as u32 - 1);
        }
        for run in &mut runs {
            let line = self.strokes[run.first as usize].line;
            let rank = |stroke: u32, end| {
                self.crossings[self.strokes[stroke as usize].inner[end] as usize].rank as usize
            };
            let crossings = &self.inner.of(line as usize)[rank(run.first, LOW)..=rank(run.last, HIGH)];
            run.beside = [Side::Left, Side::Right].map(|side| {
                let touched = |&(_, crossing): &(f64, u32)| {
                    let to = self.neighbor(crossing, side)?;
                    let stroke = self.stroke_of[to as usize];
                    (self.crossings[to as usize].line != line && stroke != NONE)
                        .then(|| run_of[stroke as usize])
                };
                let lowest = crossings.iter().find_map(touched)?;
                let highest = crossings.iter().rev().find_map(touched)?;
                Some((lowest.min(highest), lowest.max(highest)))
            });
        }
        runs
    }

    /// Goes through a block in a zigzag. Whoever calls connects the first and the last end to the blocks around.
    // Orca: FillRectilinear.cpp::polylines_from_paths, montonous_region_path_length
    fn walk(&self, runs: &[Run], block: &Block, starts_high: bool, mut visit: impl FnMut(Move)) {
        let mut high = starts_high;
        for (i, &run) in block.runs.iter().enumerate() {
            let run = &runs[run as usize];
            let (mut stroke, last, end) =
                if high { (run.last, run.first, LOW) } else { (run.first, run.last, HIGH) };
            loop {
                visit(Move::Reach(stroke, end));
                if stroke == last {
                    break;
                }
                let (next, side) = self.along(stroke, end).expect("the strokes of a run are joined");
                visit(Move::Around(self.strokes[stroke as usize].inner[end], side));
                stroke = next;
            }
            let Some(&next) = block.runs.get(i + 1) else { return };
            let next = &runs[next as usize];
            let start = if end == HIGH { next.last } else { next.first };
            if self.beside(stroke, end, Side::Right) == Some((start, end)) {
                visit(Move::Turn(self.strokes[stroke as usize].inner[end], Side::Right));
            } else {
                visit(Move::Finish(stroke, end));
                visit(Move::Start(start, end));
            }
            high = !high;
        }
    }

    /// Length in mm of what joins the lines of a block. A joint that extrudes counts half.
    fn joints(&self, runs: &[Run], block: &Block, starts_high: bool) -> f32 {
        let mut length = 0.0;
        let mut at = Point::ZERO;
        self.walk(runs, block, starts_high, |step| match step {
            Move::Turn(crossing, side) => length += 0.5 * self.length_to(crossing, side),
            Move::Finish(stroke, end) => at = self.outer_point(stroke, end),
            Move::Start(stroke, end) => length += at.distance(self.outer_point(stroke, end)),
            Move::Reach(..) | Move::Around(..) => {}
        });
        (length / rslicer_geometry::UNITS_PER_MM) as f32
    }

    /// The stroke and end at the left or right end of a block.
    fn corner(&self, runs: &[Run], block: &Block, starts_high: bool, side: Side) -> (u32, usize) {
        let (run, high) = match side {
            Side::Left => (block.runs[0], starts_high),
            Side::Right => (block.runs[block.runs.len() - 1], block.ends_high(starts_high)),
        };
        let run = &runs[run as usize];
        if high { (run.last, HIGH) } else { (run.first, LOW) }
    }

    fn emit(&self, runs: &[Run], blocks: &[Block], order: &[Visit], out: &mut Lines) {
        let rings: Vec<&[Point]> = self.outline.rings().map(|r| &**r).collect();
        let first_line = out.len();
        let mut last: Option<(u32, usize)> = None;
        for &(block, high) in order {
            let block = &blocks[block as usize];
            let start = self.corner(runs, block, high, Side::Left);
            if let Some((stroke, end)) = last {
                if self.beside(stroke, end, Side::Right) == Some(start) {
                    self.follow(&rings, self.strokes[stroke as usize].inner[end], Side::Right, out);
                } else {
                    out.replace_last(self.outer_point(stroke, end));
                    finish(out, first_line);
                    last = None;
                }
            }
            if last.is_none() {
                out.push_point(self.outer_point(start.0, start.1));
            }
            self.walk(runs, block, high, |step| match step {
                Move::Reach(stroke, end) => {
                    out.push_point(self.inner_point(self.strokes[stroke as usize].inner[end]))
                }
                Move::Around(crossing, side) | Move::Turn(crossing, side) => {
                    self.follow(&rings, crossing, side, out)
                }
                Move::Finish(stroke, end) => {
                    out.replace_last(self.outer_point(stroke, end));
                    finish(out, first_line);
                }
                Move::Start(stroke, end) => out.push_point(self.outer_point(stroke, end)),
            });
            last = Some(self.corner(runs, block, high, Side::Right));
        }
        if let Some((stroke, end)) = last {
            out.replace_last(self.outer_point(stroke, end));
            finish(out, first_line);
        }
    }
}

/// Finishes a line. If it starts where the last one ended, the two become one.
fn finish(out: &mut Lines, first_line: usize) {
    let near = |a: Point, b: Point| {
        let Vector { x, y } = a - b;
        x.abs() < i64::from(super::EPSILON) && y.abs() < i64::from(super::EPSILON)
    };
    let count = out.len();
    if count > first_line
        && let (Some(&first), Some(&last)) = (out.open().first(), out.get(count - 1).last())
        && near(first, last)
        && out.open().len() > 1
    {
        out.reopen();
    }
    end_hatch_line(out);
}

// Orca: FillRectilinear.cpp::generate_montonous_regions, connect_monotonic_regions
fn blocks(runs: &[Run]) -> Vec<Block> {
    let only = |run: u32, side: Side| match runs[run as usize].beside[side as usize] {
        Some((a, b)) if a == b => Some(a),
        _ => None,
    };
    let mut blocks: Vec<Block> = Vec::new();
    let mut block_of = vec![NONE; runs.len()];
    for first in 0..runs.len() as u32 {
        if block_of[first as usize] != NONE {
            continue;
        }
        let mut own = vec![first];
        let mut run = first;
        while let Some(next) = only(run, Side::Right)
            && only(next, Side::Left) == Some(run)
            && block_of[next as usize] == NONE
        {
            own.push(next);
            run = next;
        }
        own.iter().for_each(|&run| block_of[run as usize] = blocks.len() as u32);
        blocks.push(Block { runs: own, lengths: [0.0; 2], waits_for: Vec::new(), next: Vec::new() });
    }
    // One of two runs can touch the other without being touched back, if that has a hole there.
    let mut order: Vec<(u32, u32)> = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        let i = i as u32;
        let ends = [(block.runs[0], Side::Left), (block.runs[block.runs.len() - 1], Side::Right)];
        for (run, side) in ends {
            let Some((lowest, highest)) = runs[run as usize].beside[side as usize] else { continue };
            for other in (lowest..=highest).map(|run| block_of[run as usize]) {
                order.push(if side == Side::Left { (other, i) } else { (i, other) });
            }
        }
    }
    order.sort_unstable();
    order.dedup();
    for (before, after) in order.into_iter().filter(|(a, b)| a != b) {
        blocks[before as usize].next.push(after);
        blocks[after as usize].waits_for.push(before);
    }
    break_circles(&mut blocks);
    blocks
}

/// Lets the first of blocks that wait for each other go ahead. Touching on one side only can lead to that.
fn break_circles(blocks: &mut [Block]) {
    let mut waiting: Vec<usize> = blocks.iter().map(|b| b.waits_for.len()).collect();
    let mut done = vec![false; blocks.len()];
    let mut ready: Vec<usize> = (0..blocks.len()).filter(|&b| waiting[b] == 0).collect();
    let mut stuck = 0;
    loop {
        while let Some(block) = ready.pop() {
            done[block] = true;
            for &next in &blocks[block].next {
                let next = next as usize;
                waiting[next] = waiting[next].saturating_sub(1);
                if waiting[next] == 0 && !done[next] {
                    ready.push(next);
                }
            }
        }
        while stuck < done.len() && done[stuck] {
            stuck += 1;
        }
        if stuck == done.len() {
            return;
        }
        let (early, late): (Vec<u32>, Vec<u32>) =
            std::mem::take(&mut blocks[stuck].waits_for).into_iter().partition(|&b| done[b as usize]);
        blocks[stuck].waits_for = early;
        for before in late {
            blocks[before as usize].next.retain(|&b| b as usize != stuck);
        }
        ready.push(stuck);
    }
}

/// Where a block begins and ends if it is started at the bottom or at the top.
struct Ends {
    start: Point,
    end: Point,
    /// The visit that the outline leads to from the end, and how far that is in mm.
    beside: Option<(Visit, f32)>,
}

/// A link that was part of the best way so far.
struct Trail {
    to: Visit,
    pheromone: f32,
    /// The next trail from the same visit, or [`NONE`].
    next: u32,
}

/// Ant colony optimisation: many random walks, where links of short walks become more likely.
///
/// A plate with thousands of holes has as many blocks, and a table of all links between them would take gigabytes. But
/// lengths are quick to compute, and pheromone only builds up on the few links that were part of a best way.
// Orca: FillRectilinear.cpp::chain_monotonic_regions
struct Colony<'a> {
    blocks: &'a [Block],
    /// By block, two for each.
    ends: Vec<Ends>,
    trails: Vec<Trail>,
    /// The first trail from each visit, or [`NONE`].
    first_trail: Vec<u32>,
    /// What every other link has.
    pheromone: f32,
    /// Blocks that wait for no other, from left to right.
    starts: Vec<u32>,
    waiting: Vec<u32>,
    ready: Vec<u32>,
    choices: Vec<(Visit, f32)>,
    /// Links weighed so far.
    looks: usize,
}

fn slot((block, high): Visit) -> usize {
    2 * block as usize + usize::from(high)
}

impl<'a> Colony<'a> {
    const ROUNDS: usize = 25;
    const ROUNDS_WITHOUT_CHANGE: usize = 8;
    const ANTS: usize = 10;
    const EVAPORATION: f32 = 0.1;
    const DIVERSIFICATION: f32 = 0.1;
    const TAKE_BEST: f32 = 0.9;
    /// No more ants after so many links were weighed. That is enough for all of them up to about 1000 blocks. With more they
    /// find little that the first walk does not have.
    const LOOKS: usize = 1 << 21;
    /// Blocks that wait for nothing are considered from left to right, so many at a time.
    const MOST_READY: usize = 1024;

    fn new(hatch: &Hatch, runs: &[Run], blocks: &'a [Block]) -> Self {
        let visits = || (0..blocks.len() as u32).flat_map(|block| [(block, false), (block, true)]);
        let corner = |(block, high): Visit, side| hatch.corner(runs, &blocks[block as usize], high, side);
        let crossing = |(stroke, end): (u32, usize)| hatch.strokes[stroke as usize].inner[end];
        // The stroke and end where each visit starts.
        let start_of: HashMap<(u32, usize), Visit> = visits().map(|v| (corner(v, Side::Left), v)).collect();
        let ends = visits().map(|visit| {
            let (start, end) = (corner(visit, Side::Left), corner(visit, Side::Right));
            let beside = hatch.beside(end.0, end.1, Side::Right).and_then(|next| {
                let length = hatch.length_to(crossing(end), Side::Right);
                Some((*start_of.get(&next)?, (length / rslicer_geometry::UNITS_PER_MM) as f32))
            });
            Ends { start: hatch.inner_point(crossing(start)), end: hatch.inner_point(crossing(end)), beside }
        });
        Self {
            blocks,
            ends: ends.collect(),
            trails: Vec::new(),
            first_trail: vec![NONE; 2 * blocks.len()],
            pheromone: 0.5,
            starts: (0..blocks.len() as u32).filter(|&b| blocks[b as usize].waits_for.is_empty()).collect(),
            waiting: Vec::new(),
            ready: Vec::new(),
            choices: Vec::new(),
            looks: 0,
        }
    }

    /// Length of a link in mm.
    fn length(&self, from: Visit, to: Visit) -> f32 {
        let from = &self.ends[slot(from)];
        match from.beside {
            Some((next, length)) if next == to => length,
            _ => (from.end.distance(self.ends[slot(to)].start) / rslicer_geometry::UNITS_PER_MM) as f32,
        }
    }

    fn trail(&self, from: Visit, to: Visit) -> Option<usize> {
        let mut at = self.first_trail[slot(from)];
        while let Some(trail) = self.trails.get(at as usize) {
            if trail.to == to {
                return Some(at as usize);
            }
            at = trail.next;
        }
        None
    }

    /// Moves the pheromone of a link towards `goal`.
    fn mark(&mut self, from: Visit, to: Visit, goal: f32, by: f32) {
        let at = self.trail(from, to).unwrap_or_else(|| {
            let first = &mut self.first_trail[slot(from)];
            self.trails.push(Trail { to, pheromone: self.pheromone, next: *first });
            *first = self.trails.len() as u32 - 1;
            self.trails.len() - 1
        });
        let pheromone = &mut self.trails[at].pheromone;
        *pheromone += by * (goal - *pheromone);
    }

    fn total(&self, path: &[Visit]) -> f32 {
        let own: f32 =
            path.iter().map(|&(block, high)| self.blocks[block as usize].lengths[usize::from(high)]).sum();
        own + path.windows(2).map(|pair| self.length(pair[0], pair[1])).sum::<f32>()
    }

    /// Walks through all blocks. Blocks that just became free go first, or else any that is free.
    fn walk(
        &mut self,
        first: usize,
        high: bool,
        mut choose: impl FnMut(&[(Visit, f32)]) -> usize,
        path: &mut Vec<Visit>,
    ) {
        path.clear();
        self.waiting.clear();
        self.waiting.extend(self.blocks.iter().map(|b| b.waits_for.len() as u32));
        self.ready.clear();
        let mut offered = self.starts.len().min(Self::MOST_READY);
        self.ready.extend(&self.starts[..offered]);
        let mut at = (self.ready.swap_remove(first), high);
        path.push(at);
        while path.len() < self.blocks.len() {
            let blocks = self.blocks;
            let mut choices = std::mem::take(&mut self.choices);
            choices.clear();
            for &next in &blocks[at.0 as usize].next {
                self.waiting[next as usize] -= 1;
                if self.waiting[next as usize] == 0 {
                    choices.extend([((next, false), 0.0), ((next, true), 0.0)]);
                }
            }
            let direct = choices.len();
            if direct == 0 {
                while offered < self.starts.len() && self.ready.len() < Self::MOST_READY {
                    self.ready.push(self.starts[offered]);
                    offered += 1;
                }
                choices.extend(self.ready.iter().flat_map(|&b| [((b, false), 0.0), ((b, true), 0.0)]));
            }
            for (to, weight) in &mut choices {
                let visibility = 1.0 / (self.length(at, *to) + 1e-4);
                let pheromone = self.trail(at, *to).map_or(self.pheromone, |t| self.trails[t].pheromone);
                *weight = pheromone * visibility * visibility;
            }
            self.looks += choices.len();
            let taken = choices[choose(&choices)].0;
            if direct == 0 {
                let slot = self.ready.iter().position(|&b| b == taken.0).expect("it was chosen from these");
                self.ready.swap_remove(slot);
            } else {
                self.ready.extend(choices.iter().step_by(2).map(|((b, _), _)| *b).filter(|&b| b != taken.0));
            }
            self.choices = choices;
            at = taken;
            path.push(at);
        }
    }

    fn order(mut self) -> Vec<Visit> {
        let blocks = self.blocks;
        if let [only] = blocks {
            return vec![(0, only.lengths[1] < only.lengths[0])];
        }
        let starts = self.starts.len().min(Self::MOST_READY);
        let nearest = |choices: &[(Visit, f32)]| {
            let mut best = 0;
            for i in 1..choices.len() {
                if choices[i].1 > choices[best].1 {
                    best = i;
                }
            }
            best
        };
        let mut path = Vec::with_capacity(blocks.len());
        self.walk(starts - 1, false, nearest, &mut path);
        let mut best_length = self.total(&path);
        let mut best = path.clone();
        let deposit = 0.1 / best_length.max(1e-4);
        self.pheromone = deposit;

        let mut random = Random::new(blocks.len() as u64);
        let mut unchanged = 0;
        'rounds: for _ in 0..Self::ROUNDS {
            let mut improved = false;
            for _ in 0..Self::ANTS.min(blocks.len()) {
                if self.looks > Self::LOOKS {
                    break 'rounds;
                }
                let (first, high) = (random.below(starts), random.unit() < 0.5);
                let choose = |choices: &[(Visit, f32)]| {
                    if random.unit() < Self::TAKE_BEST {
                        return nearest(choices);
                    }
                    let mut rest = random.unit() * choices.iter().map(|c| c.1).sum::<f32>();
                    let hit = choices.iter().position(|c| {
                        rest -= c.1;
                        rest <= 0.0
                    });
                    hit.unwrap_or(choices.len() - 1)
                };
                self.walk(first, high, choose, &mut path);
                for pair in path.windows(2) {
                    // All other links have just this much.
                    if self.trail(pair[0], pair[1]).is_some() {
                        self.mark(pair[0], pair[1], deposit, Self::DIVERSIFICATION);
                    }
                }
                let length = self.total(&path);
                if length < best_length {
                    best_length = length;
                    best.clone_from(&path);
                    improved = true;
                    if length == 0.0 {
                        return best;
                    }
                }
            }
            for pair in best.windows(2) {
                self.mark(pair[0], pair[1], 1.0 / (best_length + 1e-4), Self::EVAPORATION);
            }
            unchanged = if improved { 0 } else { unchanged + 1 };
            if unchanged >= Self::ROUNDS_WITHOUT_CHANGE {
                break;
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{AreaOps, MultiPolygon, Polygon, Rotation, Workspace};

    use super::*;

    #[test]
    fn blocks_that_wait_for_each_other_go_in_turn() {
        let block = |runs: u32, waits_for: &[u32], next: &[u32]| Block {
            runs: vec![runs],
            lengths: [0.0; 2],
            waits_for: waits_for.to_vec(),
            next: next.to_vec(),
        };
        let mut blocks = [block(0, &[2], &[1]), block(1, &[0], &[2]), block(2, &[1], &[0])];
        break_circles(&mut blocks);
        assert!(blocks[0].waits_for.is_empty() && blocks[2].next.is_empty());
        assert_eq!((&blocks[1].waits_for[..], &blocks[2].waits_for[..]), (&[0][..], &[1][..]));
    }

    /// Areas with holes and notches, some only partly covered by lines.
    #[test]
    fn every_stroke_is_printed_once() {
        let mut state = 1_u64;
        let mut random = |limit: i32| {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as i32 % limit
        };
        for _ in 0..400 {
            let mut area = MultiPolygon::new();
            for i in 0..12 {
                let (x, y) = (random(1_200_000), random(1_200_000));
                let corner = |(dx, dy): (i32, i32)| Point::new(x + dx, y + dy);
                let points = [(0, 0), (400_000, random(300_000)), (random(400_000), 400_000)];
                let piece = points.into_iter().map(corner).collect::<Polygon>().merged();
                area = if i % 3 == 2 { area.difference(&piece) } else { area.union(&piece) };
            }
            for piece in area.iter() {
                let outlines =
                    Outlines::new(piece, Rotation::new(0.0), -2_000.0, -20_000.0, &mut Workspace::default());
                let from = i64::from(outlines.bounds.min.x);
                let count = (outlines.bounds.size().x / 40_000) as usize;
                for count in [count, count / 2] {
                    let scan = Scan { start: from + 20_005, step: 40_000, count };
                    for connect in [false, true] {
                        let mut hatch = Hatch::default();
                        let mut lines = Lines::default();
                        hatch.monotonic(&outlines, scan, connect, &mut lines);
                        let upright = lines.iter().flat_map(|l| l.windows(2)).filter(|s| s[0].x == s[1].x);
                        assert!(upright.count() >= hatch.strokes.len());
                    }
                }
            }
        }
    }
}
