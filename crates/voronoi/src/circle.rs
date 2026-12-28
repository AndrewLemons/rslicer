//! The circle tangent to three neighboring sites of the beach line.
//!
//! Every formula works relative to a point of one of the sites, which keeps the numbers small, and tracks its absolute error.
//! If that exceeds [`TOLERANCE`], the same circle is computed again from exact integers.
//!
//! The sweep needs the order of circles far more precisely than their positions: circles of a large radius that end within
//! 10⁻⁷ units of each other can be thousands of units apart. [`right_beyond`] answers such questions.

use std::ops::{Add, Div, Mul, Neg, Sub};

use rslicer_primitives::glam::DVec2;
use rslicer_primitives::{Point, Vector};

use crate::exact::{Int, Wide, nested_root, root2, root3, root4};
use crate::site::Site;

/// Accepted error of a vertex near the input, in units: 10⁻¹⁴ m.
pub const TOLERANCE: f64 = 1e-6;

/// Accepted error of a vertex far away from the input, relative to its distance.
const FAR_TOLERANCE: f64 = 64.0 * f64::EPSILON;

#[derive(Clone, Copy, Debug)]
pub struct Circle {
    pub center: DVec2,
    /// Sweep position at which the circle is complete: its rightmost x.
    pub right: f64,
    /// Bound of the absolute error of `right`.
    pub error: f64,
}

impl Circle {
    /// `None` when the formula degenerated, which means that there is no finite circle.
    fn new(x: f64, y: f64, right: Approx, origin: Point) -> Option<Self> {
        let sum = right.v + f64::from(origin.x);
        let error = if right.v == 0.0 && right.e == 0.0 { 0.0 } else { (right.e + sum.abs()) * f64::EPSILON };
        let circle = Self { center: DVec2::new(x, y) + origin.as_f64(), right: sum, error };
        (circle.center.is_finite() && circle.right.is_finite()).then_some(circle)
    }

    /// From the results of an exact formula. With `base`, `right` is relative to that.
    fn from_exact([x, y, right]: [f64; 3], origin: Point, base: Option<i64>) -> Option<Self> {
        if base.is_some() {
            return Some(Self { center: DVec2::ZERO, right, error: 0.0 });
        }
        Self::new(x, y, Approx { v: right, e: 16.0 * right.abs() }, origin)
    }
}

/// A value with a bound of its absolute error, in units of half an ulp of 1.
#[derive(Clone, Copy, Debug)]
struct Approx {
    v: f64,
    e: f64,
}

impl Approx {
    /// An integer rounded to `f64`.
    fn rounded(v: i64) -> Self {
        let v = v as f64;
        Self { v, e: v.abs() }
    }

    /// An integer below 2⁵³ in magnitude.
    fn exact(v: i64) -> Self {
        Self { v: v as f64, e: 0.0 }
    }

    fn sqrt(self) -> Self {
        let v = self.v.sqrt();
        let inherited = if self.e == 0.0 { 0.0 } else { self.e / (2.0 * v) };
        Self { v, e: inherited + v }
    }

    fn is_accurate(self) -> bool {
        self.v.is_finite() && self.e * (0.5 * f64::EPSILON) <= TOLERANCE.max(self.v.abs() * FAR_TOLERANCE)
    }
}

impl Add for Approx {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        let v = self.v + o.v;
        Self { v, e: self.e + o.e + v.abs() }
    }
}

impl Sub for Approx {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        self + -o
    }
}

impl Neg for Approx {
    type Output = Self;
    fn neg(self) -> Self {
        Self { v: -self.v, e: self.e }
    }
}

impl Mul for Approx {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        let v = self.v * o.v;
        Self { v, e: self.v.abs() * o.e + o.v.abs() * self.e + v.abs() }
    }
}

impl Mul<f64> for Approx {
    type Output = Self;
    /// By a power of two.
    fn mul(self, k: f64) -> Self {
        Self { v: self.v * k, e: self.e * k.abs() }
    }
}

impl Div for Approx {
    type Output = Self;
    fn div(self, o: Self) -> Self {
        let v = self.v / o.v;
        Self { v, e: (self.e + v.abs() * o.e) / o.v.abs() + v.abs() }
    }
}

fn accurate(values: [Approx; 3]) -> bool {
    values.iter().all(|v| v.is_accurate())
}

