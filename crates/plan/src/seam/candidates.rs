//! Places where a seam could go, and what speaks for each.

use std::f32::consts::PI;

use rslicer_config::enums::SeamPosition;
use rslicer_geometry::KdTree;
use rslicer_geometry::glam::{DVec2, Vec2};

use super::outline::{Interval, Outline, Overlap, TOLERANCE};
use super::surface::{Guides, ZoneKind, ZoneUse};

// Orca: SeamPlacer.hpp
/// Corners sharper than this hold the seam, in radians.
pub(super) const SHARP: f32 = 55.0 / 180.0 * PI;
/// Paint gives candidates at this distance from each other, in mm.
pub(super) const PAINT_STEP: f64 = 0.2;
const ANGLE_IMPORTANCE: f32 = 0.6;
/// Higher, as visibility is noisy.
const ANGLE_IMPORTANCE_NEAREST: f32 = 1.0;
/// How much worse a place may be and still be taken for a straight seam.
const SCORE_TOLERANCE: f32 = 0.3;
/// Smaller differences than one over this do not count.
const SCORE_STEPS: f32 = 1e4;
/// Seams this far inside of the object do not show, in mm.
const HIDDEN: f32 = -0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Blocked,
    Neutral,
    Enforced,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Candidate {
    pub at: Vec2,
    /// 0 for hidden, 1 for fully visible.
    pub visibility: f32,
    /// How far in mm the wall hangs over what the layer below can hold.
    pub overhang: f32,
    /// How far in mm the wall reaches beyond the layer below.
    pub unsupported: f32,
    /// Distance in mm to the outside of the object, which is negative where another region covers the wall.
    pub depth: f32,
    /// Left turn of the wall there in radians, as seen from the object: positive at its corners, negative in notches.
    pub angle: f32,
    pub kind: Kind,
    /// The middle of what is enforced on the wall.
    pub is_central: bool,
    /// Index of the wall.
    pub wall: u32,
}

#[derive(Clone, Debug)]
pub(super) struct Wall {
    pub start: usize,
    pub end: usize,
    pub is_hole: bool,
    /// It is known to go around something.
    pub is_loop: bool,
    /// mm
    pub width: f32,
    /// Enforced candidates reach exactly as far as they should.
    pub exact_enforced: bool,
    /// The same for blocked ones.
    pub exact_blocked: bool,
    /// The candidate that a zone chose.
    pub fixed: Option<usize>,
}

impl Wall {
    pub fn next(&self, i: usize) -> usize {
        if i + 1 == self.end { self.start } else { i + 1 }
    }

    pub fn previous(&self, i: usize) -> usize {
        if i == self.start { self.end - 1 } else { i - 1 }
    }

    pub fn len(&self) -> usize {
        self.end - self.start
    }
}

/// The candidates of a layer.
#[derive(Clone, Debug)]
pub(super) struct LayerCandidates {
    pub walls: Vec<Wall>,
    pub candidates: Vec<Candidate>,
    pub tree: KdTree<f32, 2>,
    /// As in [`Guides::zones`].
    pub zones: Vec<ZoneUse>,
}

impl LayerCandidates {
    pub fn of(&self, wall: usize) -> &[Candidate] {
        &self.candidates[self.walls[wall].start..self.walls[wall].end]
    }

    pub fn wall_of(&self, candidate: usize) -> &Wall {
        &self.walls[self.candidates[candidate].wall as usize]
    }
}

/// What is known about a wall before its candidates are made.
pub(super) struct WallInfo {
    /// Unknown for lines that are not closed.
    pub is_hole: Option<bool>,
    /// mm
    pub width: f64,
    /// Corners are measured between places this far away, in mm.
    pub arm: f64,
}

/// Collects the walls of a layer.
pub(super) struct Collector<'a> {
    guides: &'a Guides,
    layer: usize,
    /// Height of the cut through the object, in mm.
    z: f64,
    walls: Vec<Wall>,
    candidates: Vec<Candidate>,
    zones: Vec<ZoneUse>,
}

