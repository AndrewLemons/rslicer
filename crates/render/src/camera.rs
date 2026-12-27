use glam::{Mat4, Vec2, Vec3, vec2, vec3};

use crate::Ray;

/// Axis-aligned bounds in millimeters.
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
    /// Like the default one, but from below the plate.
    Beneath,
    Top,
    Bottom,
    Front,
    Back,
    Left,
    Right,
}

impl View {
    /// Yaw and pitch in radians. Yaw 0 looks from +X; −90° looks from the front.
    pub(crate) fn angles(self) -> (f32, f32) {
        let (yaw, pitch): (f32, f32) = match self {
            View::Default => (-65.0, 32.0),
            View::Beneath => (-65.0, -24.0),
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

impl Camera {
    /// Whether it looks from this side.
    pub fn is_at(&self, view: View) -> bool {
        let (yaw, pitch) = view.angles();
        let turned =
            (self.yaw - yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        turned.abs() < 0.01 && (self.pitch - pitch).abs() < 0.01
    }
}

/// The part of a viewport that nothing covers, as fractions of its size, so that it means the same in points and pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FreeSpace {
    /// From the middle of the viewport: −1 is the left or bottom edge, 1 the right or top one.
    pub center: Vec2,
    /// 1 is all of the viewport.
    pub size: Vec2,
}

impl FreeSpace {
    pub const ALL: Self = Self { center: Vec2::ZERO, size: Vec2::ONE };

    /// `min` and `max` are corners in a viewport of `size`, origin top left. What is too small to show anything in counts
    /// as everything.
    pub fn new(min: Vec2, max: Vec2, size: Vec2) -> Self {
        let (min, max) = (min.max(Vec2::ZERO) / size, max.min(size) / size);
        let free = max - min;
        if free.is_nan() || free.min_element() < 0.05 {
            return Self::ALL;
        }
        Self { center: (min + max - 1.0) * vec2(1.0, -1.0), size: free }
    }

    fn lerp(self, to: Self, t: f32) -> Self {
        Self { center: self.center.lerp(to.center, t), size: self.size.lerp(to.size, t) }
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
    /// The target appears in the middle of it. The scale does not depend on it.
    pub free: FreeSpace,
}

const FOV: f32 = 35.0;

impl Default for Camera {
    fn default() -> Self {
        let (yaw, pitch) = View::Default.angles();
        Self { target: Vec3::ZERO, distance: 500.0, yaw, pitch, orthographic: false, free: FreeSpace::ALL }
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
        // An off-center projection rather than a turned camera: what is on the plate looks the same wherever it appears.
        let shift = Mat4::from_translation(self.free.center.extend(0.0));
        shift * projection * self.view_matrix()
    }

    /// Millimeters covered by one point of a viewport `height` points tall, at `at`.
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
        let ndc = vec2(at.x / size.x * 2.0 - 1.0, 1.0 - at.y / size.y * 2.0) - self.free.center;
        let ndc = ndc * vec2(size.x / size.y, 1.0) * half;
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

    /// Centers on `bounds` and backs off until they fit into `share` of the free space. `aspect` is that of the whole viewport.
    pub fn fit(&mut self, bounds: &Aabb, aspect: f32, share: f32) {
        if bounds.is_empty() {
            return;
        }
        let middle = bounds.center();
        self.target = middle;
        let half = (FOV * 0.5).to_radians().tan() * self.free.size * vec2(aspect, 1.0);
        let (r, u, b) = (self.right(), self.up(), self.backward());
        // What is near looks larger, so the middle of what is seen is not that of the bounds. Each round comes closer.
        for _ in 0..8 {
            // Exact for each corner, so long thin parts fill the view as well as cubes do.
            let corners = bounds.corners().map(|corner| corner - self.target);
            let corners =
                corners.map(|d| (vec2(d.dot(r), d.dot(u)), if self.orthographic { 0.0 } else { d.dot(b) }));
            let needed = corners.iter().map(|(at, near)| (at.abs() / half).max_element() / share + near);
            self.distance = needed.fold(10.0, f32::max);
            let seen = corners.map(|(at, near)| at / (self.distance - near));
            let [low, high] =
                seen.iter().fold([Vec2::INFINITY, Vec2::NEG_INFINITY], |[a, b], p| [a.min(*p), b.max(*p)]);
            let off = (low + high) * 0.5 * self.distance;
            self.target += r * off.x + u * off.y;
        }
        // The view turns around a point at the height of the middle.
        if b.z > 0.3 {
            let slide = (middle.z - self.target.z) / b.z;
            self.target += b * slide;
            self.distance -= if self.orthographic { 0.0 } else { slide };
        }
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
            free: self.free,
        }
    }
}

/// Progress from one value to another, slowing down at the end.
#[derive(Clone, Copy, Debug)]
struct Flight<T> {
    from: T,
    to: T,
    at: f32,
}

impl<T: Copy> Flight<T> {
    const SECONDS: f32 = 0.25;

    fn new(from: T, to: T) -> Self {
        Self { from, to, at: 0.0 }
    }

    /// The value `dt` seconds later, and whether that is the last.
    fn advance(&mut self, dt: f32, lerp: impl Fn(T, T, f32) -> T) -> (T, bool) {
        self.at += dt / Self::SECONDS;
        if self.at >= 1.0 {
            return (self.to, true);
        }
        (lerp(self.from, self.to, 1.0 - (1.0 - self.at).powi(3)), false)
    }
}

/// Moves a camera smoothly to a new place. Any direct manipulation should cancel it.
///
/// Making room for panels is a movement of its own: it goes on while the user turns the view.
#[derive(Clone, Copy, Debug, Default)]
pub struct CameraMotion {
    flight: Option<Flight<Camera>>,
    shift: Option<Flight<FreeSpace>>,
}

impl CameraMotion {
    /// Goes to the place of `to`. Its free space does not count: see [`CameraMotion::make_room`].
    pub fn fly(&mut self, camera: &mut Camera, to: Camera, animate: bool) {
        if animate {
            self.flight = Some(Flight::new(*camera, to));
        } else {
            *camera = Camera { free: camera.free, ..to };
            self.flight = None;
        }
    }

    /// Moves the middle of the picture into the middle of `to`. Can be called on every frame: nothing starts again while
    /// `to` stays the same.
    pub fn make_room(&mut self, camera: &mut Camera, to: FreeSpace, animate: bool) {
        if !animate {
            camera.free = to;
            self.shift = None;
        } else if self.destination(camera) != to {
            self.shift = Some(Flight::new(camera.free, to));
        }
    }

    /// Where the camera is on its way to.
    pub fn goal(&self, camera: &Camera) -> Camera {
        self.flight.map_or(*camera, |flight| Camera { orthographic: camera.orthographic, ..flight.to })
    }

    /// The free space once all movement has ended.
    pub fn destination(&self, camera: &Camera) -> FreeSpace {
        self.shift.map_or(camera.free, |shift| shift.to)
    }

    /// Stays at this place. Room for panels is still made.
    pub fn cancel(&mut self) {
        self.flight = None;
    }

    pub fn is_flying(&self) -> bool {
        self.flight.is_some() || self.shift.is_some()
    }

    /// Advances by `dt` seconds. Returns true while moving.
    pub fn advance(&mut self, camera: &mut Camera, dt: f32) -> bool {
        let moved = self.is_flying();
        if let Some(flight) = &mut self.flight {
            let (at, done) = flight.advance(dt, |from, to, t| from.lerp(&to, t));
            *camera = Camera { free: camera.free, ..at };
            self.flight = self.flight.filter(|_| !done);
        }
        if let Some(shift) = &mut self.shift {
            let (free, done) = shift.advance(dt, FreeSpace::lerp);
            camera.free = free;
            self.shift = self.shift.filter(|_| !done);
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(800.0, 600.0);

    /// Between a panel on the left and a wider one on the right, below a row on top.
    fn beside_panels() -> FreeSpace {
        FreeSpace::new(vec2(150.0, 60.0), vec2(560.0, 590.0), SIZE)
    }

    fn cameras() -> impl Iterator<Item = Camera> {
        [View::Default, View::Top, View::Bottom, View::Front, View::Left].into_iter().flat_map(|view| {
            [FreeSpace::ALL, beside_panels()].into_iter().flat_map(move |free| {
                [false, true].map(|orthographic| {
                    let target = vec3(10.0, 20.0, 5.0);
                    let mut camera = Camera { orthographic, target, free, ..Camera::default() };
                    camera.look(view);
                    camera
                })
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
            camera.fit(&bounds, SIZE.x / SIZE.y, 0.92);
            let mut extent: f32 = 0.0;
            for corner in bounds.corners() {
                let ndc = camera.project(corner, SIZE).unwrap() / SIZE * 2.0 - 1.0;
                let ndc = (ndc - camera.free.center * vec2(1.0, -1.0)) / camera.free.size;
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

    #[test]
    fn what_is_framed_is_in_the_middle_of_the_free_space() {
        let plate = Aabb::new(Vec3::ZERO, vec3(256.0, 256.0, 0.0));
        for mut camera in cameras().filter(|camera| camera.free != FreeSpace::ALL) {
            camera.fit(&plate, SIZE.x / SIZE.y, 0.92);
            let seen = plate.corners().map(|corner| camera.project(corner, SIZE).unwrap());
            let low = seen.iter().copied().reduce(Vec2::min).unwrap();
            let high = seen.iter().copied().reduce(Vec2::max).unwrap();
            assert!(((low + high) / 2.0).distance(vec2(355.0, 325.0)) < 0.5, "{low} {high}");
            // Turning goes around a point close to its middle, which stays there.
            let (pivot, center) = (camera.target, camera.project(camera.target, SIZE).unwrap());
            assert!(pivot.distance(plate.center()) < 40.0, "{pivot}");
            camera.orbit(vec2(40.0, 10.0));
            assert!(camera.project(pivot, SIZE).unwrap().distance(center) < 0.05);
        }
    }

    #[test]
    fn free_space_neither_scales_nor_turns() {
        for camera in cameras() {
            let moved = Camera { free: beside_panels(), ..camera };
            let whole = Camera { free: FreeSpace::ALL, ..camera };
            let by = vec2(355.0, 325.0) - SIZE / 2.0;
            for p in [camera.target, camera.target + vec3(20.0, -30.0, 10.0)] {
                let (a, b) = (whole.project(p, SIZE).unwrap(), moved.project(p, SIZE).unwrap());
                assert!((b - a).distance(by) < 0.05, "{a} {b}");
            }
        }
        let nothing_left = FreeSpace::new(vec2(500.0, 0.0), vec2(400.0, 600.0), SIZE);
        assert_eq!(nothing_left, FreeSpace::ALL);
    }

    #[test]
    fn room_is_made_while_the_user_turns_the_view() {
        let mut camera = Camera::default();
        let mut motion = CameraMotion::default();
        let to = beside_panels();
        for _ in 0..3 {
            motion.make_room(&mut camera, to, true);
            motion.advance(&mut camera, 0.05);
        }
        assert!(camera.free != FreeSpace::ALL && camera.free != to);
        assert_eq!(motion.destination(&camera), to);
        motion.fly(&mut camera, Camera { distance: 300.0, ..Camera::default() }, true);
        motion.cancel();
        while motion.advance(&mut camera, 0.05) {}
        assert_eq!((camera.free, camera.distance), (to, 500.0));
        motion.make_room(&mut camera, FreeSpace::ALL, false);
        assert!(camera.free == FreeSpace::ALL && !motion.is_flying());
    }
}
