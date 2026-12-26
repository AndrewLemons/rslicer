//! Where the tower may stand, and how to get to it.

use rslicer_geometry::{
    Area, AreaOps, MultiPolygon, Point, Polygon, Rotation, Segment, UNITS_PER_MM, Vector, convex_hull,
};

use super::Shape;

/// Distance in mm that the nozzle keeps from the tower on its way around it.
const CLEARANCE: f64 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlaceError {
    #[error("the prime tower is not on the plate")]
    OffBed,
    #[error("the prime tower is too close to something else")]
    Blocked,
}

/// Shifts that keep convex `outer` around `inner`.
fn shifts_within(inner: &Polygon, outer: &Polygon) -> MultiPolygon {
    let shifted = |v: Point| outer.iter().map(|p| *p - (v - Point::ZERO)).collect::<Polygon>();
    let mut corners = inner.iter().map(|v| shifted(*v));
    let mut out = corners.next().unwrap_or_default().merged();
    for corner in corners {
        out = out.intersection(&corner);
    }
    out
}

/// Shifts that make two shapes touch, if both are convex.
fn shifts_onto(moved: &Polygon, obstacle: &Polygon) -> Polygon {
    convex_hull(obstacle.iter().flat_map(|o| moved.iter().map(|m| Point::ZERO + (*o - *m))))
}

impl Shape {
    /// Checks the tower with its brim against the area that all nozzles reach, and areas that are taken.
    // Orca: Print.cpp::Print::validate, GCode.cpp::check_wipe_tower_in_bed
    pub fn check(&self, bed: &Polygon, taken: &impl Area) -> Result<(), PlaceError> {
        if bed.len() >= 3 && !self.footprint.difference(&bed.snug()).is_empty() {
            return Err(PlaceError::OffBed);
        }
        if self.footprint.overlaps(taken) { Err(PlaceError::Blocked) } else { Ok(()) }
    }

    /// The shortest shift to a place on the bed that is `gap` mm away from everything that is taken. Bed and
    /// obstacles count as convex.
    // Orca: Print.cpp::nearest_clear_wipe_tower_anchor, WipeTower.cpp::WipeTower::move_box_inside_polygon
    pub fn shift_to_clear(&self, bed: &Polygon, taken: &impl Area, gap: f64) -> Option<Vector> {
        let own = convex_hull(self.footprint.iter().copied());
        let bed = convex_hull(bed.iter().copied());
        let mut allowed = shifts_within(&own, &bed);
        let blocked: Vec<Polygon> = taken
            .outlines()
            .filter(|o| o.is_ccw())
            .map(|o| convex_hull(o.offset(gap * UNITS_PER_MM).points().iter().copied()))
            .map(|o| shifts_onto(&own, &o))
            .collect();
        if !blocked.is_empty() {
            allowed = allowed.difference(&blocked);
        }
        if allowed.iter().any(|a| a.contains(Point::ZERO)) {
            return Some(Vector::ZERO);
        }
        let closest = allowed.iter().filter_map(|a| a.closest_point(Point::ZERO));
        closest.min_by_key(|p| (*p - Point::ZERO).length_sq()).map(|p| p - Point::ZERO)
    }