/// Computes the circle that ends the arc of `s2` between those of `s1` and `s3`, if they converge.
pub fn circle(s1: &Site, s2: &Site, s3: &Site) -> Option<Circle> {
    let circle = tangent(s1, s2, s3, None)?;
    // The arc of a vertical segment exists only at the heights of the segment.
    let beside = |s: &Site| {
        s.is_segment() && s.is_vertical() && {
            let (low, high) = (f64::from(s.a.y.min(s.b.y)), f64::from(s.a.y.max(s.b.y)));
            circle.center.y < low - TOLERANCE || circle.center.y > high + TOLERANCE
        }
    };
    if beside(s1) || beside(s2) || beside(s3) {
        return None;
    }
    let has_segment = s1.is_segment() || s2.is_segment() || s3.is_segment();
    (!has_segment || touches_in_order(&circle, [s1, s2, s3])).then_some(circle)
}

/// Whether the circle touches the sites in the order of their arcs.
///
/// From the rightmost point of the circle, where the sweep line touches it, the arcs follow clockwise. An arc of a segment on
/// both sides of two others leads to the same circle twice, once in the wrong order.
fn touches_in_order(circle: &Circle, sites: [&Site; 3]) -> bool {
    let radius = circle.right - circle.center.x;
    let tolerance = 8.0 * TOLERANCE.max(circle.center.abs().max_element() * FAR_TOLERANCE) / radius;
    if tolerance.is_nan() || tolerance >= 0.1 {
        return true;
    }
    let [first, second, third] = sites.map(|s| {
        let to_a = s.a.as_f64() - circle.center;
        let touch = if s.is_segment() {
            let normal = s.direction().as_f64().perp();
            normal * (normal.dot(to_a) / normal.length_squared())
        } else {
            to_a
        };
        clockwise_turn(touch)
    });
    // Within the tolerance of the start, either end of the range is right.
    let follows = |other: f64| other <= tolerance || first <= other + tolerance;
    first >= 4.0 - tolerance || (follows(second) && follows(third))
}

/// A number from 0 to 4 that grows with the clockwise angle from the x axis.
fn clockwise_turn(d: DVec2) -> f64 {
    let s = d.y / (d.x.abs() + d.y.abs());
    if d.x < 0.0 {
        2.0 + s
    } else if d.y > 0.0 {
        4.0 - s
    } else {
        -s
    }
}

/// How far the circle reaches beyond `base`, with a relative error of a few ulps and the right sign.
pub fn right_beyond(s1: &Site, s2: &Site, s3: &Site, base: i64) -> f64 {
    tangent(s1, s2, s3, Some(base)).map_or(0.0, |c| c.right)
}

/// With `base`, computes only `right - base`, and always from integers.
fn tangent(s1: &Site, s2: &Site, s3: &Site, base: Option<i64>) -> Option<Circle> {
    match (s1.is_segment(), s2.is_segment(), s3.is_segment()) {
        (false, false, false) => ppp(s1, s2, s3, base),
        (false, false, true) => pps(s1, s2, s3, 3, base),
        (false, true, false) => pps(s1, s3, s2, 2, base),
        (true, false, false) => pps(s2, s3, s1, 1, base),
        (false, true, true) => pss(s1, s2, s3, 1, base),
        (true, false, true) => pss(s2, s1, s3, 2, base),
        (true, true, false) => pss(s3, s1, s2, 3, base),
        (true, true, true) => sss(s1, s2, s3, base),
    }
}

/// `base` as seen from the origin of a formula.
fn shift(base: Option<i64>, origin: Point) -> i64 {
    base.map_or(0, |b| b - i64::from(origin.x))
}

fn ppp(s1: &Site, s2: &Site, s3: &Site, base: Option<i64>) -> Option<Circle> {
    let (u, v, w) = (s1.a - s2.a, s3.a - s2.a, s3.a - s1.a);
    let cross = u.cross(v);
    if cross <= 0 {
        return None;
    }
    let (uu, vv) = (u.length_sq(), v.length_sq());
    let wide = |a: i64, b: i64, c: i64, d: i64| i128::from(a) * i128::from(b) - i128::from(c) * i128::from(d);
    let nx = wide(uu, v.y, vv, u.y);
    let ny = wide(vv, u.x, uu, v.x);
    let scale = 0.5 / cross as f64;
    let (x, y) = (nx as f64 * scale, ny as f64 * scale);
    let squares = [uu, vv, w.length_sq()];
    let product = squares[0] as f64 * squares[1] as f64 * squares[2] as f64;
    let radius = product.sqrt() * scale;
    let right = Approx { v: x + radius, e: 8.0 * (x.abs() + radius) };
    if base.is_none() && right.is_accurate() {
        return Circle::new(x, y, right, s2.a);
    }
    let [a, b, c] = squares.map(Int::from);
    let one = Int::from(1i64);
    let whole = Int::from(nx) - &Int::from(cross) * (2 * shift(base, s2.a));
    let right = root2([&one, &whole], [&(&(&a * &b) * &c), &one]).to_f64() * scale;
    Circle::from_exact([x, y, right], s2.a, base)
}

