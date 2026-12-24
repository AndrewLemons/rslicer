//! Anchors lines that end on other lines instead of a wall, as those of adaptive cubic infill.
// Orca: FillAdaptive.cpp::connect_lines_using_hooks

use std::ops::ControlFlow;

use rslicer_geometry::{EPSILON, KdTree, MultiPolygon, Point, Segment, SegmentTree, glam::DVec2};

use crate::lines::Lines;

const SLACK: f64 = EPSILON as f64;
/// Ends closer than this belong together, in units.
const TOUCHING: f64 = 120.0;
/// How far an end may be from the line it ends on, in units.
const ON_LINE: f64 = 100.0;

/// The end of a line on another line.
struct Joint {
    /// The line it ends on.
    onto: u32,
    line: u32,
    at: Point,
    /// Whether the line comes from the left side of the other one.
    left: bool,
    used: bool,
}

struct Hooks {
    /// The straight lines as they came.
    sources: Vec<Segment>,
    /// The same with hooks, or empty when they became a part of another one.
    paths: Vec<Vec<Point>>,
    /// Which path a line went into.
    joined: Vec<u32>,
    lines: SegmentTree,
    walls: SegmentTree,
    /// How far the middle of a hook is from that of the line it lies along.
    offset: f64,
    /// How far a hook stays away from a line in its way.
    clearance: f64,
    length: f64,
    max_length: f64,
}

/// Bends the ends of straight lines that end on others, so that they run along those for `length`. If the next one is
/// not farther away than `max_length`, both are joined. All lengths are in units.
pub(crate) fn hook_ends(
    lines: &Lines,
    area: &MultiPolygon,
    spacing: f64,
    length: f64,
    max_length: f64,
    out: &mut Lines,
) {
    if lines.len() < 2 {
        out.append(lines);
        return;
    }
    let (sources, touching) = merge_straight(lines);
    let mut hooks = Hooks {
        paths: sources.iter().map(|s| vec![s.a, s.b]).collect(),
        joined: (0..sources.len() as u32).collect(),
        lines: SegmentTree::from_segments(sources.iter().copied()),
        walls: SegmentTree::from_rings(area.rings()),
        sources,
        // An overlap of a fifth, slightly less than what is allowed along walls.
        offset: 0.81 * spacing,
        clearance: 0.375 * spacing,
        length,
        max_length,
    };
    let mut joints = hooks.find_joints(&touching);
    hooks.join_touching(&touching);
    hooks.serve(&mut joints);
    hooks.paths.iter().for_each(|path| out.push(path));
}

/// Puts lines together again that were cut by a dent in the outline. Also returns the pairs of other lines that touch at
/// their ends, lower one first.
fn merge_straight(lines: &Lines) -> (Vec<Segment>, Vec<[u32; 2]>) {
    let ends: Vec<Point> = lines.iter().flat_map(|l| [l[0], l[l.len() - 1]]).collect();
    let tree = KdTree::<i32, 2>::new(ends.iter().map(|p| [p.x, p.y]));
    let mut merged: Vec<Option<Segment>> = Vec::with_capacity(lines.len());
    // The line that each end belongs to by now.
    let mut owner: Vec<u32> = (0..ends.len() as u32).map(|e| e / 2).collect();
    let mut touching = Vec::new();
    for i in 0..lines.len() as u32 {
        let mut own = Segment::new(ends[2 * i as usize], ends[2 * i as usize + 1]);
        for front in [true, false] {
            let (p, other_end) = if front { (own.a, own.b) } else { (own.b, own.a) };
            let mut nearest: Option<(f64, usize)> = None;
            tree.within([p.x, p.y], TOUCHING, |e, distance_sq| {
                if e < 2 * i as usize && owner[e] != u32::MAX && nearest.is_none_or(|n| (distance_sq, e) < n)
                {
                    nearest = Some((distance_sq, e));
                }
            });
            let Some((distance_sq, end)) = nearest else { continue };
            let Some(other) = merged[owner[end] as usize] else { continue };
            let far = if other.a == ends[end] { other.b } else { other.a };
            let is_opposite =
                distance_sq >= other.a.distance(other_end).min(other.b.distance(other_end)).powi(2);
            let cosine = direction(p, other_end).dot(direction(other.a, other.b));
            if is_opposite {
                continue;
            }
            if cosine.abs() > 0.99 {
                merged[owner[end] as usize] = None;
                // The far end moves here, and that in the middle is gone.
                for e in 0..2 * i as usize {
                    if ends[e] == far && owner[e] == owner[end] && e != end {
                        owner[e] = i;
                    }
                }
                owner[end] = u32::MAX;
                owner[2 * i as usize + usize::from(!front)] = u32::MAX;
                if front {
                    own.a = far;
                } else {
                    own.b = far;
                }
            } else {
                touching.push([owner[end], i]);
            }
        }
        merged.push(Some(own));
    }
    let mut number = 0;
    let numbers: Vec<Option<u32>> = merged
        .iter()
        .map(|line| {
            number += u32::from(line.is_some());
            line.map(|_| number - 1)
        })
        .collect();
    let numbered = |[a, b]: [u32; 2]| Some([numbers[a as usize]?, numbers[b as usize]?]);
    let mut touching: Vec<[u32; 2]> = touching.into_iter().filter_map(numbered).collect();
    touching.sort_unstable();
    touching.dedup();
    (merged.into_iter().flatten().collect(), touching)
}

