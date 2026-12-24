//! Finds the parts of lines that hang over the layer below, to print them slower and cool them.

use std::ops::ControlFlow;

use rslicer_geometry::{MultiPolygon, Point, Rect, Segment, SegmentTree, UNITS_PER_MM};
use rslicer_print::{Hazards, PathStyle};

/// Overlaps with the layer below that have a speed of their own.
const OVERLAPS: [f32; 6] = [0.9, 0.75, 0.5, 0.25, 0.13, 0.0];
/// Lines are probed at least this densely, and those from this length on are split, in units.
const MIN_PROBED: f64 = 2.0 * UNITS_PER_MM;
/// Curled lines slow down what is printed within this many line widths.
const CURLED_REACH: f64 = 10.0;
/// A line that curls up by this many layer heights slows down as much as air.
const FULL_CURL: f32 = 10.0;
const MAX_BISECTIONS: u32 = 10;

/// How parts of a line are slowed down by what they hang over.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Slowdown {
    /// Line width in units.
    width: f64,
    height: f32,
    /// Overhang in line widths from which a speed in mm/s applies. Between them it changes evenly.
    levels: [(f32, f32); 6],
    /// Speed of the path.
    speed: f32,
    slows: bool,
    /// Overlap up to which the fan runs.
    fan: Option<f32>,
    curled: bool,
}

/// A point at which the speed of a line may change.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Knot {
    /// Index of the line that it is on, or whose start it is.
    pub line: usize,
    /// Position along the line, from 0 to 1.
    pub at: f64,
    pub point: Point,
    /// mm/s from here to the next knot.
    pub speed: f64,
    /// Whether the overhang fan runs from here on.
    pub cooled: bool,
}

/// What a layer is printed on.
#[derive(Debug)]
pub(crate) struct Underlay {
    outline: SegmentTree,
    curled: SegmentTree,
    /// Height in mm by which each line of `curled` rises.
    curls: Vec<f32>,
}

#[derive(Clone, Copy)]
struct Probe {
    line: usize,
    at: f64,
    point: Point,
    /// By how much a line hangs over here, in units: 0 if it lies just inside of the outline below.
    overhang: f64,
}

impl Slowdown {
    /// `speeds` belong to falling overlaps, starting with that of a wall.
    pub fn new(
        style: &PathStyle,
        speed: f64,
        speeds: Option<[f64; 6]>,
        fan: Option<f32>,
        curled: bool,
    ) -> Self {
        let mut levels = [(0.0, speed as f32); 6];
        for (level, overlap) in levels.iter_mut().zip(OVERLAPS) {
            level.0 = 1.0 - overlap;
        }
        if let Some(speeds) = speeds {
            for (level, speed) in levels.iter_mut().zip(speeds) {
                level.1 = speed as f32;
            }
        }
        Self {
            width: f64::from(style.width) * UNITS_PER_MM,
            height: style.height,
            levels,
            speed: speed as f32,
            slows: speeds.is_some(),
            fan,
            curled: curled && speeds.is_some(),
        }
    }

    /// Speed in mm/s for an overhang in units.
    fn speed_at(&self, overhang: f64) -> f32 {
        let widths = (overhang / self.width) as f32;
        let (first, last) = (self.levels[0], self.levels[5]);
        let speed = if widths <= first.0 {
            self.speed
        } else if widths >= last.0 {
            last.1
        } else {
            let i = self.levels.iter().rposition(|l| l.0 < widths).unwrap_or(0).min(4);
            let (a, b) = (self.levels[i], self.levels[i + 1]);
            a.1 + (b.1 - a.1) * (widths - a.0) / (b.0 - a.0)
        };
        speed.round().min(self.speed)
    }

    fn overlap(&self, overhang: f64) -> f32 {
        1.0 - (overhang / self.width) as f32
    }

    fn cools(&self, overhang: f64) -> bool {
        self.fan.is_some_and(|max| self.overlap(overhang) <= max)
    }

