//! Curves to polygons.

use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{FillRule, MultiPolygon, Point, Polygon, Workspace};
use skrifa::PathSink;

/// Collects closed contours and flattens their curves on the way.
pub(crate) struct Outline {
    /// How far a chord may be from its curve, in the units of the input.
    tolerance: f64,
    origin: DVec2,
    contour: Vec<DVec2>,
    contours: Vec<Vec<DVec2>>,
    /// Points in `contours`.
    count: usize,
}

/// More steps than any curve on a print bed needs, so that damaged input cannot exhaust the memory.
const MAX_STEPS: f64 = 1000.0;

impl Outline {
    pub fn new(tolerance: f64) -> Self {
        Self { tolerance, origin: DVec2::ZERO, contour: Vec::new(), contours: Vec::new(), count: 0 }
    }

    pub fn move_origin(&mut self, to: DVec2) {
        self.finish_contour();
        self.origin = to;
    }

    pub fn finish_contour(&mut self) {
        let contour = std::mem::take(&mut self.contour);
        if contour.len() >= 3 && contour.iter().all(|p| p.is_finite()) {
            self.count += contour.len();
            self.contours.push(contour);
        }
    }

    pub fn move_to_point(&mut self, p: DVec2) {
        self.finish_contour();
        self.contour.push(self.origin + p);
    }

    pub fn line_to_point(&mut self, p: DVec2) {
        self.contour.push(self.origin + p);
    }

    pub fn quad(&mut self, control: DVec2, end: DVec2) {
        let (Some(&a), b, c) = (self.contour.last(), self.origin + control, self.origin + end) else {
            return;
        };
        // The error of n equal steps is |a - 2b + c| / 4n².
        let n = self.steps((a - 2.0 * b + c).length() / 4.0);
        for i in 1..n {
            let t = f64::from(i) / f64::from(n);
            self.contour.push(a.lerp(b, t).lerp(b.lerp(c, t), t));
        }
        self.contour.push(c);
    }

    pub fn cubic(&mut self, first: DVec2, second: DVec2, end: DVec2) {
        let Some(&a) = self.contour.last() else { return };
        let (b, c, d) = (self.origin + first, self.origin + second, self.origin + end);
        let bend = (a - 2.0 * b + c).length().max((b - 2.0 * c + d).length());
        let n = self.steps(bend * 0.75);
        for i in 1..n {
            let t = f64::from(i) / f64::from(n);
            let (ab, bc, cd) = (a.lerp(b, t), b.lerp(c, t), c.lerp(d, t));
            self.contour.push(ab.lerp(bc, t).lerp(bc.lerp(cd, t), t));
        }
        self.contour.push(d);
    }

    fn steps(&self, error_of_one: f64) -> u32 {
        (error_of_one / self.tolerance).sqrt().ceil().clamp(1.0, MAX_STEPS) as u32
    }

    /// Points collected so far.
    pub fn len(&self) -> usize {
        self.count + self.contour.len()
    }

    /// The contours collected so far, which are then forgotten. `place` maps to mm.
    pub fn take_rings(&mut self, place: impl Fn(DVec2) -> DVec2) -> Vec<Polygon> {
        self.finish_contour();
        self.count = 0;
        let to_ring = |c: Vec<DVec2>| Polygon::new(c.into_iter().map(|p| Point::from_mm(place(p))).collect());
        self.contours.drain(..).map(to_ring).collect()
    }

    /// The area inside the contours collected so far, which are then forgotten. `place` maps to mm.
    pub fn take_area(
        &mut self,
        fill: FillRule,
        workspace: &mut Workspace,
        place: impl Fn(DVec2) -> DVec2,
    ) -> MultiPolygon {
        merge(&self.take_rings(place), fill, workspace)
    }
}

/// The area inside rings that can cross.
pub fn merge(rings: &[Polygon], fill: FillRule, workspace: &mut Workspace) -> MultiPolygon {
    let mut area = MultiPolygon::default();
    if !rings.is_empty() {
        workspace.merge(rings, fill, &mut area);
    }
    area
}

impl PathSink for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.move_to_point(point(x, y));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.line_to_point(point(x, y));
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.quad(point(cx, cy), point(x, y));
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.cubic(point(cx0, cy0), point(cx1, cy1), point(x, y));
    }

    fn close(&mut self) {
        self.finish_contour();
    }
}

pub(crate) fn point(x: f32, y: f32) -> DVec2 {
    DVec2::new(x.into(), y.into())
}
