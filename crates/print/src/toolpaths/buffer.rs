use std::ops::RangeInclusive;

use rslicer_geometry::{EPSILON, Path, Point, Segment, UNITS_PER_MM, simplify_path_into};

use super::{ChainInfo, ChainRef, Lift, PathRecord, PathStyle, chain_flags, lerp, path_flags};

/// An editable copy of one chain: to place the seam, cut the ends, add a scarf joint or simplify.
///
/// Reuse one buffer for many chains to save allocations.
#[derive(Clone, Debug, Default)]
pub struct ChainBuf {
    pub(super) points: Vec<Point>,
    pub(super) paths: Vec<PathRecord>,
    /// One per point, or empty.
    pub(super) widths: Vec<f32>,
    /// One per point, or empty.
    pub(super) lifts: Vec<Lift>,
    inset: u8,
    flags: u8,
}

/// A place on a chain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChainPoint {
    /// Index of the segment, which is also that of its first vertex.
    pub segment: usize,
    pub point: Point,
}

impl ChainBuf {
    pub fn new(chain: ChainRef<'_>) -> Self {
        let mut out = Self::default();
        out.load(chain);
        out
    }

    pub fn clear(&mut self) {
        self.points.clear();
        self.paths.clear();
        self.widths.clear();
        self.lifts.clear();
        (self.inset, self.flags) = (0, 0);
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    /// Replaces the contents with a copy of `chain`.
    pub fn load(&mut self, chain: ChainRef<'_>) {
        self.clear();
        self.points.extend_from_slice(chain.points);
        self.widths.extend_from_slice(chain.widths);
        self.lifts.extend_from_slice(chain.lifts);
        self.paths
            .extend(chain.paths.iter().map(|p| PathRecord { first_point: p.first_point - chain.base, ..*p }));
        (self.inset, self.flags) = (chain.inset, chain.flags);
    }

    pub fn chain(&self) -> ChainRef<'_> {
        let mut flags = self.flags & !(chain_flags::WIDTHS | chain_flags::LIFTS);
        if !self.widths.is_empty() {
            flags |= chain_flags::WIDTHS;
        }
        if !self.lifts.is_empty() {
            flags |= chain_flags::LIFTS;
        }
        ChainRef {
            points: &self.points,
            paths: &self.paths,
            widths: &self.widths,
            lifts: &self.lifts,
            base: 0,
            inset: self.inset,
            flags,
        }
    }

    /// Sets the properties of the chain. It only counts as closed if its ends meet.
    pub fn set_info(&mut self, info: ChainInfo) {
        self.inset = info.inset;
        self.flags = info.flags();
        if !info.closed || self.points.is_empty() {
            return;
        }
        let (first, last) = (self.points[0], self.points.len() - 1);
        if last >= 2 && near(first, self.points[last]) {
            self.points[last] = first;
        } else {
            self.flags &= !chain_flags::CLOSED;
        }
    }

    /// Adds a path to the end. Returns false, and changes nothing, if it does not start there.
    ///
    /// Panics if `widths` or `lifts` differ in length from `points`.
    #[must_use]
    pub fn push_path(
        &mut self,
        style: &PathStyle,
        points: &[Point],
        widths: Option<&[f32]>,
        lifts: Option<&[Lift]>,
    ) -> bool {
        assert!(widths.is_none_or(|w| w.len() == points.len()), "one width per point");
        assert!(lifts.is_none_or(|l| l.len() == points.len()), "one lift per point");
        let flags = if widths.is_some() { path_flags::VARIABLE_WIDTH } else { 0 };
        self.push_record(PathRecord::new(style, 0, flags), points, widths, lifts)
    }

