//! Curves in space. Those in the plane of a surface's parameters are curves with z = 0.

use std::f64::consts::TAU;
use std::sync::Arc;

use rslicer_geometry::glam::{DAffine3, DMat3, DVec3};

use crate::nurbs::Spline;
use crate::surface::Surface;

/// A place with three axes at right angles.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub origin: DVec3,
    pub x: DVec3,
    pub y: DVec3,
    pub z: DVec3,
}

impl Frame {
    #[cfg(test)]
    pub const WORLD: Self = Self { origin: DVec3::ZERO, x: DVec3::X, y: DVec3::Y, z: DVec3::Z };

    /// `x` only needs to be about right, as it is made perpendicular to `z`.
    pub fn new(origin: DVec3, z: DVec3, x: Option<DVec3>) -> Self {
        let z = z.try_normalize().unwrap_or(DVec3::Z);
        let across = |x: DVec3| x - z * x.dot(z);
        // Twice, as little is left of something that is almost along z.
        let flat = |x: DVec3| {
            let x = across(x);
            (x.length() > 1e-6).then(|| across(x.normalize()).normalize())
        };
        let x = x
            .filter(|x| x.length_squared() > 0.0)
            .and_then(|x| flat(x.normalize()))
            // The standard asks for the x axis, or z where that is the direction already.
            .or_else(|| flat(DVec3::X))
            .or_else(|| flat(DVec3::Z))
            .unwrap_or(DVec3::Y);
        Self { origin, x, y: z.cross(x), z }
    }

    pub fn local(&self, p: DVec3) -> DVec3 {
        let p = p - self.origin;
        DVec3::new(p.dot(self.x), p.dot(self.y), p.dot(self.z))
    }

    pub fn affine(&self) -> DAffine3 {
        DAffine3::from_mat3_translation(DMat3::from_cols(self.x, self.y, self.z), self.origin)
    }
}

#[derive(Clone, Debug)]
pub enum Curve {
    Line {
        origin: DVec3,
        direction: DVec3,
    },
    /// Also circles.
    Ellipse {
        frame: Frame,
        radii: [f64; 2],
    },
    Hyperbola {
        frame: Frame,
        radii: [f64; 2],
    },
    Parabola {
        frame: Frame,
        focus: f64,
    },
    Spline(Spline),
    /// The parameter counts the points.
    Polyline(Vec<DVec3>),
    /// Pieces one after another, each from one parameter to another. The parameter counts the pieces.
    Chain(Vec<(Curve, [f64; 2])>),
    /// A curve in the parameters of a surface.
    OnSurface {
        surface: Arc<Surface>,
        curve: Box<Curve>,
    },
    Offset {
        curve: Box<Curve>,
        distance: f64,
        direction: DVec3,
    },
    Moved {
        curve: Box<Curve>,
        by: DAffine3,
    },
}