/// Two points `p`, `q` and a segment, which has place `segment_place` (1 to 3) among the three arcs.
fn pps(p: &Site, q: &Site, s: &Site, segment_place: u8, base: Option<i64>) -> Option<Circle> {
    let d = s.direction();
    let pq = q.a - p.a;
    if segment_place == 2 {
        // The arcs beside a segment that ends at both points never meet.
        if s.a == p.a && s.b == q.a {
            return None;
        }
    } else {
        let right_of_a = pq.cross(s.a - q.a) < 0;
        let right_of_b = pq.cross(s.b - q.a) < 0;
        let converges = match segment_place {
            1 if p.a.x >= q.a.x => right_of_a,
            3 if q.a.x >= p.a.x => right_of_b,
            _ => right_of_a || right_of_b,
        };
        if !converges {
            return None;
        }
    }
    // Heights of the points over the line of the segment, times its length.
    let heights = (d.cross(s.b - p.a), d.cross(s.b - q.a));
    if heights.0.signum() * heights.1.signum() < 0 {
        return None;
    }
    let (theta, hp, hq) = match (d.dot(pq), heights) {
        (theta, (hp, hq)) if hp < 0 || hq < 0 => (-theta, -hp, -hq),
        (theta, (hp, hq)) => (theta, hp, hq),
    };
    let slope = pq.cross(d);
    let sign = if segment_place == 2 { -1.0 } else { 1.0 };
    let along = {
        let (theta, hp, hq, slope) =
            (Approx::rounded(theta), Approx::rounded(hp), Approx::rounded(hq), Approx::rounded(slope));
        if slope.v == 0.0 {
            theta / (hp * 8.0) - hp / (theta * 2.0)
        } else {
            let square = slope * slope;
            let root = ((theta * theta + square) * (hp * hq)).sqrt();
            (root * sign + theta * (hp + hq) * 0.5) / square
        }
    };
    let x = Approx::exact(pq.x) * 0.5 + Approx::exact(pq.y) * along;
    let y = Approx::exact(pq.y) * 0.5 - Approx::exact(pq.x) * along;
    let length = Approx::rounded(d.length_sq()).sqrt();
    let to_a = s.a - p.a;
    // Distance from the center to the line: d × (center - a).
    let height = Approx::exact(d.x) * y - Approx::exact(d.y) * x - Approx::rounded(d.cross(to_a));
    let radius = Approx { v: height.v.abs(), e: height.e } / length;
    let right = x + radius;
    if base.is_none() && accurate([x, y, right]) {
        return Circle::new(x.v, y.v, right, p.a);
    }
    let result = pps_exact(d, pq, theta, hp, hq, slope, segment_place == 2, shift(base, p.a));
    Circle::from_exact(result, p.a, base)
}