    fn is_same(&self, a: f64, b: f64) -> bool {
        (self.speed_at(a) - self.speed_at(b)).abs() <= 1.0 && self.cools(a) == self.cools(b)
    }

    /// Whether `a` is slower or cooled, and `b` is not.
    fn is_worse(&self, a: f64, b: f64) -> bool {
        self.speed_at(a) < self.speed_at(b) - 1.0 || self.cools(a) && !self.cools(b)
    }

    /// Whether any overhang makes a difference.
    fn matters(&self) -> bool {
        self.fan.is_some() || self.slows && self.levels.iter().any(|l| l.1 <= self.speed)
    }
}

impl Underlay {
    pub fn new(below: &MultiPolygon, hazards: Option<&Hazards>) -> Self {
        let curled = hazards.map_or(&[][..], |h| &h.curled);
        let segments: Vec<_> = curled.iter().map(|([a, b], _)| Segment::new(*a, *b)).collect();
        Self {
            outline: SegmentTree::from(below),
            curled: SegmentTree::from_segments(segments),
            curls: curled.iter().map(|(_, height)| *height).collect(),
        }
    }

    fn overhang(&self, p: Point, slowdown: &Slowdown) -> f64 {
        self.outline.signed_distance(p) + slowdown.width / 2.0
    }

    /// Whether the line lies fully on the layer below, so that [`Self::knots`] finds nothing. This is quicker, and it
    /// does not depend on where a loop starts.
    pub fn supports(&self, points: &[Point], width: f64) -> bool {
        let margin = width / 2.0 - f64::from(1.0 - OVERLAPS[0]) * width;
        let supported = |p| self.outline.nearest_within(p, margin).is_none() && self.outline.contains(p);
        let spacing = MIN_PROBED.max(width) / 2.0;
        points.iter().all(|&p| supported(p))
            && points.windows(2).all(|w| {
                let steps = (w[0].distance(w[1]) / spacing).floor() as u32;
                (1..steps).all(|i| supported(w[0].lerp(w[1], f64::from(i) / f64::from(steps))))
            })
            && !self.is_near_curled(points, width)
    }

    fn is_near_curled(&self, points: &[Point], width: f64) -> bool {
        let around = Rect::from_points(points.iter().copied()).inflated(CURLED_REACH * width);
        !self.curls.is_empty() && self.curled.visit_in_rect(around, |_, _| ControlFlow::Break(())).is_break()
    }

    /// Splits a path where its speed or fan has to change. Returns nothing if they stay the same all along.
    // Orca: ExtrusionProcessor.hpp::estimate_points_properties,
    // ExtrusionQualityEstimator::estimate_extrusion_quality
    pub fn knots(&self, points: &[Point], slowdown: &Slowdown) -> Option<Vec<Knot>> {
        if points.len() < 2 {
            return None;
        }
        let mut probes = self.with_crossings(points, slowdown);
        if slowdown.matters() {
            probes = self.with_samples(points, probes, slowdown);
        }
        let probes = self.with_cuts(points, &probes, slowdown);

        let mut knots = Vec::with_capacity(probes.len());
        let mut overlaps = Vec::with_capacity(probes.len());
        for (i, p) in probes.iter().enumerate() {
            let next = probes.get(i + 1).unwrap_or(p);
            let curl = if slowdown.curled { self.curl(p.point, next.point, slowdown) } else { 0.0 };
            let speed = slowdown.speed_at(p.overhang).min(slowdown.speed_at(next.overhang));
            let speed = if slowdown.slows { speed.min(slowdown.speed_at(curl)) } else { slowdown.speed };
            let overlap = slowdown.overlap(p.overhang.max(next.overhang) + curl);
            overlaps.push(overlap);
            knots.push(Knot { line: p.line, at: p.at, point: p.point, speed: speed.into(), cooled: false });
        }
        // The fan runs on a stretch if both of its ends ask for it.
        let cooled = |i: usize| slowdown.fan.is_some_and(|max| overlaps[i] <= max);
        for i in 0..knots.len() {
            knots[i].cooled = cooled(i) && cooled((i + 1).min(knots.len() - 1));
        }
        let changes = knots.iter().any(|k| (k.speed - f64::from(slowdown.speed)).abs() > 1.0)
            || (1..knots.len()).any(|i| cooled(i) != cooled(i - 1))
            || cooled(0);
        changes.then_some(knots)
    }