fn direction(from: Point, to: Point) -> DVec2 {
    (to - from).as_f64().normalize_or_zero()
}

impl Hooks {
    /// Finds the ends on other lines. Lines too short for a hook are shortened there, or removed.
    fn find_joints(&mut self, touching: &[[u32; 2]]) -> Vec<Joint> {
        let slope = 2.0 / 3_f64.sqrt();
        let drop = [self.offset * (slope + 1.5) + SLACK, self.offset * (2.0 * slope + 0.5) + SLACK];
        let mut joints: Vec<Joint> = Vec::new();
        for i in 0..self.sources.len() {
            let source = self.sources[i];
            let onto = [source.a, source.b].map(|p| {
                let nearest = self.lines.nearest_where(p, ON_LINE, |other| {
                    let line = self.sources[other];
                    let (v, along) = (line.vector().as_f64(), (p - line.a).as_f64());
                    let t = v.dot(along);
                    other != i && t > SLACK && t < v.length_squared() - SLACK
                });
                let onto = nearest.map(|n| n.segment as u32)?;
                let pair = [onto.min(i as u32), onto.max(i as u32)];
                let is_joint =
                    !self.paths[onto as usize].is_empty() && touching.binary_search(&pair).is_err();
                is_joint.then_some(onto)
            });
            let count = onto.iter().flatten().count();
            if count == 0 {
                continue;
            }
            let length = source.length();
            if length < drop[count - 1] {
                self.paths[i].clear();
            } else if length > drop[count - 1] + self.offset {
                for (onto, at, other_end) in [(onto[0], source.a, source.b), (onto[1], source.b, source.a)] {
                    if let Some(onto) = onto {
                        let along = self.sources[onto as usize].vector().as_f64();
                        let left = along.perp_dot((other_end - at).as_f64()) > 0.0;
                        joints.push(Joint { onto, line: i as u32, at, left, used: false });
                    }
                }
            } else {
                let step = direction(source.a, source.b) * self.clearance * 1.155;
                for (end, step) in [(0, step), (1, -step)] {
                    if onto[end].is_some() {
                        self.paths[i][end] = Point::from_f64(self.paths[i][end].as_f64() + step);
                    }
                }
            }
        }
        joints.retain(|joint| !self.paths[joint.onto as usize].is_empty());
        joints.sort_by_key(|joint| (joint.onto, joint.left));
        joints
    }

    fn path_of(&mut self, line: u32) -> usize {
        let mut i = line;
        while self.joined[i as usize] != i {
            i = self.joined[i as usize];
        }
        self.joined[line as usize] = i;
        i as usize
    }

    fn join_touching(&mut self, touching: &[[u32; 2]]) {
        for &[a, b] in touching.iter().rev() {
            let (a, b) = (a as usize, self.path_of(b));
            if a == b || self.paths[a].is_empty() || self.paths[b].is_empty() {
                continue;
            }
            let (first, second) = (a.min(b), a.max(b));
            let mut second_path = std::mem::take(&mut self.paths[second]);
            let path = &mut self.paths[first];
            let ends = |path: &[Point]| [path[0], path[path.len() - 1]];
            let ([a0, a1], [b0, b1]) = (ends(path), ends(&second_path));
            let from_start = a0.distance(b0).min(a0.distance(b1));
            let from_end = a1.distance(b0).min(a1.distance(b1));
            if from_start < from_end {
                path.reverse();
            }
            let near = if from_start < from_end { a0 } else { a1 };
            if near.distance(b1) < near.distance(b0) {
                second_path.reverse();
            }
            let last = path.len() - 1;
            path[last] = Segment::new(path[last], second_path[0]).midpoint();
            path.extend_from_slice(&second_path[1..]);
            self.joined[second] = first as u32;
        }
    }

    /// Whether the path still has a joint as one of its ends, and if so, whether that is its first point.
    fn front(&mut self, joint: &Joint) -> Option<(usize, bool)> {
        let path = self.path_of(joint.line);
        if joint.used {
            return None;
        }
        let points = &self.paths[path];
        match (points.first(), points.last()) {
            (Some(&p), _) if p == joint.at => Some((path, true)),
            (_, Some(&p)) if p == joint.at => Some((path, false)),
            _ => None,
        }
    }