impl Curve {
    /// Point and derivative.
    pub fn eval(&self, t: f64) -> (DVec3, DVec3) {
        match self {
            Self::Line { origin, direction } => (*origin + *direction * t, *direction),
            Self::Ellipse { frame, radii: [a, b] } => {
                let (sin, cos) = t.sin_cos();
                (
                    frame.origin + frame.x * (a * cos) + frame.y * (b * sin),
                    frame.y * (b * cos) - frame.x * (a * sin),
                )
            }
            Self::Hyperbola { frame, radii: [a, b] } => {
                let (sinh, cosh) = (t.sinh(), t.cosh());
                (
                    frame.origin + frame.x * (a * cosh) + frame.y * (b * sinh),
                    frame.x * (a * sinh) + frame.y * (b * cosh),
                )
            }
            Self::Parabola { frame, focus } => (
                frame.origin + (frame.x * (t * t) + frame.y * (2.0 * t)) * *focus,
                (frame.x * (2.0 * t) + frame.y * 2.0) * *focus,
            ),
            Self::Spline(spline) => spline.eval(self.wrapped(t)),
            Self::Polyline(points) => {
                let i = (t.max(0.0) as usize).min(points.len() - 2);
                let step = points[i + 1] - points[i];
                (points[i] + step * (t - i as f64), step)
            }
            Self::Chain(pieces) => {
                let t = self.wrapped(t);
                let i = (t.max(0.0) as usize).min(pieces.len() - 1);
                let (curve, [start, end]) = &pieces[i];
                let (p, d) = curve.eval(start + (end - start) * (t - i as f64).clamp(0.0, 1.0));
                (p, d * (end - start))
            }
            Self::OnSurface { surface, curve } => {
                let (uv, d) = curve.eval(t);
                let (p, du, dv) = surface.eval(uv.x, uv.y);
                (p, du * d.x + dv * d.y)
            }
            Self::Offset { curve, distance, direction } => {
                let at = |t: f64| {
                    let (p, d) = curve.eval(t);
                    p + d.cross(*direction).normalize_or_zero() * *distance
                };
                let step = 1e-5 * curve.scale();
                (at(t), (at(t + step) - at(t - step)) / (2.0 * step))
            }
            Self::Moved { curve, by } => {
                let (p, d) = curve.eval(t);
                (by.transform_point3(p), by.transform_vector3(d))
            }
        }
    }

    /// How many points of simple curves and surfaces it takes to find one.
    pub fn cost(&self) -> usize {
        match self {
            Self::Chain(pieces) => 1 + pieces.iter().map(|(curve, _)| curve.cost()).max().unwrap_or(0),
            Self::OnSurface { surface, curve } => surface.shape.cost() + curve.cost(),
            Self::Offset { curve, .. } => 3 * curve.cost(),
            Self::Moved { curve, .. } => 1 + curve.cost(),
            _ => 1,
        }
    }

    /// Where the curve ends, for those that do.
    pub fn domain(&self) -> Option<[f64; 2]> {
        match self {
            Self::Spline(spline) => Some(spline.knots.domain()),
            Self::Polyline(points) => Some([0.0, (points.len() - 1) as f64]),
            Self::Chain(pieces) => Some([0.0, pieces.len() as f64]),
            Self::OnSurface { curve, .. } | Self::Offset { curve, .. } | Self::Moved { curve, .. } => {
                curve.domain()
            }
            _ => None,
        }
    }

    /// After which it comes back to where it was.
    pub fn period(&self) -> Option<f64> {
        match self {
            Self::Ellipse { .. } => Some(TAU),
            Self::Line { .. } | Self::Hyperbola { .. } | Self::Parabola { .. } | Self::Polyline(_) => None,
            Self::Moved { curve, .. } | Self::Offset { curve, .. } => curve.period(),
            _ => {
                let [start, end] = self.domain()?;
                let (a, b) = (self.eval(start).0, self.eval(end).0);
                let size = (self.eval((start + end) / 2.0).0 - a).length();
                ((a - b).length() < 1e-6 + 1e-7 * size).then_some(end - start)
            }
        }
    }

    /// A parameter step that is neither large nor tiny.
    fn scale(&self) -> f64 {
        self.domain().map_or(1.0, |[a, b]| b - a)
    }

    fn wrapped(&self, t: f64) -> f64 {
        let Some([start, end]) = self.domain() else { return t };
        if (start..=end).contains(&t) || self.period().is_none() {
            t
        } else {
            start + (t - start).rem_euclid(end - start)
        }
    }