impl<'a> Collector<'a> {
    pub fn new(guides: &'a Guides, layer: usize, z: f64) -> Self {
        Self {
            guides,
            layer,
            z,
            walls: vec![],
            candidates: vec![],
            zones: vec![ZoneUse::default(); guides.zones.len()],
        }
    }

    pub fn finish(mut self) -> LayerCandidates {
        // All layers are kept until their seams are aligned.
        self.walls.shrink_to_fit();
        self.candidates.shrink_to_fit();
        let tree = KdTree::new(self.candidates.iter().map(|c| c.at));
        LayerCandidates { walls: self.walls, candidates: self.candidates, tree, zones: self.zones }
    }

    /// Adds the vertices of a wall, and more places where paint and zones ask for them.
    // Orca: SeamPlacer.cpp::process_perimeter_polygon
    pub fn add(&mut self, outline: &Outline, info: &WallInfo) {
        let guides = self.guides;
        let (length, width) = (outline.length(), info.width);
        let (fixed, zones) = self.zones(outline);
        let painted = |paint: &Option<super::surface::Painted>| {
            let crossings = paint.as_ref().map_or(&[][..], |p| p.contour(self.layer));
            outline.painted(crossings, width)
        };
        let (enforced, blocked) = (painted(&guides.enforced), painted(&guides.blocked));
        // Paint all around says nothing about where the seam goes.
        let is_plain = enforced.is_empty()
            && fixed.is_none()
            && zones.is_empty()
            && guides.is_fully_enforced(&outline.points, self.z, width);
        let is_near = |paint: &Option<super::surface::Painted>, at: DVec2, reach: f64| {
            paint.as_ref().is_some_and(|p| p.is_near(at.extend(self.z), reach))
        };

        // Additional places, in mm from the first vertex.
        let mut marks: Vec<f64> = fixed.into_iter().collect();
        let gap_after = |parts: &[Interval], k: usize| {
            let next = parts.get(k + 1).map_or(parts[0].begin + length, |p| p.begin);
            Interval { begin: parts[k].end, end: next }
        };
        let mut middles: Vec<(DVec2, f64)> = vec![];
        let mut add_steps = |part: Interval, marks: &mut Vec<f64>| {
            let steps = (part.length() / PAINT_STEP) as usize;
            marks.extend((1..=steps).map(|i| part.begin + i as f64 * PAINT_STEP).filter(|s| *s < part.end));
            middles.push((outline.at(part.middle()), part.length()));
        };
        for (k, part) in enforced.iter().enumerate() {
            marks.extend([part.begin, part.end, part.middle(), gap_after(&enforced, k).middle()]);
            add_steps(*part, &mut marks);
        }
        for (k, part) in blocked.iter().enumerate() {
            // The seam may go right up to the paint.
            let gap = gap_after(&blocked, k);
            let guard = (2.0 * TOLERANCE).min(0.25 * gap.length());
            marks.extend([part.begin, part.end, part.middle()]);
            marks.extend([gap.begin + guard, gap.end - guard, gap.middle()]);
        }
        for (kind, parts) in &zones {
            let whole = [Interval { begin: 0.0, end: length }];
            for part in parts.as_deref().unwrap_or(&whole) {
                if parts.is_some() {
                    let guard = 2.0 * TOLERANCE;
                    marks.extend([part.begin, part.end, part.begin - guard, part.end + guard]);
                }
                if *kind == Kind::Enforced {
                    marks.push(part.middle());
                    add_steps(*part, &mut marks);
                }
            }
        }
        if enforced.is_empty() && !is_plain && guides.enforced.is_some() {
            // Without clear ends, places near paint count.
            for (i, side) in outline.arc.windows(2).enumerate() {
                if is_near(&guides.enforced, outline.points[i], side[1] - side[0]) {
                    let steps = ((side[1] - side[0]) / PAINT_STEP) as usize;
                    marks.extend(
                        (1..=steps).map(|k| side[0] + k as f64 * PAINT_STEP).filter(|s| *s < side[1]),
                    );
                }
            }
        }
        marks.iter_mut().for_each(|s| *s = s.rem_euclid(length));
        marks.sort_by(f64::total_cmp);
        marks.dedup_by(|a, b| *a - *b < TOLERANCE);

        let wall = self.walls.len() as u32;
        let start = self.candidates.len();
        let is_hole = info.is_hole.unwrap_or(outline.was_clockwise);
        let mut nearest_to_fixed = (f64::INFINITY, start);
        let mut add = |s: f64, at: DVec2, angle: f64| {
            let mut kind = Kind::Neutral;
            if !is_plain
                && (enforced.is_empty() || outline.is_in(s, &enforced))
                && is_near(&guides.enforced, at, width)
            {
                kind = Kind::Enforced;
            }
            if (blocked.is_empty() || outline.is_in(s, &blocked)) && is_near(&guides.blocked, at, width) {
                kind = Kind::Blocked;
            }
            for (zone, parts) in &zones {
                if parts.as_ref().is_none_or(|p| outline.is_in(s, p)) {
                    kind = *zone;
                }
            }
            if let Some(fixed) = fixed {
                kind = Kind::Blocked;
                let distance = (fixed - s).abs().min(length - (fixed - s).abs());
                if distance < nearest_to_fixed.0 {
                    nearest_to_fixed = (distance, self.candidates.len());
                }
            }
            self.candidates.push(Candidate {
                at: at.as_vec2(),
                visibility: 0.0,
                overhang: 0.0,
                unsupported: 0.0,
                depth: 0.0,
                angle: if is_hole { -angle } else { angle } as f32,
                kind,
                is_central: false,
                wall,
            });
        };
        let mut marks = marks.into_iter().peekable();
        for (i, angle) in outline.angles(info.arm).into_iter().enumerate() {
            let (from, to) = (outline.arc[i], outline.arc[i + 1]);
            add(from, outline.points[i], angle);
            while let Some(s) = marks.next_if(|s| *s < to) {
                // Marks at a corner are the corner.
                if s > from + TOLERANCE && s < to - TOLERANCE {
                    add(s, outline.at(s), 0.0);
                }
            }
        }
        let wall = Wall {
            start,
            end: self.candidates.len(),
            is_hole,
            is_loop: info.is_hole.is_some(),
            width: width as f32,
            exact_enforced: !enforced.is_empty() || zones.iter().any(|z| z.0 == Kind::Enforced),
            exact_blocked: !blocked.is_empty() || !zones.is_empty(),
            fixed: fixed.map(|_| nearest_to_fixed.1),
        };
        if let Some(fixed) = wall.fixed {
            (self.candidates[fixed].kind, self.candidates[fixed].is_central) = (Kind::Enforced, true);
        } else {
            self.mark_center(&wall, &middles);
        }
        self.walls.push(wall);
    }

