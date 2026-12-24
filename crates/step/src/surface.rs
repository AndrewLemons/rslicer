//! Surfaces, which map two parameters to points in space.

use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::sync::OnceLock;

use rslicer_geometry::glam::{DAffine3, DMat3, DVec2, DVec3};

use crate::curve::{Curve, Frame, nearest_from};
use crate::nurbs::SplineSurface;

#[derive(Debug)]
pub struct Surface {
    pub shape: Shape,
    /// Whether the normal is against `du` × `dv`, as the surface was turned into a simpler one.
    pub flipped: bool,
    /// After how much `u` and `v` come back to the same place.
    pub periods: [Option<f64>; 2],
    /// Where all of `u` is a single point.
    pub poles: Vec<f64>,
    /// The parts of a B-spline or of a curve to start a search from.
    seeds: OnceLock<Vec<(DVec3, DVec2)>>,
}

#[derive(Debug)]
pub enum Shape {
    Plane(Frame),
    Cylinder {
        frame: Frame,
        radius: f64,
    },
    /// `slope` is how much the radius grows along the axis.
    Cone {
        frame: Frame,
        radius: f64,
        slope: f64,
    },
    Sphere {
        frame: Frame,
        radius: f64,
    },
    /// `inner` is the inside of a torus that cuts itself.
    Torus {
        frame: Frame,
        major: f64,
        minor: f64,
        inner: bool,
    },
    Spline(SplineSurface),
    /// A curve moved along a line.
    Extrusion {
        curve: Curve,
        direction: DVec3,
    },
    /// A curve turned around an axis, which is the z axis of the frame.
    Revolution {
        curve: Curve,
        frame: Frame,
        domain: [f64; 2],
    },
    Offset {
        base: Box<Surface>,
        distance: f64,
    },
    Moved {
        base: Box<Surface>,
        by: DAffine3,
    },
}

/// Distance at which points are the same.
const SAME: f64 = 1e-6;

impl Surface {
    pub fn new(shape: Shape) -> Self {
        let mut flipped = false;
        let mut periods = [None; 2];
        let mut poles = Vec::new();
        let mut shape = shape;
        match &shape {
            Shape::Plane(_) => {}
            Shape::Cylinder { .. } => periods[0] = Some(TAU),
            Shape::Cone { radius, slope, .. } => {
                periods[0] = Some(TAU);
                poles.push(-radius / slope);
            }
            Shape::Sphere { .. } => {
                periods[0] = Some(TAU);
                poles = vec![-FRAC_PI_2, FRAC_PI_2];
            }
            Shape::Torus { major, minor, inner, .. } => {
                periods[0] = Some(TAU);
                if *minor < *major * (1.0 - 1e-9) {
                    periods[1] = Some(TAU);
                } else {
                    let pole = (-major / minor).max(-1.0).acos();
                    poles = if *inner { vec![pole, TAU - pole] } else { vec![-pole, pole] };
                }
            }
            Shape::Spline(_) => {
                let Shape::Spline(mut spline) = shape else { unreachable!() };
                if collapsed(&spline, true).iter().any(|c| *c) && collapsed(&spline, false) == [false; 2] {
                    spline = spline.transposed();
                    flipped = true;
                }
                let [low, high] = collapsed(&spline, false);
                let [start, end] = spline.v.domain();
                poles.extend(low.then_some(start));
                poles.extend(high.then_some(end));
                let closed = |along_u: bool| is_closed(&spline, along_u);
                let length = |[a, b]: [f64; 2]| b - a;
                periods = [
                    closed(true).then(|| length(spline.u.domain())),
                    closed(false).then(|| length(spline.v.domain())),
                ];
                shape = Shape::Spline(spline);
            }
            Shape::Extrusion { curve, .. } => periods[0] = curve.period(),
            Shape::Revolution { curve, frame, domain } => {
                periods = [Some(TAU), curve.period()];
                poles = axis_crossings(curve, frame, *domain);
                if !poles.is_empty() {
                    periods[1] = None;
                }
            }
            Shape::Offset { base, .. } => {
                (flipped, periods, poles) = (base.flipped, base.periods, base.poles.clone());
            }
            Shape::Moved { base, by } => {
                flipped = base.flipped ^ (by.matrix3.determinant() < 0.0);
                (periods, poles) = (base.periods, base.poles.clone());
            }
        }
        Self { shape, flipped, periods, poles, seeds: OnceLock::new() }
    }

