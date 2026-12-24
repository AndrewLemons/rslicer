//! Parallel lines, joined along the outline of the area they fill.
//!
//! This is the core of all rectilinear patterns. The area is turned so that the lines are upright, and two outlines are
//! made of it: lines end at the outer one, but turn along the inner one to reach their neighbour. The [`Stroke`]s are what
//! is between the outlines on each line; [`Hatch::zigzag`] and [`Hatch::monotonic`] join them.
// Orca: FillRectilinear.cpp

use rslicer_geometry::{
    EPSILON, ExPolygonRef, MITER, MultiPolygon, Point, PointsExt, Rect, Rotation, Workspace, glam::DVec2,
    round_to_coord,
};

use crate::lines::Lines;
use crate::scan::{ByLine, Scan};

mod monotonic;

/// The turned outlines of an area.
#[derive(Default)]
pub(crate) struct Outlines {
    /// Bounds of the area itself.
    pub bounds: Rect,
    outer: MultiPolygon,
    inner: MultiPolygon,
}

impl Outlines {
    /// Prepares `area` for lines at an angle of `rotation` against the y axis. The outlines are offset by `outer` and
    /// `inner` units, where the inner one is further inside.
    // Orca: FillRectilinear.cpp::ExPolygonWithOffset
    pub fn new(
        area: ExPolygonRef<'_>,
        rotation: Rotation,
        outer: f64,
        inner: f64,
        workspace: &mut Workspace,
    ) -> Self {
        let mut turned: MultiPolygon = std::iter::once(area).collect();
        turned.points_mut().rotate(rotation.inverse());
        let mut out = Self { bounds: turned.bounds(), ..Self::default() };
        let mut buffer = MultiPolygon::new();
        workspace.offset(&turned, outer, MITER, &mut buffer);
        // Specks far smaller than a line.
        out.outer = buffer.without_small(0.01 * inner * inner);
        workspace.offset(&out.outer, inner - outer, MITER, &mut buffer);
        out.inner = buffer.without_small(0.01 * inner * inner);
        out
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

/// Which side of an upright line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

/// Where a line meets the inner outline. Numbered along the outlines, ring by ring.
#[derive(Clone, Copy)]
struct Crossing {
    line: u32,
    ring: u32,
    /// Index of the segment of the ring.
    segment: u32,
    /// Position among the crossings of its line, from the bottom. The even ones are the lower ends of what is inside.
    rank: u32,
    y: f64,
    /// Distance along the ring from its first point.
    at: f64,
}

struct RingInfo {
    first: u32,
    count: u32,
    length: f64,
}

/// A stretch of a line from one outer outline to the next.
#[derive(Clone, Copy, Debug)]
struct Stroke {
    line: u32,
    /// Heights on the outer outline, from the bottom.
    outer: [f64; 2],
    /// Lowest and highest crossing with the inner outline.
    inner: [u32; 2],
}

const LOW: usize = 0;
const HIGH: usize = 1;
const NONE: u32 = u32::MAX;

/// Working memory for hatching.
#[derive(Default)]
pub(crate) struct Hatch {
    scan: Option<Scan>,
    crossings: Vec<Crossing>,
    rings: Vec<RingInfo>,
    inner: ByLine,
    outer: ByLine,
    outer_crossings: Vec<(usize, f64)>,
    strokes: Vec<Stroke>,
    /// Stroke of each crossing.
    stroke_of: Vec<u32>,
    outline: MultiPolygon,
    /// Whether lines may be joined at all.
    connect: bool,
}

impl Hatch {
    /// Cuts the lines of `scan` at the outlines.
    ///
    /// With `split`, a line that the inner outline interrupts becomes two strokes there, unless one can follow the outline
    /// around the gap.
    // Orca: FillRectilinear.cpp::slice_region_by_vertical_lines, connect_segment_intersections_by_contours,
    // pinch_contours_insert_phony_outer_intersections
    fn cut(&mut self, outlines: &Outlines, scan: Scan, connect: bool, split: bool) {
        self.scan = Some(scan);
        self.connect = connect;
        self.outline.clone_from(&outlines.inner);
        self.crossings.clear();
        self.rings.clear();
        for (index, ring) in outlines.inner.rings().enumerate() {
            let (first, mut length) = (self.crossings.len() as u32, 0.0);
            for (i, segment) in ring.segments().enumerate() {
                scan.crossings(segment, |line, y| {
                    let along =
                        f64::hypot(scan.x(line) as f64 - f64::from(segment.a.x), y - f64::from(segment.a.y));
                    self.crossings.push(Crossing {
                        line: line as u32,
                        ring: index as u32,
                        segment: i as u32,
                        rank: 0,
                        y,
                        at: length + along,
                    });
                });
                length += segment.a.distance(segment.b);
            }
            self.rings.push(RingInfo { first, count: self.crossings.len() as u32 - first, length });
        }
        self.outer_crossings.clear();
        for ring in outlines.outer.rings() {
            ring.segments().for_each(|s| scan.crossings(s, |line, y| self.outer_crossings.push((line, y))));
        }
        self.inner.sort(scan.count, self.crossings.iter().map(|c| (c.line as usize, c.y)));
        self.outer.sort(scan.count, self.outer_crossings.iter().copied());

        self.strokes.clear();
        self.stroke_of.clear();
        self.stroke_of.resize(self.crossings.len(), NONE);
        for line in 0..scan.count {
            for (rank, &(_, id)) in self.inner.of(line).iter().enumerate() {
                self.crossings[id as usize].rank = rank as u32;
            }
        }
        for line in 0..scan.count {
            let first_stroke = self.strokes.len();
            let mut slabs = self.outer.of(line).as_chunks::<2>().0.iter().map(|pair| [pair[0].0, pair[1].0]);
            let mut slab = slabs.next();
            for pair in self.inner.of(line).as_chunks::<2>().0 {
                let (low, high) = (pair[0], pair[1]);
                while slab.is_some_and(|s| s[HIGH] < low.0) {
                    slab = slabs.next();
                }
                let Some(outer) = slab else { break };
                let is_new = self.strokes.len() == first_stroke
                    || self.strokes[self.strokes.len() - 1].outer[LOW] < outer[LOW];
                let gap_below = self.strokes.last().map(|s| s.inner[HIGH]).filter(|_| !is_new);
                match gap_below {
                    Some(below) if split && !self.is_around(below, low.1) => {
                        let middle = 0.5 * (self.crossings[below as usize].y + low.0);
                        self.strokes.last_mut().expect("there is one below").outer[HIGH] = middle;
                        self.strokes.push(Stroke {
                            line: line as u32,
                            outer: [middle, outer[HIGH]],
                            inner: [low.1, high.1],
                        });
                        // Further pieces belong to the upper stroke.
                        slab = Some([middle, outer[HIGH]]);
                    }
                    Some(_) => self.strokes.last_mut().expect("there is one below").inner[HIGH] = high.1,
                    None => self.strokes.push(Stroke { line: line as u32, outer, inner: [low.1, high.1] }),
                }
                let stroke = self.strokes.len() as u32 - 1;
                self.stroke_of[low.1 as usize] = stroke;
                self.stroke_of[high.1 as usize] = stroke;
            }
        }
    }

    /// Whether two crossings of a line follow each other on the outline.
    fn is_around(&self, a: u32, b: u32) -> bool {
        self.neighbor(a, Side::Left) == Some(b) || self.neighbor(a, Side::Right) == Some(b)
    }

    fn is_low(&self, crossing: u32) -> bool {
        self.crossings[crossing as usize].rank.is_multiple_of(2)
    }

    /// Whether going to a side from a crossing means going forward along the ring.
    ///
    /// Rings have the area on their left. So they run to the right below it, and to the left above.
    fn is_forward(&self, crossing: u32, side: Side) -> bool {
        self.is_low(crossing) == (side == Side::Right)
    }

    /// The next crossing when following the outline to one side. It is on a neighbouring line, or on the same one where the
    /// outline turns back.
    fn neighbor(&self, crossing: u32, side: Side) -> Option<u32> {
        let ring = &self.rings[self.crossings[crossing as usize].ring as usize];
        let step = if self.is_forward(crossing, side) { 1 } else { ring.count - 1 };
        let other = ring.first + (crossing - ring.first + step) % ring.count;
        (other != crossing && self.stroke_of[other as usize] != NONE).then_some(other)
    }

    /// The end of a stroke on the next line that can be reached along the outline, as stroke and end.
    fn beside(&self, stroke: u32, end: usize, side: Side) -> Option<(u32, usize)> {
        let from = self.strokes[stroke as usize].inner[end];
        let to = self.neighbor(from, side)?;
        let (a, b) = (&self.crossings[from as usize], &self.crossings[to as usize]);
        let other = self.stroke_of[to as usize];
        let is_end = self.strokes[other as usize].inner[end] == to;
        (a.line != b.line && self.connect && is_end).then_some((other, end))
    }

    /// The side on which the outline leads from the end of a stroke to the next stroke on the same line.
    fn along(&self, stroke: u32, end: usize) -> Option<(u32, Side)> {
        let from = self.strokes[stroke as usize].inner[end];
        let other = if end == HIGH { stroke + 1 } else { stroke.checked_sub(1)? };
        let to = self.strokes.get(other as usize)?.inner[1 - end];
        let reaches = |side| self.neighbor(from, side) == Some(to);
        match (reaches(Side::Left), reaches(Side::Right)) {
            // An outline that meets no line but this one is a hole that fits between two others, or a speck.
            (true, true) | (false, false) => None,
            (left, _) => Some((other, if left { Side::Left } else { Side::Right })),
        }
    }

    fn point(&self, line: u32, y: f64) -> Point {
        let x = self.scan.expect("lines are cut before they are joined").x(line as usize);
        Point::new(x as i32, round_to_coord(y))
    }

    fn inner_point(&self, crossing: u32) -> Point {
        let c = &self.crossings[crossing as usize];
        self.point(c.line, c.y)
    }

    fn outer_point(&self, stroke: u32, end: usize) -> Point {
        let s = &self.strokes[stroke as usize];
        self.point(s.line, s.outer[end])
    }

    /// Length of the outline from a crossing to the next.
    fn length_to(&self, crossing: u32, side: Side) -> f64 {
        let Some(to) = self.neighbor(crossing, side) else { return f64::INFINITY };
        let (a, b) = (&self.crossings[crossing as usize], &self.crossings[to as usize]);
        let along = if self.is_forward(crossing, side) { b.at - a.at } else { a.at - b.at };
        if along < 0.0 { along + self.rings[a.ring as usize].length } else { along }
    }

    /// Follows the outline from a crossing to the next.
    fn follow(&self, rings: &[&[Point]], crossing: u32, side: Side, out: &mut Lines) {
        let Some(to) = self.neighbor(crossing, side) else { return };
        let (a, b) = (&self.crossings[crossing as usize], &self.crossings[to as usize]);
        let ring = rings[a.ring as usize];
        let (from, until) = (a.segment as usize, b.segment as usize);
        let forward = self.is_forward(crossing, side);
        let is_direct = from == until && (b.at >= a.at) == forward;
        if !is_direct {
            let n = ring.len();
            if forward {
                let count = (until + n - from - 1) % n + 1;
                out.extend_points((1..=count).map(|i| ring[(from + i) % n]));
            } else {
                let count = (from + n - until - 1) % n + 1;
                out.extend_points((0..count).map(|i| ring[(from + n - i) % n]));
            }
        }
        out.push_point(self.inner_point(to));
    }

    /// Joins the lines into a zigzag, always going on with the nearest neighbour.
    ///
    /// With `steady`, lines go up and down in turns and only join to the right, so that layers look alike.
    // Orca: FillRectilinear.cpp::traverse_graph_generate_polylines
    pub fn zigzag(&mut self, outlines: &Outlines, scan: Scan, connect: bool, steady: bool, out: &mut Lines) {
        self.cut(outlines, scan, connect, false);
        let rings: Vec<&[Point]> = self.outline.rings().map(|r| &**r).collect();
        let mut done = vec![false; self.strokes.len()];
        let mut next_start = 0;
        loop {
            // Lines are done from left to right. In a steady pattern, every other one starts at the top.
            while next_start < done.len() && done[next_start] {
                next_start += 1;
            }
            let Some(first) = self.strokes.get(next_start) else { break };
            let (mut stroke, mut going_up) = (next_start as u32, true);
            if steady && !first.line.is_multiple_of(2) {
                let same_line =
                    self.strokes[next_start..].iter().take_while(|s| s.line == first.line).count();
                let last = (next_start..next_start + same_line).rev().find(|&s| !done[s]);
                (stroke, going_up) = (last.unwrap_or(next_start) as u32, false);
            }
            out.push_point(self.outer_point(stroke, if going_up { LOW } else { HIGH }));
            loop {
                done[stroke as usize] = true;
                let end = if going_up { HIGH } else { LOW };
                let from = self.strokes[stroke as usize].inner[end];
                let free = |to: &(u32, usize)| !done[to.0 as usize];
                let left = self.beside(stroke, end, Side::Left).filter(free).filter(|_| !steady);
                let right = self.beside(stroke, end, Side::Right).filter(free);
                let side = match (left, right) {
                    (Some(_), Some(_))
                        if self.length_to(from, Side::Right) >= self.length_to(from, Side::Left) =>
                    {
                        Side::Left
                    }
                    (Some(_), None) => Side::Left,
                    _ => Side::Right,
                };
                if let Some((next, _)) = if side == Side::Left { left } else { right } {
                    out.push_point(self.inner_point(from));
                    self.follow(&rings, from, side, out);
                    (stroke, going_up) = (next, !going_up);
                    continue;
                }
                if let Some((next, side)) = self.along(stroke, end).filter(|(next, _)| !done[*next as usize])
                {
                    out.push_point(self.inner_point(from));
                    if self.connect {
                        self.follow(&rings, from, side, out);
                    } else {
                        out.end_line();
                        out.push_point(self.inner_point(self.strokes[next as usize].inner[1 - end]));
                    }
                    stroke = next;
                    continue;
                }
                out.push_point(self.outer_point(stroke, end));
                break;
            }
            end_hatch_line(out);
        }
    }
}

/// Finishes a line, unless it is no more than a point.
fn end_hatch_line(out: &mut Lines) {
    let is_dot = |line: &[Point]| match *line {
        [a, b] => (b.x - a.x).abs() < EPSILON && (b.y - a.y).abs() < EPSILON,
        _ => false,
    };
    let first = out.len();
    out.end_line();
    if out.len() > first && is_dot(out.get(first)) {
        let mut i = 0;
        out.retain(|_| {
            i += 1;
            i <= first
        });
    }
}

/// The lines of `scan` that lie `within` two x positions, cut at the outline of an area.
// Orca: FillRectilinear.cpp::make_fill_lines
pub(crate) fn separate_lines(
    area: &MultiPolygon,
    scan: Scan,
    within: std::ops::RangeInclusive<i64>,
    hatch: &mut Hatch,
    mut f: impl FnMut([Point; 2]),
) {
    hatch.outer_crossings.clear();
    for ring in area.rings() {
        ring.segments().for_each(|s| scan.crossings(s, |line, y| hatch.outer_crossings.push((line, y))));
    }
    hatch.outer.sort(scan.count, hatch.outer_crossings.iter().copied());
    for line in (0..scan.count).filter(|&line| within.contains(&scan.x(line))) {
        for pair in hatch.outer.of(line).as_chunks::<2>().0 {
            f([0, 1].map(|i| Point::from_f64(DVec2::new(scan.x(line) as f64, pair[i].0))));
        }
    }
}
