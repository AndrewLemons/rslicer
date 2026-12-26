//! The plate: models, toolpaths and the tools that float over them.

mod bed_print;
mod ears;
mod events;
pub(super) mod gpu;
mod heights;
mod lettering;
mod matching;
mod measure;
mod paint;
mod pictures;
mod shaping;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::{
    Align, Align2, Id, Key, PointerButton, Popup, Pos2, Rect, ScrollArea, Stroke, StrokeKind, Ui, vec2,
};
use egui_wgpu::RenderState;
use glam::{DAffine3, DVec3, Mat4, UVec2, Vec2, Vec3};
use rslicer_mesh::BooleanOp;
use rslicer_model::{InstanceId, ObjectId, Outline, PartId, PartKind, PlateId};
use rslicer_render::{
    Aabb, Bed, Camera, Gizmo, GizmoDrag, GizmoMode, GizmoStyle, Instance, Kind, Navigation, Ray, Scene, SceneLook,
    SectionPlane, Target, ToolpathView, ValueRange, View, Viewport, navigator,
};
use rslicer_ui::theme::{Type, colors, mix, reduced_motion, row_height, size, space};
use rslicer_ui::{
    Button, Icon, Mark, NumberField, Surface, drop_target, icon_button, icon_toggle, label, label_color,
    layer_rule, menu_divider, move_scrubber, segmented, slider, switch, truncated,
};

use self::bed_print::BedPrintCache;
use self::gpu::{MeshCache, PathCache, SkinCache, survive_errors};
use crate::engine::LayerText;
use crate::state::command::Command;
use crate::state::customizing::ADDS;
use crate::state::navigation::{Button as MouseButton, CameraAction, Held, Input};
use crate::state::picking;
use crate::state::section::Section;
use crate::state::stage::Place;
use crate::state::workspace::{Grab, Medium, Tool, Workspace};
use crate::view::shell::cover;
use crate::view::{Layout, Region, Shell, Slot, bytes, menu_row, menus, tip};

/// Triangles are shown solid down to this opacity.
const SKIPPED: f32 = 0.35;
/// As many triangles as are drawn in one frame.
const BUDGET: usize = 60_000_000;

pub struct ViewportPanel {
    render: RenderState,
    view: Viewport,
    meshes: MeshCache,
    skins: SkinCache,
    bed_print: BedPrintCache,
    paths: PathCache,
    paint: paint::PaintView,
    /// The graphics card had a problem that nothing else tells of.
    has_errors: Arc<AtomicBool>,
    told_errors: bool,
    /// The part of an object's height that is pointed out.
    object_band: Option<(ObjectId, [f32; 2])>,
    /// What the section view cuts away.
    cut: Option<SectionPlane>,
    thumbnails: HashMap<PlateId, Thumbnail>,
    rect: Rect,
    /// Framed as soon as the size of the viewport is known.
    pending_frame: Option<Aabb>,
    /// The commands on show, with the toolpath and layer they are of.
    text: ((usize, usize), LayerText),
    /// Selected copies as they were when a drag began, and its pivot.
    drag: Option<Drag>,
    drags: u64,
    /// Where the lasso began.
    lasso: Option<Pos2>,
    lasso_area: Option<Rect>,
    ruler: measure::Ruler,
    heights: heights::HeightView,
    ears: ears::EarView,
    letters: lettering::LetterView,
    /// Triangles that may still be drawn in this frame. What is beyond that shows as a box.
    budget: usize,
    knife: shaping::KnifeView,
    /// What to do with the selected objects, and which of them comes first.
    combine: (BooleanOp, usize),
    /// The settings for simplifying changed, but not for good yet.
    thin_later: bool,
    crate_: Arc<rslicer_mesh::Mesh>,
}

struct Thumbnail {
    key: (u64, bool),
    target: Target,
    texture: egui::TextureId,
}

struct Drag {
    from: Grab,
    center: Vec3,
    /// Where the pointer took hold, for dragging the object itself.
    grip: Option<Vec3>,
    tag: u64,
}

fn region_id() -> Id {
    Id::unique("viewport")
}

pub fn kind_color(kind: Kind) -> [u8; 3] {
    match kind {
        Kind::Travel => [0x4E, 0x79, 0xA7],
        Kind::Wipe => [0xE3, 0xB5, 0x2C],
        Kind::Retract => [0xC9, 0x3C, 0x8E],
        Kind::Unretract => [0x2E, 0x9E, 0x7B],
        Kind::Seam => [0xE6, 0xE6, 0xE6],
        Kind::ToolChange => [0xD9, 0x5B, 0x2B],
        Kind::ColorChange => [0x9C, 0x5B, 0x8E],
        Kind::Pause => [0xB3, 0x26, 0x1E],
        Kind::Extrude | Kind::CustomGcode => [0x80, 0x80, 0x80],
    }
}

impl ViewportPanel {
    pub fn new(render: RenderState, workspace: &Workspace) -> Self {
        let mut view = Viewport::default();
        view.camera.orthographic = workspace.prefs.orthographic;
        Self {
            has_errors: survive_errors(&render.device),
            told_errors: false,
            render,
            view,
            meshes: MeshCache::default(),
            skins: SkinCache::default(),
            paint: paint::PaintView::default(),
            cut: None,
            bed_print: BedPrintCache::default(),
            paths: PathCache::default(),
            thumbnails: HashMap::new(),
            rect: Rect::NOTHING,
            pending_frame: Some(workspace.plate_bounds(workspace.plate())),
            text: Default::default(),
            drag: None,
            drags: 0,
            lasso: None,
            lasso_area: None,
            ruler: measure::Ruler::default(),
            heights: heights::HeightView::default(),
            ears: ears::EarView::default(),
            letters: Default::default(),
            object_band: None,
            budget: BUDGET,
            knife: Default::default(),
            combine: (BooleanOp::Union, 0),
            thin_later: false,
            crate_: Arc::new(rslicer_mesh::shapes::cuboid(1.0, 1.0, 1.0)),
        }
    }

    /// Compiles shaders in the background.
    pub fn warm_up(&mut self, ctx: &egui::Context) {
        self.view.warm_up(&self.render.device, ctx);
    }

    /// Takes pictures of plates, once the shaders are compiled.
    pub(super) fn studio(&mut self) -> Option<pictures::Studio> {
        let ready = self.view.is_ready();
        ready.then(|| pictures::Studio {
            renderer: self.view.renderer(&self.render.device).clone(),
            render: self.render.clone(),
        })
    }