    /// A line or circle moved or turned gives a plane, cylinder or the like, which are faster and exact.
    pub fn simplified(shape: Shape) -> Self {
        let simple = match &shape {
            Shape::Extrusion { curve, direction } => simple_extrusion(curve, *direction),
            Shape::Revolution { curve, frame, .. } => simple_revolution(curve, frame),
            _ => None,
        };
        let surface = Self::new(shape);
        let Some(simple) = simple else { return surface };
        let mut simple = Self::new(simple);
        // Any place will do to see which side is up.
        for (u, v) in [(0.3, 0.4), (1.3, 0.1), (0.0, 0.0)] {
            let (p, normal) = (surface.eval(u, v).0, surface.normal(u, v));
            let Some(uv) = simple.uv(p, None) else { continue };
            if (simple.eval(uv.x, uv.y).0 - p).length() > 1e-6 * (1.0 + p.length()) {
                return surface;
            }
            let along = simple.normal(uv.x, uv.y).dot(normal);
            if along.abs() > 0.5 {
                simple.flipped = along < 0.0;
                return simple;
            }
        }
        surface
    }

    pub fn is_plane(&self) -> bool {
        match &self.shape {
            Shape::Plane(_) => true,
            Shape::Offset { base, .. } | Shape::Moved { base, .. } => base.is_plane(),
            _ => false,
        }
    }

    /// Point with the derivatives along `u` and `v`.
    pub fn eval(&self, u: f64, v: f64) -> (DVec3, DVec3, DVec3) {
        // Out from the axis at the angle `u`, and along the turn.
        let turn = |frame: &Frame| {
            let (sin, cos) = u.sin_cos();
            (frame.x * cos + frame.y * sin, frame.y * cos - frame.x * sin)
        };
        match &self.shape {
            Shape::Plane(frame) => (frame.origin + frame.x * u + frame.y * v, frame.x, frame.y),
            Shape::Cylinder { frame, radius } => {
                let (out, along) = turn(frame);
                (frame.origin + out * *radius + frame.z * v, along * *radius, frame.z)
            }
            Shape::Cone { frame, radius, slope } => {
                let (out, along) = turn(frame);
                let radius = radius + slope * v;
                (frame.origin + out * radius + frame.z * v, along * radius, out * *slope + frame.z)
            }
            Shape::Sphere { frame, radius } => {
                let (out, along) = turn(frame);
                let (sin, cos) = v.sin_cos();
                (
                    frame.origin + (out * cos + frame.z * sin) * *radius,
                    along * (radius * cos),
                    (frame.z * cos - out * sin) * *radius,
                )
            }
            Shape::Torus { frame, major, minor, .. } => {
                let (out, along) = turn(frame);
                let (sin, cos) = v.sin_cos();
                (
                    frame.origin + out * (major + minor * cos) + frame.z * (minor * sin),
                    along * (major + minor * cos),
                    (frame.z * cos - out * sin) * *minor,
                )
            }
            Shape::Spline(spline) => {
                let wrap = |t: f64, [start, end]: [f64; 2], period: Option<f64>| {
                    if period.is_some() && !(start..=end).contains(&t) {
                        start + (t - start).rem_euclid(end - start)
                    } else {
                        t
                    }
                };
                spline.eval(
                    wrap(u, spline.u.domain(), self.periods[0]),
                    wrap(v, spline.v.domain(), self.periods[1]),
                )
            }
            Shape::Extrusion { curve, direction } => {
                let (p, d) = curve.eval(u);
                (p + *direction * v, d, *direction)
            }
            Shape::Revolution { curve, frame, .. } => {
                let (p, d) = curve.eval(v);
                let (sin, cos) = u.sin_cos();
                let rotated = |a: DVec3| {
                    frame.x * (a.x * cos - a.y * sin) + frame.y * (a.x * sin + a.y * cos) + frame.z * a.z
                };
                let local = frame.local(p);
                let slope = DVec3::new(d.dot(frame.x), d.dot(frame.y), d.dot(frame.z));
                let at = rotated(local);
                (frame.origin + at, frame.z.cross(at), rotated(slope))
            }
            Shape::Offset { base, distance } => {
                let at = |u: f64, v: f64| base.eval(u, v).0 + base.normal(u, v) * *distance;
                let p = at(u, v);
                let [a, b] = base.steps(u, v);
                // Towards the inside at the ends of splines.
                let slope = |i: usize, step: f64| {
                    let [low, high] = base.domain()[i].unwrap_or([f64::NEG_INFINITY, f64::INFINITY]);
                    let now = [u, v][i];
                    let bound = |t: f64| if base.periods[i].is_some() { t } else { t.clamp(low, high) };
                    let (from, to) = (bound(now - step), bound(now + step));
                    let of = |t: f64| if i == 0 { at(t, v) } else { at(u, t) };
                    (of(to) - of(from)) / (to - from)
                };
                (p, slope(0, a), slope(1, b))
            }
            Shape::Moved { base, by } => {
                let (p, du, dv) = base.eval(u, v);
                (by.transform_point3(p), by.transform_vector3(du), by.transform_vector3(dv))
            }
        }
    }

