use rslicer_clipper::Rings;
use rslicer_geometry::{Point, Ring, mm_to_units_f64};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::layers::Placed;

/// A directed segment whose ends are identified by where on the mesh they lie.
#[derive(Clone, Copy, Debug)]
pub(super) struct Segment {
    pub a: Point,
    pub b: Point,
    pub a_key: u64,
    pub b_key: u64,
    pub triangle: u32,
}

/// A chain of segments that does not close.
#[derive(Default)]
struct OpenChain {
    points: Vec<Point>,
    start: u64,
    end: u64,
    length: f64,
}

/// Holes in the mesh up to this wide are bridged, in mm.
const MAX_GAP: f64 = 2.0;
/// A chain shorter than the inverse of this times its own gap is joined to another one rather than to itself.
const CLOSE_RATIO: f64 = 0.3;
const NONE: u32 = u32::MAX;

/// Joins segments into loops, with working memory that is reused between layers.
pub(super) struct Chainer<'m> {
    placed: &'m Placed<'m>,
    /// Hash table of segments by the key of their start: heads of linked lists running through `next`.
    heads: Vec<u32>,
    next: Vec<u32>,
    used: Vec<bool>,
    ring: Vec<Point>,
}

impl<'m> Chainer<'m> {
    pub fn new(placed: &'m Placed<'m>) -> Self {
        Self { placed, heads: Vec::new(), next: Vec::new(), used: Vec::new(), ring: Vec::new() }
    }

    /// Joins the segments along one slicing plane, and replaces the contents of `loops`.
    // Orca: TriangleMeshSlicer.cpp::make_loops
    pub fn run(&mut self, segments: &[Segment], loops: &mut Rings) {
        self.join(segments, true, loops);
    }

    /// Joins any other segments.
    pub fn run_outline(&mut self, segments: &[Segment], loops: &mut Rings) {
        self.join(segments, false, loops);
    }

    fn join(&mut self, segments: &[Segment], in_plane: bool, loops: &mut Rings) {
        loops.clear();
        let mut open = Vec::new();
        self.chain(segments, in_plane, loops, &mut open);
        if !open.is_empty() {
            // Pieces that agree in direction are matched first; only then may some be turned around.
            for turning in [false, true] {
                join_exact(&mut open, turning, loops);
            }
            for turning in [false, true] {
                join_near(&mut open, turning, loops);
            }
        }
    }

    /// Follows segments that continue on the same edge or vertex of the mesh.
    // Orca: TriangleMeshSlicer.cpp::chain_lines_by_triangle_connectivity
    fn chain(&mut self, segments: &[Segment], in_plane: bool, loops: &mut Rings, open: &mut Vec<OpenChain>) {
        let size = (segments.len() * 2).next_power_of_two();
        let shift = 64 - size.trailing_zeros().max(1);
        let bucket = |key: u64| (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> shift) as usize;
        self.heads.clear();
        self.heads.resize(size.max(2), NONE);
        self.next.clear();
        self.next.resize(segments.len(), NONE);
        self.used.clear();
        self.used.resize(segments.len(), false);
        // Backwards, so that lists run in ascending order.
        for (i, segment) in segments.iter().enumerate().rev() {
            let head = &mut self.heads[bucket(segment.a_key)];
            self.next[i] = *head;
            *head = i as u32;
        }

        for seed in 0..segments.len() {
            if self.used[seed] {
                continue;
            }
            self.used[seed] = true;
            self.ring.clear();
            let first = &segments[seed];
            let mut last = first;
            self.ring.push(first.a);
            loop {
                if last.b_key == first.a_key {
                    if in_plane && self.is_redundant(last, first) {
                        // The seed's own start. Removing from the front is fine once per loop.
                        self.ring.remove(0);
                    }
                    if self.ring.len() >= 3 {
                        loops.push(self.ring.iter().copied());
                    }
                    break;
                }
                let mut candidate = self.heads[bucket(last.b_key)];
                while candidate != NONE
                    && (self.used[candidate as usize] || segments[candidate as usize].a_key != last.b_key)
                {
                    candidate = self.next[candidate as usize];
                }
                if candidate == NONE {
                    self.ring.push(last.b);
                    let points = self.ring.clone();
                    let length = length(&points);
                    open.push(OpenChain { points, start: first.a_key, end: last.b_key, length });
                    break;
                }
                let next = &segments[candidate as usize];
                self.used[candidate as usize] = true;
                if !(in_plane && self.is_redundant(last, next)) {
                    self.ring.push(next.a);
                }
                last = next;
            }
        }
    }

    /// Whether the point between two segments exists only because the flat face there happens to be triangulated. Only
    /// segments along a single plane are certain to continue in the same direction on a flat face.
    fn is_redundant(&self, from: &Segment, to: &Segment) -> bool {
        // Corners of the mesh always stay.
        if to.a_key >> 32 == to.a_key & 0xFFFF_FFFF {
            return false;
        }
        // Cheap test first: the point must be on the straight line.
        let (a, p, b) = (from.a.as_f64(), to.a.as_f64(), to.b.as_f64());
        let along = b - a;
        if along.perp_dot(p - a).abs() > 2.0 * along.length() {
            return false;
        }
        self.placed.coplanar(from.triangle, to.triangle)
    }
}

