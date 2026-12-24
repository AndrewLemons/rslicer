//! Lays the outline of a face out flat, in the parameters of its surface.
//!
//! Surfaces that close on themselves are cut open: both sides of a cut use the same points, so that nothing shows of it in
//! the mesh. Where all of a row is a single point, as at the poles of a sphere, the outline goes along that row.

use rslicer_geometry::glam::{DVec2, DVec3};

use crate::brep::Loop;
use crate::budget::Budget;
use crate::divide::Quality;
use crate::error::StepError;
use crate::surface::Surface;

/// A point of an outline.
#[derive(Clone, Copy, Debug)]
pub struct Corner {
    pub uv: DVec2,
    pub point: u32,
    /// The edge that goes on from here, or [`CUT`].
    pub edge: u32,
}

/// Instead of an edge, for sides that are not on one.
pub const CUT: u32 = u32::MAX;
/// Numbers of points that the face itself adds start here.
pub const OWN: u32 = 1 << 31;

/// Why a face has no triangles yet.
#[derive(Debug)]
pub enum Trouble {
    /// These edges have to be divided more finely.
    Edges(Vec<u32>),
    Fail(&'static str),
    /// Nothing more can be read.
    Stop(StepError),
}

pub struct Layout {
    /// What is inside of an odd number of rings belongs to the face.
    pub rings: Vec<Vec<Corner>>,
    /// Points that no edge has.
    pub own: Vec<DVec3>,
}

/// An edge as the numbers of its points, from end to end.
pub struct Edges<'a> {
    pub chains: &'a [Vec<u32>],
    pub points: &'a [DVec3],
}

/// An outline before it is cut open.
struct Track {
    corners: Vec<Corner>,
    /// How often it goes around the surface, along `u` and `v`.
    turns: [i32; 2],
    /// Whether an edge is on both sides of a cut.
    has_seam: bool,
}

pub fn lay_out(
    surface: &Surface,
    loops: &[Loop],
    edges: &Edges,
    quality: Quality,
    budget: &Budget,
) -> Result<Layout, Trouble> {
    let mut work = Work { surface, edges, quality, budget, own: Vec::new() };
    let mut tracks = Vec::new();
    for around in loops {
        if let Loop::Edges(around) = around {
            let mut track = work.track(around, true)?;
            if track.as_ref().is_some_and(|track| track.turns[0].abs() == 2) {
                // It goes the wrong way around, so that the turn at a pole does not end the one along an edge.
                track = work.track(around, false)?;
            }
            tracks.extend(track);
        }
    }
    // All of its edges are only points. Then there is nothing to it, unless it is a sphere with a point on it.
    let has_edges = loops.iter().any(|around| matches!(around, Loop::Edges(_)));
    if tracks.is_empty() && has_edges && surface.poles.len() < 2 {
        return Ok(Layout { rings: Vec::new(), own: Vec::new() });
    }
    let rings = work.arrange(tracks)?;
    Ok(Layout { rings, own: work.own })
}

struct Work<'a> {
    surface: &'a Surface,
    edges: &'a Edges<'a>,
    quality: Quality,
    budget: &'a Budget,
    own: Vec<DVec3>,
}

/// Pieces that the row of a pole or a cut across a whole surface is divided into.
const ROW: usize = 24;