    /// Parameter steps for derivatives of an offset.
    fn steps(&self, u: f64, v: f64) -> [f64; 2] {
        let (_, du, dv) = self.eval(u, v);
        let range = |i: usize| self.domain()[i].map_or(1.0, |[a, b]| b - a);
        [du, dv].map(|d| 1e-4 / d.length().max(1e-4)).into_iter().enumerate().fold(
            [0.0; 2],
            |mut out, (i, step)| {
                out[i] = step.min(range(i) * 1e-3);
                out
            },
        )
    }

    /// Unit vector along `du` × `dv`. Close to poles it is that of a place next to it.
    pub fn normal(&self, u: f64, v: f64) -> DVec3 {
        let cross = |u: f64, v: f64| {
            let (_, du, dv) = self.eval(u, v);
            let normal = du.cross(dv);
            (normal.length() > 1e-9 * dv.length_squared().max(du.length_squared()))
                .then(|| normal.normalize())
        };
        if let Some(normal) = cross(u, v) {
            return normal;
        }
        let [low, high] = self.domain()[1].unwrap_or([v - 1.0, v + 1.0]);
        let step = (high - low) * 1e-4;
        let steps = if v - low > high - v { [-step, step] } else { [step, -step] };
        steps.iter().find_map(|step| cross(u, v + step)).unwrap_or_default()
    }

    /// Where the parameters end.
    pub fn domain(&self) -> [Option<[f64; 2]>; 2] {
        match &self.shape {
            Shape::Spline(spline) => [Some(spline.u.domain()), Some(spline.v.domain())],
            Shape::Extrusion { curve, .. } => [curve.domain(), None],
            Shape::Revolution { curve, domain, .. } => [None, curve.domain().map(|_| *domain)],
            Shape::Offset { base, .. } | Shape::Moved { base, .. } => base.domain(),
            Shape::Sphere { .. } => [None, Some([-FRAC_PI_2, FRAC_PI_2])],
            _ => [None, None],
        }
    }

    /// Parameters of the closest point. A search starts at `near` if there is one, and goes on elsewhere if it finds nothing.
    pub fn uv(&self, p: DVec3, near: Option<DVec2>) -> Option<DVec2> {
        let uv = match &self.shape {
            Shape::Plane(frame) => frame.local(p).truncate(),
            Shape::Cylinder { frame, .. } => {
                let q = frame.local(p);
                DVec2::new(q.y.atan2(q.x), q.z)
            }
            Shape::Cone { frame, radius, slope } => {
                let q = frame.local(p);
                let out = q.truncate().length();
                // Beyond the tip the radius is below zero, on the other side of the axis.
                let along = |sign: f64| (q.z + slope * (sign * out - radius)) / (1.0 + slope * slope);
                let miss =
                    |sign: f64| (radius + slope * along(sign) - sign * out).abs() + (along(sign) - q.z).abs();
                let sign = if miss(1.0) <= miss(-1.0) { 1.0 } else { -1.0 };
                DVec2::new((sign * q.y).atan2(sign * q.x), along(sign))
            }
            Shape::Sphere { frame, .. } => {
                let q = frame.local(p);
                DVec2::new(q.y.atan2(q.x), q.z.atan2(q.truncate().length()))
            }
            Shape::Torus { frame, major, minor, inner } => {
                let q = frame.local(p);
                let out = q.truncate().length();
                let sign = if *inner { -1.0 } else { 1.0 };
                let v = q.z.atan2(sign * out - major);
                let v = if *inner && minor >= major { v.rem_euclid(TAU) } else { v };
                DVec2::new((sign * q.y).atan2(sign * q.x), v)
            }
            Shape::Moved { base, by } => base.uv(by.inverse().transform_point3(p), near)?,
            Shape::Offset { base, distance } => {
                let mut uv = base.uv(p, near)?;
                for _ in 0..20 {
                    let next = base.uv(p - base.normal(uv.x, uv.y) * *distance, Some(uv))?;
                    let moved = base.eval(next.x, next.y).0 - base.eval(uv.x, uv.y).0;
                    uv = next;
                    if moved.length() < 1e-9 {
                        break;
                    }
                }
                uv
            }
            Shape::Extrusion { curve, direction } => {
                let axis = direction.normalize();
                let flat = |a: DVec3| a - axis * a.dot(axis);
                let eval = |t: f64| {
                    let (p, d) = curve.eval(t);
                    (flat(p), flat(d))
                };
                let domain = curve.domain().filter(|_| curve.period().is_none());
                let q = flat(p);
                let (u, _) = self.search(q, near.map(|n| n.x), eval, domain, |seed| flat(seed), |uv| uv.x)?;
                DVec2::new(u, (p - curve.eval(u).0).dot(axis) / direction.length())
            }
            Shape::Revolution { curve, frame, domain } => {
                // In the plane of the axis and the point.
                let flat = |a: DVec3| {
                    let q = frame.local(a);
                    DVec3::new(q.x.hypot(q.y), q.z, 0.0)
                };
                let eval = |t: f64| {
                    let (p, d) = curve.eval(t);
                    let q = frame.local(p);
                    let out = q.x.hypot(q.y).max(1e-300);
                    let d = DVec3::new(d.dot(frame.x), d.dot(frame.y), d.dot(frame.z));
                    (flat(p), DVec3::new((q.x * d.x + q.y * d.y) / out, d.z, 0.0))
                };
                let domain = (self.periods[1].is_none() && curve.domain().is_some()).then_some(*domain);
                let (v, _) =
                    self.search(flat(p), near.map(|n| n.y), eval, domain, |seed| flat(seed), |uv| uv.y)?;
                let (from, to) = (frame.local(curve.eval(v).0), frame.local(p));
                DVec2::new(to.y.atan2(to.x) - from.y.atan2(from.x), v)
            }
            Shape::Spline(spline) => {
                let near = near.map(|near| self.descend(spline, p, near));
                match near {
                    Some((uv, distance)) if distance < 1e-5 => uv,
                    _ => {
                        let mut seeds: Vec<_> =
                            self.seeds().iter().map(|(at, uv)| ((*at - p).length_squared(), *uv)).collect();
                        let count = seeds.len().min(4);
                        if count > 0 && count < seeds.len() {
                            seeds.select_nth_unstable_by(count - 1, |a, b| a.0.total_cmp(&b.0));
                        }
                        let found = seeds[..count].iter().map(|(_, uv)| self.descend(spline, p, *uv));
                        found.chain(near).min_by(|a, b| a.1.total_cmp(&b.1))?.0
                    }
                }
            }
        };
        uv.is_finite().then_some(uv)
    }