    /// Where the first zone that chooses a single place puts the seam, or else what the other zones say, with the parts
    /// that they cover, or none if that is everything. Later ones count more.
    // Orca: PreciseSeam.cpp::insert_strong_seam_point, collect_weak_modifier_segments
    fn zones(&mut self, outline: &Outline) -> (Option<f64>, Vec<(Kind, Option<Vec<Interval>>)>) {
        let layer = self.layer;
        let zones = self
            .guides
            .zones
            .iter()
            .zip(&mut self.zones)
            .map(|((kind, layers), used)| (*kind, &layers[layer], used));
        let (strong, others): (Vec<_>, Vec<_>) = zones.partition(|z| z.0.is_strong());
        for (kind, areas, used) in strong {
            used.asked = true;
            let overlap = outline.overlap(areas);
            used.reached |= !matches!(overlap, Overlap::None);
            used.all_around |= matches!(overlap, Overlap::Whole);
            let Overlap::Parts(parts) = overlap else { continue };
            used.many_places |= parts.len() > 1;
            let place = |part: &Interval| match kind {
                ZoneKind::Left => part.begin,
                ZoneKind::Right => part.end,
                _ => part.middle(),
            };
            // The longest part, then the one farther to the back or left.
            let rank = |part: &Interval| (part.length(), outline.at(place(part)));
            let better = |a: &&Interval, b: &&Interval| {
                let (a, b) = (rank(a), rank(b));
                a.0.total_cmp(&b.0).then(a.1.y.total_cmp(&b.1.y)).then(b.1.x.total_cmp(&a.1.x))
            };
            return (parts.iter().max_by(better).map(place), vec![]);
        }
        let mut weak = vec![];
        let mut is_covered = false;
        for (kind, areas, used) in others {
            let kind = match kind {
                ZoneKind::Enforced => Kind::Enforced,
                ZoneKind::Blocked => Kind::Blocked,
                _ => Kind::Neutral,
            };
            used.asked = true;
            match outline.overlap(areas) {
                Overlap::None => continue,
                Overlap::Parts(parts) => weak.push((kind, Some(parts))),
                Overlap::Whole => {
                    // An earlier zone that covers everything hides this one.
                    used.blocks_all |= kind == Kind::Blocked && !is_covered;
                    is_covered = true;
                    weak.push((kind, None));
                }
            }
            used.reached = true;
        }
        weak.reverse();
        (None, weak)
    }

