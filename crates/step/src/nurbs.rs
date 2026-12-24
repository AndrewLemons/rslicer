//! B-splines, rational or not.

use rslicer_geometry::glam::{DVec3, DVec4};

use crate::error::What;
use crate::limits;

const ORDER: usize = limits::DEGREE + 1;

/// Knots of one direction with the degree. There are `count + degree + 1` for that many control points.
#[derive(Clone, Debug)]
pub struct Knots {
    pub degree: usize,
    values: Vec<f64>,
}

impl Knots {
    /// Repeats each knot as often as it counts.
    pub fn new(degree: usize, count: usize, knots: &[f64], repeats: &[usize]) -> Result<Self, What> {
        if !(1..=limits::DEGREE).contains(&degree) {
            return Err(What::Invalid("the degree of the spline is out of range"));
        }
        let total = repeats.iter().try_fold(0usize, |sum, n| sum.checked_add(*n));
        if count > limits::CONTROL_POINTS {
            return Err(What::TooLarge("the spline"));
        }
        if count <= degree || knots.len() != repeats.len() || total != Some(count + degree + 1) {
            return Err(What::Invalid("the spline does not have the right number of knots"));
        }
        let values: Vec<f64> =
            knots.iter().zip(repeats).flat_map(|(knot, n)| std::iter::repeat_n(*knot, *n)).collect();
        let knots = Self { degree, values };
        let [start, end] = knots.domain();
        if !knots.values.is_sorted() || !(end - start).is_normal() {
            return Err(What::Invalid("the knots of the spline are out of order"));
        }
        Ok(knots)
    }

    pub fn uniform(degree: usize, count: usize) -> Result<Self, What> {
        let total = count.saturating_add(degree).saturating_add(1);
        if total > limits::CONTROL_POINTS + ORDER {
            return Err(What::TooLarge("the spline"));
        }
        let knots: Vec<f64> = (0..total).map(|i| i as f64 - degree as f64).collect();
        Self::new(degree, count, &knots, &vec![1; total])
    }

    /// Clamped at both ends, with `step` = 1 for quasi-uniform splines and the degree for Bézier pieces.
    pub fn clamped(degree: usize, count: usize, step: usize) -> Result<Self, What> {
        if !(1..=limits::DEGREE).contains(&degree) || count <= degree || step == 0 {
            return Err(What::Invalid("the spline has too few points"));
        }
        let inner = count - degree - 1;
        if !inner.is_multiple_of(step) || count > limits::CONTROL_POINTS {
            return Err(What::Invalid("the spline does not have the right number of points"));
        }
        let pieces = inner / step + 1;
        let knots: Vec<f64> = (0..=pieces).map(|i| i as f64).collect();
        let repeats: Vec<usize> =
            (0..=pieces).map(|i| if i == 0 || i == pieces { degree + 1 } else { step }).collect();
        Self::new(degree, count, &knots, &repeats)
    }

    pub fn count(&self) -> usize {
        self.values.len() - self.degree - 1
    }

    pub fn domain(&self) -> [f64; 2] {
        [self.values[self.degree], self.values[self.count()]]
    }

    /// Different knots within the domain, with how often each is repeated.
    pub fn steps(&self) -> Vec<(f64, usize)> {
        let mut steps: Vec<(f64, usize)> = Vec::new();
        for knot in &self.values[self.degree..=self.count()] {
            match steps.last_mut() {
                Some((last, n)) if *last == *knot => *n += 1,
                _ => steps.push((*knot, 1)),
            }
        }
        steps
    }