    /// Finds the closest point of a curve that makes the surface.
    fn search(
        &self,
        p: DVec3,
        near: Option<f64>,
        eval: impl Fn(f64) -> (DVec3, DVec3),
        domain: Option<[f64; 2]>,
        flat: impl Fn(DVec3) -> DVec3,
        parameter: impl Fn(&DVec2) -> f64,
    ) -> Option<(f64, f64)> {
        let near = near.map(|t| nearest_from(&eval, p, t, domain));
        if let Some(found) = near.filter(|(_, distance)| *distance < 1e-6) {
            return Some(found);
        }
        let mut seeds: Vec<_> =
            self.seeds().iter().map(|(at, uv)| ((flat(*at) - p).length_squared(), parameter(uv))).collect();
        seeds.sort_by(|a, b| a.0.total_cmp(&b.0));
        let found = seeds.iter().take(3).map(|(_, t)| nearest_from(&eval, p, *t, domain));
        found.chain(near).min_by(|a, b| a.1.total_cmp(&b.1))
    }

    fn seeds(&self) -> &[(DVec3, DVec2)] {
        self.seeds.get_or_init(|| match &self.shape {
            Shape::Spline(spline) => {
                let places = |steps: Vec<(f64, usize)>, degree: usize| {
                    // Enough that a search from the closest one arrives, but no more than a net of 1000 × 1000.
                    let parts = (degree + 1).min(1000 / steps.len() + 1);
                    let mut places: Vec<f64> = steps
                        .windows(2)
                        .flat_map(|w| {
                            (0..parts).map(move |i| w[0].0 + (w[1].0 - w[0].0) * i as f64 / parts as f64)
                        })
                        .collect();
                    places.extend(steps.last().map(|s| s.0));
                    let skip = places.len().div_ceil(1000);
                    places.into_iter().step_by(skip).collect::<Vec<_>>()
                };
                let us = places(spline.u.steps(), spline.u.degree);
                let vs = places(spline.v.steps(), spline.v.degree);
                let all = vs.iter().flat_map(|v| us.iter().map(|u| DVec2::new(*u, *v)));
                all.map(|uv| (spline.eval(uv.x, uv.y).0, uv)).collect()
            }
            Shape::Extrusion { curve, .. } => {
                curve_places(curve, None).into_iter().map(|t| (curve.eval(t).0, DVec2::new(t, 0.0))).collect()
            }
            Shape::Revolution { curve, domain, .. } => curve_places(curve, Some(*domain))
                .into_iter()
                .map(|t| (curve.eval(t).0, DVec2::new(0.0, t)))
                .collect(),
            _ => Vec::new(),
        })
    }