#[allow(clippy::too_many_arguments)]
fn pps_exact(
    d: Vector,
    pq: Vector,
    theta: i64,
    hp: i64,
    hq: i64,
    slope: i64,
    negative_root: bool,
    shift: i64,
) -> [f64; 3] {
    let (theta, hp, hq, slope) = (Int::from(theta), Int::from(hp), Int::from(hq), Int::from(slope));
    let length_sq = Int::from(d.length_sq());
    let length = length_sq.to_wide().sqrt();
    let one = Int::from(1i64);
    let heights = &hp + &hq;
    let (nx, ny) = (pq.y, -pq.x);
    if slope.is_zero() {
        let numerator = &theta * &theta - &heights * &heights;
        let denominator = &theta * &heights;
        let x = &denominator * (2 * pq.x) + &numerator * nx;
        let y = &denominator * (2 * pq.y) + &numerator * ny;
        let r = &(&denominator * &heights) * 2 + &numerator * &theta;
        let scale = |w: Wide| w.div(denominator.to_wide()).to_f64() * 0.25;
        return [
            scale(x.to_wide()),
            scale(y.to_wide()),
            scale(root2([&(&x - &(&denominator * (4 * shift))), &r], [&length_sq, &one]).div(length)),
        ];
    }
    let square = &slope * &slope;
    let norm = &theta * &theta + &square;
    let determinant = &(&norm * &hp * &hq) * 4;
    let k = &theta * &heights;
    let sign = if negative_root { -1 } else { 1 };
    let x = [&square * pq.x + &k * nx, Int::from(sign * nx)];
    let y = [&square * pq.y + &k * ny, Int::from(sign * ny)];
    let r = [&heights * &norm, &theta * sign];
    let scale = |w: Wide| w.div(square.to_wide()).to_f64() * 0.5;
    let roots = [&one, &determinant];
    let right = &x[0] - &(&square * (2 * shift));
    let long = [&length_sq, &(&determinant * &length_sq)];
    [
        scale(root2([&x[0], &x[1]], roots)),
        scale(root2([&y[0], &y[1]], roots)),
        scale(root4([&right, &x[1], &r[0], &r[1]], [long[0], long[1], roots[0], roots[1]]).div(length)),
    ]
}

/// A point and two segments; the point has place `point_place` (1 to 3) among the three arcs.
fn pss(p: &Site, s: &Site, t: &Site, point_place: u8, base: Option<i64>) -> Option<Circle> {
    if s.index == t.index {
        return None;
    }
    if point_place == 2 {
        let diverge = match (s.reversed, t.reversed) {
            (false, true) => true,
            (true, false) => false,
            _ => (p.a - s.a).cross(t.b - p.a) >= 0,
        };
        if diverge {
            return None;
        }
    }
    // Both segments now lead around the circle: `s` arrives from `s.b`, `t` leaves from `t.a`.
    let (u, v) = (s.a - s.b, t.b - t.a);
    // Heights of the point over both lines, times the lengths of the segments.
    let hs = (s.a - p.a).cross(u);
    let ht = v.cross(t.b - p.a);
    if hs == 0 && ht == 0 {
        // The segments meet in the point.
        let right = Approx::exact(-shift(base, p.a));
        return match base {
            Some(_) => Circle::from_exact([0.0, 0.0, right.v], p.a, base),
            None => Circle::new(0.0, 0.0, right, p.a),
        };
    }
    let turn = v.cross(u);
    if turn != 0 && hs.signum() * ht.signum() < 0 {
        return None;
    }
    let sign = if point_place == 2 { 1.0 } else { -1.0 };
    let [ux, uy, vx, vy] = [u.x, u.y, v.x, v.y].map(Approx::exact);
    let approx = if turn == 0 {
        // Parallel: the center is on the middle line, `along` it from between the two ends.
        let (s0, t0) = (s.b - p.a, t.a - p.a);
        let square = Approx::rounded(u.length_sq());
        let (mx, my) = (Approx::exact(s0.x + t0.x) * 0.5, Approx::exact(s0.y + t0.y) * 0.5);
        let opposite = t0.cross(u);
        let root = (Approx::rounded(hs) * -Approx::rounded(opposite)).sqrt();
        let along = (root * sign - ux * mx - uy * my) / square;
        let (x, y) = (mx + ux * along, my + uy * along);
        let gap = Approx::rounded((t.a - s.b).cross(u));
        let radius = Approx { v: gap.v.abs(), e: gap.e } * 0.5 / square.sqrt();
        [x, y, x + radius]
    } else if hs == 0 || ht == 0 {
        touching_at(u, v, hs, ht)
    } else {
        let turn = Approx::rounded(turn);
        let (hs, ht) = (Approx::rounded(hs), Approx::rounded(ht));
        let (us, vs) = (Approx::rounded(u.length_sq()).sqrt(), Approx::rounded(v.length_sq()).sqrt());
        let a = opening(u, v);
        // The lines cross at (ix, iy); the center is on their bisector (bx, by).
        let (ix, iy) = ((vx * hs + ux * ht) / turn, (uy * ht + vy * hs) / turn);
        let (bx, by) = (ux * vs + vx * us, uy * vs + vy * us);
        let root = (a * hs * ht * 2.0).sqrt();
        let along = (root * sign - (ix * bx + iy * by)) / (a * a);
        let (x, y) = (ix + bx * along, iy + by * along);
        let radius = along * turn;
        [x, y, x + Approx { v: radius.v.abs(), e: radius.e }]
    };
    if base.is_none() && accurate(approx) {
        return Circle::new(approx[0].v, approx[1].v, approx[2], p.a);
    }
    let shift = shift(base, p.a);
    let result = if turn == 0 {
        parallel_exact(p, s, t, u, hs, point_place == 2, shift)
    } else {
        pss_exact(u, v, hs, ht, turn, point_place == 2, shift)
    };
    Circle::from_exact(result, p.a, base)
}