    /// The first control point that matters at `t`, and the weights of `degree + 1` of them with derivatives.
    fn basis(&self, t: f64) -> (usize, [f64; ORDER], [f64; ORDER]) {
        let (p, knots) = (self.degree, &self.values);
        let count = self.count();
        let t = t.clamp(knots[p], knots[count]);
        let span = (knots[p + 1..count].partition_point(|k| *k <= t) + p).min(count - 1);
        // At the end of the domain with a repeated knot the span would be empty.
        let span = (p..=span).rev().find(|s| knots[*s] < knots[s + 1]).unwrap_or(p);
        let mut now = [0.0; ORDER];
        let mut slopes = [0.0; ORDER];
        now[0] = 1.0;
        for degree in 1..=p {
            if degree == p {
                for i in 0..=p {
                    let left = if i > 0 { now[i - 1] / (knots[span + i] - knots[span + i - p]) } else { 0.0 };
                    let right =
                        if i < p { now[i] / (knots[span + i + 1] - knots[span + i + 1 - p]) } else { 0.0 };
                    slopes[i] = p as f64 * (left - right);
                }
            }
            let mut saved = 0.0;
            for i in 0..degree {
                let (low, high) = (knots[span + i + 1 - degree], knots[span + i + 1]);
                let part = now[i] / (high - low);
                now[i] = saved + (high - t) * part;
                saved = (t - low) * part;
            }
            now[degree] = saved;
        }
        (span - p, now, slopes)
    }
}

/// Point and derivative of a sum of weighted points.
fn project(p: DVec4, d: DVec4) -> (DVec3, DVec3) {
    let point = p.truncate() / p.w;
    (point, (d.truncate() - point * d.w) / p.w)
}

/// Multiplies points with their weights.
pub fn weighted(points: Vec<DVec3>, weights: Option<Vec<f64>>) -> Result<Vec<DVec4>, What> {
    let Some(weights) = weights else { return Ok(points.into_iter().map(|p| p.extend(1.0)).collect()) };
    let largest = weights.iter().copied().fold(0.0, f64::max);
    if weights.len() != points.len() || weights.iter().any(|w| !(*w > largest * 1e-9)) {
        return Err(What::Invalid("the weights of the spline are not right"));
    }
    Ok(points.into_iter().zip(weights).map(|(p, w)| (p * (w / largest)).extend(w / largest)).collect())
}

#[derive(Clone, Debug)]
pub struct Spline {
    pub knots: Knots,
    points: Vec<DVec4>,
}

impl Spline {
    pub fn new(knots: Knots, points: Vec<DVec4>) -> Result<Self, What> {
        if knots.count() == points.len() {
            Ok(Self { knots, points })
        } else {
            Err(What::Invalid("the spline does not have the right number of points"))
        }
    }

    pub fn eval(&self, t: f64) -> (DVec3, DVec3) {
        let (first, weights, slopes) = self.knots.basis(t);
        let (mut p, mut d) = (DVec4::ZERO, DVec4::ZERO);
        for (i, point) in self.points[first..=first + self.knots.degree].iter().enumerate() {
            p += *point * weights[i];
            d += *point * slopes[i];
        }
        project(p, d)
    }
}

/// Points are in rows along `u`, with all points of the first `v` first.
#[derive(Clone, Debug)]
pub struct SplineSurface {
    pub u: Knots,
    pub v: Knots,
    points: Vec<DVec4>,
}

impl SplineSurface {
    pub fn new(u: Knots, v: Knots, points: Vec<DVec4>) -> Result<Self, What> {
        if u.count() * v.count() == points.len() {
            Ok(Self { u, v, points })
        } else {
            Err(What::Invalid("the spline does not have the right number of points"))
        }
    }

    /// Point with the derivatives along `u` and `v`.
    pub fn eval(&self, u: f64, v: f64) -> (DVec3, DVec3, DVec3) {
        let (first_u, weights_u, slopes_u) = self.u.basis(u);
        let (first_v, weights_v, slopes_v) = self.v.basis(v);
        let (mut p, mut du, mut dv) = (DVec4::ZERO, DVec4::ZERO, DVec4::ZERO);
        for j in 0..=self.v.degree {
            let start = (first_v + j) * self.u.count() + first_u;
            let (mut row, mut slope) = (DVec4::ZERO, DVec4::ZERO);
            for (i, point) in self.points[start..=start + self.u.degree].iter().enumerate() {
                row += *point * weights_u[i];
                slope += *point * slopes_u[i];
            }
            p += row * weights_v[j];
            du += slope * weights_v[j];
            dv += row * slopes_v[j];
        }
        let (point, du) = project(p, du);
        (point, du, project(p, dv).1)
    }

