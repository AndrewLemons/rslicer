use glam::{DAffine3, DVec2, DVec3, Vec2, Vec3};

/// Component-wise operations an [`Aabb`] needs from its corner type.
pub trait Corner: Copy + PartialEq + std::ops::Sub<Output = Self> + std::ops::Add<Output = Self> {
    const INFINITY: Self;
    const NEG_INFINITY: Self;
    fn min(self, other: Self) -> Self;
    fn max(self, other: Self) -> Self;
    /// `self <= other` in every component.
    fn le(self, other: Self) -> bool;
    fn half(self) -> Self;
    fn splat(v: f64) -> Self;
}

macro_rules! impl_corner {
    ($($t:ty: $scalar:ty),*) => {$(
        impl Corner for $t {
            const INFINITY: Self = <$t>::INFINITY;
            const NEG_INFINITY: Self = <$t>::NEG_INFINITY;
            #[inline]
            fn min(self, other: Self) -> Self { <$t>::min(self, other) }
            #[inline]
            fn max(self, other: Self) -> Self { <$t>::max(self, other) }
            #[inline]
            fn le(self, other: Self) -> bool { self.cmple(other).all() }
            #[inline]
            fn half(self) -> Self { self * 0.5 }
            #[inline]
            fn splat(v: f64) -> Self { <$t>::splat(v as $scalar) }
        }
    )*};
}
impl_corner!(Vec2: f32, Vec3: f32, DVec2: f64, DVec3: f64);

/// A floating-point box in 2D or 3D, normally in millimetres. Like [`crate::Rect`], the empty box is inverted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb<V> {
    pub min: V,
    pub max: V,
}

impl<V: Corner> Aabb<V> {
    pub const EMPTY: Self = Self { min: V::INFINITY, max: V::NEG_INFINITY };

    pub fn new(a: V, b: V) -> Self {
        Self { min: a.min(b), max: a.max(b) }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        !self.min.le(self.max)
    }

    #[must_use]
    #[inline]
    pub fn including(self, p: V) -> Self {
        Self { min: self.min.min(p), max: self.max.max(p) }
    }

    #[must_use]
    #[inline]
    pub fn union(self, other: Self) -> Self {
        Self { min: self.min.min(other.min), max: self.max.max(other.max) }
    }

    /// Edge lengths; zero when empty.
    pub fn size(&self) -> V {
        if self.is_empty() { V::splat(0.0) } else { self.max - self.min }
    }

    pub fn center(&self) -> V {
        (self.min + self.max).half()
    }

    #[must_use]
    pub fn inflated(self, by: f64) -> Self {
        let by = V::splat(by);
        Self { min: self.min - by, max: self.max + by }
    }

    #[inline]
    pub fn contains(&self, p: V) -> bool {
        self.min.le(p) && p.le(self.max)
    }

    pub fn contains_box(&self, other: &Self) -> bool {
        other.is_empty() || (self.contains(other.min) && self.contains(other.max))
    }

    /// Whether the boxes share a point, borders included.
    #[inline]
    pub fn intersects(&self, other: &Self) -> bool {
        self.min.le(other.max) && other.min.le(self.max)
    }
}

impl Aabb<DVec3> {
    /// Bounds of the transformed box.
    pub fn transformed(self, by: &DAffine3) -> Self {
        if self.is_empty() {
            return self;
        }
        let half = (self.max - self.min) * 0.5;
        let m = by.matrix3;
        let reach = m.x_axis.abs() * half.x + m.y_axis.abs() * half.y + m.z_axis.abs() * half.z;
        let center = by.transform_point3(self.center());
        Self { min: center - reach, max: center + reach }
    }
}

impl<V: Corner> Default for Aabb<V> {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<V: Corner> FromIterator<V> for Aabb<V> {
    fn from_iter<I: IntoIterator<Item = V>>(points: I) -> Self {
        points.into_iter().fold(Self::EMPTY, Self::including)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_union() {
        let b: Aabb<Vec3> = [Vec3::ZERO, Vec3::new(1.0, 2.0, 3.0)].into_iter().collect();
        assert_eq!(Aabb::EMPTY.union(b), b);
        assert!(Aabb::<Vec3>::EMPTY.is_empty() && !Aabb::EMPTY.intersects(&b));
        assert_eq!(Aabb::<DVec2>::EMPTY.size(), DVec2::ZERO);
        assert!(b.contains(b.center()) && b.inflated(1.0).contains_box(&b));
    }

    #[test]
    fn transformed_box_bounds_its_corners() {
        let b = Aabb::new(DVec3::new(-1.0, 0.0, 2.0), DVec3::new(3.0, 1.0, 5.0));
        let t = DAffine3::from_translation(DVec3::X)
            * DAffine3::from_rotation_z(0.7)
            * DAffine3::from_rotation_x(-2.0);
        let corners = (0..8).map(|i| {
            let pick = |bit: i32, lo: f64, hi: f64| if i & bit == 0 { lo } else { hi };
            t.transform_point3(DVec3::new(pick(1, -1.0, 3.0), pick(2, 0.0, 1.0), pick(4, 2.0, 5.0)))
        });
        let expected: Aabb<DVec3> = corners.collect();
        let got = b.transformed(&t);
        assert!((got.min - expected.min).length() < 1e-12 && (got.max - expected.max).length() < 1e-12);
    }
}