    fn push_record(
        &mut self,
        record: PathRecord,
        points: &[Point],
        widths: Option<&[f32]>,
        lifts: Option<&[Lift]>,
    ) -> bool {
        let Some((&first, rest)) = points.split_first() else { return true };
        if self.points.last().is_some_and(|&last| !near(last, first)) {
            return false;
        }
        if rest.iter().all(|&p| p == first) {
            return true;
        }
        let width_at = |i: usize| widths.map_or(record.width, |w| w[i]);
        let lift_at = |i: usize| lifts.map_or(Lift::NONE, |l| l[i]);
        if widths.is_some() && self.widths.is_empty() {
            self.widths.resize(self.points.len(), record.width);
        }
        if lifts.is_some() && self.lifts.is_empty() {
            self.lifts.resize(self.points.len(), Lift::NONE);
        }
        let has_widths = widths.is_some() || !self.widths.is_empty();
        let has_lifts = lifts.is_some() || !self.lifts.is_empty();

        let joint = self.points.len().checked_sub(1);
        if let (Some(joint), Some(widths)) = (joint, widths) {
            // Paths of constant width ignore the width at their end.
            if !self.paths.last().is_some_and(|p| p.has(path_flags::VARIABLE_WIDTH)) {
                self.widths[joint] = widths[0];
            }
        }
        // The first point is the joint, unless something changes suddenly there: then the point is repeated.
        let sudden = joint.is_some_and(|j| {
            widths.is_some_and(|w| self.widths[j] != w[0]) || (has_lifts && self.lifts[j] != lift_at(0))
        });
        for (i, &p) in points.iter().enumerate() {
            let repeats =
                i > 0 && points[i - 1] == p && width_at(i - 1) == width_at(i) && lift_at(i - 1) == lift_at(i);
            if repeats || (i == 0 && joint.is_some() && !sudden) {
                continue;
            }
            self.points.push(if i == 0 { joint.map_or(p, |j| self.points[j]) } else { p });
            if has_widths {
                self.widths.push(width_at(i));
            }
            if has_lifts {
                self.lifts.push(lift_at(i));
            }
        }
        if !self.paths.last().is_some_and(|p| p.same_style(&record)) {
            self.paths.push(PathRecord { first_point: joint.unwrap_or(0) as u32, ..record });
        }
        true
    }

    /// Adds the part of `chain` between two of its vertices.
    pub(super) fn append(&mut self, chain: ChainRef<'_>, vertices: RangeInclusive<usize>) {
        let (from, to) = vertices.into_inner();
        for (record, path) in chain.paths.iter().zip(chain.paths()) {
            let start = (record.first_point - chain.base) as usize;
            let (a, b) = (from.max(start), to.min(start + path.points().len() - 1));
            if a < b {
                let r = a - start..b - start + 1;
                let joined = self.push_record(
                    *record,
                    &path.points()[r.clone()],
                    path.widths().map(|w| &w[r.clone()]),
                    path.lifts().map(|l| &l[r]),
                );
                debug_assert!(joined, "appended a chain that starts elsewhere");
            }
        }
    }

    /// The part between two vertices, as an open chain.
    pub(super) fn part(&self, vertices: RangeInclusive<usize>) -> Self {
        let mut out = Self { inset: self.inset, flags: self.flags & !chain_flags::CLOSED, ..Self::default() };
        out.append(self.chain(), vertices);
        out
    }

    pub fn reverse(&mut self) {
        self.points.reverse();
        self.widths.reverse();
        self.lifts.reverse();
        let last = self.points.len().saturating_sub(1) as u32;
        let mut end = last;
        for path in self.paths.iter_mut().rev() {
            let start = path.first_point;
            path.first_point = last - end;
            end = start;
        }
        self.paths.reverse();
    }

