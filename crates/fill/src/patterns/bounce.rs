//! Turns crossing lines into paths that bounce off each other, so that strands of several lines never cross.
//!
//! The lines run in three directions, 60 degrees apart. Seen along one of them, every path goes from left to right. Where
//! lines cross, the lowest path stays the lowest and turns back down, and so on. Then the bends are cut flat, until the
//! paths are as far apart as a strand is wide.
// Orca: FillAdaptive.cpp::multiline_paths

use std::f64::consts::PI;
use std::ops::ControlFlow;

use rslicer_geometry::{Point, Rect, Segment, SegmentTree, UNITS_PER_MM, glam::DVec2};

use crate::lines::Lines;

/// Places closer than this are the same.
const SAME: f64 = 0.002 * UNITS_PER_MM;
/// How far a path may be on the wrong side of a cut.
const TOLERANCE: f64 = 0.1;
const HALF_SQRT_3: f64 = 0.866_025_403_784_438_6;
/// The three directions. The first is the one that paths run along.
const DIRECTIONS: [DVec2; 3] =
    [DVec2::new(1.0, 0.0), DVec2::new(0.5, HALF_SQRT_3), DVec2::new(0.5, -HALF_SQRT_3)];

/// A line that is not upright.
#[derive(Clone, Copy)]
struct Slope {
    slope: f64,
    /// Height at x = 0.
    base: f64,
}

impl Slope {
    fn through(p: DVec2, slope: f64) -> Self {
        Self { slope, base: p.y - slope * p.x }
    }

    fn at(self, x: f64) -> DVec2 {
        DVec2::new(x, self.slope * x + self.base)
    }
}

struct Line {
    /// The left end.
    a: DVec2,
    b: DVec2,
    direction: usize,
    slope: Slope,
    /// Crossings from left to right: x and number.
    crossings: Vec<(f64, usize)>,
}

impl Line {
    fn along(&self, p: DVec2) -> f64 {
        DIRECTIONS[self.direction].dot(p - self.a)
    }

    fn length(&self) -> f64 {
        self.b.distance(self.a)
    }

    /// Whether the line goes on from a place on it, to the left and to the right.
    fn goes_on(&self, p: DVec2) -> [bool; 2] {
        let along = self.along(p);
        [along > SAME, along < self.length() - SAME]
    }
}

#[derive(Clone, Copy)]
struct Bend {
    path: usize,
    index: usize,
}

struct Crossing {
    at: DVec2,
    lines: Vec<usize>,
    /// The line on which each path arrives and on which it leaves, from the lowest path up.
    through: Vec<(usize, usize)>,
    /// For each of `through`, unless the path runs straight.
    bends: Vec<Option<Bend>>,
}

#[derive(Default)]
struct Bounce {
    crossing: usize,
    /// Turns up.
    is_up: bool,
    cuts: Vec<Slope>,
}

#[derive(Default)]
struct Route {
    /// Start, bends, end.
    corners: Vec<DVec2>,
    /// The line below each piece between corners.
    lines: Vec<usize>,
    bends: Vec<Bounce>,
    /// Cuts that keep a path away from another whose own bend was cut, and the bend to cut.
    pushes: Vec<(Slope, usize)>,
    /// The crossings where the path stops on another line.
    stops: [Option<usize>; 2],
}

/// `wall` is the width of a strand. An end that meets another path reaches `overlap` into its strand. Paths run along
/// direction `along` of the three. Nothing comes back if the lines have other directions.
pub(super) fn bounce(
    segments: &[Segment],
    wall: f64,
    overlap: f64,
    along: u32,
    cover: Rect,
) -> Option<Lines> {
    let turn = DVec2::from_angle(-f64::from(along) * PI / 3.0);
    let mut lines = merged_lines(segments, turn, cover)?;
    let mut crossings = find_crossings(&mut lines);
    shorten_stubs(&mut lines, &mut crossings, wall);
    let mut routes = route(&lines, &mut crossings);
    cut_bends(&lines, &crossings, &mut routes, wall);
    let shapes: Vec<Vec<DVec2>> = routes.iter().map(|r| r.shape(&lines, 4.0 * wall)).collect();
    let trimmed = trim_ends(&lines, &crossings, &routes, &shapes, wall, wall - overlap);

    let mut out = Lines::default();
    let back = DVec2::new(turn.x, -turn.y);
    for path in trimmed.iter().filter(|path| path.len() > 1) {
        out.extend_points(path.iter().map(|&p| Point::from_f64(back.rotate(p))));
        out.end_line();
    }
    Some(out)
}