/// The product of the lengths of two vectors, plus their dot product. It is zero for opposite directions.
fn opening(u: Vector, v: Vector) -> Approx {
    let lengths = Approx::rounded(u.length_sq()).sqrt() * Approx::rounded(v.length_sq()).sqrt();
    let dot = Approx::rounded(u.dot(v));
    if dot.v >= 0.0 {
        return dot + lengths;
    }
    let turn = Approx::rounded(v.cross(u));
    turn * turn / (lengths - dot)
}

/// The circle of [`pss`] if the point is on the line of one segment, mostly because it is an end of it. The circle touches
/// that line in the point.
///
/// The general formula goes by way of the crossing of the lines, which is far away where an outline is almost straight.
fn touching_at(u: Vector, v: Vector, hs: i64, ht: i64) -> [Approx; 3] {
    let (line, height) = if hs == 0 { (u, ht) } else { (v, -hs) };
    let along = Approx::rounded(height) / opening(u, v);
    let across = line.perp();
    let radius = along * Approx::rounded(line.length_sq()).sqrt();
    let (x, y) = (Approx::exact(across.x) * along, Approx::exact(across.y) * along);
    [x, y, x + Approx { v: radius.v.abs(), e: radius.e }]
}

fn parallel_exact(
    p: &Site,
    s: &Site,
    t: &Site,
    u: Vector,
    hs: i64,
    positive_root: bool,
    shift: i64,
) -> [f64; 3] {
    let (s0, t0) = (s.b - p.a, t.a - p.a);
    let one = Int::from(1i64);
    let square = Int::from(u.length_sq());
    let product = &Int::from(hs) * -t0.cross(u);
    let sign = if positive_root { 2 } else { -2 };
    // Twice the middle point, projected across the direction of the lines.
    let across = Int::from(u.perp().dot(s0)) + Int::from(u.perp().dot(t0));
    let (x, y) = (&across * -u.y, &across * u.x);
    let gap = Int::from((t.a - s.b).cross(u).abs());
    let scale = |w: Wide| w.div(square.to_wide()).to_f64() * 0.5;
    let (rx, ry) = (Int::from(sign * u.x), Int::from(sign * u.y));
    [
        scale(root2([&rx, &x], [&product, &one])),
        scale(root2([&ry, &y], [&product, &one])),
        scale(root3([&rx, &(&x - &(&square * (2 * shift))), &gap], [&product, &one, &square])),
    ]
}

fn pss_exact(u: Vector, v: Vector, hs: i64, ht: i64, turn: i64, positive_root: bool, shift: i64) -> [f64; 3] {
    let (hs, ht) = (Int::from(hs), Int::from(ht));
    // The crossing of the lines, times `turn`.
    let ix = &hs * v.x + &ht * u.x;
    let iy = &hs * v.y + &ht * u.y;
    let square = &ix * &ix + &iy * &iy;
    let along_u = &ix * u.x + &iy * u.y;
    let along_v = &ix * v.x + &iy * v.y;
    let across_u = &iy * u.x - &ix * u.y;
    let across_v = &iy * v.x - &ix * v.y;
    let sign = if positive_root == (turn < 0) { 1 } else { -1 };
    let zero = Int::from(0i64);
    let (uu, vv) = (Int::from(u.length_sq()), Int::from(v.length_sq()));
    let roots = [&uu, &vv, &Int::from(u.dot(v)), &(&(&across_u * &across_v) * -2)];
    let sum = |a: &Int, b: &Int, c: &Int, d: &Int| nested_root([a, b, c, d], roots);
    let common = sum(&-along_v.clone(), &-along_u.clone(), &Int::from(sign), &zero);
    let turn = Int::from(turn);
    let denominator = common * turn.to_wide();
    let x = [&square * v.x - &ix * &along_v, &square * u.x - &ix * &along_u, &ix * sign];
    let y = [&square * v.y - &iy * &along_v, &square * u.y - &iy * &along_u, &iy * sign];
    let radius = &turn * &square;
    let radius = if common.signum() < 0 { -radius } else { radius };
    let back = &turn * shift;
    let right = [&x[0] + &(&back * &along_v), &x[1] + &(&back * &along_u), &x[2] - &(&back * sign)];
    [
        sum(&x[0], &x[1], &x[2], &zero),
        sum(&y[0], &y[1], &y[2], &zero),
        sum(&right[0], &right[1], &right[2], &radius),
    ]
    .map(|w| w.div(denominator).to_f64())
}

