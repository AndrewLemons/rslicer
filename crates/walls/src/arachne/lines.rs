//! Places beads along the skeleton and joins them to lines.

use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{Point, UNITS_PER_MM};

use super::Bead;
use super::beading::{Beading, Beads, Division};
use super::graph::{Graph, NONE, Node};

const FIVE_MICRONS: f64 = 0.005 * UNITS_PER_MM;
const TEN_MICRONS: f64 = 2.0 * FIVE_MICRONS;
/// How far to look for beads where the skeleton does not say.
const NEARBY: f64 = 0.1 * UNITS_PER_MM;

/// How the area is divided at a node, and where that was taken from.
#[derive(Clone, Debug)]
struct Placed {
    division: Division,
    /// The way from the node below, or above, that decided it.
    from_below: f64,
    from_above: f64,
}

/// A point of a bead on an edge.
#[derive(Clone, Copy, Debug)]
struct Junction {
    p: DVec2,
    width: f64,
    inset: u32,
}

#[derive(Debug, Default)]
pub struct Lines {
    beads: Beads,
    /// By node.
    placed: Vec<Option<Placed>>,
    /// Edges that run along the skeleton, upwards.
    spine: Vec<u32>,
    junctions: Vec<Junction>,
    /// By edge, the range in `junctions`.
    ranges: Vec<[u32; 2]>,
}

/// Adds pieces of lines to `out`, by inset. `propagation` is the length over which the number of beads found further out
/// changes to that found further in.
// Orca: SkeletalTrapezoidation.cpp::generateSegments
pub fn trace(
    graph: &Graph,
    beading: &Beading,
    propagation: f64,
    scratch: &mut Lines,
    out: &mut Vec<Vec<Bead>>,
) {
    scratch.beads.clear();
    scratch.placed.clear();
    scratch.placed.resize(graph.nodes.len(), None);
    let mut pass = Pass { graph, beading, propagation, s: scratch, out };
    pass.collect_spine();
    pass.divide_nodes();
    pass.carry_up();
    pass.carry_down();
    pass.place_junctions();
    pass.connect();
    pass.add_dots();
}

struct Pass<'a> {
    graph: &'a Graph,
    beading: &'a Beading,
    propagation: f64,
    s: &'a mut Lines,
    out: &'a mut Vec<Vec<Bead>>,
}