/// The part of a segment inside a box.
fn clipped(a: DVec2, b: DVec2, cover: Rect) -> Option<[DVec2; 2]> {
    let (min, max, along) = (cover.min.as_f64(), cover.max.as_f64(), b - a);
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for axis in 0..2 {
        if along[axis] == 0.0 {
            if a[axis] < min[axis] || a[axis] > max[axis] {
                return None;
            }
            continue;
        }
        let ends = [min, max].map(|limit| (limit[axis] - a[axis]) / along[axis]);
        from = from.max(ends[0].min(ends[1]));
        to = to.min(ends[0].max(ends[1]));
    }
    (from < to).then(|| [a + from * along, a + to * along])
}

/// Turns the lines, sorts them by direction and joins those that go on in each other.
fn merged_lines(segments: &[Segment], turn: DVec2, cover: Rect) -> Option<Vec<Line>> {
    // Distance of a piece from the origin, and where it starts and ends.
    let mut pieces: [Vec<[f64; 3]>; 3] = Default::default();
    for segment in segments {
        let Some(ends) = clipped(segment.a.as_f64(), segment.b.as_f64(), cover) else { continue };
        let [a, b] = ends.map(|p| turn.rotate(p));
        if a.distance(b) < 10.0 * SAME {
            continue;
        }
        let angle = (b - a).to_angle() / (PI / 3.0);
        if (angle - angle.round()).abs() > 0.01 {
            return None;
        }
        let direction = (angle.round() as i64).rem_euclid(3) as usize;
        let along = DIRECTIONS[direction];
        let (from, to) = (along.dot(a), along.dot(b));
        pieces[direction].push([along.perp().dot(a), from.min(to), from.max(to)]);
    }

    let mut out = Vec::new();
    for (direction, pieces) in pieces.iter_mut().enumerate() {
        let along = DIRECTIONS[direction];
        pieces.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        let mut rest = &mut pieces[..];
        while let Some(first) = rest.first() {
            let count = rest.partition_point(|p| p[0] - first[0] < SAME);
            let (same, others) = rest.split_at_mut(count);
            rest = others;
            same.sort_by(|a, b| a[1].total_cmp(&b[1]));
            let away = along.perp() * same.iter().map(|p| p[0]).sum::<f64>() / count as f64;
            let mut end = f64::MIN;
            for piece in &mut *same {
                end = end.max(piece[2]);
                piece[2] = end;
            }
            for run in same.chunk_by(|a, b| b[1] <= a[2] + SAME) {
                let end = run[run.len() - 1][2];
                let a = run[0][1] * along + away;
                let slope = Slope::through(a, along.y / along.x);
                out.push(Line { a, b: end * along + away, direction, slope, crossings: Vec::new() });
            }
        }
    }
    Some(out)
}

/// Where lines cross or end on each other.
fn find_crossings(lines: &mut [Line]) -> Vec<Crossing> {
    let mut hits: Vec<(DVec2, [usize; 2])> = Vec::new();
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by(|&a, &b| lines[a].a.x.total_cmp(&lines[b].a.x));
    for (place, &i) in order.iter().enumerate() {
        let own = &lines[i];
        for &j in order[place + 1..].iter().take_while(|&&j| lines[j].a.x <= own.b.x + SAME) {
            let other = &lines[j];
            if own.direction == other.direction {
                continue;
            }
            let x = (other.slope.base - own.slope.base) / (own.slope.slope - other.slope.slope);
            let p = own.slope.at(x);
            let is_on = |line: &Line| (-SAME..line.length() + SAME).contains(&line.along(p));
            if is_on(own) && is_on(other) {
                hits.push((p, [i, j]));
            }
        }
    }
    hits.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));

    let mut out: Vec<Crossing> = Vec::new();
    for (p, pair) in hits {
        let near = out.iter().rposition(|c| c.at.x <= p.x - SAME).map_or(0, |i| i + 1);
        let found = (near..out.len()).rev().find(|&i| (out[i].at.y - p.y).abs() < SAME);
        let crossing = match found {
            Some(i) => &mut out[i],
            None => {
                out.push(Crossing { at: p, lines: Vec::new(), through: Vec::new(), bends: Vec::new() });
                out.last_mut().expect("one was added")
            }
        };
        for line in pair {
            if !crossing.lines.contains(&line) {
                crossing.lines.push(line);
            }
        }
    }
    lines.iter_mut().for_each(|line| line.crossings.clear());
    for (i, crossing) in out.iter().enumerate() {
        crossing.lines.iter().for_each(|&line| lines[line].crossings.push((crossing.at.x, i)));
    }
    out
}

