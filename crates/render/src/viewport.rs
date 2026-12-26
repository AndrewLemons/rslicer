use std::collections::VecDeque;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use egui::{Rect, Ui};
use egui_wgpu::RenderState;
use glam::{UVec2, Vec2};

use crate::{Aabb, Camera, CameraMotion, FreeSpace, Ray, Renderer, Scene, Target, View};

const FRAMES_IN_FLIGHT: usize = 2;

/// Where there is room for the picture in a viewport.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Room {
    /// What nothing covers but the corner.
    pub free: Rect,
    /// Something small at the left end of it. What is framed goes past it, or beside it if it does not fit so.
    pub corner: Option<Rect>,
}

impl Room {
    pub fn all(free: Rect) -> Self {
        Self { free, corner: None }
    }

    /// The part right of the corner.
    fn beside_corner(&self) -> Rect {
        self.corner.map_or(self.free, |corner| {
            self.free.with_min_x(corner.right().clamp(self.free.left(), self.free.right()))
        })
    }

    fn of(&self, is_beside: bool) -> Rect {
        if is_beside { self.beside_corner() } else { self.free }
    }
}

/// See [`Viewport::pose`].
#[derive(Clone, Copy)]
pub struct Pose {
    camera: Camera,
    framed: Option<(Aabb, f32)>,
}

/// A 3D view inside egui. It owns a texture and redraws it only when the scene, the camera or its size change.
#[derive(Default)]
pub struct Viewport {
    pub camera: Camera,
    pub motion: CameraMotion,
    /// Keeps a blurred copy of the picture for [`Viewport::frosted`].
    pub frosts: bool,
    renderer: Option<Arc<Renderer>>,
    /// A renderer being built on another thread.
    starting: Option<JoinHandle<Renderer>>,
    target: Option<(Target, egui::TextureId)>,
    frosted: Option<egui::TextureId>,
    /// The viewport and the room in it, as they were last.
    room: Option<(Rect, Room)>,
    /// The picture has the room beside the corner for itself.
    is_beside_corner: bool,
    /// What the camera was last sent to, and which part of the room it fills. It stays framed when the room changes, until a
    /// hand moves the camera closer or aside.
    framed: Option<(Aabb, f32)>,
    drawn: Option<(Scene, Camera)>,
    redraws: u64,
    /// Pictures that the GPU may still be at, oldest first.
    in_flight: VecDeque<wgpu::SubmissionIndex>,
}

impl Viewport {
    /// How often the scene was drawn. An idle app must not increase it.
    pub fn redraws(&self) -> u64 {
        self.redraws
    }

    /// Starts compiling shaders on a worker, so that the first frame need not wait for them.
    pub fn warm_up(&mut self, device: &wgpu::Device, ctx: &egui::Context) {
        if self.renderer.is_none() && self.starting.is_none() {
            let (device, ctx) = (device.clone(), ctx.clone());
            self.starting = Some(std::thread::spawn(move || {
                let renderer = Renderer::new(&device);
                ctx.request_repaint();
                renderer
            }));
        }
    }

    /// The renderer, waiting for [`Viewport::warm_up`] to finish if need be.
    pub fn renderer(&mut self, device: &wgpu::Device) -> &Arc<Renderer> {
        let starting = &mut self.starting;
        self.renderer.get_or_insert_with(|| {
            let ready = starting.take().and_then(|thread| thread.join().ok());
            Arc::new(ready.unwrap_or_else(|| Renderer::new(device)))
        })
    }

    /// False while shaders are still compiling; [`Viewport::paint`] shows only the backdrop until then.
    pub fn is_ready(&self) -> bool {
        self.starting.as_ref().is_none_or(|thread| thread.is_finished())
    }

    /// GPU bytes of the viewport's own textures.
    pub fn memory(&self) -> u64 {
        self.target.as_ref().map_or(0, |(t, _)| t.memory())
    }

    /// Keeps the picture in the room that is left of `rect`: what was framed stays framed, and if a hand moved the camera
    /// since, the middle of the picture stays in the middle. Call it on each frame before anything that moves the camera. When
    /// a panel starts to fold, `room` should at once be what it will be in the end: the picture then moves over by itself, or
    /// jumps without `animate`. A window that changes its size never waits for that.
    pub fn make_room(&mut self, rect: Rect, room: Room, animate: bool) {
        let before = self.room.replace((rect, room));
        if before == Some((rect, room)) {
            return;
        }
        let animate = animate && before.is_some_and(|(old, _)| old.size() == rect.size());
        if self.framed.is_some() {
            let to = self.motion.goal(&self.camera);
            self.aim(to, animate);
        } else {
            let free = free_space(rect, room.of(self.is_beside_corner));
            self.motion.make_room(&mut self.camera, free, animate);
        }
    }

