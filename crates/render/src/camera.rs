use glam::{Mat4, Vec2, Vec3, vec2, vec3};

use crate::Ray;

/// Axis-aligned bounds in millimetres.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub const EMPTY: Self = Self { min: Vec3::INFINITY, max: Vec3::NEG_INFINITY };

    pub fn new(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Self {
        points.into_iter().fold(Self::EMPTY, |b, p| Self { min: b.min.min(p), max: b.max.max(p) })
    }

    pub fn union(self, other: Self) -> Self {
        Self { min: self.min.min(other.min), max: self.max.max(other.max) }
    }

    pub fn is_empty(&self) -> bool {
        self.min.cmpgt(self.max).any()
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn size(&self) -> Vec3 {
        if self.is_empty() { Vec3::ZERO } else { self.max - self.min }
    }

    pub fn corners(&self) -> [Vec3; 8] {
        std::array::from_fn(|i| {
            let pick =
                |bit: usize, axis: usize| if i >> bit & 1 == 1 { self.max[axis] } else { self.min[axis] };
            vec3(pick(0, 0), pick(1, 1), pick(2, 2))
        })
    }

    pub fn transformed(&self, matrix: &Mat4) -> Self {
        if self.is_empty() {
            return *self;
        }
        Self::from_points(self.corners().map(|c| matrix.transform_point3(c)))
    }
}

/// Standard views, in Orca's order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Default,
    Top,
    Bottom,
    Front,
    Back,
    Left,
    Right,
}

impl View {
    /// Yaw and pitch in radians. Yaw 0 looks from +X; −90° looks from the front.
    fn angles(self) -> (f32, f32) {
        let (yaw, pitch): (f32, f32) = match self {
            View::Default => (-65.0, 32.0),
            View::Top => (-90.0, 90.0),
            View::Bottom => (-90.0, -90.0),
            View::Front => (-90.0, 0.0),
            View::Back => (90.0, 0.0),
            View::Left => (180.0, 0.0),
            View::Right => (0.0, 0.0),
        };
        (yaw.to_radians(), pitch.to_radians())
    }
}

/// An orbit camera around `target`, Z up.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Camera {
    pub target: Vec3,
    /// Distance from the target, mm. Also sets the scale in orthographic mode.
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub orthographic: bool,
}

const FOV: f32 = 35.0;

impl Default for Camera {
    fn default() -> Self {
        let (yaw, pitch) = View::Default.angles();
        Self { target: Vec3::ZERO, distance: 500.0, yaw, pitch, orthographic: false }
    }
}

impl Camera {
    /// Unit vector from the target towards the eye.
    pub fn backward(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        vec3(cp * cy, cp * sy, sp)
    }

    pub fn right(&self) -> Vec3 {
        let (s, c) = self.yaw.sin_cos();
        vec3(-s, c, 0.0)
    }

    pub fn up(&self) -> Vec3 {
        self.backward().cross(self.right())
    }

    pub fn eye(&self) -> Vec3 {
        self.target + self.backward() * self.distance
    }

    fn view_matrix(&self) -> Mat4 {
        // Built from the basis rather than look_at, so looking straight down is not a special case.
        let (r, u, b, e) = (self.right(), self.up(), self.backward(), self.eye());
        Mat4::from_cols(
            vec3(r.x, u.x, b.x).extend(0.0),
            vec3(r.y, u.y, b.y).extend(0.0),
            vec3(r.z, u.z, b.z).extend(0.0),
            vec3(-r.dot(e), -u.dot(e), -b.dot(e)).extend(1.0),
        )
    }

    /// World to clip space with reversed depth (1 near, 0 far), which keeps precision over a whole print farm of plates.
    pub fn matrix(&self, aspect: f32) -> Mat4 {
        let half = (FOV * 0.5).to_radians().tan();
        let projection = if self.orthographic {
            let h = self.distance * half;
            let range = self.distance + 4000.0;
            let mut m = Mat4::from_scale(vec3(1.0 / (h * aspect), 1.0 / h, 0.5 / range));
            m.w_axis.z = 0.5 + 0.5 * self.distance / range;
            m
        } else {
            let near = (self.distance * 0.02).clamp(0.05, 20.0);
            Mat4::from_cols(
                vec3(1.0 / (half * aspect), 0.0, 0.0).extend(0.0),
                vec3(0.0, 1.0 / half, 0.0).extend(0.0),
                vec3(0.0, 0.0, 0.0).extend(-1.0),
                vec3(0.0, 0.0, near).extend(0.0),
            )
        };
        projection * self.view_matrix()
    }

