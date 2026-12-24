//! Links the ends of infill lines along the boundary they end at, so that the nozzle need not stop, and hooks onto the wall
//! where nothing is near enough.

use std::ops::ControlFlow;

use rslicer_geometry::{EPSILON, MultiPolygon, Path, Point, Rect, Ring, Segment, SegmentTree, glam::DVec2};

use crate::lines::Lines;

const SLACK: f64 = EPSILON as f64;
const NONE: u32 = u32::MAX;
const BACK: usize = 0;
const FORWARD: usize = 1;
/// From how many places along a ring to try the order of links.
const STARTS: u32 = 4;

/// How to connect lines. Lengths in units.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Links {
    /// Distance between two solid lines.
    pub spacing: f64,
    /// Length of a hook.
    pub anchor: f64,
    /// Longest way along the boundary from one line to the next.
    pub max: f64,
    /// Lines side by side that make up one.
    pub multiline: u32,
}

impl Links {
    /// Whether lines stay as they are.
    // Orca: FillBase.hpp::FillParams::dont_connect
    pub fn are_off(&self) -> bool {
        self.max < 0.05 * rslicer_geometry::UNITS_PER_MM
    }
}

/// The end of a line on the boundary. End `2 * i` is the first point of line `i`, end `2 * i + 1` its last.
///
/// Pairs belong to the directions [`BACK`] and [`FORWARD`] along the ring.
#[derive(Clone, Copy)]
struct End {
    /// [`NONE`] for an end inside the area.
    ring: u32,
    segment: u32,
    /// Distance along the ring from its first point.
    at: f64,
    /// The ends next to it on the ring. An end that is alone is its own neighbour.
    next: [u32; 2],
    /// How far the boundary is free of other lines.
    free: [f64; 2],
    /// Something lies between here and the neighbour.
    trimmed: [bool; 2],
    /// Already joined or hooked, or covered by a line passing by.
    used: bool,
    open: bool,
    joint: Joint,
}

#[derive(Clone, Copy)]
enum Joint {
    None,
    To { end: u32, direction: usize },
    Hook { length: f64, direction: usize },
}

impl End {
    fn trim(&mut self, direction: usize, free: f64) {
        if free < self.free[direction] {
            self.free[direction] = free;
            self.trimmed[direction] = true;
        }
    }

    fn close(&mut self, direction: usize) {
        self.free[direction] = 0.0;
        self.trimmed[direction] = true;
        self.used = true;
    }
}

struct Connector<'a> {
    lines: &'a Lines,
    links: Links,
    rings: Vec<&'a Ring>,
    /// Distance of each point along its ring, for all rings one after another.
    along: Vec<f64>,
    /// Start of each ring in `along`. A ring has one value more than points: its length.
    starts: Vec<u32>,
    ends: Vec<End>,
    /// The ends on each ring in order, as a range of `sorted`.
    on_ring: Vec<std::ops::Range<usize>>,
    sorted: Vec<u32>,
    /// Disjoint sets of lines joined so far, named after the lowest.
    joined: Vec<u32>,
}

/// Appends the connected lines to `out`.
// Orca: FillBase.cpp::Fill::connect_infill
pub(crate) fn connect(lines: &Lines, boundary: &MultiPolygon, links: Links, out: &mut Lines) {
    if links.are_off() {
        out.append(&lines.chained());
        return;
    }
    let mut connector = Connector::new(lines, boundary, links);
    connector.join_near_ends();
    connector.serve_open_ends();
    connector.emit(out);
}

/// The lowest member of the set that `i` is in.
fn find(sets: &mut [u32], mut i: u32) -> u32 {
    while sets[i as usize] != i {
        sets[i as usize] = sets[sets[i as usize] as usize];
        i = sets[i as usize];
    }
    i
}

fn unite(sets: &mut [u32], a: u32, b: u32) {
    let (a, b) = (find(sets, a), find(sets, b));
    sets[a.max(b) as usize] = a.min(b);
}

