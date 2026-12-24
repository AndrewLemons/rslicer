//! Decides how many beads go where, and where one more or less begins.

use rslicer_geometry::UNITS_PER_MM;

use super::beading::Beading;
use super::graph::{Graph, NONE};

/// Where along an upward edge the thickness calls for one bead more.
#[derive(Clone, Copy, Debug)]
struct Middle {
    at: f64,
    /// The number of beads before it.
    lower: i32,
    radius: f64,
    dropped: bool,
}

/// Where along an edge a transition begins or ends.
#[derive(Clone, Copy, Debug)]
struct End {
    edge: u32,
    at: f64,
    beads: i32,
}

#[derive(Debug, Default)]
pub struct Transitions {
    middles: Vec<Middle>,
    /// By edge, the range in `middles`.
    ranges: Vec<[u32; 2]>,
    ends: Vec<End>,
}

/// Transitions closer to each other than this may cancel out.
const NEARBY: f64 = 100.0 * UNITS_PER_MM;
/// Parts of the skeleton shorter than this may be filled to keep the number of beads.
const GAP: f64 = 0.4 * UNITS_PER_MM;
const SNAP: f64 = 0.02 * UNITS_PER_MM;

/// Sets the number of beads at the nodes of the skeleton and splits it where transitions begin and end.
///
/// Transitions nearby that cancel out are dropped if that changes line widths by at most `max_deviation`.
pub fn assign_beads(
    graph: &mut Graph,
    beading: &Beading,
    angle: f64,
    max_deviation: f64,
    scratch: &mut Transitions,
) {
    mark_central(graph, beading, angle);
    for edge in graph.edge_ids().filter(|&e| graph.is_central(e)).collect::<Vec<_>>() {
        let beads = beading.optimal_count(f64::from(graph.to(edge).radius) * 2.0);
        graph.to_mut(edge).beads = beads;
    }
    for node in 0..graph.nodes.len() as u32 {
        if graph.is_peak(node, false) {
            let radius = f64::from(graph.nodes[node as usize].radius);
            graph.nodes[node as usize].beads = beading.optimal_count(radius * 2.0);
        }
    }
    close_gaps(graph, beading);
    let mut pass = Pass { graph, beading, max_deviation, t: scratch };
    pass.find_middles();
    pass.drop_nearby();
    pass.find_ends();
    pass.split();
}

// Orca: SkeletalTrapezoidation.cpp::updateIsCentral
fn mark_central(graph: &mut Graph, beading: &Beading, angle: f64) {
    let min_radius = beading.transition_thickness(0) / 2.0;
    let slope = (angle * 0.5).sin();
    for edge in graph.edge_ids() {
        let e = graph.edges[edge as usize];
        if e.rib || edge > e.twin {
            continue;
        }
        let (from, to) = (graph.from(edge).radius, graph.to(edge).radius);
        let wide_enough = f64::from(from.max(to)) >= min_radius;
        if wide_enough && f64::from((from - to).abs()) < graph.length(edge) * slope {
            graph.set_central(edge);
        }
    }
}

/// Makes the skeleton central where it ends for a short while although the number of beads stays about the same.
// Orca: SkeletalTrapezoidation.cpp::filterNoncentralRegions
fn close_gaps(graph: &mut Graph, beading: &Beading) {
    let mut way = Vec::new();
    for start in graph.edge_ids() {
        if !graph.is_central(start) || graph.onward(start).any(|e| graph.is_central(e)) {
            continue;
        }
        let beads = graph.to(start).beads;
        way.clear();
        let mut at = start;
        let mut travelled = 0.0;
        let closes = loop {
            let radius = graph.to(at).radius;
            let next = graph
                .onward(at)
                .find(|&e| graph.to(e).radius >= radius || graph.length(e) < 0.01 * UNITS_PER_MM);
            let Some(next) = next.filter(|_| way.len() < graph.edges.len()) else { break false };
            way.push(next);
            travelled += graph.length(next);
            match graph.to(next).beads {
                n if n == beads => break true,
                n if n >= 0 => break travelled < GAP && (n - beads).abs() == 1,
                _ => at = next,
            }
        };
        if closes {
            for &edge in &way {
                graph.set_central(edge);
                let node = graph.to_mut(edge);
                node.beads = beading.optimal_count(f64::from(node.radius) * 2.0);
                node.transition = 0.0;
            }
        }
    }
}

struct Pass<'a> {
    graph: &'a mut Graph,
    beading: &'a Beading,
    max_deviation: f64,
    t: &'a mut Transitions,
}