    pub fn frame(&mut self, bounds: &Aabb) {
        self.pending_frame = Some(*bounds);
    }

    pub fn camera(&mut self) -> &mut Camera {
        &mut self.view.camera
    }

    pub fn look(&mut self, view: View) {
        let mut to = self.view.camera;
        to.look(view);
        self.view.motion.fly(&mut self.view.camera, to, true);
    }

    pub fn is_settled(&mut self) -> bool {
        self.view.is_ready()
            && !self.view.motion.is_flying()
            && self.meshes.is_settled()
            && self.skins.is_settled()
            && self.paint.is_settled()
            && self.paths.is_settled()
            && self.bed_print.is_settled()
    }

    /// Turns the camera, for measuring.
    pub fn orbit(&mut self, by: f32) {
        self.view.camera.orbit(Vec2::new(by, 0.0));
    }

    pub fn redraws(&self) -> u64 {
        self.view.redraws()
    }

    /// Bytes held on the GPU: viewport textures, thumbnails, meshes, toolpaths.
    pub fn gpu_memory(&mut self) -> u64 {
        self.view.memory()
            + self.thumbnails.values().map(|t| t.target.memory()).sum::<u64>()
            + self.meshes.memory()
            + self.skins.memory()
            + self.paint.memory()
            + self.paths.memory()
            + self.bed_print.memory()
    }

    /// What the user has to know about the graphics memory, once.
    fn take_trouble(&mut self) -> Vec<&'static str> {
        let trouble = [
            (
                self.meshes.take_failure(),
                "The graphics memory has no room for a model, so it is shown as a box. It is sliced and saved as usual.",
            ),
            (
                self.skins.take_failure() | self.paint.take_failure(),
                "The graphics memory has no room for all of the paint, so some of it is not shown. It is still there.",
            ),
            (
                self.paths.take_failure(),
                "The graphics memory has no room for the toolpaths, so they are not shown. The G-code is complete.",
            ),
            (
                self.has_errors.swap(false, Ordering::Relaxed)
                    && !std::mem::replace(&mut self.told_errors, true),
                "The graphics card reported an error, so the view may be incomplete. Save your project and start again.",
            ),
        ];
        trouble.into_iter().filter(|t| t.0).map(|t| t.1).collect()
    }

    pub fn value_range(&self) -> Option<ValueRange> {
        self.paths.shown().map(|p| p.range())
    }

    /// The point of the plate under a screen position.
    pub fn plate_point(&self, at: Pos2) -> Option<Vec2> {
        self.rect
            .contains(at)
            .then(|| self.view.ray(self.rect, at).plane(Vec3::ZERO, Vec3::Z))
            .flatten()
            .map(|p| p.truncate())
    }

    /// Where a point of the world is on the screen.
    pub fn on_screen(&self, at: Vec3) -> Option<Pos2> {
        let size = Vec2::new(self.rect.width(), self.rect.height());
        self.view.camera.project(at, size).map(|p| self.rect.min + vec2(p.x, p.y))
    }

    fn instances(
        &mut self,
        ctx: &egui::Context,
        w: &Workspace,
        plate: PlateId,
        dark: bool,
        as_printed: bool,
    ) -> Vec<Instance> {
        let document = w.document();
        let overhang = 90.0 - w.support_threshold() as f32;
        let medium = if as_printed { None } else { w.medium() };
        // The colour of the filament would mix with that of the paint.
        let plain = medium.filter(|m| *m != Medium::Color).map(|_| if dark { [0x9A; 3] } else { [0xC4; 3] });
        let only_overhangs = medium == Some(Medium::Supports) && w.easel.brush.only_overhangs;
        let band = self.band(w);
        let mut result = Vec::new();
        for (object, copy) in document.on_plate(plate) {
            let placement = w.placement(copy);
            let selected = w.selection.copies.contains(&copy.id);
            for part in &object.parts {
                let count = part.mesh.triangles().len();
                let is_boxed = (count > self.budget || self.meshes.has_failed(part.mesh.mesh()))
                    && count > self.crate_.triangles().len();
                self.budget = self.budget.saturating_sub(count);
                let mut place = placement * part.transform;
                let mesh = if is_boxed { &self.crate_ } else { part.mesh.mesh() };
                let Some(mesh) = self.meshes.get(&self.render.device, ctx, mesh) else {
                    continue;
                };
                if is_boxed {
                    let (is, unit) = (part.mesh.bounds(), self.crate_.bounds());
                    place *= DAffine3::from_translation(is.center().as_dvec3())
                        * DAffine3::from_scale(is.size().as_dvec3().max(DVec3::splat(1e-3)))
                        * DAffine3::from_translation(-unit.center().as_dvec3());
                }
                let filament = plain
                    .unwrap_or_else(|| crate::state::project::color(w.document(), object.filament_of(part)));
                let (color, opacity) = match part.kind {
                    PartKind::Solid => (filament, if copy.printable { 1.0 } else { SKIPPED }),
                    PartKind::Negative => ([120, 128, 126], 0.35),
                    PartKind::Modifier => (if dark { [0x9D, 0xB2, 0xFF] } else { [0x23, 0x49, 0xC6] }, 0.35),
                    PartKind::SupportBlocker => ([0xC9, 0x3C, 0x34], 0.4),
                    PartKind::SupportEnforcer => ([0x2E, 0x9E, 0x7B], 0.4),
                    PartKind::Seam(_) => ([0xB9, 0x6A, 0xD9], 0.4),
                };
                let shown = Instance {
                    opacity,
                    // The outline would hide what is painted at the edges.
                    selected: medium.is_none()
                        && match w.selection.part {
                            Some(id) => id == part.id,
                            None => selected,
                        },
                    overhang_angle: ((w.is_on(Command::Overhangs) || only_overhangs) && part.is_solid())
                        .then_some(overhang),
                    band: band
                        .or(self.object_band.filter(|(id, _)| *id == object.id).map(|(_, band)| band))
                        .filter(|_| part.is_solid()),
                    ..Instance::new(mesh, matrix(&place), color)
                };
                result.push(shown.clone());
                if part.is_solid() && !is_boxed {
                    self.paint_instances(ctx, w, medium.unwrap_or(Medium::Color), part, &shown, &mut result);
                }
            }
        }
        result
    }

    /// A small picture of a plate, redrawn when its content changed and the pointer is at rest.
    pub fn thumbnail(&mut self, ui: &Ui, w: &Workspace, plate: PlateId) -> Option<egui::TextureId> {
        let dark = ui.visuals().dark_mode;
        let key = (w.fingerprint(plate), dark);
        let known = self.thumbnails.get(&plate).map(|t| (t.key, t.texture));
        if let Some((k, texture)) = known
            && (k == key || ui.input(|i| i.pointer.any_down()))
        {
            return Some(texture);
        }
        if !self.view.is_ready() {
            return known.map(|(_, texture)| texture);
        }
        let parts: usize = w.document().on_plate(plate).map(|(o, _)| o.parts.len()).sum();
        let mut instances = self.instances(ui.ctx(), w, plate, dark, true);
        if instances.iter().filter(|i| !i.skin).count() < parts || !self.skins.is_settled() {
            return known.map(|(_, texture)| texture);
        }
        for instance in &mut instances {
            (instance.selected, instance.overhang_angle, instance.band) = (false, None, None);
        }
        let renderer = self.view.renderer(&self.render.device).clone();
        let thumbnail = self.thumbnails.entry(plate).or_insert_with(|| {
            let target = renderer.target(&self.render.device, UVec2::new(240, 140));
            let mut egui = self.render.renderer.write();
            let texture =
                egui.register_native_texture(&self.render.device, target.view(), wgpu::FilterMode::Linear);
            Thumbnail { key, target, texture }
        });
        thumbnail.key = key;
        let bounds = w.filled_bounds(plate);
        let scene = Scene { beds: vec![bed(w, plate, false)], instances, ..Scene::new(look(ui)) };
        let mut camera = Camera::default();
        camera.fit(&bounds, 240.0 / 140.0);
        renderer.render(&self.render.device, &self.render.queue, &scene, &camera, &thumbnail.target, 1.0);
        Some(thumbnail.texture)
    }

    fn forget_thumbnails(&mut self, w: &Workspace) {
        let gone: Vec<PlateId> =
            self.thumbnails.keys().copied().filter(|id| w.document().plate(*id).is_none()).collect();
        for id in gone {
            if let Some(thumbnail) = self.thumbnails.remove(&id) {
                self.render.renderer.write().free_texture(&thumbnail.texture);
            }
        }
    }
}