    /// Finds the middle of the longest run of enforced candidates, or a corner on it.
    fn mark_center(&mut self, wall: &Wall, middles: &[(DVec2, f64)]) {
        let is_enforced = |i: usize| self.candidates[i].kind == Kind::Enforced;
        let mut longest = 0..0;
        // Runs start after a candidate that is not enforced. If all are, there is no middle.
        for start in (wall.start..wall.end).filter(|&i| is_enforced(i) && !is_enforced(wall.previous(i))) {
            let mut count = 1;
            while is_enforced(wall.start + (start - wall.start + count) % wall.len()) {
                count += 1;
            }
            if count > longest.len() {
                longest = start..start + count;
            }
        }
        if longest.is_empty() {
            return;
        }
        let run = longest.map(|i| wall.start + (i - wall.start) % wall.len());
        let run: Vec<usize> = run.collect();
        let corners: Vec<usize> =
            run.iter().copied().filter(|&i| self.candidates[i].angle.abs() > SHARP).collect();
        let mut center = if corners.is_empty() { run[run.len() / 2] } else { corners[corners.len() / 2] };
        if corners.is_empty() {
            let mut length = f64::NEG_INFINITY;
            for &i in &run {
                let at = self.candidates[i].at.as_dvec2();
                for (_, l) in middles.iter().filter(|m| m.0.distance(at) <= TOLERANCE) {
                    if *l > length {
                        (center, length) = (i, *l);
                    }
                }
            }
        }
        self.candidates[center].is_central = true;
    }
}

/// Decides between candidates.
// Orca: SeamPlacer.cpp::SeamComparator
#[derive(Clone, Copy, Debug)]
pub(super) struct Judge {
    pub mode: SeamPosition,
}

/// `e^(1 / (1 + falloff · x²))`, scaled to be 1 at zero and 0 far away.
fn gauss(x: f32, falloff: f32) -> f32 {
    ((1.0 / (falloff * x * x + 1.0)).exp() - 1.0) / (std::f32::consts::E - 1.0)
}

/// Highest for straight walls. Notches hide a seam better than corners.
// Orca: SeamPlacer.cpp::compute_angle_penalty
pub(super) fn angle_penalty(angle: f32) -> f32 {
    gauss(angle, 3.0) + 1.0 / (2.0 + (-angle).exp())
}

impl Judge {
    fn is_aligned(self) -> bool {
        matches!(self.mode, SeamPosition::Aligned | SeamPosition::AlignedBack)
    }

    fn penalty(self, c: &Candidate) -> f32 {
        let importance = match self.mode {
            SeamPosition::Nearest => ANGLE_IMPORTANCE_NEAREST,
            _ => ANGLE_IMPORTANCE,
        };
        c.overhang + c.visibility + importance * angle_penalty(c.angle)
    }

