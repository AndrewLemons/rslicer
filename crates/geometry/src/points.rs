use crate::{Coord, Point, Rect, Rotation, Vector, round_to_coord};

/// In-place transforms shared by every point container.
pub trait PointsExt {
    fn bounds(&self) -> Rect;
    /// Bounds after rotating about the origin, without building the rotated points.
    fn bounds_rotated(&self, rotation: Rotation) -> Rect;
    fn translate(&mut self, by: Vector);
    fn rotate(&mut self, rotation: Rotation);
    fn rotate_around(&mut self, rotation: Rotation, center: Point);
    /// Scales about the origin. A negative product of the factors flips the orientation of rings.
    fn scale(&mut self, x: f64, y: f64);
    /// Mirrors about the vertical line at `x`. This flips the orientation of rings.
    fn mirror_x(&mut self, x: Coord);
}

impl PointsExt for [Point] {
    fn bounds(&self) -> Rect {
        Rect::from_points(self.iter().copied())
    }

    fn bounds_rotated(&self, rotation: Rotation) -> Rect {
        Rect::from_points(self.iter().map(|p| p.rotated(rotation)))
    }

    fn translate(&mut self, by: Vector) {
        self.iter_mut().for_each(|p| *p += by);
    }

    fn rotate(&mut self, rotation: Rotation) {
        self.iter_mut().for_each(|p| *p = p.rotated(rotation));
    }

    fn rotate_around(&mut self, rotation: Rotation, center: Point) {
        self.iter_mut().for_each(|p| *p = p.rotated_around(rotation, center));
    }

    fn scale(&mut self, x: f64, y: f64) {
        self.iter_mut()
            .for_each(|p| *p = Point::new(round_to_coord(p.x as f64 * x), round_to_coord(p.y as f64 * y)));
    }

    fn mirror_x(&mut self, x: Coord) {
        let twice = 2 * x as i64;
        self.iter_mut().for_each(|p| p.x = round_to_coord((twice - p.x as i64) as f64));
    }
}
