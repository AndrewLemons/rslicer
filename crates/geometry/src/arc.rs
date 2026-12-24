use std::f64::consts::TAU;

use glam::DVec2;

use crate::{Path, Point, Segment, Vector, mm_to_units_f64};

/// A circular arc, less than a full turn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arc {
    pub center: Point,
    pub start: Point,
    pub end: Point,
    /// Radians from start to end, positive counter-clockwise.
    pub sweep: f64,
}

impl Arc {
    /// The arc from `start` to `end` in the given direction. Equal ends give an empty arc.
    pub fn new(center: Point, start: Point, end: Point, ccw: bool) -> Self {
        let turn = (start - center).angle_to(end - center);
        let sweep = match (ccw, turn < 0.0) {
            (true, true) => turn + TAU,
            (false, false) if turn > 0.0 => turn - TAU,
            _ => turn,
        };
        Self { center, start, end, sweep }
    }

    pub fn radius(&self) -> f64 {
        self.center.distance(self.start)
    }

    pub fn length(&self) -> f64 {
        self.radius() * self.sweep.abs()
    }

    pub fn is_ccw(&self) -> bool {
        self.sweep > 0.0
    }

    pub fn reversed(&self) -> Self {
        Self { start: self.end, end: self.start, sweep: -self.sweep, ..*self }
    }

    /// The point at fraction `t` of the sweep.
    pub fn point_at(&self, t: f64) -> Point {
        let spoke = (self.start - self.center).as_f64();
        Point::from_f64(self.center.as_f64() + DVec2::from_angle(self.sweep * t).rotate(spoke))
    }

    /// Points along the arc, both ends included, straying at most `tolerance` units from it.
    pub fn flattened(&self, tolerance: f64) -> impl Iterator<Item = Point> + '_ {
        let step = 2.0 * (1.0 - (tolerance / self.radius().max(1.0)).clamp(1e-9, 1.0)).acos();
        let parts = (self.sweep.abs() / step).ceil().max(1.0) as u32;
        let inner = (1..parts).map(move |i| self.point_at(f64::from(i) / f64::from(parts)));
        std::iter::once(self.start).chain(inner).chain(std::iter::once(self.end))
    }
}

/// Limits for [`fit_arcs`].
#[derive(Clone, Copy, Debug)]
pub struct ArcFit {
    /// Greatest distance between the path and an arc, in units.
    pub tolerance: f64,
    /// Greatest radius in units. Flatter arcs stay lines.
    pub max_radius: f64,
}

impl ArcFit {
    // Orca: Circle.hpp DEFAULT_SCALED_MAX_RADIUS
    pub fn new(tolerance: f64) -> Self {
        Self { tolerance, max_radius: mm_to_units_f64(2000.0) }
    }
}

/// A run of points `first..=last` of a fitted path. Neighbouring runs share a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FittedRun {
    pub first: usize,
    pub last: usize,
    /// `None` for straight lines through the points.
    pub arc: Option<Arc>,
}

/// Splits a path into arcs and straight runs. Arcs span at least three points and are as long as possible from the front.
// Orca: ArcFitter.cpp::ArcFitter::do_arc_fitting
pub fn fit_arcs(path: &Path, fit: ArcFit) -> Vec<FittedRun> {
    let mut pieces: Vec<FittedRun> = Vec::new();
    let end = path.len().saturating_sub(1);
    let mut first = 0;
    while first < end {
        let mut found = None;
        let mut last = first + 2;
        while last <= end
            && let Some(arc) = fit_arc(&path[first..=last], fit)
        {
            found = Some(FittedRun { first, last, arc: Some(arc) });
            last += 1;
        }
        let piece = found.unwrap_or(FittedRun { first, last: first + 1, arc: None });
        first = piece.last;
        match pieces.last_mut() {
            Some(previous) if previous.arc.is_none() && piece.arc.is_none() => previous.last = piece.last,
            _ => pieces.push(piece),
        }
    }
    pieces
}