    /// Points on the way from outside the tower to a point in it, so that the nozzle comes in from the nearer side in
    /// X without crossing the rest. That is where the walls have gaps. Empty if the nozzle is there already, or if there
    /// is no room around the tower.
    // Orca: GCode.cpp::WipeTowerIntegration::generate_path_to_wipe_tower
    pub fn way_in(&self, from: Point, to: Point, bed: &Polygon) -> Vec<Point> {
        let turn = Rotation::new(self.rotation);
        let into = |p: Point| Point::from_f64(turn.inverse().apply(p.as_f64()));
        let back = |p: Point| Point::from_f64(turn.apply(p.as_f64()));
        let around = rslicer_geometry::Rect::from_points(self.outline.iter().map(|p| into(*p)));
        let around = around.inflated(CLEARANCE * UNITS_PER_MM);
        let corners = around.corners();
        let (from, to) = (into(from), into(to));
        let has_room = bed.len() < 3 || corners.iter().all(|c| bed.contains(back(*c)));
        if around.contains(from) || !has_room {
            return vec![];
        }
        let is_left = to.x < around.center().x;
        let gate = Point::new(if is_left { around.min.x } else { around.max.x }, to.y);
        let inside = around.inflated(-1.0);
        let is_free = |a: Point, b: Point| Segment { a, b }.clipped(inside).is_none();
        // Corners from the gate on, in both directions.
        let nearest = |up: bool| {
            let x = |left: bool| if left { around.min.x } else { around.max.x };
            let y = |up: bool| if up { around.max.y } else { around.min.y };
            [Point::new(x(is_left), y(up)), Point::new(x(!is_left), y(up)), Point::new(x(!is_left), y(!up))]
        };
        let path = |up: bool| {
            let mut path = vec![gate];
            for corner in nearest(up) {
                if is_free(from, path[path.len() - 1]) {
                    break;
                }
                path.push(corner);
            }
            path.reverse();
            path
        };
        let length = |path: &[Point]| {
            let steps = path.windows(2).map(|w| w[0].distance(w[1])).sum::<f64>();
            steps + path.first().map_or(0.0, |p| p.distance(from))
        };
        let [up, down] = [true, false].map(path);
        let path = if length(&up) <= length(&down) { up } else { down };
        path.into_iter().map(back).collect()
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::glam::DVec2;
    use rslicer_geometry::mm_to_units;

    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Polygon {
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        corners.into_iter().map(|c| Point::from_mm(DVec2::from(c))).collect()
    }

    fn shape(x: f64, y: f64, rotation: f64) -> Shape {
        let footprint = rect(x, y, x + 10.0, y + 10.0);
        Shape { outline: footprint.clone(), footprint, rotation, ..Shape::default() }
    }

    fn mm(v: Vector) -> [f64; 2] {
        v.to_mm().to_array().map(|v| (v * 100.0).round() / 100.0)
    }

    #[test]
    fn finds_the_nearest_free_place() {
        // Orca: test_wipe_tower.cpp, nearest_clear_wipe_tower_anchor
        let bed = rect(0.0, 0.0, 100.0, 100.0);
        let strip = rect(40.0, 0.0, 60.0, 100.0);
        let none: [Polygon; 0] = [];
        let tower = shape(42.0, 50.0, 0.0);
        assert_eq!(tower.check(&bed, &strip), Err(PlaceError::Blocked));
        assert_eq!(mm(tower.shift_to_clear(&bed, &strip, 0.0).unwrap()), [-12.0, 0.0]);
        assert_eq!(mm(tower.shift_to_clear(&bed, &strip, 1.0).unwrap()), [-13.0, 0.0]);
        assert_eq!(tower.shift_to_clear(&bed, &none, 0.0), Some(Vector::ZERO));
        assert_eq!(tower.check(&bed, &none), Ok(()));
        let outside = shape(95.0, -20.0, 0.0);
        assert_eq!(outside.check(&bed, &none), Err(PlaceError::OffBed));
        assert_eq!(mm(outside.shift_to_clear(&bed, &none, 0.0).unwrap()), [-5.0, 20.0]);
        assert_eq!(tower.shift_to_clear(&bed, &bed, 0.0), None);
        assert_eq!(tower.shift_to_clear(&rect(0.0, 0.0, 5.0, 5.0), &none, 0.0), None);
    }

    #[test]
    fn goes_around_the_tower() {
        let bed = rect(0.0, 0.0, 100.0, 100.0);
        let at = |x: f64, y: f64| Point::new(mm_to_units(x), mm_to_units(y));
        let tower = shape(40.0, 40.0, 0.0);
        let to = at(41.0, 45.0);
        assert_eq!(tower.way_in(at(10.0, 45.0), to, &bed), [at(38.0, 45.0)]);
        let way = tower.way_in(at(90.0, 43.0), to, &bed);
        assert_eq!(way, [at(52.0, 38.0), at(38.0, 38.0), at(38.0, 45.0)]);
        assert!(tower.way_in(at(45.0, 45.0), to, &bed).is_empty());
        assert!(shape(0.0, 40.0, 0.0).way_in(at(90.0, 43.0), at(1.0, 45.0), &bed).is_empty());
        // The side is that of the tower if it is turned.
        let turned = shape(40.0, 40.0, std::f64::consts::FRAC_PI_2);
        let way = turned.way_in(at(45.0, 10.0), at(45.0, 41.0), &bed);
        assert_eq!(way, [at(45.0, 38.0)]);
    }
}
