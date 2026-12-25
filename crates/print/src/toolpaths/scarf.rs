use rslicer_geometry::{Path, Point, Segment, mm_to_units};

use super::{ChainBuf, Lift, path_flags};
use crate::Role;

/// How far in mm a vertex next to a scarf joint may lie off the line that replaces it: an eighth of a common line
/// width.
const SEAM_TOLERANCE: f64 = 0.05;

/// The most that the ramp grows, in mm, to end at a corner.
const MAX_SNAP: f64 = 1.0;

/// How much of an inner wall's ramp the lower end leaves out.
const INNER_WALL_GAP: f64 = 0.4;

/// A scarf joint: the loop starts with a ramp from below, and ends by overlapping that ramp while its flow fades out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScarfParams {
    /// Length of the ramp in units.
    pub length: f64,
    /// Longest segment on the ramp in units.
    pub max_segment: f64,
    /// Line height at the start of the ramp as a fraction of the layer height, below 1.
    pub start_ratio: f64,
    /// Gap in units left between the ends of the loop.
    pub gap: f64,
}

/// The parts of a chain with a scarf joint, as numbers of paths. The wall at full height is in between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scarf {
    /// Paths of the ramp up at the start. A wipe leaves them out, because the end covers them.
    pub start: usize,
    /// Paths of the fading overlap at the end.
    pub end: usize,
}

impl ChainBuf {
    /// Turns a loop that starts at its seam into an open chain with a scarf joint there.
    ///
    /// Changes nothing and returns `None` for an open chain or a ramp without length.
    // Orca: ExtrusionEntity.cpp::ExtrusionLoopSloped. There the ramp is a list of paths with a slope each; here it is
    // one ramp over its whole length, expressed with lifts.
    pub fn scarf(&mut self, params: &ScarfParams) -> Option<Scarf> {
        // Shorter than a unit is without length too.
        if !self.chain().is_closed() || params.length < 1.0 {
            return None;
        }
        self.trim_ends();
        let top = self.ramp_end(params);
        let last = self.points.len() - 1;

        let mut ramp = self.part(0..=top);
        ramp.subdivide(params.max_segment);
        let length = Path::new(&ramp.points).length();
        let start_ratio = params.start_ratio.clamp(0.0, 1.0);
        let ratios: Vec<f64> = {
            let mut done = 0.0;
            let steps = Path::new(&ramp.points).segments().map(|s| {
                done += s.length();
                start_ratio + (1.0 - start_ratio) * (done / length).min(1.0)
            });
            std::iter::once(start_ratio).chain(steps).collect()
        };

        let mut end = ramp.clone();
        ramp.mark(path_flags::RAMP);
        end.mark(path_flags::FADE);
        end.lift(|_, i| Lift { z: 0.0, flow: (1.0 - ratios[i]) as f32 });
        ramp.lift(|height, i| Lift {
            z: ((ratios[i] - 1.0) * f64::from(height)) as f32,
            flow: ratios[i] as f32,
        });
        if params.gap > 0.0 {
            // Twice: once for the gap, and once because hardly any plastic is left there.
            end.clip_end(2.0 * params.gap);
            let inner = ramp.paths[0].role == Role::InnerWall;
            ramp.clip_start(if inner { INNER_WALL_GAP * length } else { 2.0 * params.gap });
        }

        let parts = Scarf { start: ramp.paths.len(), end: end.paths.len() };
        let info = super::ChainInfo { closed: false, ..self.chain().info() };
        let mut out = ramp;
        if top < last {
            out.append_chain(&self.part(top..=last));
        }
        out.append_chain(&end);
        out.set_info(info);
        *self = out;
        Some(parts)
    }

    /// Drops the vertices next to the seam that are so close that a printer would nearly stop there: a scarf extrudes
    /// through both ends.
    // Orca: ExtrusionEntity.cpp::trim_seam_ends
    fn trim_ends(&mut self) {
        let short = f64::from(mm_to_units(SEAM_TOLERANCE));
        while self.points.len() > 2 && self.points[0].distance(self.points[1]) < short {
            self.copy_shape(1, 0);
            self.remove_vertex(1);
        }
        while let last = self.points.len() - 1
            && last > 1
            && self.points[last - 1].distance(self.points[last]) < short
        {
            self.copy_shape(last - 1, last);
            self.remove_vertex(last - 1);
        }
    }