/// The scene in the colors of the theme.
fn look(ui: &Ui) -> SceneLook {
    let c = colors(ui);
    let base = if ui.visuals().dark_mode { SceneLook::dark() } else { SceneLook::light() };
    SceneLook {
        top: bytes(c.scene[0]),
        bottom: bytes(c.scene[1]),
        outline: bytes(c.accent),
        hover: bytes(mix(c.accent, c.scene[1], 0.45)),
        ..base
    }
}

pub(super) fn matrix(by: &DAffine3) -> Mat4 {
    Mat4::from(by.as_affine3a())
}

fn bed(w: &Workspace, plate: PlateId, active: bool) -> Bed {
    let bed = w.bed();
    Bed {
        origin: (w.plate_origin(plate) + bed.min).truncate(),
        size: bed.size().truncate(),
        round: matches!(w.volume().outline, Outline::Circle { .. }),
        active,
        excluded: w.volume().excluded.first().map(|area| {
            let points = area.outline.iter().map(|p| p.as_vec2() - bed.min.truncate());
            points.fold([Vec2::INFINITY, Vec2::NEG_INFINITY], |[a, b], p| [a.min(p), b.max(p)])
        }),
        front: 0.0,
        print: None,
    }
}

/// The copy, part and world position under a ray.
struct Pick {
    copy: InstanceId,
    part: PartId,
    triangle: u32,
    /// Seen from outside, and not through a section.
    is_front: bool,
    at: Vec3,
    normal: Vec3,
}

fn pick(w: &Workspace, ray: &Ray, section: Option<SectionPlane>) -> Option<Pick> {
    // Start where the ray enters what the section leaves, and go no further than where it leaves that.
    let (mut start, mut end) = (0.0, f32::INFINITY);
    if let Some(SectionPlane { point, normal }) = section {
        let (height, slope) = ((ray.origin - point).dot(normal), ray.direction.dot(normal));
        match (height > 0.0, -height / slope) {
            (true, t) if slope < 0.0 => start = t,
            (true, _) => return None,
            (false, t) if slope > 0.0 => end = t,
            _ => {}
        }
    }
    let ray = &Ray { origin: ray.at(start), direction: ray.direction };
    let end = end - start;
    let mut best: Option<(f32, Pick)> = None;
    for (object, copy) in w.document().instances() {
        if ray.enters(&w.world_bounds(copy)).is_none() {
            continue;
        }
        let place = w.placement(copy);
        for part in object.solids() {
            let matrix = matrix(&(place * part.transform));
            let inverse = matrix.inverse();
            // Not normalised, so distances mean the same for every part.
            let local = Ray {
                origin: inverse.transform_point3(ray.origin),
                direction: inverse.transform_vector3(ray.direction),
            };
            if let Some(hit) = picking::cast(&part.mesh, &local)
                && hit.t < end
                && best.as_ref().is_none_or(|(t, _)| hit.t < *t)
            {
                let corners = part.mesh.corners(hit.triangle as usize).map(|v| matrix.transform_point3(v));
                let normal =
                    (corners[1] - corners[0]).cross(corners[2] - corners[0]) * matrix.determinant().signum();
                let pick = Pick {
                    copy: copy.id,
                    part: part.id,
                    triangle: hit.triangle,
                    is_front: normal.dot(ray.direction) < 0.0,
                    at: ray.at(hit.t),
                    normal,
                };
                best = Some((hit.t, pick));
            }
        }
    }
    best.map(|(_, pick)| pick)
}

impl Shell {
    /// The scene under everything, with what is drawn in it. Tells the layout what is behind the panels.
    pub(super) fn scene(&mut self, ui: &mut Ui, layout: &mut Layout) {
        let rect = layout.window;
        self.viewport.rect = rect;
        self.viewport.view.camera.orthographic = self.workspace.prefs.orthographic;
        self.viewport.view.frosts = colors(ui).panel_opacity < 1.0;
        let is_first = self.viewport.view.redraws() == 0;
        let animate = !is_first && !reduced_motion(ui.ctx());
        // An edge that is dragged takes the plate along; it does not follow behind.
        let is_resizing = ui.input(|i| i.pointer.any_down());
        self.viewport.view.make_room(rect, layout.free, animate && !is_resizing);
        if let Some(bounds) = self.viewport.pending_frame.take() {
            self.viewport.view.frame(rect, &bounds, animate);
        }
        if self.workspace.stage().place().is_of_project() {
            self.project_scene(ui, layout);
        } else {
            // Printers has nothing on the plate to show.
            self.viewport.view.paint(ui, rect, &self.viewport.render, Scene::new(look(ui)));
        }
        let behind = self.viewport.view.frosted(rect, rect);
        layout.backdrop = behind.map(|(texture, _)| rslicer_ui::Backdrop { texture, covers: rect });
    }