/// Joins chains whose ends lie on the same edge or vertex, starting with the longest.
// Orca: TriangleMeshSlicer.cpp::chain_open_polylines_exact
fn join_exact(chains: &mut Vec<OpenChain>, turning: bool, loops: &mut Rings) {
    sort_by_length(chains);
    let mut ends: FxHashMap<u64, SmallVec<[(u32, bool); 2]>> = FxHashMap::default();
    for (i, chain) in chains.iter().enumerate() {
        ends.entry(chain.start).or_default().push((i as u32, true));
        if turning {
            ends.entry(chain.end).or_default().push((i as u32, false));
        }
    }
    for i in 0..chains.len() {
        let mut turned = false;
        while !chains[i].points.is_empty() {
            let key = chains[i].end;
            let next = ends.get(&key).and_then(|list| {
                list.iter().copied().find(|&(j, _)| j != i as u32 && !chains[j as usize].points.is_empty())
            });
            let Some((j, from_start)) = next else { break };
            let other = std::mem::take(&mut chains[j as usize]);
            let chain = &mut chains[i];
            append(&mut chain.points, &other.points, from_start, true);
            chain.length += other.length;
            chain.end = if from_start { other.end } else { other.start };
            turned |= !from_start;
            if turning {
                // The other chain's far end now belongs to this one.
                ends.get_mut(&key).unwrap().retain(|e| *e != (i as u32, false));
                ends.entry(chain.end).or_default().push((i as u32, false));
            }
            if chain.start == chain.end {
                let mut points = std::mem::take(&mut chain.points);
                points.pop();
                finish(points, turned, loops);
            }
        }
    }
    chains.retain(|c| !c.points.is_empty());
}

/// Joins chains across gaps, starting with the longest. What still does not close is dropped.
// Orca: TriangleMeshSlicer.cpp::chain_open_polylines_close_gaps
fn join_near(chains: &mut Vec<OpenChain>, turning: bool, loops: &mut Rings) {
    sort_by_length(chains);
    let max_gap = mm_to_units_f64(MAX_GAP);
    let cell = |p: Point| (p.as_f64() / max_gap).floor().as_ivec2().to_array();
    let mut ends: FxHashMap<[i32; 2], Vec<(u32, bool)>> = FxHashMap::default();
    for (i, chain) in chains.iter().enumerate() {
        let (Some(&first), Some(&last)) = (chain.points.first(), chain.points.last()) else { continue };
        ends.entry(cell(first)).or_default().push((i as u32, true));
        if turning {
            ends.entry(cell(last)).or_default().push((i as u32, false));
        }
    }
    for i in 0..chains.len() {
        let mut turned = false;
        while let (Some(&first), Some(&last)) = (chains[i].points.first(), chains[i].points.last()) {
            let [x, y] = cell(last);
            let nearest = (-1..=1)
                .flat_map(|dx| (-1..=1).map(move |dy| [x + dx, y + dy]))
                .filter_map(|c| ends.get(&c))
                .flatten()
                .filter(|&&(j, _)| j != i as u32)
                .filter_map(|&(j, start)| {
                    let points = &chains[j as usize].points;
                    let end = if start { points.first() } else { points.last() };
                    end.map(|p| (p.as_f64().distance(last.as_f64()), j, start))
                })
                .filter(|&(distance, ..)| distance < max_gap)
                .min_by(|a, b| a.0.total_cmp(&b.0).then((a.1, !a.2).cmp(&(b.1, !b.2))));
            let gap = first.as_f64().distance(last.as_f64());
            let mut closes = gap < max_gap;
            if closes && nearest.is_some_and(|(distance, ..)| gap < distance) {
                closes = gap < CLOSE_RATIO * length(&chains[i].points);
            }
            if closes {
                let mut points = std::mem::take(&mut chains[i].points);
                if first == last {
                    points.pop();
                }
                finish(points, turned, loops);
                break;
            }
            let Some((_, j, from_start)) = nearest else { break };
            let other = std::mem::take(&mut chains[j as usize]);
            append(&mut chains[i].points, &other.points, from_start, false);
            turned |= turning;
            if turning {
                let end = *chains[i].points.last().unwrap();
                ends.get_mut(&[x, y]).unwrap().retain(|e| *e != (i as u32, false));
                ends.entry(cell(end)).or_default().push((i as u32, false));
            }
        }
    }
    chains.retain(|c| !c.points.is_empty());
}

fn append(points: &mut Vec<Point>, other: &[Point], from_start: bool, same_end: bool) {
    let near = if from_start { other.first() } else { other.last() };
    let skip = (same_end || near == points.last()) as usize;
    if from_start {
        points.extend_from_slice(&other[skip..]);
    } else {
        points.extend(other.iter().rev().skip(skip));
    }
}

/// Loops patched together from pieces of opposite direction are taken as solid, since there is no telling.
fn finish(points: Vec<Point>, turned: bool, loops: &mut Rings) {
    if points.len() < 3 {
        return;
    }
    if turned && !Ring::new(&points).is_ccw() {
        loops.push(points.into_iter().rev());
    } else {
        loops.push(points);
    }
}

fn sort_by_length(chains: &mut [OpenChain]) {
    for chain in chains.iter_mut() {
        chain.length = length(&chain.points);
    }
    chains.sort_by(|a, b| b.length.total_cmp(&a.length));
}

fn length(points: &[Point]) -> f64 {
    points.windows(2).map(|w| w[0].as_f64().distance(w[1].as_f64())).sum()
}