    /// Shows `bounds` as large as `share` of the room allows, even if that is still about to change.
    pub fn frame(&mut self, bounds: &Aabb, share: f32, animate: bool) {
        if !bounds.is_empty() {
            self.framed = Some((*bounds, share));
            let to = self.motion.goal(&self.camera);
            self.aim(to, animate);
        }
    }

    /// Like [`Viewport::frame`], unless all of it is in sight and large enough to work on: then the camera stays.
    pub fn approach(&mut self, bounds: &Aabb, share: f32, animate: bool) {
        /// Of the room, along the side that it fills most of.
        const ENOUGH: f32 = 0.35;
        let Some((rect, room)) = self.room else { return self.frame(bounds, share, animate) };
        let to = Camera { free: self.motion.destination(&self.camera), ..self.motion.goal(&self.camera) };
        let free = room.of(self.is_beside_corner);
        let is_fine = seen(&to, rect, bounds).is_some_and(|points| {
            let all = Rect::from_points(&points);
            let filled = all.size() / free.size();
            free.contains_rect(all)
                && filled.max_elem() >= ENOUGH
                && !room.corner.is_some_and(|corner| touches(&points, corner))
        });
        if !is_fine {
            self.frame(bounds, share, animate);
        }
    }

    /// Looks from one of the standard sides at what was framed, or at the same place as before.
    pub fn look(&mut self, view: View, animate: bool) {
        self.turn(view.angles(), animate);
    }

    /// The same from any side, as yaw and pitch.
    pub fn turn(&mut self, (yaw, pitch): (f32, f32), animate: bool) {
        let to = Camera { yaw, pitch, ..self.motion.goal(&self.camera) };
        if self.framed.is_some() {
            self.aim(to, animate);
        } else {
            self.motion.fly(&mut self.camera, to, animate);
        }
    }

    /// How the camera stands and what it shows, for coming back to it after something else was on show.
    pub fn pose(&self) -> Pose {
        Pose { camera: self.motion.goal(&self.camera), framed: self.framed }
    }

    /// The same on the way there, while the same thing stays on show.
    pub fn go_back(&mut self, pose: Pose, animate: bool) {
        self.framed = pose.framed;
        match self.framed {
            Some(_) => self.aim(pose.camera, animate),
            None => self.motion.fly(&mut self.camera, pose.camera, animate),
        }
    }

    pub fn resume(&mut self, pose: Pose) {
        self.motion.cancel();
        let free = self.motion.destination(&self.camera);
        self.camera = Camera { free, ..pose.camera };
        self.framed = pose.framed;
        // Panels may have moved since.
        self.room = None;
    }

    /// Forgets what was framed: the user chose something else to look at.
    pub fn let_go(&mut self) {
        self.framed = None;
    }

    /// Flies to where what is framed fits, looking the way that `to` does.
    fn aim(&mut self, mut to: Camera, animate: bool) {
        let (Some((bounds, share)), Some((rect, room))) = (self.framed, self.room) else { return };
        let mut fit = |is_beside: bool| {
            to.free = free_space(rect, room.of(is_beside));
            to.fit(&bounds, rect.aspect_ratio(), share);
            to
        };
        let mut to = fit(false);
        let is_met = |corner: Rect| seen(&to, rect, &bounds).is_some_and(|points| touches(&points, corner));
        self.is_beside_corner = room.corner.is_some_and(is_met);
        if self.is_beside_corner {
            to = fit(true);
        }
        self.motion.make_room(&mut self.camera, to.free, animate);
        self.motion.fly(&mut self.camera, to, animate);
    }

    /// The blurred copy of what is behind `panel`: a texture and the part of it to draw, below the panel's own translucent
    /// color. Call it after [`Viewport::paint`]. `None` while there is no copy: the panel then has to be opaque.
    pub fn frosted(&self, rect: Rect, panel: Rect) -> Option<(egui::TextureId, Rect)> {
        let part = |p: egui::Pos2| ((p - rect.min) / rect.size()).to_pos2();
        self.frosted.map(|texture| (texture, Rect::from_min_max(part(panel.min), part(panel.max))))
    }