    fn project_scene(&mut self, ui: &mut Ui, layout: &Layout) {
        let rect = layout.window;
        let plate = self.workspace.plate();
        let toolpaths = self.workspace.shows_toolpaths() && self.workspace.result(plate).is_some();

        let medium = self.workspace.medium().filter(|_| !toolpaths);
        let (shift, alt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt));
        let busy = self.viewport.drag.is_some()
            || self.viewport.lasso.is_some()
            || self.viewport.paint.is_painting();
        let orbit = !busy && (!shift || toolpaths || medium.is_some());
        let response = ui.interact(rect, region_id(), egui::Sense::click_and_drag());
        self.begins(Region::Stage, region_id());
        // The brush changes its size with the wheel then.
        let keeps_still = medium.is_some() && alt;
        self.navigate(ui, &response, orbit, keeps_still);
        response.widget_info(|| {
            let count = self.workspace.document().on_plate(plate).count();
            let text = crate::state::workspace::counted(count, "object");
            egui::WidgetInfo::labeled(egui::Role::Image, true, format!("Plate with {text}"))
        });
        self.viewport.cut =
            self.knife_section().filter(|_| !toolpaths).or_else(|| self.workspace.section_plane());
        match medium {
            Some(_) => self.paint_pointer(ui, &response),
            None if !toolpaths => {
                if self.workspace.tool == Tool::Cut {
                    self.knife_pointer(ui, &response);
                } else {
                    self.point(ui, &response);
                }
            }
            None => {}
        }
        if !Self::is_typing(ui) {
            match medium {
                Some(medium) => self.paint_keys(ui, medium),
                None => self.arrow_keys(ui, toolpaths),
            }
        }

        let scene = self.contents(ui, toolpaths);
        self.viewport.view.paint(ui, rect, &self.viewport.render, scene);
        self.viewport.meshes.sweep();
        self.viewport.sweep_paint(&self.workspace);
        if !toolpaths {
            self.viewport.skins.sweep();
        }
        self.viewport.forget_thumbnails(&self.workspace);
        for trouble in self.viewport.take_trouble() {
            self.workspace.fail(trouble);
        }

        if let Some(area) = self.viewport.lasso_area {
            let c = colors(ui);
            let stroke = Stroke::new(1.0, c.accent);
            ui.painter().rect(area, 0.0, c.accent.gamma_multiply(0.12), stroke, StrokeKind::Inside);
        }
        if self.is_preparing() {
            self.gizmo(ui, rect);
            self.knife_overlay(ui, rect);
            self.measure_overlay(ui, rect, response.hovered());
            self.rest_overlay(ui, rect, response.hovered());
            self.brush_ring(ui);
            self.height_curve(ui, layout);
            self.ears_overlay(ui, rect, response.hovered());
        }
        rslicer_ui::theme::focus_ring(ui, &response, layout.stage);