    /// Follows a B-spline from `uv` to the closest point to `p`.
    fn descend(&self, spline: &SplineSurface, p: DVec3, uv: DVec2) -> (DVec2, f64) {
        let domains = [spline.u.domain(), spline.v.domain()];
        let inside = |uv: DVec2| {
            let one = |t: f64, i: usize| {
                if self.periods[i].is_some() { t } else { t.clamp(domains[i][0], domains[i][1]) }
            };
            DVec2::new(one(uv.x, 0), one(uv.y, 1))
        };
        let mut uv = inside(uv);
        let (mut at, mut du, mut dv) = self.eval(uv.x, uv.y);
        let mut distance = (at - p).length_squared();
        for _ in 0..30 {
            let rest = p - at;
            let (a, b, c) = (du.length_squared(), du.dot(dv), dv.length_squared());
            let (x, y) = (rest.dot(du), rest.dot(dv));
            // A little less than a whole step where the directions are almost the same or one of them is nothing.
            let damp = 1e-12 * (a + c);
            let det = (a + damp) * (c + damp) - b * b;
            let mut step = DVec2::new(((c + damp) * x - b * y) / det, ((a + damp) * y - b * x) / det);
            if !step.is_finite() {
                break;
            }
            // Along the border where the step would leave the surface.
            for i in 0..2 {
                let [low, high] = domains[i];
                let stuck = self.periods[i].is_none()
                    && (uv[i] <= low && step[i] < 0.0 || uv[i] >= high && step[i] > 0.0);
                if stuck {
                    let other = 1 - i;
                    step[i] = 0.0;
                    step[other] = if other == 0 { x / a } else { y / c };
                    if !step[other].is_finite() {
                        step[other] = 0.0;
                    }
                }
            }
            let mut next = None;
            for part in [1.0, 0.5, 0.2, 0.05, 0.01] {
                let to = inside(uv + step * part);
                let found = self.eval(to.x, to.y);
                let d = (found.0 - p).length_squared();
                if d < distance {
                    next = Some((to, found, d));
                    break;
                }
            }
            let Some((to, found, d)) = next else { break };
            let done = distance - d < 1e-22;
            (uv, (at, du, dv), distance) = (to, found, d);
            if done {
                break;
            }
        }
        (uv, distance.sqrt())
    }

    /// Parameters between which it is simple, for each direction, as places to begin with.
    pub fn breaks(&self) -> [Vec<f64>; 2] {
        let of_curve = |curve: &Curve| curve.breaks().into_iter().map(|(t, _)| t).collect();
        match &self.shape {
            Shape::Spline(spline) => {
                [&spline.u, &spline.v].map(|knots| knots.steps().into_iter().map(|(t, _)| t).collect())
            }
            Shape::Extrusion { curve, .. } => [of_curve(curve), Vec::new()],
            Shape::Revolution { curve, .. } => [Vec::new(), of_curve(curve)],
            Shape::Offset { base, .. } | Shape::Moved { base, .. } => base.breaks(),
            _ => Default::default(),
        }
    }
}

fn curve_places(curve: &Curve, domain: Option<[f64; 2]>) -> Vec<f64> {
    let breaks = curve.breaks();
    if breaks.len() > 1 {
        let parts = (2000 / breaks.len()).clamp(1, 6);
        let mut places: Vec<f64> = breaks
            .windows(2)
            .flat_map(|w| (0..parts).map(move |i| w[0].0 + (w[1].0 - w[0].0) * i as f64 / parts as f64))
            .collect();
        places.push(breaks[breaks.len() - 1].0);
        return places;
    }
    let [start, end] = domain.or(curve.period().map(|p| [0.0, p])).unwrap_or([-1.0, 1.0]);
    (0..=32).map(|i| start + (end - start) * f64::from(i) / 32.0).collect()
}

/// Whether all points of the first and last row are the same. With `along_u` these are the points of the first and last `u`.
fn collapsed(spline: &SplineSurface, along_u: bool) -> [bool; 2] {
    let (nu, nv) = (spline.u.count(), spline.v.count());
    let net: Vec<DVec3> = spline.net().collect();
    let row = |at: usize| -> Vec<DVec3> {
        if along_u {
            (0..nv).map(|j| net[j * nu + at]).collect()
        } else {
            net[at * nu..(at + 1) * nu].to_vec()
        }
    };
    [0, if along_u { nu - 1 } else { nv - 1 }].map(|at| {
        let row = row(at);
        row.iter().all(|p| (*p - row[0]).length() < SAME)
    })
}

/// Whether the ends of one direction are at the same place, everywhere.
fn is_closed(spline: &SplineSurface, along_u: bool) -> bool {
    let ([u0, u1], [v0, v1]) = (spline.u.domain(), spline.v.domain());
    let mut size = 0f64;
    let mut gap = 0f64;
    for i in 0..=16 {
        let part = f64::from(i) / 16.0;
        let (a, b, middle) = if along_u {
            let v = v0 + (v1 - v0) * part;
            (spline.eval(u0, v).0, spline.eval(u1, v).0, spline.eval((u0 + u1) / 2.0, v).0)
        } else {
            let u = u0 + (u1 - u0) * part;
            (spline.eval(u, v0).0, spline.eval(u, v1).0, spline.eval(u, (v0 + v1) / 2.0).0)
        };
        size = size.max((middle - a).length());
        gap = gap.max((a - b).length());
    }
    gap < SAME + 1e-6 * size && size > 10.0 * gap
}

