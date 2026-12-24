use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

use bytemuck::{Pod, Zeroable};
use glam::DVec2;

use crate::units::{Coord, MM_PER_UNIT, UNITS_PER_MM, round_to_coord};

/// A position in the plane, in units of 10 nm. Orders by x, then y.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(C)]
pub struct Point {
    pub x: Coord,
    pub y: Coord,
}

/// A displacement between points, wide enough that dot and cross products are exact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Vector {
    pub x: i64,
    pub y: i64,
}

/// A rotation with its sine and cosine worked out once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rotation {
    pub cos: f64,
    pub sin: f64,
}

impl Point {
    pub const ZERO: Self = Self::new(0, 0);

    #[inline]
    pub const fn new(x: Coord, y: Coord) -> Self {
        Self { x, y }
    }

    /// Rounds a position given in units.
    #[inline]
    pub fn from_f64(units: DVec2) -> Self {
        Self::new(round_to_coord(units.x), round_to_coord(units.y))
    }

    #[inline]
    pub fn from_mm(mm: DVec2) -> Self {
        Self::from_f64(mm * UNITS_PER_MM)
    }

    /// The position in units.
    #[inline]
    pub fn as_f64(self) -> DVec2 {
        DVec2::new(self.x.into(), self.y.into())
    }

    #[inline]
    pub fn to_mm(self) -> DVec2 {
        self.as_f64() / UNITS_PER_MM
    }

    /// The vector from the origin.
    #[inline]
    pub const fn to_vector(self) -> Vector {
        Vector::new(self.x as i64, self.y as i64)
    }

    #[inline]
    pub fn distance(self, other: Self) -> f64 {
        (self - other).length()
    }

    #[inline]
    pub fn distance_sq(self, other: Self) -> i64 {
        (self - other).length_sq()
    }

    #[inline]
    pub const fn midpoint(self, other: Self) -> Self {
        Self::new(self.x.midpoint(other.x), self.y.midpoint(other.y))
    }

    /// The point at fraction `t` of the way to `other`.
    #[inline]
    pub fn lerp(self, other: Self, t: f64) -> Self {
        Self::from_f64(self.as_f64() + (other - self).as_f64() * t)
    }

    /// Rotates about the origin.
    #[inline]
    pub fn rotated(self, rotation: Rotation) -> Self {
        Self::from_f64(rotation.apply(self.as_f64()))
    }

    #[inline]
    pub fn rotated_around(self, rotation: Rotation, center: Self) -> Self {
        Self::from_f64(center.as_f64() + rotation.apply((self - center).as_f64()))
    }

    #[inline]
    pub fn min(self, other: Self) -> Self {
        Self::new(self.x.min(other.x), self.y.min(other.y))
    }

    #[inline]
    pub fn max(self, other: Self) -> Self {
        Self::new(self.x.max(other.x), self.y.max(other.y))
    }
}

impl From<[Coord; 2]> for Point {
    #[inline]
    fn from([x, y]: [Coord; 2]) -> Self {
        Self::new(x, y)
    }
}

impl From<(Coord, Coord)> for Point {
    #[inline]
    fn from((x, y): (Coord, Coord)) -> Self {
        Self::new(x, y)
    }
}

impl From<Point> for [Coord; 2] {
    #[inline]
    fn from(p: Point) -> Self {
        [p.x, p.y]
    }
}

impl Vector {
    pub const ZERO: Self = Self::new(0, 0);

    #[inline]
    pub const fn new(x: i64, y: i64) -> Self {
        Self { x, y }
    }

    /// Rounds a displacement given in units.
    #[inline]
    pub fn from_f64(units: DVec2) -> Self {
        Self::new(units.x.round() as i64, units.y.round() as i64)
    }

    #[inline]
    pub fn from_mm(mm: DVec2) -> Self {
        Self::from_f64(mm * UNITS_PER_MM)
    }

    #[inline]
    pub fn as_f64(self) -> DVec2 {
        DVec2::new(self.x as f64, self.y as f64)
    }

    #[inline]
    pub fn to_mm(self) -> DVec2 {
        self.as_f64() / UNITS_PER_MM
    }

    #[inline]
    pub const fn dot(self, other: Self) -> i64 {
        self.x * other.x + self.y * other.y
    }

    /// Positive when `other` points to the left of `self`.
    #[inline]
    pub const fn cross(self, other: Self) -> i64 {
        self.x * other.y - self.y * other.x
    }

    #[inline]
    pub const fn length_sq(self) -> i64 {
        self.dot(self)
    }

    #[inline]
    pub fn length(self) -> f64 {
        (self.length_sq() as f64).sqrt()
    }

    #[inline]
    pub fn length_mm(self) -> f64 {
        self.length() * MM_PER_UNIT
    }

    /// Turned by 90° counter-clockwise.
    #[inline]
    pub const fn perp(self) -> Self {
        Self::new(-self.y, self.x)
    }