fn sss(s1: &Site, s2: &Site, s3: &Site, base: Option<i64>) -> Option<Circle> {
    if s1.index == s2.index || s2.index == s3.index {
        return None;
    }
    // An end shared with a neighbor makes the best origin: it makes offsets vanish.
    let shared = |p| s1.has_end(p) || s3.has_end(p);
    let origin = if shared(s2.b) { s2.b } else { s2.a };
    let d = [s1, s2, s3].map(|s| s.direction());
    // Offsets of the lines from the origin, times the lengths of the segments.
    let c = [s1, s2, s3].map(|s| (s.a - origin).cross(s.b - origin));
    let turns = turns(d);
    // Two segments that meet in the origin.
    let corner = [0, 1, 2].into_iter().find(|&i| turns[i] != 0 && c[(i + 1) % 3] == 0 && c[(i + 2) % 3] == 0);
    if let Some(i) = corner.filter(|_| base.is_none()) {
        let approx = from_corner(d[(i + 1) % 3], d[(i + 2) % 3], d[i], c[i]);
        if accurate(approx) {
            return Circle::new(approx[0].v, approx[1].v, approx[2], origin);
        }
    }
    let [xs, ys] = weights(d, c);
    let lengths = d.map(|v| Approx::rounded(v.length_sq()).sqrt());
    let wide = |v: i128| Approx { v: v as f64, e: (v as f64).abs() };
    let weigh = |a: [Approx; 3]| a[0] * lengths[0] + a[1] * lengths[1] + a[2] * lengths[2];
    let denominator = weigh(turns.map(Approx::rounded));
    let x = weigh(xs.map(wide));
    let y = weigh(ys.map(wide));
    let radius = [0, 1, 2].map(|i| Approx::rounded(turns[i]) * Approx::rounded(c[i]));
    let radius = -(radius[0] + radius[1] + radius[2]);
    let approx = [x / denominator, y / denominator, (x + radius) / denominator];
    if base.is_none() && accurate(approx) {
        return Circle::new(approx[0].v, approx[1].v, approx[2], origin);
    }

    Circle::from_exact(sss_exact(d, c, shift(base, origin)), origin, base)
}

/// How each line turns to the next, for the two lines other than the one with that index.
fn turns(d: [Vector; 3]) -> [i64; 3] {
    [d[1].cross(d[2]), d[2].cross(d[0]), d[0].cross(d[1])]
}

/// What the length of each segment counts for x and y of the center.
fn weights(d: [Vector; 3], c: [i64; 3]) -> [[i128; 3]; 2] {
    let cross = |a: [i64; 3], i: usize| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        i128::from(a[j]) * i128::from(c[k]) - i128::from(a[k]) * i128::from(c[j])
    };
    [d.map(|v| v.x), d.map(|v| v.y)].map(|a| [0, 1, 2].map(|i| cross(a, i)))
}

fn sss_exact(d: [Vector; 3], c: [i64; 3], shift: i64) -> [f64; 3] {
    let squares = d.map(|v| Int::from(v.length_sq()));
    let squares = [&squares[0], &squares[1], &squares[2]];
    let one = Int::from(1i64);
    let sum = |a: &[Int; 3]| root3([&a[0], &a[1], &a[2]], squares);
    let turns = turns(d);
    let denominator = sum(&turns.map(Int::from));
    let [x, y] = weights(d, c).map(|a| a.map(Int::from));
    let radius = (0..3).fold(Int::from(0i64), |sum, i| sum - &Int::from(turns[i]) * &Int::from(c[i]));
    let beyond = [0, 1, 2].map(|i| &x[i] - &(&Int::from(turns[i]) * shift));
    let right =
        root4([&beyond[0], &beyond[1], &beyond[2], &radius], [squares[0], squares[1], squares[2], &one]);
    [sum(&x), sum(&y), right].map(|w| w.div(denominator).to_f64())
}