    /// Parameters where it may have a corner, and enough others that each part between them is simple. In order, with the ends
    /// of the domain.
    pub fn breaks(&self) -> Vec<(f64, bool)> {
        match self {
            Self::Spline(spline) => {
                let degree = spline.knots.degree;
                let steps = spline.knots.steps();
                steps.into_iter().map(|(t, n)| (t, n >= degree)).collect()
            }
            Self::Polyline(points) => (0..points.len()).map(|i| (i as f64, true)).collect(),
            Self::Chain(pieces) => {
                let mut breaks = vec![(0.0, true)];
                for (i, (curve, [start, end])) in pieces.iter().enumerate() {
                    let inner =
                        curve.breaks().into_iter().map(|(t, sharp)| ((t - start) / (end - start), sharp));
                    let mut inner: Vec<_> = inner.filter(|(t, _)| (1e-9..1.0 - 1e-9).contains(t)).collect();
                    inner.sort_by(|a, b| a.0.total_cmp(&b.0));
                    breaks.extend(inner.into_iter().map(|(t, sharp)| (i as f64 + t, sharp)));
                    breaks.push((i as f64 + 1.0, true));
                }
                breaks
            }
            Self::OnSurface { curve, .. } | Self::Offset { curve, .. } | Self::Moved { curve, .. } => {
                curve.breaks()
            }
            _ => Vec::new(),
        }
    }

    /// The parameter of the closest point.
    pub fn nearest(&self, p: DVec3) -> f64 {
        match self {
            Self::Line { origin, direction } => {
                (p - *origin).dot(*direction) / direction.length_squared().max(f64::MIN_POSITIVE)
            }
            Self::Ellipse { frame, radii: [a, b] } => {
                let local = frame.local(p);
                let start = (local.y / b).atan2(local.x / a);
                if a == b { start } else { self.descend(p, start, None).0 }
            }
            Self::Hyperbola { frame, radii: [_, b] } => (frame.local(p).y / b).asinh(),
            Self::Parabola { frame, focus } => frame.local(p).y / (2.0 * focus),
            Self::Moved { curve, by } => curve.nearest(by.inverse().transform_point3(p)),
            _ => {
                let mut points = Vec::new();
                let breaks = self.breaks();
                // Every few will do for one of thousands of parts, as the search goes on from there.
                let breaks: Vec<_> = breaks.iter().step_by(breaks.len().div_ceil(4000).max(1)).collect();
                for pair in breaks.windows(2) {
                    points.extend((0..4).map(|i| pair[0].0 + (pair[1].0 - pair[0].0) * f64::from(i) / 4.0));
                }
                let [start, end] = self.domain().unwrap_or([0.0, 1.0]);
                points.push(end);
                // Ends first, as edges mostly are whole curves.
                for t in [start, end] {
                    if (self.eval(t).0 - p).length() < 1e-7 {
                        return t;
                    }
                }
                let mut near: Vec<(f64, f64)> =
                    points.iter().map(|t| ((self.eval(*t).0 - p).length_squared(), *t)).collect();
                near.sort_by(|a, b| a.0.total_cmp(&b.0));
                near.truncate(4);
                let found = near.into_iter().map(|(_, t)| self.descend(p, t, Some([start, end])));
                found.min_by(|a, b| a.1.total_cmp(&b.1)).map_or(start, |(t, _)| t)
            }
        }
    }

    /// Goes from `t` to where the distance no longer falls. Returns that with the distance.
    pub fn descend(&self, p: DVec3, t: f64, domain: Option<[f64; 2]>) -> (f64, f64) {
        nearest_from(|t| self.eval(t), p, t, domain)
    }
}