    /// Exchanges `u` and `v`, which turns the normal around.
    pub fn transposed(self) -> Self {
        let (nu, nv) = (self.u.count(), self.v.count());
        let points = (0..nu).flat_map(|i| (0..nv).map(move |j| j * nu + i)).map(|i| self.points[i]).collect();
        Self { u: self.v, v: self.u, points }
    }

    /// The control points, without their weights.
    pub fn net(&self) -> impl Iterator<Item = DVec3> + '_ {
        self.points.iter().map(|p| p.truncate() / p.w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arc() -> Spline {
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let points = vec![DVec3::X, DVec3::new(1.0, 1.0, 0.0), DVec3::Y];
        let knots = Knots::clamped(2, 3, 2).unwrap();
        Spline::new(knots, weighted(points, Some(vec![1.0, half, 1.0])).unwrap()).unwrap()
    }

    #[test]
    fn a_rational_arc_is_round() {
        let arc = arc();
        for i in 0..=20 {
            let t = i as f64 / 20.0;
            let (p, d) = arc.eval(t);
            assert!((p.length() - 1.0).abs() < 1e-14 && p.dot(d).abs() < 1e-14);
            let step = 1e-6;
            let (a, b) = ((t - step).max(0.0), (t + step).min(1.0));
            assert!(((arc.eval(b).0 - arc.eval(a).0) / (b - a) - d).length() < 1e-5);
        }
        assert_eq!((arc.eval(0.0).0, arc.eval(1.0).0), (DVec3::X, DVec3::Y));
    }

    #[test]
    fn surfaces_agree_with_their_transposed_ones() {
        let u = Knots::new(2, 4, &[0.0, 0.3, 1.0], &[3, 1, 3]).unwrap();
        let v = Knots::uniform(3, 6).unwrap();
        let point = |i: usize| {
            let (x, y) = ((i % 4) as f64, (i / 4) as f64);
            DVec3::new(x, y, (x * 1.3 + y * y * 0.7).sin())
        };
        let weights = (0..24).map(|i| 1.0 + (i % 5) as f64 * 0.2).collect();
        let points = weighted((0..24).map(point).collect(), Some(weights)).unwrap();
        let surface = SplineSurface::new(u, v, points).unwrap();
        let turned = surface.clone().transposed();
        assert_eq!(surface.v.domain(), [0.0, 3.0]);
        for i in 0..50 {
            let (u, v) = ((i % 7) as f64 / 6.0, (i % 11) as f64 * 0.3);
            let (p, du, dv) = surface.eval(u, v);
            let (q, dv2, du2) = turned.eval(v, u);
            assert!((p - q).length() + (du - du2).length() + (dv - dv2).length() < 1e-12);
            let h = 1e-6;
            let (low, high) = ((v - h).max(0.0), (v + h).min(3.0));
            let slope = (surface.eval(u, high).0 - surface.eval(u, low).0) / (high - low);
            assert!((slope - dv).length() < 1e-4, "{slope} {dv}");
        }
    }

    #[test]
    fn refuses_what_does_not_fit() {
        assert!(Knots::new(3, 4, &[0.0, 1.0], &[4, usize::MAX]).is_err());
        assert!(Knots::new(3, 4, &[0.0, 1.0], &[4, 3]).is_err());
        assert!(Knots::new(3, 4, &[1.0, 0.0], &[4, 4]).is_err());
        assert!(Knots::new(3, 4, &[1.0, 1.0], &[4, 4]).is_err());
        assert!(Knots::new(300, 400, &[0.0, 1.0], &[301, 400]).is_err());
        assert!(Knots::uniform(3, usize::MAX).is_err());
        assert!(Knots::clamped(3, 5, 3).is_err() && Knots::clamped(3, 7, 3).is_ok());
        assert!(weighted(vec![DVec3::ZERO; 2], Some(vec![1.0, 0.0])).is_err());
        assert!(weighted(vec![DVec3::ZERO; 2], Some(vec![1.0, f64::NAN])).is_err());
    }
}