/// A line that ends on another just past a crossing now ends at the crossing. Its stub would leave a hole.
fn shorten_stubs(lines: &mut [Line], crossings: &mut Vec<Crossing>, wall: f64) {
    for _ in 0..3 {
        // Lines whose crossings are out of date.
        let mut touched = vec![false; lines.len()];
        for (i, crossing) in crossings.iter().enumerate() {
            let [a, b] = crossing.lines[..] else { continue };
            let is_free = |line: usize| !touched[line] && lines[line].goes_on(crossing.at) == [true; 2];
            if !is_free(a) || !is_free(b) {
                continue;
            }
            // For both lines the shorter way to an end on another line.
            let stub = [a, b].map(|line| {
                let line = &lines[line];
                let own = line.crossings.iter().position(|c| c.1 == i).expect("lines know their crossings");
                let along = line.along(crossing.at);
                let ends_at = |c: usize| line.goes_on(crossings[c].at);
                let right = line.crossings.get(own + 1).filter(|c| !ends_at(c.1)[1]);
                let left = own.checked_sub(1).map(|j| &line.crossings[j]).filter(|c| !ends_at(c.1)[0]);
                let right = right.map(|c| (line.length() - along, true, c.1));
                let left = left.map(|c| (along, false, c.1));
                match (right, left) {
                    (Some(right), Some(left)) => Some(if left.0 < right.0 { left } else { right }),
                    (right, left) => right.or(left),
                }
            });
            let length = |k: usize| stub[k].map_or(f64::MAX, |s| s.0);
            let k = usize::from(length(1) < length(0));
            let Some((_, is_right, end)) = stub[k].filter(|s| s.0 < 2.0 * wall) else { continue };
            let line = &mut lines[crossing.lines[k]];
            *(if is_right { &mut line.b } else { &mut line.a }) = crossing.at;
            crossings[end].lines.iter().for_each(|&line| touched[line] = true);
        }
        if !touched.contains(&true) {
            return;
        }
        *crossings = find_crossings(lines);
    }
}

/// Lets paths follow the lines from left to right, without changing their order at crossings.
fn route(lines: &[Line], crossings: &mut [Crossing]) -> Vec<Route> {
    for crossing in crossings.iter_mut() {
        let both = |&line: &usize| lines[line].goes_on(crossing.at) == [true; 2];
        let mut right: Vec<usize> = crossing.lines.iter().copied().filter(both).collect();
        right.sort_by(|&a, &b| lines[a].slope.slope.total_cmp(&lines[b].slope.slope));
        crossing.through = right.iter().rev().copied().zip(right.iter().copied()).collect();
        crossing.bends = vec![None; right.len()];
    }

    let mut out = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        let first = line.crossings.first().map(|c| c.1).filter(|&c| !line.goes_on(crossings[c].at)[0]);
        let start = first.map_or(line.a, |c| crossings[c].at);
        let mut route =
            Route { corners: vec![start], lines: vec![i], stops: [first, None], ..Route::default() };
        let (mut current, mut x) = (i, start.x);
        loop {
            let Some(&(next_x, c)) = lines[current].crossings.iter().find(|c| c.0 > x + 0.25 * SAME) else {
                route.corners.push(lines[current].b);
                break;
            };
            let crossing = &mut crossings[c];
            let Some(k) = crossing.through.iter().position(|pair| pair.0 == current) else {
                route.corners.push(crossing.at);
                route.stops[1] = Some(c);
                break;
            };
            let next = crossing.through[k].1;
            if next != current {
                crossing.bends[k] = Some(Bend { path: out.len(), index: route.bends.len() });
                route.corners.push(crossing.at);
                route.lines.push(next);
                let is_up = lines[next].slope.slope > lines[current].slope.slope;
                route.bends.push(Bounce { crossing: c, is_up, cuts: Vec::new() });
                current = next;
            }
            x = next_x;
        }
        out.push(route);
    }
    out
}