impl<'a> Connector<'a> {
    // Orca: FillBase.cpp::create_boundary_infill_graph
    fn new(lines: &'a Lines, boundary: &'a MultiPolygon, links: Links) -> Self {
        let rings: Vec<&Ring> = boundary.rings().collect();
        let tree = SegmentTree::from_rings(rings.iter().copied());
        let (mut along, mut starts) =
            (Vec::with_capacity(tree.len() + rings.len()), Vec::with_capacity(rings.len()));
        for ring in &rings {
            starts.push(along.len() as u32);
            let mut length = 0.0;
            along.push(length);
            along.extend(ring.segments().map(|s| {
                length += s.length();
                length
            }));
        }
        let end = |p: Point| {
            let mut end = End {
                ring: NONE,
                segment: 0,
                at: 0.0,
                next: [NONE; 2],
                free: [f64::MAX; 2],
                trimmed: [false; 2],
                used: false,
                open: true,
                joint: Joint::None,
            };
            if let Some(near) = tree.nearest_within(p, SLACK) {
                let (ring, segment) = tree.locate(near.segment);
                let base = starts[ring] as usize;
                let at = along[base + segment] + rings[ring][segment].distance(p);
                (end.ring, end.segment) = (ring as u32, segment as u32);
                end.at = at.min(along[base + segment + 1]);
            }
            end
        };
        let ends: Vec<End> = lines.iter().flat_map(|l| [end(l[0]), end(l[l.len() - 1])]).collect();

        let mut sorted: Vec<u32> =
            (0..ends.len() as u32).filter(|&e| ends[e as usize].ring != NONE).collect();
        let key = |e: u32| &ends[e as usize];
        sorted.sort_by(|&a, &b| {
            let (x, y) = (key(a), key(b));
            x.ring.cmp(&y.ring).then(x.segment.cmp(&y.segment)).then(x.at.total_cmp(&y.at)).then(a.cmp(&b))
        });
        let mut on_ring = Vec::with_capacity(rings.len());
        let mut first = 0;
        for ring in 0..rings.len() as u32 {
            let count = sorted[first..].iter().take_while(|&&e| ends[e as usize].ring == ring).count();
            on_ring.push(first..first + count);
            first += count;
        }
        let joined = (0..lines.len() as u32).collect();
        let mut out = Self { lines, links, rings, along, starts, ends, on_ring, sorted, joined };
        for range in out.on_ring.clone() {
            let count = range.len();
            for i in 0..count {
                let at = |i: usize| out.sorted[range.start + i % count];
                let (own, next) = (at(i), at(i + 1));
                let distance =
                    if own == next { out.ring_length(own) } else { out.distance(own, next, FORWARD) };
                out.ends[own as usize].next[FORWARD] = next;
                out.ends[own as usize].free[FORWARD] = distance;
                out.ends[next as usize].next[BACK] = own;
                out.ends[next as usize].free[BACK] = distance;
            }
        }
        out.mark_covered(&tree);
        out
    }

    fn ring_length(&self, end: u32) -> f64 {
        let ring = self.ends[end as usize].ring as usize;
        self.along[self.starts[ring] as usize + self.rings[ring].len()]
    }

    /// Distance along the ring from one end to another.
    fn distance(&self, from: u32, to: u32, direction: usize) -> f64 {
        let (a, b) = (self.ends[from as usize].at, self.ends[to as usize].at);
        let d = if direction == FORWARD { b - a } else { a - b };
        if d < 0.0 { d + self.ring_length(from) } else { d }
    }

    /// Finds the parts of the boundary where lines already pass close by, so that nothing is printed there twice.
    // Orca: FillBase.cpp::mark_boundary_segments_touching_infill
    fn mark_covered(&mut self, tree: &SegmentTree) {
        let radius = 0.8 * self.links.spacing;
        let clip = 1.7 * self.links.spacing;
        for i in 0..self.lines.len() {
            let line = self.lines.get(i);
            let mut before = 0.0;
            let length = line.length();
            for segment in line.segments() {
                let own = segment.length();
                // The ends of the line are meant to touch.
                let (from, to) = (clip - before, length - clip - before);
                before += own;
                if to <= 0.0 || from >= own || from >= to || own == 0.0 {
                    continue;
                }
                let (a, b) = (segment.a.as_f64(), segment.b.as_f64());
                let a = if from > 0.0 { a.lerp(b, from / own) } else { a };
                let b = if to < own { segment.a.as_f64().lerp(b, to / own) } else { b };
                let bounds = Rect::new(Point::from_f64(a), Point::from_f64(b)).inflated(radius + SLACK);
                let _ = tree.visit_in_rect(bounds, |index, boundary| {
                    let (ring, segment) = tree.locate(index);
                    if !self.on_ring[ring].is_empty()
                        && let Some(covered) = within(boundary, [a, b], radius)
                    {
                        let base = self.along[self.starts[ring] as usize + segment];
                        self.cover(ring, covered.map(|x| base + x));
                    }
                    ControlFlow::Continue(())
                });
            }
        }
    }