    /// Millimetres covered by one point of a viewport `height` points tall, at `at`.
    pub fn mm_per_point(&self, at: Vec3, height: f32) -> f32 {
        let half = (FOV * 0.5).to_radians().tan();
        let depth =
            if self.orthographic { self.distance } else { (self.eye() - at).dot(self.backward()).max(0.01) };
        2.0 * half * depth / height.max(1.0)
    }

    /// World position to a point in a viewport of `size`, origin top left. `None` behind the eye.
    pub fn project(&self, world: Vec3, size: Vec2) -> Option<Vec2> {
        let clip = self.matrix(size.x / size.y) * world.extend(1.0);
        (clip.w > 1e-4).then(|| {
            let ndc = vec2(clip.x, clip.y) / clip.w;
            vec2((ndc.x * 0.5 + 0.5) * size.x, (0.5 - ndc.y * 0.5) * size.y)
        })
    }

    /// The ray through point `at` of a viewport of `size`.
    pub fn ray(&self, at: Vec2, size: Vec2) -> Ray {
        let half = (FOV * 0.5).to_radians().tan();
        let ndc =
            vec2(at.x / size.x * 2.0 - 1.0, 1.0 - at.y / size.y * 2.0) * vec2(size.x / size.y, 1.0) * half;
        let across = self.right() * ndc.x + self.up() * ndc.y;
        if self.orthographic {
            let origin = self.eye() + across * self.distance + self.backward() * 4000.0;
            Ray { origin, direction: -self.backward() }
        } else {
            Ray { origin: self.eye(), direction: (across - self.backward()).normalize() }
        }
    }