    /// The world ray under a screen position.
    pub fn ray(&self, rect: Rect, at: egui::Pos2) -> Ray {
        self.camera
            .ray(Vec2::new(at.x - rect.left(), at.y - rect.top()), Vec2::new(rect.width(), rect.height()))
    }

    /// Paints `scene` into `rect`.
    pub fn paint(&mut self, ui: &mut Ui, rect: Rect, state: &RenderState, scene: Scene) {
        let dt = ui.input(|i| i.stable_dt).min(0.05);
        if self.motion.advance(&mut self.camera, dt) {
            ui.ctx().request_repaint();
        }
        if !self.is_ready() {
            let [r, g, b] = scene.look.top;
            ui.painter().rect_filled(rect, 0.0, egui::Color32::from_rgb(r, g, b));
            return;
        }
        let scale = ui.pixels_per_point();
        let size = UVec2::new((rect.width() * scale).round() as u32, (rect.height() * scale).round() as u32)
            .max(UVec2::ONE);
        let renderer = self.renderer(&state.device).clone();
        if self.target.as_ref().is_none_or(|(t, _)| t.size() != size) {
            let target = renderer.target(&state.device, size);
            let mut egui = state.renderer.write();
            let id = match self.target.take() {
                Some((_, id)) => {
                    egui.update_egui_texture_from_wgpu_texture(
                        &state.device,
                        target.view(),
                        wgpu::FilterMode::Nearest,
                        id,
                    );
                    id
                }
                None => egui.register_native_texture(&state.device, target.view(), wgpu::FilterMode::Nearest),
            };
            self.target = Some((target, id));
            self.drawn = None;
        }
        let Some((target, texture)) = &mut self.target else { return };
        if renderer.frost(&state.device, target, self.frosts.then_some(scale), &scene.look) {
            let mut egui = state.renderer.write();
            let linear = wgpu::FilterMode::Linear;
            self.frosted = match (target.frosted(), self.frosted) {
                (Some(view), Some(id)) => {
                    egui.update_egui_texture_from_wgpu_texture(&state.device, view, linear, id);
                    Some(id)
                }
                (Some(view), None) => Some(egui.register_native_texture(&state.device, view, linear)),
                (None, known) => {
                    known.inspect(|id| egui.free_texture(id));
                    None
                }
            };
            self.drawn = None;
        }
        if self.drawn.as_ref().is_none_or(|(s, c)| *s != scene || *c != self.camera) {
            // The system slows down only windows that can be seen. Frames of a covered one would pile up by the thousand,
            // with several megabytes each.
            if self.in_flight.len() >= FRAMES_IN_FLIGHT {
                let wait = wgpu::PollType::Wait {
                    submission_index: self.in_flight.pop_front(),
                    timeout: Some(Duration::from_secs(1)),
                };
                if let Err(error) = state.device.poll(wait) {
                    tracing::warn!(%error, "the GPU is late");
                }
            }
            let drawing = renderer.render(&state.device, &state.queue, &scene, &self.camera, target, scale);
            self.in_flight.push_back(drawing);
            self.drawn = Some((scene, self.camera));
            self.redraws += 1;
        }
        let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        ui.painter().image(*texture, rect, uv, egui::Color32::WHITE);
    }
}

fn free_space(rect: Rect, free: Rect) -> FreeSpace {
    let corner = |p: egui::Pos2| Vec2::new(p.x - rect.left(), p.y - rect.top());
    let size = Vec2::new(rect.width(), rect.height()).max(Vec2::ONE);
    FreeSpace::new(corner(free.min), corner(free.max), size)
}

/// Where the corners of `bounds` are on the screen. `None` if one of them is behind the eye.
fn seen(camera: &Camera, rect: Rect, bounds: &Aabb) -> Option<[egui::Pos2; 8]> {
    let size = Vec2::new(rect.width(), rect.height());
    let mut points = [egui::Pos2::ZERO; 8];
    for (point, corner) in points.iter_mut().zip(bounds.corners()) {
        let at = camera.project(corner, size)?;
        *point = rect.min + egui::vec2(at.x, at.y);
    }
    Some(points)
}

