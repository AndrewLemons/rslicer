use glam::DVec2;

use crate::{Point, Ring};

/// Area and first and second moments of a region, in units. Rings add up with their sign, so holes subtract.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Moments {
    /// Moments are taken about this point to keep precision far from the origin of the plate.
    origin: DVec2,
    area: f64,
    first: DVec2,
    xx: f64,
    yy: f64,
    xy: f64,
}

impl Moments {
    pub fn of_ring(ring: &Ring) -> Self {
        Self::of_rings([ring])
    }

    pub fn of_rings<'a>(rings: impl IntoIterator<Item = &'a Ring>) -> Self {
        let mut rings = rings.into_iter().filter(|r| !r.is_empty()).peekable();
        let origin: Point = rings.peek().map_or(Point::ZERO, |r| r[0]);
        let mut m = Self { origin: origin.as_f64(), ..Self::default() };
        for edge in rings.flat_map(|r| r.segments()) {
            let (a, b) = ((edge.a - origin).as_f64(), (edge.b - origin).as_f64());
            let cross = a.perp_dot(b);
            m.area += cross / 2.0;
            m.first += (a + b) * (cross / 6.0);
            m.xx += cross * (a.x * a.x + a.x * b.x + b.x * b.x) / 12.0;
            m.yy += cross * (a.y * a.y + a.y * b.y + b.y * b.y) / 12.0;
            m.xy += cross * (2.0 * (a.x * a.y + b.x * b.y) + a.x * b.y + b.x * a.y) / 24.0;
        }
        m
    }

    /// Signed area in square units.
    pub fn area(&self) -> f64 {
        self.area
    }

    pub fn centroid(&self) -> Option<DVec2> {
        (self.area != 0.0).then(|| self.origin + self.first / self.area)
    }

    /// Covariance of position over the area: `(var x, var y, cov xy)`.
    pub fn covariance(&self) -> Option<(f64, f64, f64)> {
        (self.area != 0.0).then(|| {
            let mean = self.first / self.area;
            (
                self.xx / self.area - mean.x * mean.x,
                self.yy / self.area - mean.y * mean.y,
                self.xy / self.area - mean.x * mean.y,
            )
        })
    }

    /// Unit vectors along the longest and shortest extent, each with its standard deviation.
    // Orca: PrincipalComponents2D.cpp::compute_principal_components
    pub fn principal_axes(&self) -> Option<[(DVec2, f64); 2]> {
        let (xx, yy, xy) = self.covariance()?;
        let axis = DVec2::from_angle(0.5 * (2.0 * xy).atan2(xx - yy));
        let mean = (xx + yy) / 2.0;
        let spread = ((xx - yy) / 2.0).hypot(xy);
        Some([(axis, (mean + spread).max(0.0).sqrt()), (axis.perp(), (mean - spread).max(0.0).sqrt())])
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::FRAC_PI_6;

    use super::*;
    use crate::{Polygon, Rect, Rotation, points::PointsExt};

    #[test]
    fn rectangle_axes_follow_rotation() {
        let mut p = Polygon::from(Rect::new(Point::new(900_000, 0), Point::new(1_300_000, 100_000)));
        p.rotate(Rotation::new(FRAC_PI_6));
        let m = Moments::of_ring(&p);
        let [(long, long_dev), (_, short_dev)] = m.principal_axes().unwrap();
        assert!(long.perp_dot(DVec2::from_angle(FRAC_PI_6)).abs() < 1e-4);
        assert!((long_dev - 400_000.0 / 12f64.sqrt()).abs() < 1.0);
        assert!((short_dev - 100_000.0 / 12f64.sqrt()).abs() < 1.0);
    }

    #[test]
    fn holes_subtract() {
        let outer = Polygon::from(Rect::new(Point::ZERO, Point::new(100, 100)));
        let mut hole = Polygon::from(Rect::new(Point::new(50, 0), Point::new(100, 100)));
        hole.reverse();
        let m = Moments::of_rings([&*outer, &*hole]);
        assert_eq!(m.area(), 5000.0);
        assert!((m.centroid().unwrap() - DVec2::new(25.0, 50.0)).length() < 1e-9);
        assert_eq!(Moments::of_rings([]).centroid(), None);
    }
}