    /// Whether `a` is the better place. `near` only matters for seams close to the nozzle.
    pub fn is_better(self, a: &Candidate, b: &Candidate, near: Vec2) -> bool {
        if self.is_aligned() && a.is_central != b.is_central {
            return a.is_central;
        }
        if a.kind != b.kind {
            return a.kind > b.kind;
        }
        if a.overhang > 0.0 || b.overhang > 0.0 {
            return a.overhang < b.overhang;
        }
        if (a.depth < HIDDEN) != (b.depth < HIDDEN) {
            return a.depth < HIDDEN;
        }
        if self.mode == SeamPosition::Back && a.at.y != b.at.y {
            return a.at.y > b.at.y;
        }
        let distance = |c: &Candidate| match self.mode {
            SeamPosition::Nearest => 1.0 - gauss(c.at.distance(near), 0.005),
            _ => 0.0,
        };
        // Among corners that only rounding tells apart, take the one at the back right on every layer.
        let score = |c: &Candidate| ((self.penalty(c) + distance(c)) * SCORE_STEPS).round();
        let corner = |c: &Candidate| (c.at.element_sum() * 100.0).round();
        let (first, second) = (score(a), score(b));
        first < second || first == second && corner(a) > corner(b)
    }

    /// Whether `a` can be taken in place of `b`.
    pub fn is_good_enough(self, a: &Candidate, b: &Candidate, width: f32) -> bool {
        if self.is_aligned() && a.is_central != b.is_central {
            return a.is_central;
        }
        if a.kind != b.kind {
            return a.kind > b.kind;
        }
        if a.kind == Kind::Enforced {
            return true;
        }
        if (a.overhang > 0.0 || b.overhang > 0.0) && (a.overhang - b.overhang).abs() > 0.1 * width {
            return a.overhang < b.overhang;
        }
        if (a.depth < HIDDEN) != (b.depth < HIDDEN) {
            return a.depth < HIDDEN;
        }
        match self.mode {
            SeamPosition::Random => true,
            SeamPosition::Back => a.at.y + 5.0 * SCORE_TOLERANCE > b.at.y,
            _ => self.penalty(a) - self.penalty(b) < SCORE_TOLERANCE,
        }
    }

    /// The best candidate of a wall.
    pub fn best(self, layer: &LayerCandidates, wall: usize, near: Vec2) -> usize {
        let wall = &layer.walls[wall];
        let mut best = wall.start;
        for i in wall.start + 1..wall.end {
            if self.is_better(&layer.candidates[i], &layer.candidates[best], near) {
                best = i;
            }
        }
        best
    }
}

/// Picks a place at random, but the same one each time, of those that are allowed and hold. Returns it with the candidate
/// before it.
// Orca: SeamPlacer.cpp::pick_random_seam_point
pub(super) fn random_place(layer: &LayerCandidates, wall: usize, z: f32) -> (usize, Vec2) {
    let judge = Judge { mode: SeamPosition::Random };
    let (wall, all) = (&layer.walls[wall], &layer.candidates);
    let first = all[wall.start].at;
    let seed = first.x * 12.9898 + first.y * 78.233 + z * 133.3333;
    let random = (seed.sin() * 43758.547).abs().fract();

    let mut example = wall.start;
    let mut sides: Vec<(usize, Vec2)> = vec![];
    for i in wall.start..wall.end {
        let is_good = judge.is_good_enough(&all[i], &all[example], wall.width);
        if is_good && !judge.is_good_enough(&all[example], &all[i], wall.width) {
            example = i;
            sides.clear();
        } else if !is_good {
            continue;
        }
        let next = &all[wall.next(i)];
        // Not from paint into what is next to it.
        let leaves = wall.exact_enforced && all[i].kind == Kind::Enforced && next.kind != Kind::Enforced
            || wall.exact_blocked && all[i].kind != Kind::Blocked && next.kind == Kind::Blocked;
        sides.push((i, if leaves { Vec2::ZERO } else { next.at - all[i].at }));
    }
    let mut left = sides.iter().map(|s| s.1.length()).sum::<f32>() * random;
    for (i, side) in &sides {
        let length = side.length();
        if left <= length {
            return (*i, all[*i].at + side.normalize_or_zero() * left);
        }
        left -= length;
    }
    (example, all[example].at)
}