/// Follows a curve to the closest point to `p` near `t`.
pub fn nearest_from(
    eval: impl Fn(f64) -> (DVec3, DVec3),
    p: DVec3,
    mut t: f64,
    domain: Option<[f64; 2]>,
) -> (f64, f64) {
    let inside = |t: f64| domain.map_or(t, |[a, b]| t.clamp(a, b));
    let (mut at, mut slope) = eval(t);
    let mut distance = (at - p).length_squared();
    for _ in 0..40 {
        let step = (p - at).dot(slope) / slope.length_squared();
        if !step.is_finite() {
            break;
        }
        // Shorter steps where the curve bends too much for a whole one.
        let mut next = None;
        for part in [1.0, 0.5, 0.1, 0.01] {
            let to = inside(t + step * part);
            let (a, s) = eval(to);
            let d = (a - p).length_squared();
            if d < distance {
                next = Some((to, a, s, d));
                break;
            }
        }
        let Some((to, a, s, d)) = next else { break };
        let done = (to - t).abs() <= 1e-15 * t.abs() || distance - d < 1e-28;
        (t, at, slope, distance) = (to, a, s, d);
        if done {
            break;
        }
    }
    (t, distance.sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nurbs::{Knots, weighted};

    fn curves() -> Vec<(Curve, [f64; 2])> {
        let frame = Frame::new(DVec3::new(1.0, 2.0, 3.0), DVec3::new(1.0, 1.0, 1.0), None);
        let points: Vec<_> =
            (0..7).map(|i| DVec3::new(i as f64, (i * i % 5) as f64, i as f64 * 0.3)).collect();
        let spline = Curve::Spline(
            Spline::new(Knots::clamped(3, 7, 1).unwrap(), weighted(points.clone(), None).unwrap()).unwrap(),
        );
        let line = Curve::Line { origin: DVec3::X, direction: DVec3::new(0.0, 2.0, 1.0) };
        let moved = DAffine3::from_rotation_y(0.4) * DAffine3::from_translation(DVec3::X);
        vec![
            (line.clone(), [-3.0, 5.0]),
            (Curve::Ellipse { frame, radii: [3.0, 3.0] }, [0.1, 6.0]),
            (Curve::Ellipse { frame, radii: [3.0, 1.0] }, [0.1, 6.0]),
            (Curve::Hyperbola { frame, radii: [3.0, 1.0] }, [-1.5, 2.0]),
            (Curve::Parabola { frame, focus: 0.7 }, [-1.5, 2.0]),
            (Curve::Polyline(points), [0.0, 6.0]),
            (Curve::Chain(vec![(line, [0.0, 1.0]), (spline.clone(), [0.0, 4.0])]), [0.0, 2.0]),
            (Curve::Moved { curve: Box::new(spline.clone()), by: moved }, [0.0, 4.0]),
            (
                Curve::Offset { curve: Box::new(spline.clone()), distance: 0.1, direction: DVec3::Z },
                [0.1, 3.9],
            ),
            (spline, [0.0, 4.0]),
        ]
    }

    #[test]
    fn slopes_and_nearest_points_agree_with_points() {
        for (curve, [start, end]) in curves() {
            for i in 0..=40 {
                let t = start + (end - start) * (f64::from(i) + 0.37) / 41.0;
                let (p, d) = curve.eval(t);
                let h = 1e-6;
                let slope = (curve.eval(t + h).0 - curve.eval(t - h).0) / (2.0 * h);
                assert!((slope - d).length() < 1e-4 * (1.0 + d.length()), "{curve:?} {t} {slope} {d}");
                let found = curve.eval(curve.nearest(p)).0;
                assert!((found - p).length() < 1e-6, "{curve:?} {t}: {found} {p}");
            }
        }
    }

    #[test]
    fn frames_are_square_whatever_they_are_given() {
        for (z, x) in [
            (DVec3::Z, None),
            (DVec3::X, None),
            (DVec3::X * 9.0, Some(DVec3::X)),
            (DVec3::ZERO, Some(DVec3::ZERO)),
            (DVec3::new(1.0, 1e-9, 0.0), Some(DVec3::new(1.0, 0.0, 0.0))),
            (DVec3::Y, Some(DVec3::new(1.0, 1.0, 0.0))),
        ] {
            let f = Frame::new(DVec3::ZERO, z, x);
            let m = DMat3::from_cols(f.x, f.y, f.z);
            assert!(
                (m.determinant() - 1.0).abs() < 1e-9
                    && (m * m.transpose() - DMat3::IDENTITY).x_axis.length() < 1e-9
            );
        }
    }
}