/// The arc through both ends that best follows the points, if it is good enough.
fn fit_arc(points: &[Point], fit: ArcFit) -> Option<Arc> {
    /// Twice the area below which three points count as a line, in mm².
    const FLAT_AREA_MM2: f64 = 1e-4;
    /// Relative difference allowed between the lengths of the path and the arc.
    const LENGTH_TOLERANCE: f64 = 0.05;

    let (&start, &end) = (points.first()?, points.last()?);
    let chord = end - start;
    let half = chord.length() / 2.0;
    if half == 0.0 {
        return None;
    }
    // In the frame of the chord the centre is (0, s), and a point (u, v) lies on the circle when u² + v² - half² = 2 v s.
    // Solve that for s over all points by least squares.
    let along = chord.normalized();
    let middle = start.as_f64().midpoint(end.as_f64());
    let (mut numerator, mut denominator, mut highest) = (0.0, 0.0, 0.0f64);
    for p in &points[1..points.len() - 1] {
        let w = p.as_f64() - middle;
        let (u, v) = (w.dot(along), along.perp_dot(w));
        numerator += v * (u * u + v * v - half * half);
        denominator += 2.0 * v * v;
        highest = highest.max(v.abs());
    }
    if highest * 2.0 * half <= FLAT_AREA_MM2 * crate::UNITS_PER_MM * crate::UNITS_PER_MM {
        return None;
    }
    let offset = numerator / denominator;
    let radius = half.hypot(offset);
    if radius > fit.max_radius {
        return None;
    }
    let center = Point::from_f64(middle + along.perp() * offset);

    let strays = |p: Point| (p.distance(center) - radius).abs() > fit.tolerance;
    let (mut sweep, mut length) = (0.0, 0.0);
    for w in points.windows(2) {
        let edge = Segment::new(w[0], w[1]);
        // The middle of an edge is where it leaves the circle farthest.
        if strays(edge.b) || strays(edge.closest_point(center)) {
            return None;
        }
        let turn = Vector::angle_to(edge.a - center, edge.b - center);
        // Every edge has to go round the same way.
        if turn * sweep < 0.0 || turn == 0.0 {
            return None;
        }
        sweep += turn;
        length += edge.length();
    }
    let good = sweep.abs() < TAU && (radius * sweep.abs() - length).abs() <= LENGTH_TOLERANCE * length;
    good.then_some(Arc { center, start, end, sweep })
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, PI};

    use super::*;
    use crate::{Polygon, Polyline};

    #[test]
    fn arc_basics() {
        let (c, r, top) = (Point::new(10, 10), Point::new(1010, 10), Point::new(10, 1010));
        let ccw = Arc::new(c, r, top, true);
        assert!((ccw.sweep - FRAC_PI_2).abs() < 1e-12);
        assert!((Arc::new(c, r, top, false).sweep + 1.5 * PI).abs() < 1e-12);
        assert!((ccw.length() - 500.0 * PI).abs() < 1e-9);
        assert_eq!((ccw.point_at(0.0), ccw.point_at(1.0)), (r, top));
        assert_eq!(ccw.reversed().point_at(0.0), top);
        assert_eq!(ccw.point_at(0.5), Point::new(717, 717));
        let flat: Vec<Point> = ccw.flattened(5.0).collect();
        assert_eq!((flat[0], flat[flat.len() - 1]), (r, top));
        assert!(flat.windows(2).all(|w| Segment::new(w[0], w[1]).closest_point(c).distance(c) > 994.0));
    }

    /// Straight, 3/4 turn clockwise, straight.
    fn hook() -> Polyline {
        let arc = Arc::new(Point::new(0, 1_000_000), Point::ZERO, Point::new(1_000_000, 1_000_000), false);
        let mut p = Polyline::from(vec![Point::new(3_000_000, 0), Point::new(1_500_000, 0)]);
        arc.flattened(100.0).for_each(|q| p.push_distinct(q));
        p.push_distinct(Point::new(1_000_000, -2_000_000));
        p
    }

    #[test]
    fn finds_the_arc_between_lines() {
        let p = hook();
        let pieces = fit_arcs(&p, ArcFit::new(500.0));
        assert_eq!(pieces.len(), 3, "{pieces:?}");
        assert_eq!((pieces[0].first, pieces[0].last, pieces[0].arc), (0, 2, None));
        let arc = pieces[1].arc.unwrap();
        assert!(arc.center.distance(Point::new(0, 1_000_000)) < 500.0);
        assert!((arc.sweep + 1.5 * PI).abs() < 0.01);
        assert_eq!((pieces[1].last, pieces[2].last), (p.len() - 2, p.len() - 1));
    }

    #[test]
    fn lines_and_short_paths_stay_lines() {
        for n in [2, 3, 10] {
            let p: Polyline = (0..n).map(|i| Point::new(i * 100_000, i * 50_000)).collect();
            assert_eq!(
                fit_arcs(&p, ArcFit::new(1000.0)),
                [FittedRun { first: 0, last: n as usize - 1, arc: None }]
            );
        }
        assert!(fit_arcs(Path::new(&[]), ArcFit::new(1000.0)).is_empty());
        assert!(fit_arcs(Path::new(&[Point::ZERO]), ArcFit::new(1000.0)).is_empty());
        let square =
            Polygon::from(crate::Rect::new(Point::ZERO, Point::new(1_000_000, 1_000_000))).open_at(0);
        assert_eq!(fit_arcs(&square, ArcFit::new(1000.0)).len(), 1);
    }

    #[test]
    fn full_circles_become_less_than_full_arcs() {
        let circle = Polygon::circle(1_000_000.0, 50.0).open_at(0);
        let pieces = fit_arcs(&circle, ArcFit::new(500.0));
        assert_eq!(pieces.last().unwrap().last, circle.len() - 1);
        assert!(pieces[0].arc.unwrap().sweep > 1.8 * PI);
        assert!(pieces.len() <= 2);
    }
}