    /// Turns by a drag of `delta` points.
    pub fn orbit(&mut self, delta: Vec2) {
        self.yaw = (self.yaw - delta.x * 0.008).rem_euclid(std::f32::consts::TAU);
        self.pitch =
            (self.pitch + delta.y * 0.008).clamp(-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
    }

    /// Moves so that the target plane follows a drag of `delta` points.
    pub fn pan(&mut self, delta: Vec2, height: f32) {
        let scale = self.mm_per_point(self.target, height);
        self.target += (self.up() * delta.y - self.right() * delta.x) * scale;
    }

    /// Zooms by `factor` (above 1 is closer), keeping whatever is under `at` in place.
    pub fn zoom(&mut self, factor: f32, at: Vec2, size: Vec2) {
        let anchor = |camera: &Self| {
            let ray = camera.ray(at, size);
            let t =
                (camera.target - ray.origin).dot(camera.backward()) / ray.direction.dot(camera.backward());
            ray.origin + ray.direction * t
        };
        let before = anchor(self);
        self.distance = (self.distance / factor).clamp(2.0, 6000.0);
        self.target += before - anchor(self);
    }

    pub fn look(&mut self, view: View) {
        (self.yaw, self.pitch) = view.angles();
    }

    /// Centres on `bounds` and backs off until they fit, with some air.
    pub fn fit(&mut self, bounds: &Aabb, aspect: f32) {
        if bounds.is_empty() {
            return;
        }
        self.target = bounds.center();
        let half = (FOV * 0.5).to_radians().tan();
        let (r, u, b) = (self.right(), self.up(), self.backward());
        // Exact for each corner, so long thin parts fill the view as well as cubes do.
        self.distance = bounds
            .corners()
            .iter()
            .map(|&corner| {
                let d = corner - self.target;
                let across = (d.dot(r).abs() / (half * aspect)).max(d.dot(u).abs() / half);
                across * 1.12 + if self.orthographic { 0.0 } else { d.dot(b) }
            })
            .fold(10.0, f32::max);
    }

    fn lerp(&self, to: &Self, t: f32) -> Self {
        let turn = (to.yaw - self.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        Self {
            target: self.target.lerp(to.target, t),
            distance: self.distance * (to.distance / self.distance).powf(t),
            yaw: self.yaw + turn * t,
            pitch: self.pitch + (to.pitch - self.pitch) * t,
            orthographic: to.orthographic,
        }
    }
}

/// Moves a camera smoothly to a new place. Any direct manipulation should cancel it.
#[derive(Clone, Copy, Debug, Default)]
pub struct CameraMotion {
    flight: Option<(Camera, Camera, f32)>,
}

impl CameraMotion {
    const SECONDS: f32 = 0.22;

    pub fn fly(&mut self, camera: &mut Camera, to: Camera, animate: bool) {
        if animate {
            self.flight = Some((*camera, to, 0.0));
        } else {
            *camera = to;
            self.flight = None;
        }
    }

    pub fn cancel(&mut self) {
        self.flight = None;
    }

    pub fn is_flying(&self) -> bool {
        self.flight.is_some()
    }

    /// Advances by `dt` seconds. Returns true while moving.
    pub fn advance(&mut self, camera: &mut Camera, dt: f32) -> bool {
        let Some((from, to, t)) = &mut self.flight else { return false };
        *t = (*t + dt / Self::SECONDS).min(1.0);
        let eased = 1.0 - (1.0 - *t).powi(3);
        *camera = if *t >= 1.0 { *to } else { from.lerp(to, eased) };
        if *t >= 1.0 {
            self.flight = None;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(800.0, 600.0);

    fn cameras() -> impl Iterator<Item = Camera> {
        [View::Default, View::Top, View::Bottom, View::Front, View::Left].into_iter().flat_map(|view| {
            [false, true].map(|orthographic| {
                let mut camera = Camera { orthographic, target: vec3(10.0, 20.0, 5.0), ..Camera::default() };
                camera.look(view);
                camera
            })
        })
    }

    #[test]
    fn rays_invert_projection() {
        for camera in cameras() {
            let world = camera.target + camera.right() * 30.0 + camera.up() * 20.0 + camera.backward() * 15.0;
            let ray = camera.ray(camera.project(world, SIZE).unwrap(), SIZE);
            let closest = ray.origin + ray.direction * (world - ray.origin).dot(ray.direction);
            assert!(closest.distance(world) < 0.05, "{camera:?}: {closest} vs {world}");
        }
    }

    #[test]
    fn zoom_keeps_the_point_under_the_cursor() {
        for mut camera in cameras() {
            let cursor = vec2(620.0, 180.0);
            let ray = camera.ray(cursor, SIZE);
            let t =
                (camera.target - ray.origin).dot(camera.backward()) / ray.direction.dot(camera.backward());
            let world = ray.origin + ray.direction * t;
            camera.zoom(2.5, cursor, SIZE);
            assert!(camera.project(world, SIZE).unwrap().distance(cursor) < 0.1);
        }
    }

    #[test]
    fn fit_shows_every_corner_and_wastes_little() {
        let bounds = Aabb::new(vec3(-90.0, 0.0, 0.0), vec3(130.0, 20.0, 60.0));
        for mut camera in cameras() {
            camera.fit(&bounds, SIZE.x / SIZE.y);
            let mut extent: f32 = 0.0;
            for corner in bounds.corners() {
                let ndc = camera.project(corner, SIZE).unwrap() / SIZE * 2.0 - 1.0;
                assert!(ndc.abs().max_element() <= 1.0, "{camera:?}: {ndc}");
                extent = extent.max(ndc.abs().max_element());
            }
            assert!(extent > 0.6, "{camera:?}: only {extent}");
        }
    }

    #[test]
    fn depth_decreases_with_distance() {
        for camera in cameras() {
            let depth = |back: f32| {
                let clip = camera.matrix(1.0) * (camera.target + camera.backward() * back).extend(1.0);
                clip.z / clip.w
            };
            assert!(depth(50.0) > depth(0.0) && depth(0.0) > depth(-500.0) && depth(-500.0) > 0.0);
            assert!(depth(50.0) < 1.0);
        }
    }

    #[test]
    fn flights_take_the_short_way_round() {
        let mut camera = Camera { yaw: 0.1, ..Camera::default() };
        let to = Camera { yaw: std::f32::consts::TAU - 0.1, ..camera };
        let mut motion = CameraMotion::default();
        motion.fly(&mut camera, to, true);
        motion.advance(&mut camera, 0.05);
        assert!(camera.yaw.abs() <= 0.1);
        while motion.advance(&mut camera, 0.05) {}
        assert_eq!(camera, to);
    }
}