/// Where a curve that turns around an axis touches it.
fn axis_crossings(curve: &Curve, frame: &Frame, domain: [f64; 2]) -> Vec<f64> {
    let out = |t: f64| {
        let q = frame.local(curve.eval(t).0);
        q.x.hypot(q.y)
    };
    let mut places = curve_places(curve, Some(domain));
    places.retain(|t| (domain[0]..=domain[1]).contains(t));
    places.push(domain[0]);
    places.push(domain[1]);
    places.sort_by(f64::total_cmp);
    places.dedup();
    let mut found: Vec<f64> = Vec::new();
    for i in 0..places.len() {
        let (low, high) = (places[i.saturating_sub(1)], places[(i + 1).min(places.len() - 1)]);
        if out(places[i]) > out(low) || out(places[i]) > out(high) {
            continue;
        }
        // The distance falls and rises again between the neighbours.
        let (mut a, mut b) = (low, high);
        for _ in 0..100 {
            let (c, d) = (a + (b - a) / 3.0, b - (b - a) / 3.0);
            if out(c) < out(d) { b = d } else { a = c }
        }
        let best = [(a + b) / 2.0, low, high].into_iter().min_by(|x, y| out(*x).total_cmp(&out(*y)));
        if let Some(t) = best.filter(|t| out(*t) < SAME)
            && found
                .iter()
                .all(|f| (curve.eval(*f).0 - curve.eval(t).0).length() > 10.0 * SAME || (f - t).abs() > 1e-3)
        {
            found.push(t);
        }
    }
    found.sort_by(f64::total_cmp);
    found
}

fn simple_extrusion(curve: &Curve, direction: DVec3) -> Option<Shape> {
    let axis = direction.try_normalize()?;
    match curve {
        Curve::Line { origin, direction } => {
            let normal = direction.normalize_or_zero().cross(axis);
            (normal.length() > 1e-6).then(|| Shape::Plane(Frame::new(*origin, normal, Some(axis))))
        }
        Curve::Ellipse { frame, radii: [a, b] } if a == b && frame.z.cross(axis).length() < 1e-9 => {
            Some(Shape::Cylinder { frame: *frame, radius: *a })
        }
        _ => None,
    }
}

fn simple_revolution(curve: &Curve, frame: &Frame) -> Option<Shape> {
    match curve {
        Curve::Line { origin, direction } => {
            let (at, along) = (frame.local(*origin), direction.try_normalize()?);
            let along = DVec3::new(along.dot(frame.x), along.dot(frame.y), along.dot(frame.z));
            // The line has to be in a plane with the axis.
            if (at.x * along.y - at.y * along.x).abs() > 1e-9 * (1.0 + at.length()) {
                return None;
            }
            let out = at.x.hypot(at.y);
            let radial =
                if out > 1e-9 { (at.x * along.x + at.y * along.y) / out } else { along.x.hypot(along.y) };
            let axial = along.z;
            if axial.abs() < 1e-9 {
                Some(Shape::Plane(Frame { origin: frame.origin + frame.z * at.z, ..*frame }))
            } else if radial.abs() < 1e-9 {
                (out > 1e-9).then(|| Shape::Cylinder { frame: *frame, radius: out })
            } else {
                let frame = Frame { origin: frame.origin + frame.z * at.z, ..*frame };
                Some(Shape::Cone { frame, radius: out, slope: radial / axial })
            }
        }
        Curve::Ellipse { frame: circle, radii: [a, b] } if a == b => {
            let center = frame.local(circle.origin);
            let major = center.x.hypot(center.y);
            let is_flat = circle.z.dot(frame.z).abs() < 1e-9
                && (circle.origin - frame.origin).dot(circle.z).abs() < 1e-9 * (1.0 + major);
            let frame = Frame { origin: frame.origin + frame.z * center.z, ..*frame };
            if !is_flat {
                None
            } else if major < 1e-9 {
                Some(Shape::Sphere { frame, radius: *a })
            } else {
                (major > *a * (1.0 + 1e-9)).then_some(Shape::Torus { frame, major, minor: *a, inner: false })
            }
        }
        _ => None,
    }
}

/// How a cone or cylinder with this half angle is described.
pub fn cone(frame: Frame, radius: f64, angle: f64) -> Shape {
    let slope = angle.tan();
    // So thin that the tip is further away than anything.
    if slope.abs() < 1e-9 && radius > 0.0 {
        Shape::Cylinder { frame, radius }
    } else {
        Shape::Cone { frame, radius, slope }
    }
}

/// Angles are fine up to a right angle.
pub const MAX_CONE: f64 = PI / 2.0 - 1e-7;