    /// Gives a vertex the width and lift of another, so that the line beyond the other keeps its shape without it.
    fn copy_shape(&mut self, from: usize, to: usize) {
        if !self.widths.is_empty() {
            self.widths[to] = self.widths[from];
        }
        if !self.lifts.is_empty() {
            self.lifts[to] = self.lifts[from];
        }
    }

    /// Removes a vertex between two others. A path that loses its only segment goes too.
    fn remove_vertex(&mut self, i: usize) {
        self.points.remove(i);
        if !self.widths.is_empty() {
            self.widths.remove(i);
        }
        if !self.lifts.is_empty() {
            self.lifts.remove(i);
        }
        // Near the start, the paths behind the vertex move up; near the end, the joint falls onto the end.
        for path in &mut self.paths {
            let first = path.first_point as usize;
            if first > i || (first == i && i == 1) {
                path.first_point -= 1;
            }
        }
        let last = self.points.len() as u32 - 1;
        let starts: Vec<u32> = self.paths.iter().skip(1).map(|p| p.first_point).chain([last]).collect();
        let mut next = starts.into_iter();
        self.paths.retain(|p| next.next().is_some_and(|end| end > p.first_point));
    }

    /// The vertex where the ramp ends, which is made if needed.
    ///
    /// A vertex shortly after the end would leave a stub that makes the printer slow down. If the line is nearly
    /// straight there, that vertex goes, so that the ramp ends at the same place on every layer. At a corner the ramp
    /// goes on to the corner.
    // Orca: ExtrusionEntity.cpp::split_at_slope_end
    fn ramp_end(&mut self, params: &ScarfParams) -> usize {
        let last = self.points.len() - 1;
        let Some(at) = self.at_length(params.length) else { return last };
        let next = at.segment + 1;
        let rest = at.point.distance(self.points[next]);
        if rest >= (0.5 * params.max_segment).min(f64::from(mm_to_units(MAX_SNAP))) {
            return self.vertex_at(at, 0.0);
        }
        let ends_path = next == last || self.paths.iter().any(|p| p.first_point as usize == next);
        if rest <= 1.0 || ends_path || !self.can_skip(at.point, next) {
            return next;
        }
        let vertex = self.vertex_at(at, 0.0);
        if vertex != next {
            return vertex;
        }
        self.remove_vertex(next + 1);
        vertex
    }

    fn can_skip(&self, from: Point, vertex: usize) -> bool {
        let chord = Segment::new(from, self.points[vertex + 1]);
        let p = self.points[vertex];
        let tolerance = f64::from(mm_to_units(SEAM_TOLERANCE));
        let t = chord.project(p);
        let split = Segment::new(self.points[vertex - 1], p).project(from);
        let straight = |at: &dyn Fn(usize) -> f32| {
            let expected = super::lerp(super::lerp(at(vertex - 1), at(vertex), split), at(vertex + 1), t);
            f64::from((at(vertex) - expected).abs()) <= SEAM_TOLERANCE
        };
        let even = (self.widths.is_empty() || straight(&|i| self.widths[i]))
            && (self.lifts.is_empty() || straight(&|i| self.lifts[i].z));
        even && chord.distance_sq(p) <= tolerance * tolerance
    }

    /// Halves segments until none is longer than `max_length` units.
    fn subdivide(&mut self, max_length: f64) {
        // A step of no length would never be reached.
        let max_length = max_length.max(f64::from(mm_to_units(SEAM_TOLERANCE)));
        let mut i = 0;
        while i + 1 < self.points.len() {
            let segment = Segment::new(self.points[i], self.points[i + 1]);
            if segment.length() > max_length {
                self.vertex_at(super::ChainPoint { segment: i, point: segment.midpoint() }, 0.0);
            } else {
                i += 1;
            }
        }
    }

    fn mark(&mut self, flag: u8) {
        for path in &mut self.paths {
            path.flags |= flag;
        }
    }

    /// Adds a lift to every vertex, given the line height there and the vertex's index.
    fn lift(&mut self, by: impl Fn(f32, usize) -> Lift) {
        self.lifts.resize(self.points.len(), Lift::NONE);
        let mut path = 0;
        for (i, lift) in self.lifts.iter_mut().enumerate() {
            while self.paths.get(path + 1).is_some_and(|p| (p.first_point as usize) < i) {
                path += 1;
            }
            *lift = lift.and(by(self.paths[path].height, i));
        }
    }

    fn append_chain(&mut self, other: &Self) {
        if !other.is_empty() {
            self.append(other.chain(), 0..=other.points.len() - 1);
        }
    }
}