/// Cuts the bends of paths that touch, until they are a strand apart, but not beyond the next bends the other way.
fn cut_bends(lines: &[Line], crossings: &[Crossing], routes: &mut [Route], wall: f64) {
    for crossing in crossings {
        let [first, .., last] = &crossing.bends[..] else { continue };
        let (Some(low), Some(high)) = (*first, *last) else { continue };
        let direction = |line: usize| DIRECTIONS[lines[line].direction];
        let (arrives, leaves) = crossing.through[crossing.through.len() - 1];
        let up = (direction(leaves) - direction(arrives)).normalize();
        let cut = |away: f64| Slope::through(crossing.at + away * up, -up.x / up.y);
        if crossing.bends.len() == 3 {
            routes[low.path].bends[low.index].cuts.push(cut(-wall));
            routes[high.path].bends[high.index].cuts.push(cut(wall));
            continue;
        }

        let (arrives, leaves) = crossing.through[0];
        let is_sharp = lines[arrives].direction != 0 && lines[leaves].direction != 0;
        let neighbors = |route: &Route, bend: usize, is_up: bool| {
            let mut near = [bend.checked_sub(1), Some(bend + 1)];
            for n in &mut near {
                *n = n.filter(|&n| route.bends.get(n).is_some_and(|b| b.is_up == is_up));
            }
            near.into_iter().flatten()
        };
        // How far a bend can go back.
        let room = |bend: Bend, is_up: bool| {
            let route = &routes[bend.path];
            let sign = if is_up { -1.0 } else { 1.0 };
            let back = |p: DVec2| sign * up.dot(p - crossing.at);
            let mut room = f64::MAX;
            if is_sharp {
                for n in neighbors(route, bend.index, is_up) {
                    room = room.min(back(crossings[route.bends[n].crossing].at));
                }
            }
            if bend.index == 0 && route.stops[0].is_some() {
                room = room.min(back(route.corners[0]));
            }
            if bend.index + 1 == route.bends.len() && route.stops[1].is_some() {
                room = room.min(back(route.corners[route.corners.len() - 1]));
            }
            room.max(0.0)
        };
        let (room_low, room_high) = (room(low, true), room(high, false));
        let away_low = if wall - room_high <= room_low {
            (0.5 * wall).clamp(wall - room_high, room_low)
        } else if room_low + room_high > 0.0 {
            wall * room_low / (room_low + room_high)
        } else {
            0.5 * wall
        };
        let away_high = wall - away_low;

        // The next path has to make room for a bend that is cut far back.
        let mut pushes: Vec<(Bend, Slope)> = Vec::new();
        if is_sharp {
            for (bend, is_up, away) in [(low, true, -away_low - wall), (high, false, away_high + wall)] {
                let route = &routes[bend.path];
                for n in neighbors(route, bend.index, is_up) {
                    let there = &crossings[route.bends[n].crossing];
                    let own = there.through.iter().position(|pair| pair.0 == route.lines[n]);
                    let next = own.and_then(|own| if is_up { own.checked_sub(1) } else { Some(own + 1) });
                    if let Some(&Some(next)) = next.and_then(|next| there.bends.get(next)) {
                        pushes.push((next, cut(away)));
                    }
                }
            }
        }
        routes[low.path].bends[low.index].cuts.push(cut(-away_low));
        routes[high.path].bends[high.index].cuts.push(cut(away_high));
        for (bend, cut) in pushes {
            routes[bend.path].pushes.push((cut, bend.index));
        }
    }
}

/// Where a cut may change a path. All are x coordinates.
struct Extent {
    /// Only what reaches in here is cut.
    window: [f64; 2],
    limits: [f64; 2],
    /// Whether to stop at the ends of the window.
    stop_at_window: bool,
    /// Whether to leave out what goes on beyond the limits.
    skip_beyond_limits: bool,
}