    /// The points of the path, and those where it crosses the outline below.
    fn with_crossings(&self, points: &[Point], slowdown: &Slowdown) -> Vec<Probe> {
        let edge = slowdown.width / 2.0;
        let min_spacing = slowdown.width / 4.0;
        let probe = |line, at, point| Probe { line, at, point, overhang: self.overhang(point, slowdown) };
        let mut out: Vec<Probe> = Vec::with_capacity(points.len() + 4);
        out.push(probe(0, 0.0, points[0]));
        for (line, w) in points.windows(2).enumerate() {
            let (a, b) = (w[0], w[1]);
            let mut next = probe(line + 1, 0.0, b);
            if line + 2 == points.len() {
                (next.line, next.at) = (line, 1.0);
            }
            let outside = |p: &Probe| p.overhang > edge + 10.0;
            if out.last().is_some_and(|last| outside(last) != outside(&next)) {
                let length = a.distance(b);
                for crossing in self.outline.crossings(Segment::new(a, b)) {
                    let p = crossing.point;
                    if p.distance(a) > min_spacing && p.distance(b) > min_spacing {
                        out.push(Probe { line, at: a.distance(p) / length, point: p, overhang: edge });
                    }
                }
            }
            out.push(next);
        }
        out
    }

    /// Adds points inside of long lines whose support differs from that of their ends.
    fn with_samples(&self, points: &[Point], probes: Vec<Probe>, slowdown: &Slowdown) -> Vec<Probe> {
        let spacing = MIN_PROBED.max(slowdown.width);
        if probes.windows(2).all(|w| w[0].point.distance(w[1].point) < spacing) {
            return probes;
        }
        let mut out = Vec::with_capacity(probes.len() + 8);
        let mut inside: Vec<Probe> = vec![];
        let mut pending = vec![];
        for w in probes.windows(2) {
            let (a, b) = (w[0], w[1]);
            out.push(a);
            let length = a.point.distance(b.point);
            inside.clear();
            pending.push((0.0, 1.0, MAX_BISECTIONS));
            while let Some((t0, t1, depth)) = pending.pop() {
                if depth == 0 || (t1 - t0) * length < spacing {
                    continue;
                }
                let t = 0.5 * (t0 + t1);
                inside.push(self.between(points, &a, &b, t, slowdown));
                pending.push((t0, t, depth - 1));
                pending.push((t, t1, depth - 1));
            }
            inside.sort_by(|a, b| a.at.total_cmp(&b.at));
            let mut last: Option<f64> = None;
            for (i, p) in inside.iter().enumerate() {
                let (here, before) = (p.overhang, last.unwrap_or(a.overhang));
                let after = inside.get(i + 1);
                let to = after.map_or(b.overhang, |p| p.overhang);
                let is_new =
                    !slowdown.is_same(here, before) && (last.is_some() || slowdown.is_worse(here, before));
                let is_last = !slowdown.is_same(here, to) && (after.is_some() || slowdown.is_worse(here, to));
                if is_new || is_last {
                    out.push(*p);
                    last = Some(here);
                }
            }
        }
        out.extend(probes.last());
        out
    }

    /// The point at `t` between two probes on the same line.
    fn between(&self, points: &[Point], a: &Probe, b: &Probe, t: f64, slowdown: &Slowdown) -> Probe {
        let line = a.line;
        let end = if b.line == line { b.at } else { 1.0 };
        let at = a.at + (end - a.at) * t;
        let point = points[line].lerp(points[line + 1], at);
        Probe { line, at, point, overhang: self.overhang(point, slowdown) }
    }