    /// The place on the chain nearest to `p`. With `avoid_bridges` it is not on a path over air, if there is another.
    // Orca: ExtrusionEntity.cpp::ExtrusionLoop::get_closest_path_and_point
    pub fn nearest(&self, p: Point, avoid_bridges: bool) -> Option<ChainPoint> {
        let search = |skip_bridges: bool| {
            let mut best: Option<(f64, ChainPoint)> = None;
            let mut start = 0;
            for path in self.chain().paths() {
                if !(skip_bridges && path.role().is_bridge())
                    && let Some((segment, point)) = Path::new(path.points()).closest_point(p)
                {
                    let distance = p.distance_sq(point) as f64;
                    if best.is_none_or(|(d, _)| distance < d) {
                        best = Some((distance, ChainPoint { segment: start + segment, point }));
                    }
                }
                start += path.points().len() - 1;
            }
            best.map(|(_, at)| at)
        };
        avoid_bridges.then(|| search(true)).flatten().or_else(|| search(false))
    }

    /// The place `distance` units from the start, or `None` beyond the end.
    pub fn at_length(&self, distance: f64) -> Option<ChainPoint> {
        let mut left = distance.max(0.0);
        for (segment, line) in Path::new(&self.points).segments().enumerate() {
            let length = line.length();
            if left <= length && length > 0.0 {
                return Some(ChainPoint { segment, point: line.point_at(left / length) });
            }
            left -= length;
        }
        None
    }

    /// Makes `at` a vertex, unless one is within `snap` units on its segment, and returns the index of the vertex.
    pub(super) fn vertex_at(&mut self, at: ChainPoint, snap: f64) -> usize {
        let ChainPoint { segment: i, point } = at;
        let line = Segment::new(self.points[i], self.points[i + 1]);
        let (to_a, to_b) = (point.distance(line.a), point.distance(line.b));
        if to_a.min(to_b) <= snap {
            return if to_a <= to_b { i } else { i + 1 };
        }
        let t = to_a / line.length();
        self.points.insert(i + 1, point);
        if !self.widths.is_empty() {
            self.widths.insert(i + 1, lerp(self.widths[i], self.widths[i + 1], t));
        }
        if !self.lifts.is_empty() {
            self.lifts.insert(i + 1, self.lifts[i].lerp(self.lifts[i + 1], t));
        }
        for path in &mut self.paths {
            if path.first_point as usize > i {
                path.first_point += 1;
            }
        }
        i + 1
    }

    /// Turns a loop so that it starts and ends at `at`, or at a vertex within `snap` units of it.
    ///
    /// Does nothing to an open chain.
    // Orca: ExtrusionEntity.cpp::ExtrusionLoop::split_at
    pub fn start_at(&mut self, at: ChainPoint, snap: f64) {
        if !self.chain().is_closed() {
            return;
        }
        let vertex = self.vertex_at(at, snap);
        let last = self.points.len() - 1;
        if vertex == 0 || vertex == last {
            return;
        }
        let mut turned = self.part(vertex..=last);
        turned.append(self.chain(), 0..=vertex);
        turned.flags = self.flags;
        *self = turned;
    }

    /// Cuts the chain in two at `at`, and returns the second part. Both are open.
    pub fn split_off(&mut self, at: ChainPoint) -> Self {
        let vertex = self.vertex_at(at, 0.0);
        let rest = self.part(vertex..=self.points.len() - 1);
        *self = self.part(0..=vertex);
        rest
    }

    /// Cuts `distance` units off the end, which opens a loop. Nothing is left if the chain is not longer.
    // Orca: ExtrusionEntity.cpp::ExtrusionLoop::clip_end
    pub fn clip_end(&mut self, distance: f64) {
        if distance <= 0.0 || self.is_empty() {
            return;
        }
        self.flags &= !chain_flags::CLOSED;
        let mut left = distance;
        while self.points.len() >= 2 {
            let last = self.points.len() - 1;
            let line = Segment::new(self.points[last - 1], self.points[last]);
            let length = line.length();
            if left < length {
                let t = 1.0 - left / length;
                self.points[last] = line.point_at(t);
                if !self.widths.is_empty() {
                    self.widths[last] = lerp(self.widths[last - 1], self.widths[last], t);
                }
                if !self.lifts.is_empty() {
                    self.lifts[last] = self.lifts[last - 1].lerp(self.lifts[last], t);
                }
                return;
            }
            left -= length;
            self.points.pop();
            self.widths.pop();
            self.lifts.pop();
            while self.paths.last().is_some_and(|p| p.first_point as usize + 1 >= self.points.len()) {
                self.paths.pop();
            }
        }
        self.clear();
    }