impl Work<'_> {
    /// Edges have the face on their left, unless told otherwise.
    fn track(&self, around: &[(u32, bool)], on_left: bool) -> Result<Option<Track>, Trouble> {
        let surface = self.surface;
        let mut points: Vec<(u32, u32)> = Vec::new();
        for (edge, forward) in around {
            let chain = &self.edges.chains[*edge as usize];
            let mut push = |point: &u32| {
                if points.last().is_none_or(|(last, _)| last != point) {
                    points.push((*point, *edge));
                } else if let Some(last) = points.last_mut() {
                    last.1 = *edge;
                }
            };
            let inner = chain.len().saturating_sub(1);
            if *forward {
                chain[..inner].iter().for_each(&mut push)
            } else {
                chain[1..].iter().rev().for_each(&mut push)
            }
        }
        self.budget.work(points.len() * self.surface.shape.cost()).map_err(Trouble::Stop)?;
        while points.len() > 1 && points[0].0 == points[points.len() - 1].0 {
            points.pop();
        }
        if points.len() < 2 {
            return Ok(None);
        }

        let tips: Vec<DVec3> = surface.poles.iter().map(|v| surface.eval(0.0, *v).0).collect();
        let place = |point: u32| self.edges.points[point as usize];
        // Several poles can be at the same place, where a closed curve turns around an axis that it touches.
        let tip_at = |p: DVec3, v: f64| {
            let there = (0..tips.len()).filter(|i| (tips[*i] - p).length() < 2e-5);
            there.min_by(|a, b| (surface.poles[*a] - v).abs().total_cmp(&(surface.poles[*b] - v).abs()))
        };
        // Begin somewhere that is not a pole.
        let Some(first) = points.iter().position(|(point, _)| tip_at(place(*point), 0.0).is_none()) else {
            return Ok(None);
        };
        points.rotate_left(first);

        let size =
            points.iter().map(|(point, _)| (place(*point) - place(points[0].0)).length()).fold(0.0, f64::max);
        let farthest = 0.05 + 0.02 * size;
        let mut corners: Vec<Corner> = Vec::with_capacity(points.len() + 4);
        let mut turns = [0; 2];
        // The pole that the outline is at, with the edge that led there.
        let mut at_tip: Option<(usize, u32, u32)> = None;
        for i in 0..=points.len() {
            let (point, edge) = points[i % points.len()];
            let p = place(point);
            let last = corners.last().copied();
            if let Some(tip) = tip_at(p, last.map_or(0.0, |last| last.uv.y)) {
                let came = at_tip.map_or(points[i - 1].1, |(_, came, _)| came);
                at_tip = Some((tip, came, point));
                continue;
            }
            let mut uv = if i == points.len() {
                corners[0].uv
            } else {
                surface
                    .uv(p, last.map(|c| c.uv))
                    .ok_or(Trouble::Fail("a point has no place on the surface"))?
            };
            if i < points.len() && (surface.eval(uv.x, uv.y).0 - p).length() > farthest {
                return Err(Trouble::Fail("its edges are not on its surface"));
            }
            if let Some(last) = last {
                if let Some((tip, came, tip_point)) = at_tip.take() {
                    let left_by = points[i - 1].1;
                    let pole = surface.poles[tip];
                    let crosses = (last.uv.y < pole) != (uv.y < pole);
                    if let Some(period) = surface.periods[0].filter(|_| crosses) {
                        // Straight on to the other side.
                        uv.x += period * ((last.uv.x - uv.x) / period).round();
                    } else if let Some(period) = surface.periods[0] {
                        // The face is on the left. At the upper end that means to go back, at the lower end to go on.
                        let upper = (last.uv.y < pole) == on_left;
                        let turn = if upper { last.uv.x - uv.x } else { uv.x - last.uv.x };
                        let mut turn = turn - period * (turn / period).floor();
                        // Up and down along the same line is either all around or nothing.
                        if turn < 1e-6 * period || turn > (1.0 - 1e-6) * period {
                            turn = if came == left_by { period } else { 0.0 };
                        }
                        uv.x = if upper { last.uv.x - turn } else { last.uv.x + turn };
                    }
                    let steps = surface.periods[0].map_or(4.0, |p| ROW as f64 * (uv.x - last.uv.x).abs() / p);
                    let steps = steps.ceil().max(1.0) as usize;
                    for k in 0..=steps {
                        let u = last.uv.x + (uv.x - last.uv.x) * k as f64 / steps as f64;
                        let edge = if k == steps { left_by } else { CUT };
                        corners.push(Corner { uv: DVec2::new(u, pole), point: tip_point, edge });
                    }
                } else {
                    for axis in 0..2 {
                        if let Some(period) = surface.periods[axis] {
                            uv[axis] += period * ((last.uv[axis] - uv[axis]) / period).round();
                            if (uv[axis] - last.uv[axis]).abs() > 0.4 * period {
                                return Err(Trouble::Edges(vec![last.edge]));
                            }
                        }
                    }
                }
            }
            if i < points.len() {
                corners.push(Corner { uv, point, edge });
            } else {
                for axis in 0..2 {
                    if let Some(period) = surface.periods[axis] {
                        turns[axis] = ((uv[axis] - corners[0].uv[axis]) / period).round() as i32;
                    }
                }
            }
        }
        let mut seen: Vec<u32> = around.iter().map(|(edge, _)| *edge).collect();
        seen.sort_unstable();
        let has_seam = seen.windows(2).any(|pair| pair[0] == pair[1]);
        Ok(Some(Track { corners, turns, has_seam }))
    }

    fn arrange(&mut self, tracks: Vec<Track>) -> Result<Vec<Vec<Corner>>, Trouble> {
        let (periods, poles) = (self.surface.periods, &self.surface.poles);
        let (mut open, mut closed): (Vec<Track>, Vec<Track>) =
            tracks.into_iter().partition(|track| track.turns != [0, 0]);
        if periods == [None, None] {
            return if closed.is_empty() {
                self.whole()
            } else {
                Ok(closed.into_iter().map(|t| t.corners).collect())
            };
        }
        if open.is_empty() {
            let total: f64 = closed.iter().map(|track| area(&track.corners)).sum();
            let has_no_end = periods[0].is_some() && (poles.len() >= 2 || periods[1].is_some());
            let has_seam = closed.iter().any(|track| track.has_seam);
            if closed.is_empty() || total < 0.0 && has_no_end && !has_seam {
                return self.all_but(closed);
            }
            // The largest is on the outside, and the others have to be moved to where they are in it.
            let outer = (0..closed.len())
                .max_by(|a, b| area(&closed[*a].corners).abs().total_cmp(&area(&closed[*b].corners).abs()));
            let outer = closed.swap_remove(outer.unwrap_or(0)).corners;
            let mut rings = vec![outer];
            self.put_inside(&mut rings, closed)?;
            return Ok(rings);
        }

        let along = usize::from(open.iter().all(|track| track.turns[0] == 0));
        if open.iter().any(|track| track.turns[1 - along] != 0 || track.turns[along].abs() != 1) {
            return Err(Trouble::Fail("its outline goes around the surface in more than one direction"));
        }
        let height = |track: &Track| height(track, along);
        if let [track] = &open[..] {
            // A cap, which ends at a pole.
            let mean = height(track);
            if along == 1 {
                return Err(Trouble::Fail("its outline goes around the surface only once"));
            }
            let above = poles.iter().copied().filter(|v| *v > mean).reduce(f64::min);
            let below = poles.iter().copied().filter(|v| *v < mean).reduce(f64::max);
            // To the left, or to the only side that ends.
            let pole = if track.turns[0] > 0 { above.or(below) } else { below.or(above) };
            let pole = pole.ok_or(Trouble::Fail("its outline goes around the surface only once"))?;
            let row = self.row(pole);
            let turns = [if pole > mean { -1 } else { 1 }, 0];
            let track = &mut open[0];
            if turns[0] == track.turns[0] {
                reverse(track);
            }
            let row =
                Track { corners: if turns[0] > 0 { row } else { reversed(row) }, turns, has_seam: false };
            open.push(row);
        }
        if !open.len().is_multiple_of(2) {
            return Err(Trouble::Fail("its outline goes around the surface an odd number of times"));
        }
        open.sort_by(|a, b| height(a).total_cmp(&height(b)));
        // A face can cross where the other direction starts again. Then the lowest outline is the upper end of it.
        let rises = |track: &Track| (track.turns[along] > 0) == (along == 0);
        if let Some(period) = periods[1 - along]
            && !rises(&open[0])
            && rises(&open[open.len() - 1])
        {
            let mut first = open.remove(0);
            first.corners.iter_mut().for_each(|c| c.uv[1 - along] += period);
            open.push(first);
        }
        let mut rings = Vec::new();
        let mut open = open.into_iter();
        while let (Some(mut low), Some(mut high)) = (open.next(), open.next()) {
            if !rises(&low) {
                reverse(&mut low);
            }
            if rises(&high) {
                reverse(&mut high);
            }
            rings.push(self.band(low, high, along, &mut closed)?);
        }
        self.put_inside(&mut rings, closed)?;
        Ok(rings)
    }

    /// Corners all along `u` at a height that is a single point.
    fn row(&mut self, pole: f64) -> Vec<Corner> {
        let point = self.add(self.surface.eval(0.0, pole).0);
        let period = self.surface.periods[0].unwrap_or(1.0);
        let at = |i: usize| DVec2::new(period * i as f64 / ROW as f64, pole);
        (0..ROW).map(|i| Corner { uv: at(i), point, edge: CUT }).collect()
    }

    fn add(&mut self, p: DVec3) -> u32 {
        self.own.push(p);
        OWN + (self.own.len() - 1) as u32
    }

    /// The surface as far as it goes.
    fn whole(&mut self) -> Result<Vec<Vec<Corner>>, Trouble> {
        let [Some([u0, u1]), Some([v0, v1])] = self.surface.domain() else {
            return Err(Trouble::Fail("it has no outline"));
        };
        let places = [DVec2::new(u0, v0), DVec2::new(u1, v0), DVec2::new(u1, v1), DVec2::new(u0, v1)];
        let mut ring: Vec<Corner> = Vec::new();
        for i in 0..4 {
            let point = self.add(self.surface.eval(places[i].x, places[i].y).0);
            ring.push(Corner { uv: places[i], point, edge: CUT });
            for uv in self.cut(places[i], places[(i + 1) % 4])? {
                let point = self.add(self.surface.eval(uv.x, uv.y).0);
                ring.push(Corner { uv, point, edge: CUT });
            }
        }
        Ok(vec![ring])
    }

    /// All of a surface without ends but for some holes.
    fn all_but(&mut self, mut holes: Vec<Track>) -> Result<Vec<Vec<Corner>>, Trouble> {
        let poles = self.surface.poles.clone();
        let [Some(period), other] = self.surface.periods else { return self.whole() };
        let (low, high) = if let [first, .., last] = poles[..] {
            (self.row(first), self.row(last))
        } else if let Some(other) = other {
            // A cut all along `u` where no hole is in the way.
            let start = self.surface.domain()[1].map_or(0.0, |d| d[0]);
            let is_free = |v: f64| {
                holes.iter().all(|hole| {
                    let (min, max) = range(hole.corners.iter().map(|c| c.uv.y));
                    let below = v - other * ((v - min) / other).floor();
                    below > max
                })
            };
            let v = (0..64).map(|i| start + other * f64::from(i) / 64.0).find(|v| is_free(*v));
            let v = v.ok_or(Trouble::Fail("its holes are all around the surface"))?;
            self.ring_at(v, period, other)?
        } else if let Some([v0, v1]) = self.surface.domain()[1] {
            // A tube with open ends.
            let low = match poles[..] {
                [pole] if pole == v0 => self.row(v0),
                _ => self.ring_at(v0, period, 0.0)?.0,
            };
            let high = match poles[..] {
                [pole] if pole == v1 => self.row(v1),
                _ => self.ring_at(v1, period, 0.0)?.0,
            };
            (low, high)
        } else {
            return Err(Trouble::Fail("it has no outline"));
        };
        let low = Track { corners: low, turns: [1, 0], has_seam: false };
        let high = Track { corners: reversed(high), turns: [-1, 0], has_seam: false };
        let mut rings = vec![self.band(low, high, 0, &mut holes)?];
        self.put_inside(&mut rings, holes)?;
        Ok(rings)
    }

    /// A line all along `u`, and the same points again further up.
    fn ring_at(&mut self, v: f64, period: f64, up: f64) -> Result<(Vec<Corner>, Vec<Corner>), Trouble> {
        let mut places = vec![DVec2::new(0.0, v)];
        for i in 0..4 {
            let at = |i: usize| DVec2::new(period * i as f64 / 4.0, v);
            if i > 0 {
                places.push(at(i));
            }
            places.extend(self.cut(at(i), at(i + 1))?);
        }
        let ring: Vec<Corner> = places
            .into_iter()
            .map(|uv| Corner { uv, point: self.add(self.surface.eval(uv.x, uv.y).0), edge: CUT })
            .collect();
        let again = ring.iter().map(|c| Corner { uv: c.uv + DVec2::Y * up, ..*c }).collect();
        Ok((ring, again))
    }

    /// Divides a line across the surface as finely as an edge. Without the ends.
    fn cut(&self, a: DVec2, b: DVec2) -> Result<Vec<DVec2>, Trouble> {
        let at = |uv: DVec2| self.surface.eval(uv.x, uv.y).0;
        let mut out = Vec::new();
        let mut parts = vec![(a, b, 0)];
        while let Some((a, b, depth)) = parts.pop() {
            let (p, q) = (at(a), at(b));
            let is_bad = |t: f64| (at(a.lerp(b, t)) - p.lerp(q, t)).length() > self.quality.deflection;
            let bends = || {
                let (from, to) = (self.surface.normal(a.x, a.y), self.surface.normal(b.x, b.y));
                (p - q).length() > self.quality.deflection && from.angle_between(to) > self.quality.angle
            };
            if depth < 16 && (is_bad(0.5) || is_bad(0.3) || is_bad(0.85) || bends()) {
                let middle = a.lerp(b, 0.5);
                parts.push((middle, b, depth + 1));
                parts.push((a, middle, depth + 1));
            } else if !parts.is_empty() {
                out.push(b);
            }
            if out.len() > crate::limits::CURVE_POINTS {
                return Err(Trouble::Fail("it needs too many points at this deflection"));
            }
        }
        self.budget.work(16 * out.len() * self.surface.shape.cost()).map_err(Trouble::Stop)?;
        Ok(out)
    }

    /// Joins two outlines that go around the surface with a cut between them.
    fn band(
        &mut self,
        mut low: Track,
        high: Track,
        along: usize,
        holes: &mut Vec<Track>,
    ) -> Result<Vec<Corner>, Trouble> {
        if let Some(period) = self.surface.periods[1 - along] {
            // Holes have to be in the way where the band is, and not a turn away.
            let start = height(&low, along);
            for hole in holes.iter_mut() {
                let turns = ((height(hole, along) - start) / period).floor();
                hole.corners.iter_mut().for_each(|c| c.uv[1 - along] -= turns * period);
            }
        }
        let period = self.surface.periods[along].unwrap_or(1.0);
        let turn = |k: i32| {
            let mut shift = DVec2::ZERO;
            shift[along] = period * f64::from(k);
            shift
        };
        loop {
            let mut walls = Vec::new();
            for track in holes.iter().chain([&low, &high]) {
                let next = turn(track.turns[along]);
                for k in -2..=2 {
                    walls.extend(sides(&track.corners, next).map(|(a, b)| [a + turn(k), b + turn(k)]));
                }
            }
            self.budget.work(4 * walls.len()).map_err(Trouble::Stop)?;
            if let Some((i, j, k)) = self.bridge(&low.corners, &high.corners, &walls, &turn) {
                let (a, b) = (low.corners[i], high.corners[j]);
                let up = self.crossing(a, Corner { uv: b.uv + turn(k), ..b })?;
                // One turn on the low side, up, one turn back on the high side, and down again at the start.
                let sign = turn(low.turns[along]);
                let mut ring = Vec::with_capacity(low.corners.len() + high.corners.len() + 2 * up.len() + 2);
                let go_on =
                    |ring: &mut Vec<Corner>, corners: &[Corner], start: usize, shift: DVec2, step: DVec2| {
                        for n in 0..=corners.len() {
                            let at = start + n;
                            let lap = if at >= corners.len() { step } else { DVec2::ZERO };
                            let corner = corners[at % corners.len()];
                            let edge = if n == corners.len() { CUT } else { corner.edge };
                            ring.push(Corner { uv: corner.uv + shift + lap, edge, ..corner });
                        }
                    };
                go_on(&mut ring, &low.corners, i, DVec2::ZERO, sign);
                ring.extend(up.iter().map(|c| Corner { uv: c.uv + sign, ..*c }));
                go_on(&mut ring, &high.corners, j, turn(k) + sign, -sign);
                ring.extend(up.iter().rev());
                return Ok(ring);
            }
            // Something is in the way everywhere. Go there first.
            let found = (0..holes.len().min(16)).find_map(|h| {
                self.bridge(&low.corners, &holes[h].corners, &walls, &turn).map(|(i, j, k)| (h, i, j, k))
            });
            let (h, i, j, k) = found.ok_or(Trouble::Fail("its surface could not be cut open"))?;
            let hole = holes.swap_remove(h);
            let moved: Vec<Corner> =
                hole.corners.iter().map(|c| Corner { uv: c.uv + turn(k), ..*c }).collect();
            let there = self.crossing(low.corners[i], moved[j])?;
            let mut joined = low.corners[..i].to_vec();
            joined.push(Corner { edge: CUT, ..low.corners[i] });
            joined.extend(&there);
            joined.extend(moved[j..].iter().chain(&moved[..j]));
            joined.push(Corner { edge: CUT, ..moved[j] });
            joined.extend(there.iter().rev());
            joined.extend(&low.corners[i..]);
            low.corners = joined;
        }
    }

    /// The points of a cut from one corner to another, without these.
    fn crossing(&mut self, a: Corner, b: Corner) -> Result<Vec<Corner>, Trouble> {
        let cut = self.cut(a.uv, b.uv)?;
        Ok(cut
            .into_iter()
            .map(|uv| Corner { uv, point: self.add(self.surface.eval(uv.x, uv.y).0), edge: CUT })
            .collect())
    }

    /// Looks for a short line from one outline to another that no wall is in the way of.
    fn bridge(
        &self,
        from: &[Corner],
        to: &[Corner],
        walls: &[[DVec2; 2]],
        turn: &impl Fn(i32) -> DVec2,
    ) -> Option<(usize, usize, i32)> {
        let middle = from[0].uv;
        let (_, du, dv) = self.surface.eval(middle.x, middle.y);
        let scale = DVec2::new(du.length().max(1e-9), dv.length().max(1e-9));
        let mut lines = Vec::new();
        for i in (0..from.len()).step_by(from.len().div_ceil(48)) {
            let nearest = (0..to.len()).flat_map(|j| (-2..=2).map(move |k| (j, k)));
            let length =
                |(j, k): &(usize, i32)| ((to[*j].uv + turn(*k) - from[i].uv) * scale).length_squared();
            let best = nearest.map(|jk| (length(&jk), jk)).min_by(|a, b| a.0.total_cmp(&b.0));
            lines.extend(best.map(|(length, (j, k))| (length, i, j, k)));
        }
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        let line = lines.into_iter().find(|(_, i, j, k)| {
            let (a, b) = (from[*i].uv, to[*j].uv + turn(*k));
            !walls.iter().any(|[c, d]| is_crossed(a, b, *c, *d))
        });
        line.map(|(_, i, j, k)| (i, j, k))
    }

    /// Moves holes by whole turns to the ring that they belong to.
    fn put_inside(&self, rings: &mut Vec<Vec<Corner>>, holes: Vec<Track>) -> Result<(), Trouble> {
        let [pu, pv] = self.surface.periods.map(|p| p.unwrap_or(0.0));
        let count = |p: f64| if p > 0.0 { -2..=2 } else { 0..=0 };
        let outer = rings.len();
        for hole in holes {
            let shifts = count(pu)
                .flat_map(|i| count(pv).map(move |j| DVec2::new(pu * f64::from(i), pv * f64::from(j))));
            // A corner can be on the outline itself, so ask a few of them.
            let step = hole.corners.len().div_ceil(7);
            let sides: usize = rings[..outer].iter().map(Vec::len).sum();
            self.budget.work(sides).map_err(Trouble::Stop)?;
            let votes = |shift: DVec2| {
                let corners = hole.corners.iter().step_by(step);
                corners.filter(|c| rings[..outer].iter().any(|ring| contains(ring, c.uv + shift))).count()
            };
            let best = shifts
                .map(|shift| (votes(shift), shift))
                .max_by(|a, b| a.0.cmp(&b.0).then(b.1.length_squared().total_cmp(&a.1.length_squared())));
            let shift = best.map_or(DVec2::ZERO, |(_, shift)| shift);
            rings.push(hole.corners.into_iter().map(|c| Corner { uv: c.uv + shift, ..c }).collect());
        }
        Ok(())
    }
}