impl Route {
    /// The path with all cuts made.
    fn shape(&self, lines: &[Line], reach: f64) -> Vec<DVec2> {
        let x_of = |bend: usize| self.corners[bend + 1].x;
        let ends = [self.corners[0].x, self.corners[self.corners.len() - 1].x];
        let limits = |bend: usize| [x_of(bend) - reach, x_of(bend) + reach];
        let is_sharp =
            |bend: usize| self.lines[bend..bend + 2].iter().all(|&line| lines[line].direction != 0);
        // From the last bend the other way to the next.
        let window = |bend: usize| {
            let is_other = |b: &Bounce| b.is_up != self.bends[bend].is_up;
            let left = self.bends[..bend].iter().rposition(is_other);
            let right = self.bends[bend..].iter().position(is_other);
            [left.map_or(ends[0], x_of), right.map_or(ends[1], |right| x_of(bend + right))]
        };

        let mut path = self.corners.clone();
        for (i, bend) in self.bends.iter().enumerate().filter(|&(i, _)| !is_sharp(i)) {
            let extent = Extent {
                window: window(i),
                limits: limits(i),
                stop_at_window: true,
                skip_beyond_limits: false,
            };
            bend.cuts.iter().for_each(|&cut| cut_path(&mut path, cut, bend.is_up, &extent));
        }
        // Sharp bends last, so that they win at the tip of a small triangle.
        for (i, bend) in self.bends.iter().enumerate().filter(|&(i, _)| is_sharp(i)) {
            let extent = Extent {
                window: [x_of(i); 2],
                limits: limits(i),
                stop_at_window: false,
                skip_beyond_limits: true,
            };
            bend.cuts.iter().for_each(|&cut| cut_path(&mut path, cut, bend.is_up, &extent));
        }
        for &(cut, i) in &self.pushes {
            let extent = Extent {
                window: window(i),
                limits: limits(i),
                stop_at_window: true,
                skip_beyond_limits: true,
            };
            cut_path(&mut path, cut, self.bends[i].is_up, &extent);
        }

        let mut out: Vec<DVec2> = Vec::with_capacity(path.len());
        for p in path {
            while let [.., a, b] = out[..]
                && (b - a).perp_dot(p - b).abs() <= 1e-9 * a.distance(b) * b.distance(p)
            {
                out.pop();
            }
            out.push(p);
        }
        out
    }
}

/// Height of a path at `x`, on the piece between two points.
fn height(a: DVec2, b: DVec2, x: f64) -> f64 {
    if b.x > a.x { a.y + (x - a.x) / (b.x - a.x) * (b.y - a.y) } else { b.y }
}