    fn cover(&mut self, ring: usize, covered: [f64; 2]) {
        let on_ring = &self.sorted[self.on_ring[ring].clone()];
        let at = |e: u32| self.ends[e as usize].at;
        let first_from = |x: f64| on_ring.partition_point(|&e| at(e) < x) % on_ring.len();
        let high = on_ring[first_from(covered[1])];
        let mut low = on_ring[first_from(covered[0])];
        if at(low) != covered[0] || on_ring.len() == 1 {
            low = self.ends[low as usize].next[BACK];
        }
        let length = self.ring_length(low);
        let gap = |from: f64, to: f64| if to < from { to - from + length } else { to - from };
        let (before, after) = (gap(at(low), covered[0]), gap(covered[1], at(high)));
        let mut end = self.ends[low as usize].next[FORWARD];
        while end != high && low != high {
            self.ends[end as usize].close(BACK);
            self.ends[end as usize].close(FORWARD);
            end = self.ends[end as usize].next[FORWARD];
        }
        self.ends[low as usize].trim(FORWARD, before);
        self.ends[high as usize].trim(BACK, after);
    }

    /// Whether the boundary between an end and its neighbour is free.
    fn can_join(&self, end: u32, direction: usize) -> bool {
        let own = &self.ends[end as usize];
        let other = &self.ends[own.next[direction] as usize];
        own.next[direction] != end
            && !own.used
            && !other.used
            && !own.trimmed[direction]
            && !other.trimmed[1 - direction]
    }

    fn join_length(&self) -> f64 {
        let Links { spacing, anchor, max, .. } = self.links;
        // Two hooks could meet.
        if anchor > SLACK { max.max(2.0 * anchor + spacing) } else { max }
    }