impl Pass<'_> {
    /// Widest first. Plateaus come before what lies below them, starting where they are entered from above.
    fn collect_spine(&mut self) {
        let graph = self.graph;
        self.s.spine.clear();
        self.s.spine.extend(graph.edge_ids().filter(|&e| {
            let edge = &graph.edges[e as usize];
            edge.prev != NONE && edge.next != NONE && graph.is_upward(e)
        }));
        self.s.spine.sort_by(|&a, &b| {
            let key = |e| (graph.from(e).radius < graph.to(e).radius, graph.to(e).climb);
            let ((a_slope, a_climb), (b_slope, b_climb)) = (key(a), key(b));
            let level = graph.to(b).radius.cmp(&graph.to(a).radius).then(a_slope.cmp(&b_slope));
            level.then_with(|| if a_slope { std::cmp::Ordering::Equal } else { a_climb.total_cmp(&b_climb) })
        });
    }

    fn divide_nodes(&mut self) {
        for (node, placed) in self.graph.nodes.iter().zip(&mut self.s.placed) {
            if node.beads <= 0 {
                continue;
            }
            let thickness = f64::from(node.radius) * 2.0;
            let mut division = self.beading.divide(thickness, node.beads, &mut self.s.beads);
            if node.transition != 0.0 {
                let more = self.beading.divide(thickness, node.beads + 1, &mut self.s.beads);
                division = self.s.beads.mix(&division, 1.0 - node.transition, &more);
            }
            *placed = Some(Placed { division, from_below: 0.0, from_above: 0.0 });
        }
    }

    // Orca: SkeletalTrapezoidation.cpp::propagateBeadingsUpward
    fn carry_up(&mut self) {
        for &edge in self.s.spine.iter().rev() {
            let [from, to] = self.ends(edge);
            if self.graph.nodes[to].beads >= 0 || self.s.placed[to].is_some() {
                continue;
            }
            if let Some(mut placed) = self.s.placed[from].clone() {
                placed.from_below += self.graph.length(edge);
                self.s.placed[to] = Some(placed);
            }
        }
    }

    fn ends(&self, edge: u32) -> [usize; 2] {
        let edge = self.graph.edges[edge as usize];
        [edge.from as usize, edge.to as usize]
    }

    // Orca: SkeletalTrapezoidation.cpp::propagateBeadingsDownward
    fn carry_down(&mut self) {
        for i in 0..self.s.spine.len() {
            let mut edge = self.s.spine[i];
            if self.graph.is_central(edge) {
                continue;
            }
            let [from, to] = self.ends(edge);
            let level = self.graph.nodes[from].radius == self.graph.nodes[to].radius;
            if level && self.s.placed[from].is_some() && self.s.placed[to].is_none() {
                edge = self.graph.edges[edge as usize].twin;
            }
            let [low, high] = self.ends(edge);
            let mut placed = self.placed_at(high);
            placed.from_above += self.graph.length(edge);
            if let Some(bottom) = &self.s.placed[low] {
                let way = (placed.from_above + bottom.from_below).min(self.propagation);
                let ratio = (bottom.from_below / way).max(0.0);
                if ratio < 1.0 {
                    let radius = f64::from(self.graph.nodes[low].radius);
                    let division = self.s.beads.mix_at(&placed.division, ratio, &bottom.division, radius);
                    placed = Placed { division, from_below: 0.0, from_above: 0.0 };
                }
            }
            self.s.placed[low] = Some(placed);
        }
    }

    // Orca: SkeletalTrapezoidation.cpp::getOrCreateBeading
    fn placed_at(&mut self, node: usize) -> Placed {
        if let Some(placed) = &self.s.placed[node] {
            return placed.clone();
        }
        let Node { radius, mut beads, .. } = self.graph.nodes[node];
        if beads < 0 {
            if let Some(placed) = self.nearest_placed(node) {
                return placed;
            }
            let reach = |e| f64::from(self.graph.to(e).radius) + self.graph.length(e);
            let radius = self.graph.outgoing(node as u32).map(reach).fold(f64::INFINITY, f64::min);
            beads = self.beading.optimal_count(radius * 2.0);
        }
        let division = self.beading.divide(f64::from(radius) * 2.0, beads, &mut self.s.beads);
        let placed = Placed { division, from_below: 0.0, from_above: 0.0 };
        self.s.placed[node] = Some(placed.clone());
        placed
    }

    // Orca: SkeletalTrapezoidation.cpp::getNearestBeading
    fn nearest_placed(&self, node: usize) -> Option<Placed> {
        let mut open: Vec<(f64, u32)> =
            self.graph.outgoing(node as u32).map(|e| (self.graph.length(e), e)).collect();
        for _ in 0..1000 {
            let nearest = (0..open.len()).min_by(|&a, &b| open[a].0.total_cmp(&open[b].0))?;
            let (distance, edge) = open.swap_remove(nearest);
            if distance > NEARBY {
                return None;
            }
            if let Some(placed) = &self.s.placed[self.ends(edge)[1]] {
                return Some(placed.clone());
            }
            open.extend(self.graph.onward(edge).map(|e| (distance + self.graph.length(e), e)));
        }
        None
    }

    // Orca: SkeletalTrapezoidation.cpp::generateJunctions
    fn place_junctions(&mut self) {
        self.s.junctions.clear();
        self.s.ranges.clear();
        for edge in self.graph.edge_ids() {
            let start = self.s.junctions.len() as u32;
            let [low, high] = self.ends(edge);
            let (from, to) = (self.graph.nodes[low], self.graph.nodes[high]);
            let along_center = from.beads == to.beads && from.beads >= 0;
            if !along_center && from.radius < to.radius {
                let division = self.placed_at(high).division;
                self.place_on_edge(from, to, &division);
            }
            self.s.ranges.push([start, self.s.junctions.len() as u32]);
        }
    }

    /// Places the beads of one half that cross the edge, from the inside out.
    fn place_on_edge(&mut self, from: Node, to: Node, division: &Division) {
        let beads = self.s.beads.of(division);
        let (low, high) = (f64::from(from.radius), f64::from(to.radius));
        let half = beads.len().div_ceil(2);
        let mut end = beads[..half].iter().rposition(|b| b.at <= high + 1.0).map_or(0, |i| i + 1);
        if end < beads.len()
            && beads[end].at <= high + FIVE_MICRONS
            && division.thickness < high + FIVE_MICRONS
        {
            end += 1;
        }
        for (inset, bead) in beads[..end].iter().enumerate().rev() {
            if bead.at < low {
                break;
            }
            let p = if bead.at > high - FIVE_MICRONS {
                to.p
            } else {
                to.p.lerp(from.p, (high - bead.at) / (high - low))
            };
            self.s.junctions.push(Junction { p, width: bead.width, inset: inset as u32 });
        }
    }

    fn junctions(&self, edge: u32) -> &[Junction] {
        let [start, end] = self.s.ranges[edge as usize];
        &self.s.junctions[start as usize..end as usize]
    }

    /// Goes around the outline quad by quad and connects the beads on the two sides of each.
    // Orca: SkeletalTrapezoidation.cpp::connectJunctions
    fn connect(&mut self) {
        let graph = self.graph;
        let mut visited = vec![false; graph.edges.len()];
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for first in graph.edge_ids() {
            if graph.edges[first as usize].prev != NONE || visited[first as usize] {
                continue;
            }
            let mut start = first;
            let mut fresh = true;
            loop {
                visited[start as usize] = true;
                let end = graph.last(start);
                let to_peak = self.widest(start);
                let from_peak = graph.edges[to_peak as usize].next;
                let twin = |e: u32| graph.edges[e as usize].twin;
                self.gather(to_peak, graph.edges[to_peak as usize].prev, &mut left);
                let beyond = graph.edges[from_peak as usize].next;
                let beyond = if beyond == NONE { NONE } else { twin(beyond) };
                self.gather(twin(from_peak), beyond, &mut right);

                let spine = graph.edges[start as usize].next;
                let (a, b) = (graph.edges[start as usize].to, graph.edges[end as usize].from);
                let count = left.len().min(right.len());
                for i in 0..count {
                    let (from, to) = (left[left.len() - 1 - i], right[right.len() - 1 - i]);
                    let last = i == count - 1;
                    let odd = last && self.is_odd(a, from) && self.is_odd(b, to);
                    // Both quads along the middle come by here.
                    if odd && visited[twin(spine) as usize] {
                        continue;
                    }
                    visited[spine as usize] = true;
                    let fork =
                        |node: u32| odd && graph.outgoing(node).filter(|&e| graph.is_central(e)).count() > 2;
                    self.add_piece(from, to, odd, fresh, fork(a), fork(b));
                }
                fresh = false;
                start = twin(end);
                if start == first {
                    break;
                }
                if visited[start as usize] {
                    debug_assert!(false, "an outline that does not close");
                    break;
                }
            }
        }
    }

    /// The edge of the quad that ends where the area is widest.
    // Orca: SkeletalTrapezoidation.cpp::getQuadMaxRedgeTo
    fn widest(&self, start: u32) -> u32 {
        let next = |e: u32| self.graph.edges[e as usize].next;
        let mut best = start;
        let mut edge = next(start);
        while edge != NONE {
            if self.graph.to(edge).radius > self.graph.to(best).radius {
                best = edge;
            }
            edge = next(edge);
        }
        best
    }

    /// The junctions on one side of a quad, from the inside out: those on `inner`, then those on `outer`.
    fn gather(&self, inner: u32, outer: u32, out: &mut Vec<Junction>) {
        out.clear();
        out.extend_from_slice(self.junctions(inner));
        if outer != NONE {
            let outer = self.junctions(outer);
            if let Some(first) = outer.first() {
                while out.last().is_some_and(|j| j.inset <= first.inset) {
                    out.pop();
                }
            }
            out.extend_from_slice(outer);
        }
    }

    /// Whether the junction is the middle one of an odd number of beads at the node.
    fn is_odd(&self, node: u32, junction: Junction) -> bool {
        let node = &self.graph.nodes[node as usize];
        node.beads > 0
            && node.beads % 2 == 1
            && node.transition == 0.0
            && junction.p.distance(node.p) < FIVE_MICRONS
    }

    // Orca: SkeletalTrapezoidation.cpp::addToolpathSegment
    fn add_piece(
        &mut self,
        from: Junction,
        to: Junction,
        odd: bool,
        fresh: bool,
        from_fork: bool,
        to_fork: bool,
    ) {
        let (a, b) = (Point::from_f64(from.p), Point::from_f64(to.p));
        if a == b && from.width == to.width {
            return;
        }
        let inset = from.inset as usize;
        if self.out.len() <= inset {
            self.out.resize_with(inset + 1, Vec::new);
        }
        let lines = &mut self.out[inset];
        if let Some(line) = lines.last_mut().filter(|line| !fresh && line.odd == odd) {
            let n = line.points.len() - 1;
            let continues = |p: Point, width: f64| {
                line.points[n].distance(p) < TEN_MICRONS
                    && (f64::from(line.widths[n]) - width).abs() < TEN_MICRONS
            };
            if !from_fork && continues(a, from.width) {
                line.push(b, to.width);
                return;
            }
            if odd && !to_fork && continues(b, to.width) {
                line.push(a, from.width);
                return;
            }
        }
        let mut line = Bead { inset: from.inset, odd, ..Bead::default() };
        line.push(a, from.width);
        line.push(b, to.width);
        lines.push(line);
    }

    /// Adds a dot where the area is widest if a single bead fits there but nowhere around.
    // Orca: SkeletalTrapezoidation.cpp::generateLocalMaximaSingleBeads
    fn add_dots(&mut self) {
        for (i, node) in self.graph.nodes.iter().enumerate() {
            let Some(placed) = &self.s.placed[i] else { continue };
            let beads = self.s.beads.of(&placed.division);
            let node_id = i as u32;
            if beads.len().is_multiple_of(2)
                || !self.graph.is_peak(node_id, true)
                || self.graph.outgoing(node_id).any(|e| self.graph.is_central(e))
            {
                continue;
            }
            let inset = beads.len() / 2;
            let width = beads[inset].width;
            let mut dot = Bead { inset: inset as u32, odd: true, ..Bead::default() };
            for corner in 0..6 {
                let direction = DVec2::from_angle(std::f64::consts::TAU / 6.0 * f64::from(corner));
                dot.push(Point::from_f64(node.p + direction * (width / 8.0)), width);
            }
            if self.out.len() <= inset {
                self.out.resize_with(inset + 1, Vec::new);
            }
            self.out[inset].push(dot);
        }
    }
}