impl Pass<'_> {
    fn middles(&self, edge: u32) -> std::ops::Range<usize> {
        let [start, end] = self.t.ranges[edge as usize];
        start as usize..end as usize
    }

    fn first_middle(&self, edge: u32) -> Option<usize> {
        self.middles(edge).find(|&i| !self.t.middles[i].dropped)
    }

    fn last_middle(&self, edge: u32) -> Option<usize> {
        self.middles(edge).rfind(|&i| !self.t.middles[i].dropped)
    }

    // Orca: SkeletalTrapezoidation.cpp::generateTransitionMids
    fn find_middles(&mut self) {
        self.t.middles.clear();
        self.t.ranges.clear();
        for edge in self.graph.edge_ids() {
            let start = self.t.middles.len() as u32;
            let (from, to) = (self.graph.from(edge), self.graph.to(edge));
            if self.graph.is_central(edge) && from.radius < to.radius {
                let (low, high) = (f64::from(from.radius), f64::from(to.radius));
                let length = self.graph.length(edge);
                for lower in from.beads..to.beads {
                    let radius = (self.beading.transition_thickness(lower) / 2.0).clamp(low, high);
                    let at = length * (radius - low) / (high - low);
                    self.t.middles.push(Middle { at, lower, radius, dropped: false });
                }
            }
            self.t.ranges.push([start, self.t.middles.len() as u32]);
        }
    }

    // Orca: SkeletalTrapezoidation.cpp::filterTransitionMids
    fn drop_nearby(&mut self) {
        let mut found = Vec::new();
        for edge in self.graph.edge_ids() {
            if let Some(last) = self.last_middle(edge) {
                self.drop_with_neighbours(edge, edge, last, true, &mut found);
            }
            if let Some(first) = self.first_middle(edge) {
                self.drop_with_neighbours(
                    edge,
                    self.graph.edges[edge as usize].twin,
                    first,
                    false,
                    &mut found,
                );
            }
        }
    }

    /// Drops a transition on `edge` if, on from the end of `towards`, others undo it or the skeleton ends soon.
    fn drop_with_neighbours(
        &mut self,
        edge: u32,
        towards: u32,
        index: usize,
        up: bool,
        found: &mut Vec<usize>,
    ) {
        let middle = self.t.middles[index];
        let rest = if up { self.graph.length(edge) - middle.at } else { middle.at };
        found.clear();
        self.neighbours(towards, &middle, rest, up, found);
        let mut dropped = !found.is_empty();
        let (stays, goes) =
            if up { (middle.lower, middle.lower + 1) } else { (middle.lower + 1, middle.lower) };
        if dropped {
            self.replace_count(towards, goes, stays);
            for &i in &*found {
                self.t.middles[i].dropped = true;
            }
        }
        let anchor = self.beading.transition_anchor(middle.lower);
        let share = if up { 1.0 - anchor } else { anchor };
        let half = share * self.beading.transition_length(middle.lower);
        dropped |= self.ends_within(towards, rest, half, stays);
        if dropped {
            self.t.middles[index].dropped = true;
        }
    }

    /// Finds the transitions in every direction that cancel out with `origin`. All directions need one.
    // Orca: SkeletalTrapezoidation.cpp::dissolveNearbyTransitions
    fn neighbours(&self, start: u32, origin: &Middle, travelled: f64, up: bool, found: &mut Vec<usize>) {
        let before = found.len();
        if travelled > NEARBY {
            return;
        }
        for edge in self.graph.onward(start).filter(|&e| self.graph.is_central(e)) {
            let length = self.graph.length(edge);
            let deviation = (origin.radius - f64::from(self.graph.from(edge).radius)).abs() * 2.0;
            // An odd number of beads changes the middle one only, an even number two of them.
            let odd = (origin.lower % 2 == 1) == up;
            if if odd { deviation } else { deviation / 2.0 } > self.max_deviation {
                found.truncate(before);
                return;
            }
            let upward = self.graph.is_upward(edge);
            let aligned = if upward { edge } else { self.graph.edges[edge as usize].twin };
            let here = found.len();
            for i in self.middles(aligned) {
                let middle = self.t.middles[i];
                let at = if upward { middle.at } else { length - middle.at };
                if !middle.dropped && middle.lower == origin.lower && travelled + at < NEARBY {
                    found.push(i);
                }
            }
            if found.len() == here {
                self.neighbours(edge, origin, travelled + length, up, found);
                if found.len() == here {
                    found.truncate(before);
                    return;
                }
            }
        }
    }

    // Orca: SkeletalTrapezoidation.cpp::dissolveBeadCountRegion
    fn replace_count(&mut self, start: u32, old: i32, new: i32) {
        let mut open = vec![start];
        while let Some(edge) = open.pop() {
            let node = self.graph.to_mut(edge);
            if node.beads == old {
                node.beads = new;
                open.extend(self.graph.onward(edge).filter(|&e| self.graph.is_central(e)));
            }
        }
    }

    /// Whether the skeleton ends within `limit`. If so, sets the number of beads on the way there.
    // Orca: SkeletalTrapezoidation.cpp::filterEndOfCentralTransition
    fn ends_within(&mut self, start: u32, travelled: f64, limit: f64, beads: i32) -> bool {
        if travelled > limit {
            return false;
        }
        let onward: Vec<u32> = self.graph.onward(start).filter(|&e| self.graph.is_central(e)).collect();
        let mut ends = onward.is_empty() && travelled < limit;
        for edge in onward {
            ends |= self.ends_within(edge, travelled + self.graph.length(edge), limit, beads);
        }
        if ends {
            self.graph.to_mut(start).beads = beads;
        }
        ends
    }

    // Orca: SkeletalTrapezoidation.cpp::generateAllTransitionEnds
    fn find_ends(&mut self) {
        self.t.ends.clear();
        for edge in self.graph.edge_ids() {
            for i in self.middles(edge) {
                let Middle { at, lower, dropped, .. } = self.t.middles[i];
                if dropped {
                    continue;
                }
                let twin = self.graph.edges[edge as usize].twin;
                let anchor = self.beading.transition_anchor(lower);
                let length = self.beading.transition_length(lower);
                let start = self.graph.length(edge) - at;
                let half = anchor * length;
                self.find_end(twin, start, start + half, half, anchor, 0.0, lower);
                let half = (1.0 - anchor) * length;
                self.find_end(edge, at, at + half, half, anchor, 1.0, lower);
            }
        }
    }

    /// Follows a transition from `start` on the edge, where it is at `start_ratio`, until `end`, which may lie beyond the
    /// edge. Returns whether all ways it went on lead to fewer beads, so that it does not end there.
    // Orca: SkeletalTrapezoidation.cpp::generateTransitionEnd
    fn find_end(
        &mut self,
        edge: u32,
        start: f64,
        end: f64,
        half: f64,
        start_ratio: f64,
        end_ratio: f64,
        lower: i32,
    ) -> bool {
        let length = self.graph.length(edge);
        if !self.graph.is_central(edge) {
            return false;
        }
        if end <= length {
            self.t.ends.push(End { edge, at: end, beads: lower + i32::from(end_ratio > 0.0) });
            return false;
        }
        let up = end_ratio > start_ratio;
        let ratio = end_ratio - (end_ratio - start_ratio) * (end - length) / (end - start);
        let onward: Vec<u32> = self.graph.onward(edge).filter(|&e| self.graph.is_central(e)).collect();
        let forks = onward.len() > 1;
        let mut only_down = true;
        let mut went_on = false;
        for next in onward {
            if forks && up && self.goes_down(next, 0.0, end - length + half, lower) {
                continue;
            }
            only_down &= self.find_end(next, 0.0, end - length, half, ratio, end_ratio, lower);
            went_on = true;
        }
        if !up || (went_on && !only_down) {
            let node = self.graph.to_mut(edge);
            node.transition = ratio;
            node.beads = lower;
        }
        only_down
    }

    /// Whether the number of beads falls to `lower` that way.
    // Orca: SkeletalTrapezoidation.cpp::isGoingDown
    fn goes_down(&self, edge: u32, travelled: f64, limit: f64, lower: i32) -> bool {
        let to = self.graph.to(edge);
        if to.radius == 0 {
            return true;
        }
        if to.beads > lower + 1 {
            return false;
        }
        let up = to.radius >= self.graph.from(edge).radius;
        let length = self.graph.length(edge);
        let middle =
            if up { self.first_middle(edge) } else { self.last_middle(self.graph.edges[edge as usize].twin) };
        if let Some(middle) = middle.map(|i| self.t.middles[i]) {
            let at = if up { middle.at } else { length - middle.at };
            if middle.lower == lower && travelled + at < limit {
                return true;
            }
        }
        if travelled + length > limit {
            return false;
        }
        if to.beads < lower || (to.beads == lower && to.transition <= 0.0) {
            return true;
        }
        let mut onward = self.graph.onward(edge).filter(|&e| self.graph.is_central(e)).peekable();
        onward.peek().is_some() && onward.all(|e| self.goes_down(e, travelled + length, limit, lower))
    }

    // Orca: SkeletalTrapezoidation.cpp::applyTransitions
    fn split(&mut self) {
        for end in &mut self.t.ends {
            let twin = self.graph.edges[end.edge as usize].twin;
            if twin < end.edge {
                end.at = self.graph.length(end.edge) - end.at;
                end.edge = twin;
            }
        }
        self.t.ends.sort_by(|a, b| a.edge.cmp(&b.edge).then(a.at.total_cmp(&b.at)));
        for ends in self.t.ends.chunk_by(|a, b| a.edge == b.edge) {
            let mut rest = ends[0].edge;
            let [from, to] = [self.graph.edges[rest as usize].from, self.graph.edges[rest as usize].to];
            let length = self.graph.length(rest);
            let mut passed = 0.0;
            for end in ends {
                let near = if end.at < length / 2.0 { from } else { to };
                let near = &mut self.graph.nodes[near as usize];
                if (end.at < SNAP || end.at > length - SNAP) && near.beads == end.beads {
                    near.transition = 0.0;
                    continue;
                }
                // Splitting at the very end would leave an edge without direction.
                let at = end.at.clamp(1.0, (length - 1.0).max(1.0)) - passed;
                if at < 1.0 || self.graph.length(rest) - at < 1.0 {
                    continue;
                }
                rest = self.graph.split(rest, at, end.beads);
                debug_assert_ne!(rest, NONE);
                passed += at;
            }
        }
    }
}