    /// The unit vector, or zero for a zero vector.
    #[inline]
    pub fn normalized(self) -> DVec2 {
        self.as_f64().normalize_or_zero()
    }

    /// Same direction, given length in units.
    #[inline]
    pub fn with_length(self, length: f64) -> Self {
        Self::from_f64(self.normalized() * length)
    }

    /// Direction in radians, in (-π, π].
    #[inline]
    pub fn angle(self) -> f64 {
        (self.y as f64).atan2(self.x as f64)
    }

    /// Signed turn from `self` to `other` in radians, positive counter-clockwise, in (-π, π].
    #[inline]
    pub fn angle_to(self, other: Self) -> f64 {
        (self.cross(other) as f64).atan2(self.dot(other) as f64)
    }

    #[inline]
    pub const fn is_zero(self) -> bool {
        self.x == 0 && self.y == 0
    }
}

impl Rotation {
    pub const IDENTITY: Self = Self { cos: 1.0, sin: 0.0 };

    #[inline]
    pub fn new(radians: f64) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self { cos, sin }
    }

    #[inline]
    pub fn inverse(self) -> Self {
        Self { cos: self.cos, sin: -self.sin }
    }

    #[inline]
    pub fn apply(self, v: DVec2) -> DVec2 {
        DVec2::new(self.cos * v.x - self.sin * v.y, self.cos * v.y + self.sin * v.x)
    }
}

/// Narrows back to a coordinate. Leaving the i32 range is a logic error; saturate rather than wrap in release builds.
#[inline]
fn narrow(v: i64) -> Coord {
    debug_assert!(Coord::try_from(v).is_ok(), "coordinate {v} out of range");
    v.clamp(Coord::MIN as i64, Coord::MAX as i64) as Coord
}

impl Sub for Point {
    type Output = Vector;
    #[inline]
    fn sub(self, other: Self) -> Vector {
        Vector::new(self.x as i64 - other.x as i64, self.y as i64 - other.y as i64)
    }
}

impl Add<Vector> for Point {
    type Output = Self;
    #[inline]
    fn add(self, v: Vector) -> Self {
        Self::new(narrow(self.x as i64 + v.x), narrow(self.y as i64 + v.y))
    }
}

impl Sub<Vector> for Point {
    type Output = Self;
    #[inline]
    fn sub(self, v: Vector) -> Self {
        self + -v
    }
}

impl AddAssign<Vector> for Point {
    #[inline]
    fn add_assign(&mut self, v: Vector) {
        *self = *self + v;
    }
}

impl SubAssign<Vector> for Point {
    #[inline]
    fn sub_assign(&mut self, v: Vector) {
        *self = *self - v;
    }
}

impl Add for Vector {
    type Output = Self;
    #[inline]
    fn add(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y)
    }
}

impl Sub for Vector {
    type Output = Self;
    #[inline]
    fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y)
    }
}

impl Neg for Vector {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y)
    }
}

impl Mul<i64> for Vector {
    type Output = Self;
    #[inline]
    fn mul(self, k: i64) -> Self {
        Self::new(self.x * k, self.y * k)
    }
}

impl Div<i64> for Vector {
    type Output = Self;
    #[inline]
    fn div(self, k: i64) -> Self {
        Self::new(self.x / k, self.y / k)
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

    use super::*;
    use crate::units::MAX_COORD;

    #[test]
    fn products_are_exact_at_the_coordinate_limit() {
        let v = Point::new(MAX_COORD, MAX_COORD) - Point::new(-MAX_COORD, -MAX_COORD);
        assert_eq!(v.length_sq(), 8_000_000_000_000_000_000);
        assert_eq!(v.cross(v.perp()), v.length_sq());
        assert_eq!(v.cross(Vector::new(v.x, v.y - 1)), -v.x);
    }

    #[test]
    fn rotates_about_a_center() {
        let quarter = Rotation::new(FRAC_PI_2);
        assert_eq!(Point::new(10, 0).rotated(quarter), Point::new(0, 10));
        assert_eq!(Point::new(30, 20).rotated_around(quarter, Point::new(20, 20)), Point::new(20, 30));
    }

    #[test]
    fn measures_angles() {
        let v = Vector::new(100, 0);
        assert!((v.angle_to(Vector::new(5, 5)) - FRAC_PI_4).abs() < 1e-12);
        assert!((v.angle_to(Vector::new(5, -5)) + FRAC_PI_4).abs() < 1e-12);
        assert_eq!(Vector::new(-1, 0).angle(), PI);
    }

    #[test]
    fn lerp_hits_both_ends() {
        let (a, b) = (Point::new(-7, 3), Point::new(1_000_003, -99));
        assert_eq!(a.lerp(b, 0.0), a);
        assert_eq!(a.lerp(b, 1.0), b);
    }
}