    /// Cuts `distance` units off the start.
    pub fn clip_start(&mut self, distance: f64) {
        self.reverse();
        self.clip_end(distance);
        self.reverse();
    }

    /// Drops vertices while each path stays within `tolerance(style)` units of where it was. For a path of varying
    /// width, that includes its edges. Leaves a lifted chain alone, because its vertices follow a surface.
    pub fn simplify(&mut self, tolerance: impl Fn(&PathStyle) -> f64) {
        if self.points.len() <= 2 || !self.lifts.is_empty() {
            return;
        }
        let old = std::mem::take(self);
        (self.inset, self.flags) = (old.inset, old.flags);
        let (mut points, mut widths) = (Vec::new(), Vec::new());
        for (record, path) in old.paths.iter().zip(old.chain().paths()) {
            points.clear();
            widths.clear();
            let tolerance = tolerance(&path.style());
            match path.widths() {
                None => simplify_path_into(path.points(), tolerance, &mut points),
                Some(w) => simplify_variable(path.points(), w, tolerance, &mut points, &mut widths),
            }
            let joined = self.push_record(*record, &points, path.widths().map(|_| &widths[..]), None);
            debug_assert!(joined, "simplifying keeps the ends");
        }
    }

    /// Whether a loop has no corner sharper than `angle` radians, where π is straight on. Corners are measured between
    /// points at least `min_arm` units away on both sides. Scarf joints are worth it only on smooth loops.
    // Orca: ExtrusionEntity.cpp::ExtrusionLoop::is_smooth
    pub fn is_smooth(&self, angle: f64, min_arm: f64) -> bool {
        let points = match &self.points[..] {
            [first, .., last] if first == last => &self.points[1..],
            _ => return false,
        };
        let n = points.len();
        // Without this, short loops would search for an arm forever.
        if Path::new(&self.points).length() < min_arm {
            return false;
        }
        let arm = |from: usize, step: usize| {
            let (mut i, mut length) = (from, 0.0);
            while length < min_arm {
                let next = (i + step) % n;
                length += points[i].distance(points[next]);
                i = next;
            }
            points[i]
        };
        (0..n).all(|i| {
            let (before, after) = (arm(i, n - 1) - points[i], arm(i, 1) - points[i]);
            before.angle_to(after).abs() >= angle
        })
    }
}

fn near(a: Point, b: Point) -> bool {
    a.distance_sq(b) <= i64::from(EPSILON).pow(2)
}

/// Douglas-Peucker where the error is that of the line's edges: the center's distance or half the change in width.
fn simplify_variable(
    points: &[Point],
    widths: &[f32],
    tolerance: f64,
    out: &mut Vec<Point>,
    out_widths: &mut Vec<f32>,
) {
    out.push(points[0]);
    out_widths.push(widths[0]);
    let mut anchor = 0;
    let mut pending = vec![points.len() - 1];
    while let Some(&floater) = pending.last() {
        let chord = Segment::new(points[anchor], points[floater]);
        let (mut worst, mut at) = (0.0, anchor);
        for i in anchor + 1..floater {
            let width = lerp(widths[anchor], widths[floater], chord.project(points[i]));
            let side = 0.5 * f64::from((widths[i] - width).abs()) * UNITS_PER_MM;
            let error = chord.distance_sq(points[i]).sqrt().max(side);
            if error > worst {
                (worst, at) = (error, i);
            }
        }
        if worst <= tolerance {
            out.push(points[floater]);
            out_widths.push(widths[floater]);
            anchor = floater;
            pending.pop();
        } else {
            pending.push(at);
        }
    }
}