    /// Splits lines with an overhang at one end, so that only the part next to it slows down.
    fn with_cuts(&self, points: &[Point], probes: &[Probe], slowdown: &Slowdown) -> Vec<Probe> {
        let edge = slowdown.width / 2.0;
        let min_spacing = slowdown.width / 4.0;
        let is_close = |p: &Probe| p.overhang > -edge && p.overhang < edge + MIN_PROBED;
        let is_bad = |p: &Probe| slowdown.is_worse(p.overhang, 0.0);
        let mut out = Vec::with_capacity(probes.len() + 8);
        for w in probes.windows(2) {
            let (a, b) = (w[0], w[1]);
            out.push(a);
            let length = a.point.distance(b.point);
            if length < MIN_PROBED || !(is_close(&a) || is_close(&b)) || !(is_bad(&a) || is_bad(&b)) {
                continue;
            }
            let reach = |p: &Probe| (p.overhang + 3.0 * edge) / length;
            let (t0, t1) = (reach(&a).clamp(0.0, 1.0), (1.0 - reach(&b)).clamp(0.0, 1.0));
            let cut = |t: f64| {
                let clear = t * length > min_spacing && (1.0 - t) * length > min_spacing;
                clear.then(|| self.between(points, &a, &b, t, slowdown))
            };
            let differs = |p: &Probe, q: &Probe| !slowdown.is_same(p.overhang, q.overhang);
            let (first, second) = (cut(t0.min(t1)), cut(t0.max(t1)));
            let first = first.filter(|p| differs(p, &a) || differs(p, second.as_ref().unwrap_or(&b)));
            let second = second.filter(|p| differs(p, first.as_ref().unwrap_or(&a)) || differs(p, &b));
            let second =
                second.filter(|p| first.is_none_or(|first| first.point.distance(p.point) > min_spacing));
            out.extend(first);
            out.extend(second);
        }
        out.extend(probes.last());
        out
    }

    /// Overhang in units that stands for the curled lines near a line, which the nozzle could hit.
    fn curl(&self, a: Point, b: Point, slowdown: &Slowdown) -> f64 {
        if self.curls.is_empty() {
            return 0.0;
        }
        let reach = CURLED_REACH * slowdown.width;
        let middle = a.midpoint(b);
        let around = Rect::from_points([middle]).inflated(reach);
        let length = a.distance(b);
        let along = (b - a).normalized();
        let (mut most, mut covered) = (0.0_f64, 0.0);
        let _ = self.curled.visit_in_rect(around, |i, line| {
            let distance = line.distance_sq(middle).sqrt();
            if distance > reach {
                return ControlFlow::Continue(());
            }
            // Both ends in the frame of the line, cut to the box that the line can touch.
            let local = |p: Point| {
                let v = (p - a).as_f64();
                (v.dot(along), v.perp_dot(along))
            };
            let ((x0, y0), (x1, y1)) = (local(line.a), local(line.b));
            covered += clipped_run((x0, y0), (x1, y1), length, reach);
            let near = 1.0 - distance / reach;
            let rise = self.curls.get(i).copied().unwrap_or(0.0) / (slowdown.height * FULL_CURL);
            most = most.max(slowdown.width * near * near * f64::from(rise));
            ControlFlow::Continue(())
        });
        // One short curled line next to the middle is no reason to slow a long line down.
        if length > MIN_PROBED && covered < 0.4 * length { 0.0 } else { most }
    }
}

/// Length along X of the part of a line that lies in `0..length` and within `reach` of the X axis.
fn clipped_run(a: (f64, f64), b: (f64, f64), length: f64, reach: f64) -> f64 {
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (from, to, min, max) in [(a.0, b.0, 0.0, length), (a.1, b.1, -reach, reach)] {
        let d = to - from;
        if d == 0.0 {
            if from < min || from > max {
                return 0.0;
            }
            continue;
        }
        let (u, v) = ((min - from) / d, (max - from) / d);
        t0 = t0.max(u.min(v));
        t1 = t1.min(u.max(v));
    }
    if t1 > t0 { (t1 - t0) * (b.0 - a.0).abs() } else { 0.0 }
}