/// Applies a mirror or a scale to a surface.
pub fn moved(base: Surface, by: DAffine3) -> Surface {
    let turned = |frame: &Frame| Frame {
        origin: by.transform_point3(frame.origin),
        x: by.transform_vector3(frame.x),
        y: by.transform_vector3(frame.y),
        z: by.transform_vector3(frame.z),
    };
    let gram = by.matrix3.transpose() * by.matrix3;
    let is_rigid = (gram - DMat3::IDENTITY).to_cols_array().iter().all(|e| e.abs() < 1e-9)
        && by.matrix3.determinant() > 0.0;
    match &base.shape {
        Shape::Plane(frame) if is_rigid => {
            Surface { flipped: base.flipped, ..Surface::new(Shape::Plane(turned(frame))) }
        }
        _ => Surface::new(Shape::Moved { base: Box::new(base), by }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nurbs::{Knots, Spline, weighted};

    fn frame() -> Frame {
        Frame::new(DVec3::new(1.0, 2.0, 3.0), DVec3::new(1.0, 0.5, 2.0), None)
    }

    fn wave() -> SplineSurface {
        let point = |i: usize| {
            let (x, y) = ((i % 6) as f64, (i / 6) as f64);
            DVec3::new(x, y, (x * 0.9).sin() + (y * 0.7).cos())
        };
        let points = weighted((0..30).map(point).collect(), None).unwrap();
        SplineSurface::new(Knots::clamped(3, 6, 1).unwrap(), Knots::clamped(2, 5, 1).unwrap(), points)
            .unwrap()
    }

    fn profile() -> Curve {
        let points = [0.0, 1.0, 2.5, 2.0].iter().enumerate();
        let points = points.map(|(i, x)| frame().affine().transform_point3(DVec3::new(*x, 0.0, i as f64)));
        let points = weighted(points.collect(), None).unwrap();
        Curve::Spline(Spline::new(Knots::clamped(3, 4, 1).unwrap(), points).unwrap())
    }

    fn surfaces() -> Vec<(Shape, [f64; 4])> {
        let frame = frame();
        vec![
            (Shape::Plane(frame), [-1.0, 1.0, -1.0, 1.0]),
            (Shape::Cylinder { frame, radius: 2.0 }, [-3.0, 3.0, -1.0, 1.0]),
            (Shape::Cone { frame, radius: 2.0, slope: 0.5 }, [-3.0, 3.0, -3.0, 1.0]),
            (Shape::Cone { frame, radius: 2.0, slope: 0.5 }, [-3.0, 3.0, -9.0, -5.0]),
            (Shape::Sphere { frame, radius: 2.0 }, [-3.0, 3.0, -1.5, 1.5]),
            (Shape::Torus { frame, major: 3.0, minor: 1.0, inner: false }, [-3.0, 3.0, -3.0, 3.0]),
            (Shape::Torus { frame, major: 1.0, minor: 2.0, inner: false }, [-3.0, 3.0, -2.0, 2.0]),
            (Shape::Torus { frame, major: 1.0, minor: 2.0, inner: true }, [-3.0, 3.0, 2.2, 4.0]),
            (Shape::Spline(wave()), [0.0, 3.0, 0.0, 3.0]),
            (
                Shape::Extrusion { curve: profile(), direction: DVec3::new(0.0, 3.0, 0.1) },
                [0.0, 1.0, -1.0, 1.0],
            ),
            (Shape::Revolution { curve: profile(), frame, domain: [0.0, 1.0] }, [-3.0, 3.0, 0.01, 1.0]),
            (
                Shape::Offset { base: Box::new(Surface::new(Shape::Spline(wave()))), distance: 0.2 },
                [0.0, 3.0, 0.0, 3.0],
            ),
            (
                Shape::Moved {
                    base: Box::new(Surface::new(Shape::Sphere { frame, radius: 2.0 })),
                    by: DAffine3::from_scale(DVec3::new(-2.0, 2.0, 2.0)),
                },
                [-3.0, 3.0, -1.5, 1.5],
            ),
        ]
    }

    #[test]
    fn derivatives_and_parameters_agree_with_points() {
        for (shape, [u0, u1, v0, v1]) in surfaces() {
            let surface = Surface::new(shape);
            for i in 0..100 {
                let (u, v) = (
                    u0 + (u1 - u0) * (f64::from(i * 37 % 100) + 0.5) / 100.0,
                    v0 + (v1 - v0) * (f64::from(i) + 0.5) / 100.0,
                );
                let (p, du, dv) = surface.eval(u, v);
                let h = 1e-6;
                let slope_u = (surface.eval(u + h, v).0 - surface.eval(u - h, v).0) / (2.0 * h);
                let slope_v = (surface.eval(u, v + h).0 - surface.eval(u, v - h).0) / (2.0 * h);
                assert!((slope_u - du).length() + (slope_v - dv).length() < 1e-3, "{:?}", surface.shape);
                let uv = surface.uv(p, None).unwrap();
                let found = surface.eval(uv.x, uv.y).0;
                assert!((found - p).length() < 1e-5, "{:?} {u} {v}: {uv} {found} {p}", surface.shape);
                assert!(uv.y - v < 1e-3 && v - uv.y < 1e-3, "{:?} {u} {v}: {uv}", surface.shape);
            }
        }
    }

    #[test]
    fn finds_poles_and_periods() {
        let of = |shape| {
            let surface = Surface::new(shape);
            (surface.periods.map(|p| p.is_some()), surface.poles.len())
        };
        let frame = frame();
        assert_eq!(of(Shape::Revolution { curve: profile(), frame, domain: [0.0, 1.0] }), ([true, false], 1));
        assert_eq!(of(Shape::Torus { frame, major: 1.0, minor: 1.0, inner: false }), ([true, false], 2));
        assert_eq!(of(Shape::Spline(wave())), ([false, false], 0));
        let circle = Curve::Ellipse {
            frame: Frame { origin: frame.origin, z: frame.y, x: frame.x, y: -frame.z },
            radii: [2.0, 2.0],
        };
        assert_eq!(
            of(Shape::Revolution { curve: circle.clone(), frame, domain: [0.0, TAU] }),
            ([true, false], 2)
        );
        // A cone of a B-spline whose tip is on the side of `u`.
        let points =
            (0..6).map(|i| if i % 2 == 0 { DVec3::ZERO } else { DVec3::new(i as f64, 1.0, 2.0) }).collect();
        let knots = |n| Knots::clamped(1, n, 1).unwrap();
        let fan = SplineSurface::new(knots(2), knots(3), weighted(points, None).unwrap()).unwrap();
        let fan = Surface::new(Shape::Spline(fan));
        assert!(fan.flipped && fan.poles == [0.0]);
    }

    #[test]
    fn simple_curves_give_simple_surfaces() {
        let frame = frame();
        let line = |origin: DVec3, direction: DVec3| Curve::Line {
            origin: frame.affine().transform_point3(origin),
            direction: frame.affine().transform_vector3(direction),
        };
        let circle = |x: f64| Curve::Ellipse {
            frame: Frame { origin: frame.origin + frame.x * x, z: frame.y, x: frame.x, y: -frame.z },
            radii: [1.0; 2],
        };
        let revolution = |curve| Shape::Revolution { curve, frame, domain: [-1.0, 1.0] };
        let slanted = line(DVec3::new(2.0, 0.0, 1.0), DVec3::new(1.0, 0.0, -2.0));
        for (shape, wanted) in [
            (Shape::Extrusion { curve: slanted.clone(), direction: DVec3::X }, "Plane"),
            (Shape::Extrusion { curve: circle(0.0), direction: frame.y * -3.0 }, "Cylinder"),
            (Shape::Extrusion { curve: circle(0.0), direction: frame.y + frame.x }, "Extrusion"),
            (revolution(slanted), "Cone"),
            (revolution(line(DVec3::X, DVec3::Z)), "Cylinder"),
            (revolution(line(DVec3::X, DVec3::X)), "Plane"),
            (revolution(line(DVec3::X, DVec3::new(0.0, 1.0, 1.0))), "Revolution"),
            (revolution(circle(0.0)), "Sphere"),
            (revolution(circle(3.0)), "Torus"),
        ] {
            let sample = |s: &Surface, u: f64, v: f64| {
                (s.eval(u, v).0, s.normal(u, v) * if s.flipped { -1.0 } else { 1.0 })
            };
            let expected: Vec<_> = {
                let plain = match &shape {
                    Shape::Extrusion { curve, direction } => {
                        Surface::new(Shape::Extrusion { curve: curve.clone(), direction: *direction })
                    }
                    Shape::Revolution { curve, frame, domain } => Surface::new(Shape::Revolution {
                        curve: curve.clone(),
                        frame: *frame,
                        domain: *domain,
                    }),
                    _ => unreachable!(),
                };
                [(0.2, 0.3), (1.0, -0.4), (2.0, 0.8)].map(|(u, v)| sample(&plain, u, v)).to_vec()
            };
            let simple = Surface::simplified(shape);
            assert!(format!("{:?}", simple.shape).starts_with(wanted), "{:?} is not {wanted}", simple.shape);
            for (p, normal) in expected {
                let uv = simple.uv(p, None).unwrap();
                let (q, other) = sample(&simple, uv.x, uv.y);
                assert!(
                    (p - q).length() < 1e-6 && normal.dot(other) > 0.99,
                    "{wanted}: {p} {q} {normal} {other}"
                );
            }
        }
    }
}