    fn serve(&mut self, joints: &mut [Joint]) {
        for joints in joints.chunk_by_mut(|a, b| (a.onto, a.left) == (b.onto, b.left)) {
            let along = self.sources[joints[0].onto as usize].vector();
            joints.sort_by_key(|joint| along.dot(joint.at - Point::ZERO));
            for i in 0..joints.len() {
                let Some((path, front)) = self.front(&joints[i]) else { continue };
                let gap = |a: usize, b: usize| along.dot(joints[b].at - joints[a].at);
                let before = i.checked_sub(1).filter(|&j| self.front(&joints[j]).is_some());
                let after = Some(i + 1).filter(|&j| j < joints.len() && self.front(&joints[j]).is_some());
                let nearest = match (before, after) {
                    (Some(b), Some(a)) => Some(if gap(i, a) < gap(b, i) { a } else { b }),
                    (b, a) => a.or(b),
                };
                let bridge = nearest.and_then(|j| Some((j, self.bridge(&joints[i], &joints[j])?)));
                if let Some((j, [from, to])) = bridge
                    && let Some((other, other_front)) = self.front(&joints[j])
                {
                    self.join((path, front, from), (other, other_front, to), &joints[i]);
                    joints[j].used = true;
                } else {
                    self.hook(&joints[i], path, front);
                }
                joints[i].used = true;
            }
        }
    }

    /// The line beside `line` on the side of the joint, slightly longer so that it surely meets others.
    // Orca: FillAdaptive.cpp::create_offset_line
    fn beside(&self, line: Segment, joint: &Joint) -> Segment {
        let onto = self.sources[joint.onto as usize];
        let aside = direction(onto.a, onto.b).perp() * if joint.left { self.offset } else { -self.offset };
        let more = direction(line.a, line.b) * self.offset * 1.16;
        Segment::new(
            Point::from_f64(line.a.as_f64() + aside - more),
            Point::from_f64(line.b.as_f64() + aside + more),
        )
    }

    /// The way from one joint to another, if they are near and nothing is in between.
    fn bridge(&self, a: &Joint, b: &Joint) -> Option<[Point; 2]> {
        let beside = self.beside(Segment::new(a.at, b.at), a);
        let from = self.sources[a.line as usize].intersection(beside)?;
        let to = self.sources[b.line as usize].intersection(beside)?;
        let way = Segment::new(from, to);
        if way.length() > self.max_length || self.walls.intersects(way) {
            return None;
        }
        let is_own = |line: usize| line == a.line as usize || line == b.line as usize;
        self.lines.crossings(way).iter().all(|c| is_own(c.segment)).then_some([from, to])
    }

    fn join(
        &mut self,
        (path, front, from): (usize, bool, Point),
        (other, other_front, to): (usize, bool, Point),
        joint: &Joint,
    ) {
        if path == other {
            // A closed loop.
            let points = &mut self.paths[path];
            let (first, last) = if front { (from, to) } else { (to, from) };
            let end = points.len() - 1;
            points[0] = first;
            points[end] = last;
            points.insert(0, last);
            return;
        }
        // Hooks at the other ends must not get into the way.
        let onto = self.sources[joint.onto as usize];
        let aside =
            direction(onto.a, onto.b).perp() * if joint.left { self.clearance } else { -self.clearance };
        let way = Segment::new(Point::from_f64(from.as_f64() + aside), Point::from_f64(to.as_f64() + aside));
        let trimmed = |points: &[Point], front: bool| {
            (points.len() == 3).then(|| other_hook(points, front)?.intersection(way)).flatten()
        };
        let trims = [trimmed(&self.paths[path], front), trimmed(&self.paths[other], other_front)];
        let mut first = std::mem::take(&mut self.paths[path]);
        let mut second = std::mem::take(&mut self.paths[other]);
        if front {
            first.reverse();
        }
        if !other_front {
            second.reverse();
        }
        let (end, last) = (first.len() - 1, second.len() - 1);
        if let Some(p) = trims[0] {
            first[0] = p;
        }
        if let Some(p) = trims[1] {
            second[last] = p;
        }
        first[end] = from;
        second[0] = to;
        first.append(&mut second);
        let (kept, gone) = (path.min(other), path.max(other));
        self.paths[kept] = first;
        self.joined[gone] = kept as u32;
    }