    /// Joins neighbours on the boundary, or hooks both if they are too far apart. The nearest go first.
    fn join_near_ends(&mut self) {
        let mut arcs: Vec<(f64, u32)> = (0..self.ends.len() as u32)
            .filter(|&e| self.ends[e as usize].ring != NONE && self.can_join(e, FORWARD))
            .map(|e| (self.distance(e, self.ends[e as usize].next[FORWARD], FORWARD), e))
            .collect();
        arcs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));

        // Distances often are about the same. Then going around the boundary in order can join more, and where to start
        // matters too.
        let mut most = self.count_joins(&arcs);
        let bucket = |length: f64| (length / (0.5 * self.links.spacing)).round() as i64;
        for start in 0..STARTS {
            let from_start = |end: &End| {
                let ring = end.ring as usize;
                let length = self.along[self.starts[ring] as usize + self.rings[ring].len()];
                (end.at - length * f64::from(start) / f64::from(STARTS)).rem_euclid(length)
            };
            for backwards in [false, true] {
                let mut ordered = arcs.clone();
                ordered.sort_by(|a, b| {
                    let (x, y) = (&self.ends[a.1 as usize], &self.ends[b.1 as usize]);
                    let along = from_start(x).total_cmp(&from_start(y));
                    bucket(a.0)
                        .cmp(&bucket(b.0))
                        .then(x.ring.cmp(&y.ring))
                        .then(if backwards { along.reverse() } else { along })
                        .then(a.1.cmp(&b.1))
                });
                let count = self.count_joins(&ordered);
                if count > most {
                    (most, arcs) = (count, ordered);
                }
            }
        }

        for (length, end) in arcs {
            let other = self.ends[end as usize].next[FORWARD];
            if self.ends[end as usize].used
                || self.ends[other as usize].used
                || self.is_gap_in_multiline(length)
            {
                continue;
            }
            if find(&mut self.joined, end / 2) == find(&mut self.joined, other / 2) {
                continue;
            }
            if length < self.join_length() {
                self.join(end, other, FORWARD);
            } else if self.links.anchor > SLACK {
                self.hook(end, FORWARD, self.links.anchor);
                self.hook(other, BACK, self.links.anchor);
            }
        }
    }

    /// Lines of the same strand should not be joined to each other.
    fn is_gap_in_multiline(&self, length: f64) -> bool {
        self.links.multiline > 1 && length < self.links.spacing * f64::from(self.links.multiline)
    }

    /// The number of joins that an order would give.
    fn count_joins(&self, arcs: &[(f64, u32)]) -> usize {
        let mut used: Vec<bool> = self.ends.iter().map(|e| e.used).collect();
        let mut joined = self.joined.clone();
        let mut open = vec![true; self.ends.len()];
        let mut joins = 0;
        let anchored = self.links.anchor > SLACK;
        for &(length, end) in arcs {
            let other = self.ends[end as usize].next[FORWARD];
            if used[end as usize] || used[other as usize] || self.is_gap_in_multiline(length) {
                continue;
            }
            if find(&mut joined, end / 2) == find(&mut joined, other / 2) {
                continue;
            }
            if length < self.join_length() {
                unite(&mut joined, end / 2, other / 2);
                (open[end as usize], open[other as usize]) = (false, false);
                joins += 1;
            } else if !anchored {
                continue;
            }
            used[end as usize] = true;
            used[other as usize] = true;
        }
        for end in 0..self.ends.len() as u32 {
            let own = &self.ends[end as usize];
            if used[end as usize] || own.ring == NONE {
                continue;
            }
            let reach = |direction: usize| {
                let other = own.next[direction];
                let trimmed = own.trimmed[direction] || self.ends[other as usize].trimmed[1 - direction];
                if other == end || used[other as usize] || trimmed {
                    f64::MAX
                } else {
                    self.distance(end, other, direction)
                }
            };
            let reaches = [reach(BACK), reach(FORWARD)];
            used[end as usize] = anchored;
            for direction in nearest_first(reaches) {
                if reaches[direction] > self.join_length() {
                    break;
                }
                let other = own.next[direction];
                if find(&mut joined, end / 2) == find(&mut joined, other / 2) {
                    continue;
                }
                unite(&mut joined, end / 2, other / 2);
                used[end as usize] = true;
                used[other as usize] = true;
                (open[end as usize], open[other as usize]) = (false, false);
                joins += 1;
                break;
            }
        }
        // Ends that come close by their hooks get joined later.
        for end in 0..self.ends.len() as u32 {
            let own = &self.ends[end as usize];
            let other = own.next[FORWARD];
            if own.ring == NONE || !open[end as usize] || !open[other as usize] {
                continue;
            }
            let hook = own.free[FORWARD].max(self.ends[other as usize].free[BACK]).min(self.links.anchor);
            if self.distance(end, other, FORWARD) - hook < 2.0 * self.links.spacing
                && find(&mut joined, end / 2) != find(&mut joined, other / 2)
            {
                unite(&mut joined, end / 2, other / 2);
                joins += 1;
            }
        }
        joins
    }

    /// Joins or hooks the ends that are left.
    fn serve_open_ends(&mut self) {
        for end in 0..self.ends.len() as u32 {
            if self.ends[end as usize].used || self.ends[end as usize].ring == NONE {
                continue;
            }
            let reaches = [BACK, FORWARD].map(|direction| {
                if self.can_join(end, direction) {
                    self.distance(end, self.ends[end as usize].next[direction], direction)
                } else {
                    f64::MAX
                }
            });
            let mut joined = false;
            for direction in nearest_first(reaches) {
                if reaches[direction] == f64::MAX || reaches[direction] > self.join_length() {
                    break;
                }
                let other = self.ends[end as usize].next[direction];
                if find(&mut self.joined, end / 2) != find(&mut self.joined, other / 2) {
                    self.join(end, other, direction);
                    joined = true;
                    break;
                }
            }
            if joined || self.links.anchor <= SLACK {
                continue;
            }
            // A hook towards another open end shortens the way there. If both are as far, the one with more room holds
            // better.
            let free = self.ends[end as usize].free;
            let open = [BACK, FORWARD].map(|direction| self.distance_to_open_end(end, direction));
            let direction = if open[BACK] < open[FORWARD] - SLACK && free[BACK] > SLACK {
                BACK
            } else if open[FORWARD] < open[BACK] - SLACK && free[FORWARD] > SLACK {
                FORWARD
            } else if free[BACK] > free[FORWARD] {
                BACK
            } else {
                FORWARD
            };
            let length = self.links.anchor.min(self.hook_limit(end, direction));
            if free[direction] > SLACK {
                self.hook(end, direction, length.max(0.0));
            }
        }
    }

    fn distance_to_open_end(&mut self, end: u32, direction: usize) -> f64 {
        let own = find(&mut self.joined, end / 2);
        let mut distance = 0.0;
        let mut at = end;
        for _ in 0..64 {
            let other = self.ends[at as usize].next[direction];
            if other == end {
                break;
            }
            distance += self.distance(at, other, direction);
            if self.ends[other as usize].open && find(&mut self.joined, other / 2) != own {
                return distance;
            }
            at = other;
        }
        f64::MAX
    }

    /// How long a hook may get before it covers the line next to it in a strand of several.
    fn hook_limit(&self, end: u32, direction: usize) -> f64 {
        let other = self.ends[end as usize].next[direction];
        let strand = self.links.spacing * f64::from(self.links.multiline);
        if self.links.multiline <= 1 || other == end {
            return f64::MAX;
        }
        let line = self.lines.get(end as usize / 2);
        let p = self.point(end);
        let mut inwards = DVec2::ZERO;
        for i in 1..line.len() {
            inwards = (p - line[if end.is_multiple_of(2) { i } else { line.len() - 1 - i }]).as_f64();
            if inwards.length() >= 2.0 * strand {
                break;
            }
        }
        let to_other = (self.point(other) - p).as_f64();
        let across = inwards.normalize_or_zero().perp_dot(to_other).abs();
        if across > SLACK && across < strand {
            self.distance(end, other, direction)
                - 0.5 * self.links.spacing * (1.0 + to_other.length() / across)
        } else {
            f64::MAX
        }
    }

    fn point(&self, end: u32) -> Point {
        let line = self.lines.get(end as usize / 2);
        if end.is_multiple_of(2) { line[0] } else { line[line.len() - 1] }
    }

    // Orca: FillBase.cpp::take
    fn join(&mut self, end: u32, other: u32, direction: usize) {
        self.ends[end as usize].joint = Joint::To { end: other, direction };
        self.ends[other as usize].joint = Joint::To { end, direction: 1 - direction };
        self.ends[end as usize].close(direction);
        self.ends[other as usize].close(1 - direction);
        self.ends[end as usize].open = false;
        self.ends[other as usize].open = false;
        unite(&mut self.joined, end / 2, other / 2);
    }

    // Orca: FillBase.cpp::take_limited
    fn hook(&mut self, end: u32, direction: usize, max: f64) {
        let own = self.ends[end as usize];
        if own.used || own.free[direction] <= SLACK {
            return;
        }
        let other = own.next[direction];
        let gap = if other == end { self.ring_length(end) } else { self.distance(end, other, direction) };
        let length = max.min(own.free[direction]).min(gap - 0.5 * self.links.spacing).max(0.0);
        self.ends[end as usize].close(direction);
        if other == end {
            self.ends[end as usize].close(1 - direction);
        }
        if length > SLACK {
            self.ends[other as usize].trim(1 - direction, gap - length);
            self.ends[end as usize].joint = Joint::Hook { length, direction };
        }
    }

    /// Follows the boundary from an end, for a distance or up to another end.
    fn walk(&self, end: u32, direction: usize, length: f64, out: &mut impl FnMut(Point)) {
        let from = &self.ends[end as usize];
        let ring = self.rings[from.ring as usize];
        let along = &self.along[self.starts[from.ring as usize] as usize..][..=ring.len()];
        let n = ring.len();
        let mut last = self.point(end);
        let mut done = 0.0;
        let mut at = from.at;
        let mut segment = from.segment as usize;
        for _ in 0..=n {
            // The next corner, how far it is, and the segment after it.
            let (corner, step) = if direction == FORWARD {
                ((segment + 1) % n, along[segment + 1] - at)
            } else {
                (segment, at - along[segment])
            };
            if done + step >= length {
                if step > 0.0 {
                    let t = (length - done) / step;
                    out(Point::from_f64(last.as_f64().lerp(ring[corner].as_f64(), t)));
                }
                return;
            }
            done += step;
            last = ring[corner];
            out(last);
            if direction == FORWARD {
                segment = corner;
                at = along[segment];
            } else {
                segment = (corner + n - 1) % n;
                at = along[segment + 1];
            }
        }
    }

    /// Writes the lines and what joins them, ordered by the first line of each chain.
    fn emit(&self, out: &mut Lines) {
        let mut done = vec![false; self.lines.len()];
        let mut hook = Vec::new();
        for line in 0..self.lines.len() as u32 {
            if done[line as usize] {
                continue;
            }
            // Chains have two ends, because lines are only joined when they are not yet.
            let mut start = 2 * line;
            while let Joint::To { end, .. } = self.ends[start as usize].joint {
                start = end ^ 1;
            }
            if let Joint::Hook { length, direction } = self.ends[start as usize].joint {
                self.walk(start, direction, length, &mut |p| hook.push(p));
                out.extend_points(hook.drain(..).rev());
            }
            loop {
                done[start as usize / 2] = true;
                let points: &Path = self.lines.get(start as usize / 2);
                if start.is_multiple_of(2) {
                    out.extend_points(points.iter().copied());
                } else {
                    out.extend_points(points.iter().rev().copied());
                }
                let last = start ^ 1;
                match self.ends[last as usize].joint {
                    Joint::None => break,
                    Joint::Hook { length, direction } => {
                        self.walk(last, direction, length, &mut |p| out.push_point(p));
                        break;
                    }
                    Joint::To { end, direction } => {
                        // The last point is that of the next line.
                        let length = self.distance(last, end, direction);
                        self.walk(last, direction, length - 0.5, &mut |p| hook.push(p));
                        hook.pop();
                        out.extend_points(hook.drain(..));
                        start = end;
                    }
                }
            }
            out.end_line();
        }
    }
}