/// Where an outline is on the average, across the direction that it goes around in.
fn height(track: &Track, along: usize) -> f64 {
    track.corners.iter().map(|c| c.uv[1 - along]).sum::<f64>() / track.corners.len() as f64
}

fn sides(corners: &[Corner], turn: DVec2) -> impl Iterator<Item = (DVec2, DVec2)> + '_ {
    (0..corners.len()).map(move |i| {
        let next = if i + 1 < corners.len() { corners[i + 1].uv } else { corners[0].uv + turn };
        (corners[i].uv, next)
    })
}

/// Twice the area, above zero if the inside is on the left.
fn area(corners: &[Corner]) -> f64 {
    sides(corners, DVec2::ZERO).map(|(a, b)| (a - corners[0].uv).perp_dot(b - corners[0].uv)).sum()
}

fn reversed(mut corners: Vec<Corner>) -> Vec<Corner> {
    let edges: Vec<u32> = corners.iter().map(|c| c.edge).collect();
    corners.reverse();
    let count = corners.len();
    for (i, corner) in corners.iter_mut().enumerate() {
        corner.edge = edges[(2 * count - 2 - i) % count];
    }
    corners
}

fn reverse(track: &mut Track) {
    track.corners = reversed(std::mem::take(&mut track.corners));
    track.turns = track.turns.map(|t| -t);
}

fn range(values: impl Iterator<Item = f64>) -> (f64, f64) {
    values.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| (low.min(v), high.max(v)))
}

/// Whether two lines meet anywhere but at an end that they share.
fn is_crossed(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> bool {
    let side = |p: DVec2, q: DVec2, r: DVec2| (q - p).perp_dot(r - p);
    let same = |p: DVec2, q: DVec2| (p - q).length_squared() < 1e-20 * (1.0 + p.length_squared());
    if same(a, c) || same(a, d) || same(b, c) || same(b, d) {
        return false;
    }
    let (s1, s2, s3, s4) = (side(a, b, c), side(a, b, d), side(c, d, a), side(c, d, b));
    s1 * s2 <= 0.0 && s3 * s4 <= 0.0 && !(s1 == 0.0 && s2 == 0.0)
}

fn contains(ring: &[Corner], p: DVec2) -> bool {
    let crossings = sides(ring, DVec2::ZERO)
        .filter(|(a, b)| (a.y > p.y) != (b.y > p.y) && p.x < a.x + (b.x - a.x) * (p.y - a.y) / (b.y - a.y));
    crossings.count() % 2 == 1
}
