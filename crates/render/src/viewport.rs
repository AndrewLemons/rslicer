use std::collections::VecDeque;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use egui::{PointerButton, Rect, Response, Sense, Ui};
use egui_wgpu::RenderState;
use glam::{UVec2, Vec2};

use crate::{Aabb, Camera, CameraMotion, FreeSpace, Ray, Renderer, Scene, Target};

const FRAMES_IN_FLIGHT: usize = 2;

/// How two-finger scrolling behaves on a trackpad. A mouse wheel always zooms.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Navigation {
    /// Scroll pans, Alt+scroll orbits, pinch zooms.
    #[default]
    ScrollPans,
    /// Scroll zooms, as in OrcaSlicer.
    ScrollZooms,
}

/// A 3D view inside egui. It owns a texture and redraws it only when the scene, the camera or its size change.
#[derive(Default)]
pub struct Viewport {
    pub camera: Camera,
    pub motion: CameraMotion,
    pub navigation: Navigation,
    /// Leaves scrolling to someone else.
    pub keeps_still: bool,
    /// Keeps a blurred copy of the picture for [`Viewport::frosted`].
    pub frosts: bool,
    renderer: Option<Arc<Renderer>>,
    /// A renderer being built on another thread.
    starting: Option<JoinHandle<Renderer>>,
    target: Option<(Target, egui::TextureId)>,
    frosted: Option<egui::TextureId>,
    /// Size of the viewport when room was last made.
    room_in: egui::Vec2,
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

    /// Keeps the middle of the picture in the middle of `free`, the part of `rect` that nothing covers. Call it on each frame
    /// before [`Viewport::interact`]. When a panel starts to fold, `free` should at once be what it will be in the end: the
    /// picture then moves over by itself, or jumps without `animate`. A window that changes its size never waits for that.
    pub fn make_room(&mut self, rect: Rect, free: Rect, animate: bool) {
        let corner = |p: egui::Pos2| Vec2::new(p.x - rect.left(), p.y - rect.top());
        let size = Vec2::new(rect.width(), rect.height()).max(Vec2::ONE);
        let to = FreeSpace::new(corner(free.min), corner(free.max), size);
        let same_window = std::mem::replace(&mut self.room_in, rect.size()) == rect.size();
        self.motion.make_room(&mut self.camera, to, animate && same_window);
    }

    /// Shows `bounds` as large as the free space allows, even if that is still about to change.
    pub fn frame(&mut self, rect: Rect, bounds: &Aabb, animate: bool) {
        let mut to = Camera { free: self.motion.destination(&self.camera), ..self.camera };
        to.fit(bounds, rect.aspect_ratio());
        self.motion.fly(&mut self.camera, to, animate);
    }

    /// The blurred copy of what is behind `panel`: a texture and the part of it to draw, below the panel's own translucent
    /// color. Call it after [`Viewport::paint`]. `None` while there is no copy: the panel then has to be opaque.
    pub fn frosted(&self, rect: Rect, panel: Rect) -> Option<(egui::TextureId, Rect)> {
        let part = |p: egui::Pos2| ((p - rect.min) / rect.size()).to_pos2();
        self.frosted.map(|texture| (texture, Rect::from_min_max(part(panel.min), part(panel.max))))
    }

    /// Handles camera input for `rect` and returns its response, for the caller's own clicks and drags.
    ///
    /// Left-drag starting where `orbit_with_left` is true, and right-drag anywhere, orbit; middle-drag pans.
    pub fn interact(&mut self, ui: &mut Ui, id: egui::Id, rect: Rect, orbit_with_left: bool) -> Response {
        let response = ui.interact(rect, id, Sense::click_and_drag());
        let size = Vec2::new(rect.width(), rect.height());
        let drag = Vec2::new(response.drag_delta().x, response.drag_delta().y);
        if drag != Vec2::ZERO {
            let shift = ui.input(|i| i.modifiers.shift);
            let pan = response.dragged_by(PointerButton::Middle)
                || response.dragged_by(PointerButton::Secondary) && shift;
            let orbit = response.dragged_by(PointerButton::Secondary)
                || response.dragged_by(PointerButton::Primary) && orbit_with_left;
            if pan || orbit {
                self.motion.cancel();
            }
            if pan {
                self.camera.pan(drag, size.y);
            } else if orbit {
                self.camera.orbit(drag);
            }
        }
        if let Some(pointer) = response.hover_pos().filter(|_| !self.keeps_still) {
            let at = Vec2::new(pointer.x - rect.left(), pointer.y - rect.top());
            let (scroll, trackpad, pinch, alt) = ui.input(|i| {
                let trackpad = i
                    .events
                    .iter()
                    .any(|e| matches!(e, egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, .. }));
                (i.smooth_scroll_delta(), trackpad, i.zoom_delta(), i.modifiers.alt)
            });
            let scroll = Vec2::new(scroll.x, scroll.y);
            // Momentum keeps arriving after the last wheel event; treat it like the gesture that caused it.
            let memory = id.with("trackpad");
            if trackpad || scroll == Vec2::ZERO {
                ui.data_mut(|d| d.insert_temp(memory, trackpad));
            }
            let trackpad = trackpad || ui.data(|d| d.get_temp(memory)).unwrap_or(false);
            if scroll != Vec2::ZERO || pinch != 1.0 {
                self.motion.cancel();
            }
            if pinch != 1.0 {
                self.camera.zoom(pinch, at, size);
            } else if trackpad && self.navigation == Navigation::ScrollPans {
                if alt {
                    self.camera.orbit(scroll);
                } else {
                    self.camera.pan(scroll, size.y);
                }
            } else if scroll.y != 0.0 {
                self.camera.zoom((scroll.y * 0.004).exp(), at, size);
            }
        }
        response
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
            let [r, g, b] = scene.look().top;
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
        if renderer.frost(&state.device, target, self.frosts.then_some(scale)) {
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