/// Whether the smallest convex shape around `points` meets `rect`.
fn touches(points: &[egui::Pos2], rect: Rect) -> bool {
    let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
    let span = |of: &[egui::Pos2], axis: egui::Vec2| {
        let along = of.iter().map(|p| p.to_vec2().dot(axis));
        along.fold([f32::INFINITY, f32::NEG_INFINITY], |[a, b], t| [a.min(t), b.max(t)])
    };
    // They are apart if a line fits between them, and then one along a side of either does.
    let is_apart = |axis: egui::Vec2| {
        let ([a, b], [c, d]) = (span(points, axis), span(&corners, axis));
        axis != egui::Vec2::ZERO && (b <= c || d <= a)
    };
    let sides = points.iter().flat_map(|p| points.iter().map(move |q| (*q - *p).rot90()));
    !sides.chain([egui::Vec2::X, egui::Vec2::Y]).any(is_apart)
}

#[cfg(test)]
mod tests {
    use egui::{pos2, vec2};
    use glam::vec3;

    use super::*;

    const WINDOW: Rect = Rect { min: pos2(0.0, 0.0), max: pos2(1200.0, 800.0) };
    const PLATE: Aabb = Aabb { min: glam::Vec3::ZERO, max: vec3(256.0, 256.0, 0.0) };
    const CUBE: Aabb = Aabb { min: vec3(200.0, 10.0, 0.0), max: vec3(230.0, 40.0, 30.0) };

    fn room() -> Room {
        let free = Rect::from_min_max(pos2(260.0, 100.0), pos2(860.0, 700.0));
        Room { free, corner: Some(Rect::from_min_max(pos2(260.0, 480.0), pos2(350.0, 700.0))) }
    }

    fn covered(view: &Viewport, bounds: &Aabb) -> [egui::Pos2; 8] {
        seen(&view.camera, WINDOW, bounds).expect("in front of the eye")
    }

    fn is_clear(view: &Viewport, bounds: &Aabb, room: Room) -> bool {
        let points = covered(view, bounds);
        room.free.contains_rect(Rect::from_points(&points))
            && !room.corner.is_some_and(|c| touches(&points, c))
    }

    #[test]
    fn nothing_that_is_framed_is_under_anything() {
        for view in [View::Default, View::Top, View::Bottom, View::Front, View::Left] {
            for bounds in [PLATE, CUBE] {
                let mut viewport = Viewport::default();
                viewport.make_room(WINDOW, room(), false);
                viewport.frame(&bounds, 0.9, false);
                viewport.look(view, false);
                assert!(is_clear(&viewport, &bounds, room()), "{view:?} {bounds:?}");
                let size = Rect::from_points(&covered(&viewport, &bounds)).size() / room().free.size();
                assert!(size.max_elem() > 0.6, "{view:?} {bounds:?}: {size}");
            }
        }
    }

    #[test]
    fn what_was_framed_stays_so_until_a_hand_moves_the_camera() {
        let mut viewport = Viewport::default();
        viewport.frame(&PLATE, 0.9, false);
        viewport.make_room(WINDOW, room(), false);
        assert!(is_clear(&viewport, &PLATE, room()), "also when the room is only known later");
        let narrow = Room { free: room().free.with_max_x(600.0), ..room() };
        viewport.make_room(WINDOW, narrow, false);
        assert!(is_clear(&viewport, &PLATE, narrow));
        let near = viewport.camera.distance;
        viewport.camera.distance /= 2.0;
        viewport.let_go();
        viewport.make_room(WINDOW, room(), false);
        assert_eq!(viewport.camera.distance, near / 2.0);
    }

    #[test]
    fn the_camera_stays_where_there_is_enough_to_see() {
        let mut viewport = Viewport::default();
        viewport.make_room(WINDOW, room(), false);
        viewport.frame(&PLATE, 0.9, false);
        let far = viewport.camera;
        viewport.approach(&PLATE, 0.8, false);
        assert_eq!(viewport.camera, far);
        viewport.approach(&CUBE, 0.8, false);
        assert!(viewport.camera.distance < far.distance / 2.0, "too small to work on");
        let close = viewport.camera;
        viewport.approach(&CUBE, 0.8, false);
        assert_eq!(viewport.camera, close);
    }

    #[test]
    fn shapes_touch_only_where_they_do() {
        let slope = [pos2(0.0, 0.0), pos2(100.0, 100.0), pos2(100.0, 0.0)];
        let at = |x: f32, y: f32| Rect::from_min_size(pos2(x, y), vec2(20.0, 20.0));
        assert!(!touches(&slope, at(10.0, 60.0)), "inside the box around it, but not in it");
        assert!(touches(&slope, at(40.0, 45.0)) && touches(&slope, at(70.0, 10.0)));
    }
}