    /// Adds a hook in the direction with more space.
    // Orca: FillAdaptive.cpp::add_hook
    fn hook(&mut self, joint: &Joint, path: usize, front: bool) {
        if self.length < SLACK {
            return;
        }
        let onto = self.sources[joint.onto as usize];
        let line = self.sources[joint.line as usize];
        let Some(start) = line.intersection(self.beside(onto, joint)) else { return };
        let other = other_hook(&self.paths[path], front);
        let along = direction(onto.a, onto.b);
        let forward = self.free_length(start, along, joint.line, other);
        let backward = if forward < self.length - SLACK {
            self.free_length(start, -along, joint.line, other)
        } else {
            0.0
        };
        let way = if forward > backward { forward } else { -backward };
        let end = Point::from_f64(start.as_f64() + way * along);
        let points = &mut self.paths[path];
        if front {
            points[0] = start;
            points.insert(0, end);
        } else {
            let last = points.len() - 1;
            points[last] = start;
            points.push(end);
        }
    }

    /// How long a hook can get in a direction.
    fn free_length(&self, start: Point, along: DVec2, line: u32, other_hook: Option<Segment>) -> f64 {
        // Lines are found by their middle, but it is their edge that is in the way.
        let far = start.as_f64() + (self.length + 1.16 * self.clearance) * along;
        let way = Segment::new(start, Point::from_f64(far));
        let distance = |s: Segment| {
            let v = s.vector().as_f64();
            (s.a - start).as_f64().perp_dot(v) / along.perp_dot(v)
        };
        let clearance = |s: Segment| self.clearance * along.perp_dot(direction(s.a, s.b)).abs();
        let mut free = self.length;
        let _ = self.lines.visit_in_rect(way.bounds(), |i, s| {
            if i != line as usize && s.intersection(way).is_some() {
                free = free.min(distance(s) - clearance(s));
            }
            ControlFlow::Continue(())
        });
        let _ = self.walls.visit_in_rect(way.bounds(), |_, s| {
            if s.intersection(way).is_some() {
                free = free.min(distance(s));
            }
            ControlFlow::Continue(())
        });
        if let Some(hook) = other_hook
            && let Some(p) = hook.intersection(way)
        {
            free = free.min((p - start).as_f64().dot(along) - clearance(hook));
        }
        if free.is_nan() { 0.0 } else { free.max(0.0) }
    }
}

/// The hook at the end of a line opposite to `front`, if it has one.
fn other_hook(points: &[Point], front: bool) -> Option<Segment> {
    let n = points.len();
    (n >= 3).then(|| {
        if front { Segment::new(points[1], points[2]) } else { Segment::new(points[n - 2], points[n - 3]) }
    })
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{AreaOps, Polygon, Rect};

    use super::*;

    const MM: i32 = 100_000;

    fn hooked(lines: &[[[i32; 2]; 2]], length: f64, max_length: f64) -> Lines {
        let mut input = Lines::default();
        lines.iter().for_each(|line| input.push(&line.map(|[x, y]| Point::new(x * MM, y * MM))));
        let area = Polygon::from(Rect::new(Point::ZERO, Point::new(40 * MM, 40 * MM))).merged();
        let mut out = Lines::default();
        hook_ends(
            &input,
            &area,
            0.4 * f64::from(MM),
            length * f64::from(MM),
            max_length * f64::from(MM),
            &mut out,
        );
        out
    }

    #[test]
    fn an_end_on_a_line_gets_a_hook() {
        let out = hooked(&[[[0, 20], [40, 20]], [[10, 20], [10, 40]]], 2.0, 2.0);
        assert_eq!(out.len(), 2);
        let hook = out.get(1);
        assert_eq!(hook.len(), 3);
        assert_eq!(hook[1], Point::new(10 * MM, 20 * MM + 32_400));
        assert_eq!(hook[0].distance(hook[1]), 2.0 * f64::from(MM));
    }

    #[test]
    fn near_ends_are_joined() {
        let lines = [[[0, 20], [40, 20]], [[10, 20], [10, 40]], [[13, 20], [13, 40]]];
        assert_eq!(hooked(&lines, 2.0, 2.0).len(), 3);
        let out = hooked(&lines, 2.0, 4.0);
        assert_eq!(out.len(), 2);
        assert_eq!(out.get(1).len(), 4);
        // Not from one side to the other.
        let lines = [[[0, 20], [40, 20]], [[10, 20], [10, 40]], [[13, 20], [13, 0]]];
        assert_eq!(hooked(&lines, 2.0, 4.0).len(), 3);
    }

    #[test]
    fn straight_lines_grow_together() {
        let out = hooked(&[[[0, 20], [10, 20]], [[10, 20], [20, 20]], [[20, 20], [20, 40]]], 2.0, 2.0);
        assert_eq!(out.len(), 1, "the corner is joined too");
        assert_eq!(out.get(0).len(), 3);
    }
}