fn nearest_first(reaches: [f64; 2]) -> [usize; 2] {
    if reaches[FORWARD] < reaches[BACK] { [FORWARD, BACK] } else { [BACK, FORWARD] }
}

/// The part of `segment` closer than `radius` to a line, as distances from its first point.
// Orca: FillBase.cpp::line_rounded_thick_segment_collision
fn within(segment: Segment, line: [DVec2; 2], radius: f64) -> Option<[f64; 2]> {
    let a = segment.a.as_f64();
    let v = segment.b.as_f64() - a;
    let length = v.length();
    if length == 0.0 {
        return None;
    }
    let v = v / length;
    let mut out = [f64::MAX, f64::MIN];
    let mut extend = |from: f64, to: f64| {
        let (from, to) = (from.max(0.0), to.min(length));
        if from <= to {
            out = [out[0].min(from), out[1].max(to)];
        }
    };
    for p in line {
        let (along, across) = (v.dot(p - a), v.perp_dot(p - a));
        let half = radius * radius - across * across;
        if half >= 0.0 {
            extend(along - half.sqrt(), along + half.sqrt());
        }
    }
    // The band beside the line, between its ends.
    let u = line[1] - line[0];
    let width = u.length();
    if width > 0.0 {
        let u = u / width;
        let mut band = [0.0, length];
        for (start, slope, low, high) in [
            (u.dot(a - line[0]), u.dot(v), 0.0, width),
            (u.perp_dot(a - line[0]), u.perp_dot(v), -radius, radius),
        ] {
            if slope.abs() < 1e-12 {
                if start < low || start > high {
                    band = [1.0, 0.0];
                }
                continue;
            }
            let (p, q) = ((low - start) / slope, (high - start) / slope);
            band = [band[0].max(p.min(q)), band[1].min(p.max(q))];
        }
        if band[0] <= band[1] {
            extend(band[0], band[1]);
        }
    }
    (out[0] <= out[1]).then_some(out)
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Polygon, UNITS_PER_MM};

    use super::*;

    fn mm(x: f64, y: f64) -> Point {
        Point::from_f64(DVec2::new(x, y) * UNITS_PER_MM)
    }

    fn square(size: f64) -> MultiPolygon {
        use rslicer_geometry::AreaOps;
        Polygon::from(Rect::new(mm(0.0, 0.0), mm(size, size))).merged()
    }

    fn uprights(xs: &[f64]) -> Lines {
        let mut lines = Lines::default();
        xs.iter().for_each(|&x| lines.push(&[mm(x, 0.0), mm(x, 10.0)]));
        lines
    }

    fn links(anchor: f64, max: f64) -> Links {
        Links {
            spacing: 0.4 * UNITS_PER_MM,
            anchor: anchor * UNITS_PER_MM,
            max: max * UNITS_PER_MM,
            multiline: 1,
        }
    }

    fn connected(lines: &Lines, links: Links) -> Lines {
        let mut out = Lines::default();
        connect(lines, &square(10.0), links, &mut out);
        out
    }

    #[test]
    fn near_lines_become_a_zigzag() {
        let lines = uprights(&[2.0, 4.0, 6.0]);
        let out = connected(&lines, links(0.0, 3.0));
        assert_eq!(out.len(), 1);
        assert!((out.length() - 34.0 * UNITS_PER_MM).abs() < 1.0);
    }

    #[test]
    fn far_lines_get_hooks() {
        let out = connected(&uprights(&[2.0, 6.0]), links(1.0, 1.0));
        assert_eq!(out.len(), 2);
        // Both ends of both lines.
        assert!((out.length() - 24.0 * UNITS_PER_MM).abs() < 1.0, "{out:?}");
        // Around a corner.
        let out = connected(&uprights(&[2.0]), links(3.0, 3.0));
        assert_eq!(out.len(), 1);
        assert!(out.length() > 15.0 * UNITS_PER_MM);
    }

    #[test]
    fn no_joint_where_a_line_passes_by() {
        let mut lines = Lines::default();
        // The middle one bends along the edge between the ends of the others.
        lines.push(&[mm(1.0, 0.0), mm(1.0, 10.0)]);
        lines.push(&[mm(5.0, 10.0), mm(5.0, 0.1), mm(3.0, 0.1), mm(3.0, 5.0)]);
        lines.push(&[mm(6.0, 0.0), mm(6.0, 10.0)]);
        let out = connected(&lines, links(0.0, 5.5));
        let bottom = out.iter().flat_map(|l| l.segments()).filter(|s| s.a.y == 0 && s.b.y == 0).count();
        assert_eq!(bottom, 0, "{out:?}");
    }

    #[test]
    fn rounding_does_not_choose_the_side_of_a_hook() {
        let mut lines = Lines::default();
        // The only other end is on the far side, 10 nm nearer by the left.
        lines.push(&[mm(5.0, 0.0), mm(5.0, 4.0)]);
        lines.push(&[mm(4.99999, 10.0), mm(5.0, 7.0)]);
        // Other lines take some of the wall on both sides, and more on the left.
        lines.push(&[mm(1.0, 0.1), mm(4.0, 0.1)]);
        lines.push(&[mm(7.5, 0.1), mm(9.5, 0.1)]);
        let out = connected(&lines, links(2.0, 2.0));
        let hook = out.iter().flat_map(|line| line.iter()).filter(|p| p.y == 0 && p.x != mm(5.0, 0.0).x);
        assert_eq!(hook.copied().collect::<Vec<_>>(), [mm(7.0, 0.0)], "{out:?}");
    }

    #[test]
    fn free_ends_stay() {
        let mut lines = Lines::default();
        lines.push(&[mm(3.0, 3.0), mm(3.0, 6.0)]);
        assert_eq!(connected(&lines, links(2.0, 5.0)), lines);
    }
}