/// Moves what lies beyond a cut onto it: all below it if the path is to stay above, or all above it.
fn cut_path(path: &mut Vec<DVec2>, cut: Slope, stays_above: bool, extent: &Extent) {
    let from = extent.limits[0].max(path[0].x);
    let to = extent.limits[1].min(path[path.len() - 1].x);
    if to <= from {
        return;
    }
    let first = path.partition_point(|p| p.x <= from);
    let last = first + path[first..].partition_point(|p| p.x < to);
    let mut part = vec![DVec2::new(from, height(path[first - 1], path[first], from))];
    part.extend(&path[first..last]);
    part.push(DVec2::new(to, height(path[last - 1], path[last], to)));

    let side = if stays_above { 1.0 } else { -1.0 };
    let beyond = |p: DVec2| side * (cut.at(p.x).y - p.y) - TOLERANCE;
    let mut stretches: Vec<[f64; 2]> = Vec::new();
    for piece in part.windows(2).filter(|piece| piece[1].x > piece[0].x) {
        let (p, q) = (piece[0], piece[1]);
        let (at_p, at_q) = (beyond(p), beyond(q));
        let edge = p.x + at_p / (at_p - at_q) * (q.x - p.x);
        let stretch = match (at_p > 0.0, at_q > 0.0) {
            (true, true) => [p.x, q.x],
            (true, false) => [p.x, edge],
            (false, true) => [edge, q.x],
            (false, false) => continue,
        };
        match stretches.last_mut() {
            Some(last) if last[1] >= stretch[0] => last[1] = stretch[1],
            _ => stretches.push(stretch),
        }
    }
    let [low, high] = extent.window;
    stretches.retain_mut(|stretch| {
        let goes_on =
            (stretch[0] <= from && from == extent.limits[0]) || (stretch[1] >= to && to == extent.limits[1]);
        let is_kept = stretch[1] >= low && stretch[0] <= high && !(extent.skip_beyond_limits && goes_on);
        if extent.stop_at_window {
            *stretch = [stretch[0].max(low), stretch[1].min(high)];
        }
        is_kept
    });
    if stretches.is_empty() {
        return;
    }

    let height_at = |x: f64| {
        let next = part.partition_point(|p| p.x < x).clamp(1, part.len() - 1);
        height(part[next - 1], part[next], x)
    };
    let mut out: Vec<DVec2> = path[..first].to_vec();
    let mut push = |p: DVec2| {
        if out.last().is_none_or(|last| p.x > last.x || (p.y - last.y).abs() > 2.0 * TOLERANCE) {
            out.push(p);
        }
    };
    let mut stretches = stretches.into_iter().peekable();
    let on_cut = |[from, to]: [f64; 2]| {
        [DVec2::new(from, height_at(from)), cut.at(from), cut.at(to), DVec2::new(to, height_at(to))]
    };
    for &p in &part {
        while let Some(done) = stretches.next_if(|stretch| stretch[1] < p.x) {
            on_cut(done).into_iter().for_each(&mut push);
        }
        if stretches.peek().is_none_or(|stretch| p.x < stretch[0]) {
            push(p);
        }
    }
    stretches.flat_map(on_cut).for_each(&mut push);
    path[last..].iter().copied().for_each(&mut push);
    *path = out;
}

fn length(path: &[DVec2]) -> f64 {
    path.windows(2).map(|piece| piece[0].distance(piece[1])).sum()
}

/// The place at a distance along a path, and the point after it.
fn place(path: &[DVec2], mut distance: f64) -> (DVec2, usize) {
    for i in 1..path.len() {
        let length = path[i - 1].distance(path[i]);
        if distance <= length {
            return (path[i - 1].lerp(path[i], if length > 0.0 { distance / length } else { 0.0 }), i);
        }
        distance -= length;
    }
    (path[path.len() - 1], path.len() - 1)
}

struct Trimmer<'a> {
    shapes: &'a [Vec<DVec2>],
    tree: SegmentTree,
    /// For each segment its path, and how far along that it starts.
    segments: Vec<(usize, f64)>,
    /// What is left of each path, as distances along it.
    kept: Vec<[f64; 2]>,
    wall: f64,
    clearance: f64,
}