/// The circle of [`sss`] if the lines of `u` and `v` cross in the origin. `offset` is that of the third line, `w`.
///
/// The turn from `u` to `v` cancels out, so nothing gets lost where an outline is almost straight.
fn from_corner(u: Vector, v: Vector, w: Vector, offset: i64) -> [Approx; 3] {
    let length = |d: Vector| Approx::rounded(d.length_sq()).sqrt();
    let (lu, lv, lw) = (length(u), length(v), length(w));
    // The center is across from the direction halfway between both.
    let halfway = [(u.x, v.x), (u.y, v.y)].map(|(u, v)| Approx::exact(u) * lv + Approx::exact(v) * lu);
    let opening = opening(u, v);
    let (far, near) = (lw * opening, halfway[0] * Approx::exact(w.x) + halfway[1] * Approx::exact(w.y));
    let denominator = if near.v <= 0.0 {
        far - near
    } else {
        // The difference of the squares, for a third line in almost the same direction.
        let across = lu * Approx::rounded(v.cross(w)) + lv * Approx::rounded(u.cross(w));
        let turn = lw * Approx::rounded(u.cross(v));
        (across - turn) * (across + turn) / (far + near)
    };
    let along = Approx::rounded(offset) / denominator;
    let (x, y) = (-halfway[1] * along, halfway[0] * along);
    [x, y, x - opening * along]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vectors of all lengths. Every second one is almost parallel to the one before.
    fn directions() -> impl Iterator<Item = Vector> {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move |reach: i64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 1) as i64 % (2 * reach + 1) - reach
        };
        let mut last = Vector::new(1, 0);
        (0_u32..).map(move |i| {
            let reach = 10_i64.pow(2 + i / 2 % 6);
            last = if i % 2 == 0 {
                Vector::new(next(reach), next(reach))
            } else {
                Vector::new(last.x + next(3), last.y + next(3))
            };
            last
        })
    }

    /// Whether the numbers are as near to the exact ones as they claim.
    fn assert_near(approx: [Approx; 3], exact: [f64; 3], input: impl std::fmt::Debug) {
        for (a, e) in approx.iter().zip(exact) {
            let bound = (a.e + 32.0 * e.abs()) * f64::EPSILON;
            assert!((a.v - e).abs() <= bound, "{approx:?} instead of {exact:?} for {input:?}");
        }
    }

    #[test]
    fn a_point_on_a_line_rarely_needs_the_exact_formula() {
        let mut all = directions();
        let mut next = || all.next().unwrap();
        let (mut count, mut good) = (0, 0);
        for _ in 0..20_000 {
            let (u, v, to_line) = (next(), next(), next());
            let (turn, height) = (v.cross(u), v.cross(to_line));
            if turn == 0 || height == 0 {
                continue;
            }
            for (hs, ht) in [(0, height), (u.cross(to_line), 0)] {
                let approx = touching_at(u, v, hs, ht);
                assert_near(approx, pss_exact(u, v, hs, ht, turn, false, 0), (u, v, hs, ht));
                count += 1;
                good += usize::from(accurate(approx));
            }
        }
        assert!(good * 100 > count * 95, "{good} of {count}");
    }

    #[test]
    fn two_segments_that_meet_rarely_need_the_exact_formula() {
        let mut all = directions();
        let mut next = || all.next().unwrap();
        let (mut count, mut good) = (0, 0);
        for _ in 0..20_000 {
            let (u, v, w, to_line) = (next(), next(), next(), next());
            let offset = to_line.cross(w);
            if u.cross(v) == 0 || w == Vector::new(0, 0) || offset == 0 {
                continue;
            }
            let approx = from_corner(u, v, w, offset);
            let exact = sss_exact([u, v, w], [0, 0, offset], 0);
            if approx.iter().all(|a| a.v.is_finite()) && exact.iter().all(|e| e.is_finite()) {
                assert_near(approx, exact, (u, v, w, offset));
            }
            count += 1;
            good += usize::from(accurate(approx));
        }
        assert!(good * 100 > count * 95, "{good} of {count}");
    }
}