        if !toolpaths && medium.is_none() {
            self.context_menu(&response);
        }
    }

    /// Moves the camera the way the user is used to. `is_free` tells whether a drag with the left button means nothing else.
    fn navigate(&mut self, ui: &Ui, response: &egui::Response, is_free: bool, keeps_still: bool) {
        let mouse = self.workspace.prefs.mouse;
        let held = ui.input(|i| Held {
            shift: i.modifiers.shift,
            command: i.modifiers.command,
            alt: i.modifiers.alt,
        });
        let mut inputs = Vec::new();
        for (button, pointer) in [
            (MouseButton::Left, PointerButton::Primary),
            (MouseButton::Middle, PointerButton::Middle),
            (MouseButton::Right, PointerButton::Secondary),
        ] {
            if response.dragged_by(pointer) {
                inputs.push(Input::Drag { button, by: response.drag_delta().into(), is_free });
            }
        }
        if response.hovered() && !keeps_still {
            let is_swipe = |event: &egui::Event| {
                matches!(event, egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, .. })
            };
            let (scroll, mut is_trackpad, pinch) =
                ui.input(|i| (i.smooth_scroll_delta(), i.events.iter().any(is_swipe), i.zoom_delta()));
            // Momentum keeps arriving after the last event. It is still the gesture that caused it.
            let memory = Id::unique("trackpad");
            if is_trackpad || scroll == egui::Vec2::ZERO {
                ui.data_mut(|d| d.insert_temp(memory, is_trackpad));
            } else {
                is_trackpad = ui.data(|d| d.get_temp(memory)).unwrap_or(false);
            }
            inputs.push(match (pinch != 1.0, is_trackpad) {
                (true, _) => Input::Pinch(pinch),
                (_, true) => Input::Swipe(scroll.into()),
                _ => Input::Wheel(scroll.y),
            });
        }
        let size = Vec2::new(response.rect.width(), response.rect.height());
        let view = &mut self.viewport.view;
        for action in inputs.into_iter().filter_map(|input| mouse.camera(input, held)) {
            view.motion.cancel();
            match action {
                CameraAction::Orbit(by) => view.camera.orbit(by.into()),
                CameraAction::Pan(by) => view.camera.pan(by.into(), size.y),
                CameraAction::Zoom { factor, at_pointer } => {
                    let pointer = response.hover_pos().filter(|_| at_pointer);
                    let at = pointer.unwrap_or(response.rect.center()) - response.rect.min;
                    view.camera.zoom(factor, Vec2::new(at.x, at.y), size);
                }
            }
        }
    }

    fn is_typing(ui: &Ui) -> bool {
        ui.ctx().text_edit_focused()
    }

    /// What is in the scene.
    fn contents(&mut self, ui: &Ui, toolpaths: bool) -> Scene {
        let shown = if toolpaths { self.workspace.layers_on_show() } else { None };
        let w = &self.workspace;
        let active = w.plate();
        let document = w.document().clone();
        let dark = ui.visuals().dark_mode;
        let render = self.viewport.render.clone();
        self.viewport.bed_print.update(&render.device, &render.queue, ui.ctx(), w);
        let mut scene = Scene::new(look(ui));
        self.viewport.object_band = self.height_band().filter(|_| !toolpaths);
        self.viewport.budget = BUDGET;
        for plate in &document.plates {
            if toolpaths && plate.id != active {
                continue;
            }
            let (front, print) = (self.viewport.bed_print.front(), self.viewport.bed_print.get().cloned());
            scene.beds.push(Bed { front, print, ..bed(w, plate.id, plate.id == active) });
            if !toolpaths {
                scene.instances.extend(self.viewport.instances(ui.ctx(), w, plate.id, dark, false));
            }
        }
        if toolpaths && let Some(shown) = shown {
            let mode = w.color_mode();
            let device = &self.viewport.render.device;
            if let Some(path) = self.viewport.paths.get(device, ui.ctx(), &shown.sliced.toolpath, mode) {
                scene.toolpaths.push(ToolpathView {
                    path,
                    offset: w.plate_origin(active),
                    layers: shown.range,
                    moves: shown.at,
                    visibility: w.visibility(),
                    palette: Arc::new(w.path_colors()),
                    focus_top: shown.dims_below,
                    fade: if w.is_stale(active) { 0.55 } else { 0.0 },
                });
            }
        }
        scene.instances.extend(self.viewport.fill_preview(&self.workspace).filter(|_| !toolpaths));
        if !toolpaths {
            let accent = bytes(colors(ui).accent);
            scene.instances.extend(self.knife_instances(ui.ctx(), accent));
        }
        scene.section = self.viewport.cut;
        scene
    }

    /// What is under a place on the screen.
    fn pick(&self, at: Pos2) -> Option<Pick> {
        let ray = self.viewport.view.ray(self.viewport.rect, at);
        pick(&self.workspace, &ray, self.viewport.cut)
    }

    /// Selecting, dragging objects, the lasso, and tools that work by clicking.
    fn point(&mut self, ui: &mut Ui, response: &egui::Response) {
        let rect = self.viewport.rect;
        let Some(pointer) = ui.input(|i| i.pointer.interact_pos()) else { return };
        let (shift, command) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
        if self.slide(ui, response) {
            return;
        }
        self.viewport.lasso_area = None;
        let can_move = matches!(self.workspace.tool, Tool::Select | Tool::Move | Tool::Emboss);
        if response.drag_started_by(PointerButton::Primary) {
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pointer);
            let hit = self.pick(origin);
            let is_empty = hit.is_none() && self.workspace.prefs.mouse.leaves_left();
            if shift || is_empty {
                self.viewport.lasso = Some(origin);
            } else if let Some(hit) = hit.filter(|_| can_move) {
                if !self.workspace.selection.copies.contains(&hit.copy) {
                    self.workspace.select([hit.copy], command);
                }
                self.viewport.view.motion.cancel();
                self.begin_drag(Some(hit.at));
            }
        }
        if response.dragged_by(PointerButton::Primary)
            && let Some(drag) = &self.viewport.drag
            && let Some(grip) = drag.grip
            && let Some(to) = self.viewport.view.ray(rect, pointer).plane(grip, Vec3::Z)
        {
            let by = (to - grip) * Vec3::new(1.0, 1.0, 0.0);
            let (from, center, tag) = (drag.from.clone(), drag.center, drag.tag);
            self.workspace.drag(&from, center, GizmoDrag::Translate(by), tag);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if let Some(start) = self.viewport.lasso {
            let area = Rect::from_two_pos(start, pointer);
            self.viewport.lasso_area = Some(area);
            if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
                (self.viewport.lasso, self.viewport.lasso_area) = (None, None);
                self.select_area(area, command);
            }
        }
        if response.drag_stopped() && self.viewport.drag.as_ref().is_some_and(|d| d.grip.is_some()) {
            self.viewport.drag = None;
            self.workspace.drop_selection();
        }
        if response.clicked_by(PointerButton::Primary) || response.clicked_by(PointerButton::Secondary) {
            let hit = self.pick(pointer);
            let secondary = response.clicked_by(PointerButton::Secondary);
            match (hit, self.workspace.tool) {
                (hit, Tool::PlaceOnFace) if !secondary => {
                    if self.rest_click(hit.as_ref(), pointer) {
                        self.workspace.put_tool_away();
                    }
                }
                (hit, Tool::Measure) if !secondary => {
                    self.measure_click(&ui.ctx().clone(), hit.as_ref(), pointer);
                }
                (_, Tool::Ears) if !secondary && self.ear_click(pointer) => {}
                // Clicking what is written on does not end the writing.
                (Some(hit), Tool::Emboss) if self.workspace.selection.copies.contains(&hit.copy) => {}
                (Some(hit), _) => {
                    let already = self.workspace.selection.copies.contains(&hit.copy);
                    if !(secondary && already) {
                        self.workspace.select([hit.copy], shift || command);
                    }
                }
                (None, _) if !(shift || command) => {
                    self.workspace.run(Command::Deselect);
                    if let Some(at) = self.viewport.plate_point(pointer) {
                        self.enter_plate(at);
                    }
                }
                _ => {}
            }
        }
        if response.double_clicked() && !self.workspace.selection.is_empty() {
            let part = self.pick(pointer).map(|hit| hit.part);
            if !part.is_some_and(|part| self.workspace.edit_lettering(part)) {
                self.workspace.run(Command::Frame);
            }
        }
    }

    fn enter_plate(&mut self, at: Vec2) {
        if let Some((plate, _)) = self.workspace.plate_under(at) {
            self.workspace.set_plate(plate);
        }
    }

    fn begin_drag(&mut self, grip: Option<Vec3>) {
        self.viewport.drags += 1;
        self.viewport.drag = Some(Drag {
            from: self.workspace.grab(),
            center: self.workspace.selection_bounds().center(),
            grip,
            tag: Id::unique(("drag", self.viewport.drags)).value(),
        });
    }

    fn project(&self, at: Vec3) -> Option<Pos2> {
        self.viewport.on_screen(at)
    }

    fn select_area(&mut self, area: Rect, extend: bool) {
        let document = self.workspace.document().clone();
        let inside: Vec<InstanceId> = document
            .on_plate(self.workspace.plate())
            .filter(|(_, copy)| {
                let bounds = self.workspace.world_bounds(copy);
                !bounds.is_empty() && self.project(bounds.center()).is_some_and(|p| area.contains(p))
            })
            .map(|(_, copy)| copy.id)
            .collect();
        self.workspace.select(inside, extend);
    }

    fn style(ui: &Ui) -> GizmoStyle {
        let c = colors(ui);
        GizmoStyle {
            axes: c.axes,
            ink: c.ink,
            plate: c.raised,
            highlight: c.accent,
            font: Type::ValueSmall.font(),
        }
    }

    fn gizmo(&mut self, ui: &mut Ui, rect: Rect) {
        let mode = match self.workspace.tool {
            Tool::Move => GizmoMode::Move,
            Tool::Rotate => GizmoMode::Rotate,
            Tool::Scale => GizmoMode::Scale,
            _ => return,
        };
        let bounds = self.workspace.selection_bounds();
        if bounds.is_empty() {
            return;
        }
        let style = Self::style(ui);
        let camera = self.viewport.view.camera;
        let gizmo = Gizmo {
            mode,
            center: bounds.center(),
            half_size: bounds.size() / 2.0,
            camera: &camera,
            style: &style,
            typed: None,
        };
        let response = gizmo.show(ui, Id::unique("gizmo"), rect);
        if response.started {
            self.begin_drag(None);
        }
        if let (Some(change), Some(drag)) = (response.drag, &self.viewport.drag) {
            let (from, center, tag) = (drag.from.clone(), drag.center, drag.tag);
            self.workspace.drag(&from, center, change, tag);
        }
        if response.finished {
            self.viewport.drag = None;
            self.workspace.drop_selection();
        }
    }

    fn arrow_keys(&mut self, ui: &Ui, toolpaths: bool) {
        let free = ui.memory(|m| m.focused().is_none_or(|id| id == region_id()));
        if !free {
            return;
        }
        let (mut x, mut y, shift) = ui.input(|i| {
            let axis = |plus, minus| i.num_presses(plus) as i32 - i.num_presses(minus) as i32;
            (axis(Key::ArrowRight, Key::ArrowLeft), axis(Key::ArrowUp, Key::ArrowDown), i.modifiers.shift)
        });
        if (x, y) == (0, 0) {
            return;
        }
        if !toolpaths {
            let step = if shift { 1.0 } else { 10.0 };
            self.workspace.transform_selection("Nudge", Some(0x4E_55), false, |placed| {
                DAffine3::from_translation(DVec3::new(f64::from(x), f64::from(y), 0.0) * step)
                    * placed.transform
            });
            return;
        }
        if shift {
            (x, y) = (x * 10, y * 10);
        }
        if y != 0 {
            self.workspace.step_layers(y);
        } else {
            self.workspace.step_moves(x);
        }
    }

    fn context_menu(&mut self, response: &egui::Response) {
        Popup::context_menu(response).show(|ui| {
            if let Some(part) = self.workspace.selected_lettering() {
                if menu_row(ui, Some(Icon::Type), "Change text or drawing", "", true) {
                    self.workspace.edit_lettering(part);
                }
                menu_divider(ui);
            }
            let entries = self.workspace.scene_menu();
            menus::entries(ui, &mut self.workspace, &entries);
        });
    }

    // ---- What floats on top ----

    /// Whether the project can be worked on, rather than looked at.
    fn is_preparing(&self) -> bool {
        self.workspace.stage().place() == Place::Prepare && !self.workspace.is_viewing()
    }

    pub(super) fn has_drop_target(&self) -> bool {
        let w = &self.workspace;
        w.stage().place().is_of_project() && !w.is_viewing() && w.document().objects.is_empty()
    }

    /// Everything over the scene and between the panels.
    pub(super) fn stage(&mut self, ui: &mut Ui, layout: &Layout) {
        if !self.workspace.stage().place().is_of_project() {
            return self.printers_stage(ui, layout);
        }
        self.focus_hint(ui, layout);
        if self.workspace.stage().is_focused() {
            return;
        }
        if self.has_drop_target() {
            self.empty_plate(ui, layout);
        }
        self.view_controls(ui, layout);
        if let Some(section) = self.workspace.section() {
            self.section_bar(ui, layout, section);
        }
        if self.is_preparing() {
            self.tool_options(ui, layout);
            self.dock(ui, layout);
        } else if self.workspace.stage().place() == Place::Preview {
            self.toolpath_controls(ui, layout);
        }
    }

    /// Where the camera stands and how it looks: the axes, and buttons for the rest.
    fn view_controls(&mut self, ui: &mut Ui, layout: &Layout) {
        if let Some((center, radius)) = layout.navigator() {
            let style = Self::style(ui);
            let camera = self.viewport.view.camera;
            match navigator(ui, Id::unique("navigator"), center, radius, &camera, &style) {
                Some(Navigation::Look(view)) => {
                    let mut to = camera;
                    to.look(view);
                    let animate = !reduced_motion(ui.ctx());
                    self.viewport.view.motion.fly(&mut self.viewport.view.camera, to, animate);
                }
                Some(Navigation::Orbit(by)) => {
                    self.viewport.view.motion.cancel();
                    self.viewport.view.camera.orbit(by);
                }
                None => {}
            }
        }
        let is_upright = layout.has_upright_controls;
        let surface = Surface::panel().margin(space::S as i8);
        layout.view_controls().show(ui, Id::unique("view controls"), surface, |ui| {
            let direction = if is_upright {
                egui::Layout::top_down(Align::Min)
            } else {
                egui::Layout::left_to_right(Align::Min)
            };
            ui.with_layout(direction, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                for command in [Command::Frame, Command::Section, Command::Overhangs, Command::Orthographic] {
                    let icon =
                        if command == Command::Orthographic { Icon::Perspective } else { command.icon() };
                    let name = tip(ui, &self.workspace, command);
                    let is_on = self.workspace.is_on(command);
                    if icon_toggle(ui, icon, &name, is_on, size::PRIMARY).clicked() {
                        self.workspace.run(command);
                    }
                }
            });
        });
    }

    fn tool_options(&mut self, ui: &mut Ui, layout: &Layout) {
        // High panels would hide the plate from above the dock.
        let (strip, aside) = (layout.strip(), layout.aside());
        match self.workspace.tool {
            Tool::Move | Tool::Rotate | Tool::Scale if !self.workspace.selection.is_empty() => {
                self.transform_panel(ui, strip);
            }
            Tool::Ears => self.ears_panel(ui, aside),
            Tool::Emboss => self.lettering_panel(ui, aside),
            Tool::Layers => self.heights_panel(ui, aside),
            Tool::Cut => self.knife_panel(ui, aside),
            Tool::Simplify => self.simplify_panel(ui, aside),
            Tool::Combine => self.combine_panel(ui, aside),
            Tool::PlaceOnFace => self.hint(ui, strip, "Click the face that should lie on the plate."),
            Tool::Measure => self.measure_panel(ui, aside),
            Tool::Move | Tool::Rotate | Tool::Scale => self.hint(ui, strip, "Select something first."),
            Tool::Paint(medium) => self.paint_panel(ui, aside, medium),
            Tool::Select => self.matching_panel(ui, aside, 252.0),
        }
    }

    fn hint(&mut self, ui: &mut Ui, slot: Slot, text: &str) {
        let shown =
            slot.show(ui, Id::unique("hint"), Surface::bar().margin(egui::Margin::symmetric(12, 4)), |ui| {
                label(ui, text, Type::Body);
            });
        self.strip = Some(shown.response.rect);
    }

    /// Exact numbers for the tool in use.
    fn transform_panel(&mut self, ui: &mut Ui, slot: Slot) {
        let Some(numbers) = self.workspace.numbers() else { return };
        let is_scale = numbers.percents.is_some();
        let style = Self::style(ui);
        let width = slot.most.x;
        let surface = Surface::panel().margin(egui::Margin::symmetric(12, 8));
        let shown = slot.show(ui, Id::unique("transform"), surface, |ui| {
            ui.spacing_mut().item_spacing = vec2(space::S, space::S);
            ui.set_max_width(width - 2.0 * space::INSET);
            ui.horizontal_wrapped(|ui| {
                label(ui, numbers.title, Type::Strong);
                for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                    label_color(ui, name, Type::Strong, style.axes[axis]);
                    // Not that of the last selection, should it change while somebody types.
                    let copies = &self.workspace.selection.copies;
                    let id = Id::unique(("transform", numbers.title, axis, copies));
                    let mut value = numbers.values[axis];
                    let field = NumberField::new(name, &mut value).unit(numbers.unit).step(1.0);
                    let response = field.decimals(2).width(96.0).show(ui, id);
                    if response.changed() {
                        let tag = response.dragged().then(|| id.value());
                        self.workspace.set_number(axis, value, tag);
                    }
                    if response.drag_stopped() {
                        self.workspace.seal();
                    }
                }
                let (command, text) = if self.workspace.is_on(Command::Move) {
                    (Command::DropToPlate, "Drop to plate")
                } else {
                    (Command::ResetTransform, "Reset")
                };
                if ui.add(Button::quiet(text).icon(command.icon())).clicked() {
                    self.workspace.run(command);
                }
            });
            if let Some(percents) = numbers.percents.filter(|_| is_scale) {
                ui.horizontal_wrapped(|ui| self.percents(ui, percents));
            }
            if numbers.is_for_several {
                label(ui, "Applies to all selected", Type::Small);
            }
        });
        self.strip = Some(shown.response.rect);
    }

    fn percents(&mut self, ui: &mut Ui, percents: [f64; 3]) {
        for (axis, mut percent) in percents.into_iter().enumerate() {
            let id = Id::unique(("transform percent", axis, &self.workspace.selection.copies));
            let name = ["Scale X", "Scale Y", "Scale Z"][axis];
            let field = NumberField::new(name, &mut percent).unit("%").step(1.0);
            let response = field.decimals(1).width(82.0).range(1.0, 100_000.0).show(ui, id);
            if response.changed() {
                let tag = response.dragged().then(|| id.value());
                self.workspace.set_percent(axis, percent, tag);
            }
            if response.drag_stopped() {
                self.workspace.seal();
            }
        }
        let mut is_even = self.workspace.keeps_proportions();
        if switch(ui, &mut is_even, "Keep proportions").clicked() {
            self.workspace.keep_proportions(is_even);
        }
        label(ui, "Keep proportions", Type::Body);
        for command in [Command::MirrorX, Command::MirrorY, Command::MirrorZ] {
            let letter = command.id().trim_start_matches("mirror-").to_uppercase();
            let response = ui.add(Button::quiet(&letter).icon(command.icon()));
            if response.on_hover_text(command.title()).clicked() {
                self.workspace.run(command);
            }
        }
    }

    /// What to do with an empty project.
    fn empty_plate(&mut self, ui: &mut Ui, layout: &Layout) {
        let recent = self.workspace.recent_files(3);
        let rows = recent.len() as f32 * row_height(ui) + if recent.is_empty() { 0.0 } else { space::L };
        let rect = layout.center(vec2(380.0, 252.0 + rows));
        cover(ui, Id::unique("drop target"), rect);
        let is_over = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        drop_target(&mut child, rect.size(), is_over, |ui| {
            let c = colors(ui);
            ui.spacing_mut().item_spacing = vec2(space::XS, space::S);
            label(ui, "Drop a model here", Type::Title);
            label_color(ui, "Models, projects, drawings and G-code", Type::Small, c.ink_2);
            ui.add_space(space::S);
            let open = Button::primary("Open…").icon(Icon::FolderOpen).min_width(148.0);
            if ui.add(open).on_hover_text(tip(ui, &self.workspace, Command::Open)).clicked() {
                self.workspace.run(Command::Open);
            }
            ui.add_space(space::M);
            label_color(ui, "or start with a shape", Type::Small, c.ink_2);
            for row in ADDS.chunks(4) {
                centered_row(ui, row, |ui, command| {
                    let name = command.title().trim_start_matches("Add ");
                    let name = name[..1].to_uppercase() + &name[1..];
                    if ui.add(Button::quiet(&name).icon(command.icon())).clicked() {
                        self.workspace.run(*command);
                    }
                });
            }
            if recent.is_empty() {
                return;
            }
            ui.add_space(space::S);
            for path in &recent {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let button = ui.add(Button::quiet(&name).icon(Icon::File));
                if button.on_hover_text(path.display().to_string()).clicked() {
                    self.workspace.open(path, None);
                }
            }
        });
    }

    fn section_bar(&mut self, ui: &mut Ui, layout: &Layout, mut section: Section) {
        let mut slot = layout.strip();
        // The options of a tool come first.
        if let Some(strip) = self.strip {
            slot.at.y = strip.top() - space::GAP;
        }
        let surface = Surface::bar().margin(egui::Margin::symmetric(12, 6));
        let shown = slot.show(ui, Id::unique("section"), surface, |ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            label(ui, "Cut away", Type::Body);
            let axes = [(0, "X"), (1, "Y"), (2, "Z")];
            segmented(ui, &mut section.axis, &axes, false);
            let mut at = f64::from(section.at);
            slider(ui, "Position of the section", &mut at, 0.0..=1.0, 140.0);
            section.at = at as f32;
            if icon_button(ui, Icon::FlipHorizontal, "Show the other side").clicked() {
                section.flipped = !section.flipped;
            }
            !icon_button(ui, Icon::X, "Close section view").clicked()
        });
        self.strip = Some(shown.response.rect);
        self.workspace.cut_away(shown.inner.then_some(section));
    }

    fn toolpath_controls(&mut self, ui: &mut Ui, layout: &Layout) {
        let Some(shown) = self.workspace.layers_on_show() else { return };
        let rule = layout.layer_rule;
        let marks: Vec<Mark> = shown
            .events
            .iter()
            .map(|event| Mark { layer: event.layer, icon: event.icon, name: event.name })
            .collect();
        let mut range = shown.range;
        cover(ui, Id::unique("layer rule"), rule);
        let response = layer_rule(ui, Id::unique("layers"), rule, &shown.tops, &mut range, &marks);
        if response.changed {
            self.workspace.show_layers(range);
        }
        self.layer_menu(ui, &response);

        // Moves of the top layer.
        let Some(shown) = self.workspace.layers_on_show() else { return };
        let area = layout.scrubber;
        cover(ui, Id::unique("moves"), area);
        let surface = Surface::capsule().backdrop(layout.backdrop).margin(egui::Margin::symmetric(8, 0));
        surface.show_in(ui, area, |ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            let (icon, name) = if shown.is_playing {
                (Icon::Pause, "Stop playing")
            } else {
                (Icon::Play, "Play this layer")
            };
            if icon_button(ui, icon, name).clicked() {
                self.workspace.toggle_playing();
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                let name = tip(ui, &self.workspace, Command::GcodeText);
                let is_on = self.workspace.is_on(Command::GcodeText);
                if icon_toggle(ui, Icon::Type, &name, is_on, size::TARGET).clicked() {
                    self.workspace.run(Command::GcodeText);
                }
                let name = "Dim the layers below";
                if icon_toggle(ui, Icon::Layers2, name, shown.dims_below, size::TARGET).clicked() {
                    self.workspace.toggle_dimming();
                }
                ui.with_layout(egui::Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let width = ui.available_width();
                    ui.allocate_ui(vec2(width, 20.0), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = space::M;
                            label(ui, &shown.title, Type::Strong);
                            let more = shown.doing.as_ref().map_or_else(
                                || shown.detail.clone(),
                                |doing| format!("{} · {doing}", shown.detail),
                            );
                            truncated(ui, &more, Type::Small, colors(ui).ink_2);
                        });
                    });
                    let (mut at, count) = (shown.at, shown.moves.len());
                    if move_scrubber(ui, Id::unique("scrubber"), width, &mut at, count, area.top() - 6.0) {
                        self.workspace.show_moves(at);
                    }
                });
            });
        });
        if self.workspace.play(ui.input(|i| i.stable_dt).min(0.1)) {
            ui.ctx().request_repaint();
        }
        self.nozzle_marker(ui, layout.window, shown.nozzle);
        if self.workspace.is_on(Command::GcodeText) {
            let top = shown.range[1];
            let key = (Arc::as_ptr(&shown.sliced.toolpath) as usize, top);
            if self.viewport.text.0 != key {
                self.viewport.text = (key, shown.sliced.gcode.layer(top));
            }
            let aside = layout.aside();
            let area = Rect::from_min_size(aside.at, vec2(340.0_f32.min(aside.most.x), aside.most.y));
            let text = &self.viewport.text.1;
            cover(ui, Id::unique("gcode"), area);
            let surface = Surface::panel().backdrop(layout.backdrop).margin(space::M as i8);
            surface.show_in(ui, area, |ui| {
                gcode_text(ui, text, text.line_of_move(shown.at.saturating_sub(1)));
            });
        } else if self.viewport.text.0 != (0, 0) {
            self.viewport.text = Default::default();
        }
    }

    fn nozzle_marker(&self, ui: &Ui, rect: Rect, at: Option<Vec3>) {
        let c = colors(ui);
        let origin = self.workspace.plate_origin(self.workspace.plate());
        if let Some(p) = at.and_then(|at| self.project(at + origin)) {
            // A nozzle: a cone standing on the point it prints.
            let painter = ui.painter_at(rect);
            let points = vec![
                p,
                p + vec2(-7.0, -13.0),
                p + vec2(-7.0, -22.0),
                p + vec2(7.0, -22.0),
                p + vec2(7.0, -13.0),
            ];
            painter.add(egui::Shape::convex_polygon(points, c.accent, Stroke::new(1.5, c.raised)));
        }
    }
}

