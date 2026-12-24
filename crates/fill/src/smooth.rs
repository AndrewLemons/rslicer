//! Rounds the corners of infill lines, so that the nozzle can keep its speed.

use rslicer_geometry::{Point, Polygon, Ring, glam::DVec2};

use crate::lines::Lines;

/// How to round corners.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Smoothing {
    /// From 0, sharp corners, to 1, where curves take up all of a line.
    pub factor: f64,
    /// Units that the result may be off the curve.
    pub tolerance: f64,
    /// Units before a corner where the curve may start.
    pub max_reach: f64,
}

impl Smoothing {
    pub const NONE: Self = Self { factor: 0.0, tolerance: 0.0, max_reach: f64::INFINITY };

    // Orca: FillCornerSmoothing.cpp::corner_smoothing_tolerance
    pub fn new(factor: f64, resolution: f64) -> Self {
        let factor = if factor.is_finite() { factor.clamp(0.0, 1.0) } else { 0.0 };
        Self { factor, tolerance: resolution.max(500.0), max_reach: f64::INFINITY }
    }

    pub fn is_on(&self) -> bool {
        self.factor > 0.0
    }

    /// Rounds the corners of all lines.
    // Orca: FillCornerSmoothing.cpp::smooth_polylines_corners
    pub fn apply(&self, lines: &mut Lines) {
        if !self.is_on() {
            return;
        }
        let mut out = Lines::default();
        for line in lines.iter() {
            self.round(line, |_, _| true, &mut |p| out.push_point(p));
            out.end_line();
        }
        *lines = out;
    }

    /// Rounds the corners of one line. `allow` is asked about each curve, given its two ends.
    pub fn round(&self, line: &[Point], allow: impl Fn(DVec2, DVec2) -> bool, out: &mut impl FnMut(Point)) {
        let mut window = [DVec2::ZERO; 2];
        let mut held = 0;
        for p in line.iter().map(|p| p.as_f64()) {
            match held {
                0 => out(Point::from_f64(p)),
                1 => {}
                // Points along a straight run would limit the curves.
                _ if is_straight(window[0], window[1], p) => {
                    window[1] = p;
                    continue;
                }
                _ => self.corner(window[0], window[1], p, &allow, out),
            }
            window = [window[1], p];
            held += 1;
        }
        if held > 1 {
            out(Point::from_f64(window[1]));
        }
    }

    /// Rounds the corners of a closed line.
    pub fn round_ring(&self, ring: &Ring, allow: impl Fn(DVec2, DVec2) -> bool) -> Polygon {
        // Start in the middle of the longest edge, where there is nothing to round.
        let edge = |i: usize| ring.segment(i);
        let Some(longest) = (0..ring.len()).max_by(|&a, &b| edge(a).length().total_cmp(&edge(b).length()))
        else {
            return ring.to_polygon();
        };
        let start = edge(longest).midpoint();
        let mut line = vec![start];
        line.extend((1..=ring.len()).map(|i| ring[(longest + i) % ring.len()]));
        line.push(start);
        let mut out = Vec::with_capacity(line.len());
        self.round(&line, allow, &mut |p| out.push(p));
        out.pop();
        Polygon::new(out)
    }

    /// A Bézier curve of the fifth degree, which starts and ends without curvature.
    fn corner(
        &self,
        from: DVec2,
        corner: DVec2,
        to: DVec2,
        allow: &impl Fn(DVec2, DVec2) -> bool,
        out: &mut impl FnMut(Point),
    ) {
        let (incoming, outgoing) = (corner - from, to - corner);
        let (u, v) = (incoming.normalize_or_zero(), outgoing.normalize_or_zero());
        let reach = (0.5 * self.factor * incoming.length().min(outgoing.length())).min(self.max_reach);
        let cosine = u.dot(v);
        // Lines that turn back sharply would end up far from where they should be.
        if reach <= 0.0
            || cosine < -0.9
            || u.perp_dot(v).abs() < 1e-4
            || !allow(corner - reach * u, corner + reach * v)
        {
            return out(Point::from_f64(corner));
        }
        // The deviation of n chords is about that of a circle with the radius of the tightest part.
        let turn = cosine.clamp(-1.0, 1.0).acos();
        let radius = 0.6 * reach / (0.5 * turn).tan();
        let count = (turn / (8.0 * self.tolerance / radius).sqrt().min(1.0)).ceil().clamp(1.0, 256.0) as u32;
        if count < 2 {
            return out(Point::from_f64(corner));
        }
        let inner = reach * (1.0 - 2.0 * 0.3);
        let middle = reach * (1.0 - 0.3);
        let control = [-reach * u, -middle * u, -inner * u, inner * v, middle * v, reach * v];
        for i in 0..=count {
            let t = f64::from(i) / f64::from(count);
            let mut p = control;
            for n in (1..p.len()).rev() {
                for k in 0..n {
                    p[k] = p[k].lerp(p[k + 1], t);
                }
            }
            out(Point::from_f64(corner + p[0]));
        }
    }
}

fn is_straight(a: DVec2, b: DVec2, c: DVec2) -> bool {
    let (u, v) = ((b - a).normalize_or_zero(), (c - b).normalize_or_zero());
    (u == DVec2::ZERO || v == DVec2::ZERO) || (u.dot(v) > 0.0 && u.perp_dot(v).abs() < 1e-4)
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Path, UNITS_PER_MM};

    use super::*;

    fn rounded(factor: f64, line: &[(f64, f64)]) -> Vec<Point> {
        let line: Vec<Point> = line.iter().map(|&(x, y)| Point::from_mm(DVec2::new(x, y))).collect();
        let mut out = Vec::new();
        Smoothing::new(factor, 0.01 * UNITS_PER_MM).round(&line, |_, _| true, &mut |p| out.push(p));
        out
    }

    #[test]
    fn corners_become_curves() {
        let line = [(0.0, 0.0), (5.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
        let sharp = rounded(0.0, &line);
        assert_eq!(sharp.len(), 3, "{sharp:?}");
        let round = rounded(1.0, &line);
        assert!(round.len() > 6);
        assert_eq!((round[0], round[round.len() - 1]), (sharp[0], sharp[2]));
        assert!(Path::new(&round).length() < Path::new(&sharp).length() - UNITS_PER_MM);
        let turn = |w: &[Point]| (w[1] - w[0]).as_f64().angle_to((w[2] - w[1]).as_f64()).abs();
        assert!(round.windows(3).map(turn).fold(0.0, f64::max) < 0.5);
    }

    #[test]
    fn hairpins_stay_sharp() {
        assert_eq!(rounded(1.0, &[(0.0, 0.0), (10.0, 0.0), (0.0, 0.5)]).len(), 3);
    }
}