impl Trimmer<'_> {
    /// Whether a place on a path has room next to what is left of the others.
    fn is_clear(&self, path: usize, p: DVec2) -> bool {
        let around = Rect::from_points([Point::from_f64(p)]).inflated(self.clearance + 1.0);
        let found = self.tree.visit_in_rect(around, |index, segment| {
            let (other, start) = self.segments[index];
            let (a, along) = (segment.a.as_f64(), (segment.b - segment.a).as_f64());
            let length = along.length();
            let from = (self.kept[other][0] - start).max(0.0);
            let to = (self.kept[other][1] - start).min(length);
            if other == path || length == 0.0 || from > to {
                return ControlFlow::Continue(());
            }
            let along = along / length;
            let nearest = a + along.dot(p - a).clamp(from, to) * along;
            if nearest.distance(p) < self.clearance {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        found.is_continue()
    }

    /// How much to take away at an end of a path. All of it is possible.
    fn excess(&self, path: usize, is_end: bool) -> f64 {
        let [from, to] = self.kept[path];
        let is_clear = |t: f64| {
            let at = if is_end { to - t } else { from + t };
            self.is_clear(path, place(&self.shapes[path], at).0)
        };
        let step = self.wall / 32.0;
        let mut t = 0.0;
        while t <= to - from && !is_clear(t) {
            t += step;
        }
        if t == 0.0 || t > to - from {
            return t.min(to - from);
        }
        let mut low = t - step;
        while t - low > step / 256.0 {
            let middle = 0.5 * (low + t);
            *(if is_clear(middle) { &mut t } else { &mut low }) = middle;
        }
        t
    }

    fn trim(&mut self, path: usize, stops: [bool; 2]) {
        if stops[0] {
            self.kept[path][0] += self.excess(path, false);
        }
        if stops[1] {
            self.kept[path][1] -= self.excess(path, true);
        }
        if self.kept[path][1] - self.kept[path][0] < self.wall {
            self.kept[path] = [0.0, -1.0];
        }
    }
}

/// Shortens paths that end on others.
fn trim_ends(
    lines: &[Line],
    crossings: &[Crossing],
    routes: &[Route],
    shapes: &[Vec<DVec2>],
    wall: f64,
    clearance: f64,
) -> Vec<Vec<DVec2>> {
    let mut segments = Vec::new();
    let mut starts = Vec::new();
    for (path, shape) in shapes.iter().enumerate() {
        let mut start = 0.0;
        for piece in shape.windows(2) {
            segments.push(Segment::new(Point::from_f64(piece[0]), Point::from_f64(piece[1])));
            starts.push((path, start));
            start += piece[0].distance(piece[1]);
        }
    }
    let whole: Vec<[f64; 2]> = shapes.iter().map(|shape| [0.0, length(shape)]).collect();
    let tree = SegmentTree::from_segments(segments);
    let mut trimmer = Trimmer { shapes, tree, segments: starts, kept: whole.clone(), wall, clearance };

    let order = order_to_trim(lines, crossings, routes);
    let stops = |path: usize| routes[path].stops.map(|stop| stop.is_some());
    // Ends grow back where those that they gave way to were trimmed later. The last pass only shortens.
    for pass in 0..3 {
        for &path in &order {
            if pass < 2 {
                trimmer.kept[path] = whole[path];
            }
            if trimmer.kept[path][1] >= 0.0 {
                trimmer.trim(path, stops(path));
            }
        }
    }

    let kept = trimmer.kept.iter().zip(shapes);
    let part = |([from, to], shape): (&[f64; 2], &Vec<DVec2>)| {
        if to <= from {
            return Vec::new();
        }
        let ((first, after), (last, end)) = (place(shape, *from), place(shape, *to));
        let mut out = vec![first];
        out.extend(&shape[after..end]);
        out.push(last);
        out
    };
    kept.map(part).collect()
}

/// Paths that stop on another come before it, so that they give way to it.
fn order_to_trim(lines: &[Line], crossings: &[Crossing], routes: &[Route]) -> Vec<usize> {
    // The paths along each line and where.
    let mut on_line: Vec<Vec<([f64; 2], usize)>> = vec![Vec::new(); lines.len()];
    for (path, route) in routes.iter().enumerate() {
        for (&line, ends) in route.lines.iter().zip(route.corners.windows(2)) {
            on_line[line].push(([ends[0].x, ends[1].x], path));
        }
    }
    let mut stopping_on: Vec<Vec<usize>> = vec![Vec::new(); routes.len()];
    for (path, route) in routes.iter().enumerate() {
        let ends = [route.lines[0], route.lines[route.lines.len() - 1]];
        for (stop, own) in route.stops.iter().zip(ends) {
            let Some(crossing) = stop.map(|stop| &crossings[stop]) else { continue };
            for &(x, other) in crossing.lines.iter().filter(|&&l| l != own).flat_map(|&l| &on_line[l]) {
                if other != path && (x[0] - SAME..=x[1] + SAME).contains(&crossing.at.x) {
                    stopping_on[other].push(path);
                }
            }
        }
    }
    let mut out = Vec::with_capacity(routes.len());
    let mut is_seen = vec![false; routes.len()];
    let mut open = Vec::new();
    for path in 0..routes.len() {
        if is_seen[path] {
            continue;
        }
        is_seen[path] = true;
        open.push((path, 0));
        while let Some((path, next)) = open.last_mut() {
            match stopping_on[*path].get(*next) {
                Some(&child) => {
                    *next += 1;
                    if !std::mem::replace(&mut is_seen[child], true) {
                        open.push((child, 0));
                    }
                }
                None => {
                    out.push(*path);
                    open.pop();
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MM: f64 = UNITS_PER_MM;

    fn segment(from: DVec2, angle: f64, length: f64) -> Segment {
        let to = from + length * DVec2::from_angle(angle.to_radians());
        Segment::new(Point::from_f64(from * MM), Point::from_f64(to * MM))
    }

    fn square(half: f64) -> Rect {
        Rect::new(Point::from_f64(DVec2::splat(-half * MM)), Point::from_f64(DVec2::splat(half * MM)))
    }

    /// The smallest distance between two paths within `area`, in mm.
    fn gap(lines: &Lines, area: Rect) -> f64 {
        let mut gap = f64::MAX;
        for (i, line) in lines.iter().enumerate() {
            let others = lines.iter().enumerate().filter(|other| other.0 != i).map(|other| other.1);
            let others = SegmentTree::from_paths(others);
            for step in
                line.segments().flat_map(|s| (0..=20).map(move |i| s.a.lerp(s.b, f64::from(i) / 20.0)))
            {
                if area.contains(step) {
                    gap = gap.min(others.nearest(step).unwrap().distance);
                }
            }
        }
        gap / MM
    }

    // Orca: test_fill.cpp, "Multiline adaptive cubic paths touch where they bounce off each other"
    #[test]
    fn paths_stay_a_strand_apart() {
        let (wall, pitch) = (0.8, 8.0);
        // How far the third direction misses the crossings of the others, and whether lines start on others.
        let shifts = [0.0, 0.1, 0.5, 1.0, 2.5, -0.5, -1.0];
        for (shift, is_starting) in shifts.into_iter().flat_map(|s| [(s, false), (s, true)]) {
            let mut segments = Vec::new();
            for (k, angle) in [0.0_f64, 60.0, 120.0].into_iter().enumerate() {
                let along = DVec2::from_angle(angle.to_radians());
                for i in -6..=6 {
                    let away = f64::from(i) * pitch + if k == 2 { shift * wall } else { 0.0 };
                    let middle = away * along.perp();
                    let start = if k == 1 && is_starting { -middle.y / along.y } else { -10.0 * pitch };
                    segments.push(segment(middle + start * along, angle, 10.0 * pitch - start));
                }
            }
            for along in 0..3 {
                let out = bounce(&segments, wall * MM, 0.0, along, square(20.0)).unwrap();
                let gap = gap(&out, square(12.0));
                assert!((0.99 * wall..1.02 * wall).contains(&gap), "{shift} {is_starting} {along}: {gap}");
            }
        }
    }

    // Orca: test_fill.cpp, "Multiline adaptive cubic paths reach the line they end on when another path ends on them"
    #[test]
    fn ends_stop_in_the_side_of_a_strand() {
        let wall = 0.8;
        let diagonal = DVec2::from_angle(PI / 3.0);
        for start in [0.3, 0.6, 1.0, 2.0] {
            let segments = [
                segment(-30.0 * diagonal, 60.0, 60.0),
                segment(DVec2::ZERO, 0.0, 30.0),
                segment(DVec2::new(start * wall, 0.0), -60.0, 30.0),
            ];
            for along in 0..3 {
                let out = bounce(&segments, wall * MM, 0.1 * wall * MM, along, square(40.0)).unwrap();
                let level = out.iter().find(|l| l.iter().all(|p| p.y.abs() < 10)).unwrap();
                let end = level[0].as_f64().min(level[level.len() - 1].as_f64());
                let distance = diagonal.perp_dot(end).abs() / MM;
                assert!((distance - 0.9 * wall).abs() < 0.01 * wall, "{start} {along}: {distance}");
            }
        }
    }

    #[test]
    fn pieces_of_a_line_become_one() {
        let segments = [segment(DVec2::ZERO, 0.0, 5.0), segment(DVec2::new(5.0, 0.0), 0.0, 5.0)];
        let out = bounce(&segments, 0.8 * MM, 0.2 * MM, 0, square(20.0)).unwrap();
        assert_eq!((out.len(), out.length().round()), (1, 10.0 * MM));
    }

    #[test]
    fn other_directions_are_not_for_us() {
        assert!(bounce(&[segment(DVec2::ZERO, 45.0, 5.0)], 0.8 * MM, 0.0, 0, square(20.0)).is_none());
    }
}