/// Buttons in the middle of a column. Their width is known from the frame before.
fn centered_row<T>(ui: &mut Ui, items: &[T], mut add: impl FnMut(&mut Ui, &T)) {
    let id = ui.auto_id_with("centered row");
    let known: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    let used = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(((ui.available_width() - known) / 2.0).max(0.0));
        let start = ui.cursor().left();
        items.iter().for_each(|item| add(ui, item));
        ui.min_rect().right() - start
    });
    if (used.inner - known).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, used.inner));
        ui.ctx().request_discard("measuring a row");
    }
}

/// The commands of a layer, with the one that made the last visible move.
fn gcode_text(ui: &mut Ui, gcode: &LayerText, line: usize) {
    const ROW: f32 = 18.0;
    let c = colors(ui);
    ui.spacing_mut().item_spacing.y = 0.0;
    let id = Id::unique("gcode-line");
    let moved = ui.data(|d| d.get_temp::<usize>(id)) != Some(line);
    ui.data_mut(|d| d.insert_temp(id, line));
    let mut scroll = ScrollArea::both().auto_shrink([false, false]).id_salt("gcode");
    if moved {
        let top = line as f32 * ROW - ui.available_height() / 2.0;
        scroll = scroll.vertical_scroll_offset(top.max(0.0));
    }
    scroll.show_rows(ui, ROW, gcode.len(), |ui, rows| {
        for i in rows {
            let text = gcode.line(i);
            let (_, rect) = ui.allocate_space(vec2(ui.available_width().max(320.0), ROW));
            if i == line {
                ui.painter().rect_filled(rect, 2.0, c.accent_soft);
            }
            let number = (i + 1).to_string();
            let gutter = rect.left_center() + vec2(58.0, 0.0);
            ui.painter().text(gutter, Align2::RIGHT_CENTER, number, Type::ValueSmall.font(), c.ink_3);
            let ink = if text.starts_with(';') { c.ink_3 } else { c.ink };
            let at = rect.left_center() + vec2(68.0, 0.0);
            ui.painter().text(at, Align2::LEFT_CENTER, rslicer_ui::line(text), Type::ValueSmall.font(), ink);
        }
    });
}
