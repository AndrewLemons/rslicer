//! The plate: models, toolpaths and the tools that float over them.

mod ears;
mod events;
mod heights;
mod lettering;
mod matching;
mod measure;
mod paint;
mod shaping;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::{
    Align, Align2, Id, Key, Layout, PointerButton, Popup, Pos2, Rect, ScrollArea, Sense, Stroke, StrokeKind,
    Ui, pos2, vec2,
};
use egui_wgpu::RenderState;
use glam::{DAffine3, DVec3, Mat4, UVec2, Vec2, Vec3};
use rslicer_mesh::BooleanOp;
use rslicer_model::{InstanceId, ObjectId, Outline, PartId, PartKind, PlateId};
use rslicer_render::{
    Aabb, Backdrop, Bed, Camera, ColorMode, Feature, Gizmo, GizmoDrag, GizmoMode, GizmoStyle, Instance, Kind,
    Ray, Scene, SectionPlane, Target, ToolpathView, ValueRange, View, Viewport, Visibility, navigator,
};
use rslicer_ui::theme::{Type, colors, reduced_motion};
use rslicer_ui::{
    Button, Icon, Mark, NumberField, badge, bottom_of, icon_button, icon_toggle, label, label_color,
    layer_rule, move_scrubber, progress_bar, segmented, slider, switch,
};

use super::bed_print::BedPrintCache;
use super::gpu::{MeshCache, PathCache, SkinCache, survive_errors};
use super::{Shell, bytes, duration, floating, menu_item, menu_row, tip};
use crate::engine::LayerText;

use crate::state::command::Command;
use crate::state::navigation::{Button as MouseButton, CameraAction, Held, Input};
use crate::state::picking;
use crate::state::stage::{Place, Side, Surface};
use crate::state::workspace::{Grab, Medium, Tool, Workspace, angles};

pub const SHAPES: [Command; 8] = [
    Command::AddCube,
    Command::AddCylinder,
    Command::AddSphere,
    Command::AddCone,
    Command::AddTorus,
    Command::AddDisc,
    Command::AddText,
    Command::AddDrawing,
];

/// Triangles are shown solid down to this opacity.
const SKIPPED: f32 = 0.35;
/// Commands that change the mesh of what is selected.
const RESHAPE: [Command; 7] = [
    Command::Simplify,
    Command::Combine,
    Command::Carve,
    Command::Repair,
    Command::SplitParts,
    Command::Split,
    Command::Merge,
];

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
    pub visibility: Visibility,
    pub color_mode: ColorMode,
    pub overhangs: bool,
    pub gcode: bool,
    /// The commands on show, with the toolpath and layer they are of.
    text: ((usize, usize), LayerText),
    section: Option<Section>,
    layers: Layers,
    /// Selected copies as they were when a drag began, and its pivot.
    drag: Option<Drag>,
    drags: u64,
    lasso: Option<Pos2>,
    ruler: measure::Ruler,
    heights: heights::HeightView,
    ears: ears::EarView,
    letters: lettering::LetterView,
    /// What is asked about a layer.
    pub(super) asking: Option<events::Asking>,
    uniform: bool,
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

#[derive(Clone, Copy, PartialEq)]
struct Section {
    axis: usize,
    /// 0 to 1 along the plate.
    at: f32,
    flipped: bool,
}

/// Which layers and moves are shown.
#[derive(Default)]
struct Layers {
    /// The toolpath this applies to, by address.
    of: usize,
    range: [usize; 2],
    /// Moves of the top layer; all of them if `None`.
    moves: Option<usize>,
    playing: bool,
    focus_top: bool,
}

pub fn region_id() -> Id {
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
            visibility: Visibility::default(),
            color_mode: ColorMode::default(),
            overhangs: false,
            gcode: false,
            text: Default::default(),
            section: None,
            layers: Layers::default(),
            drag: None,
            drags: 0,
            lasso: None,
            ruler: measure::Ruler::default(),
            heights: heights::HeightView::default(),
            ears: ears::EarView::default(),
            letters: Default::default(),
            asking: None,
            object_band: None,
            uniform: true,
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
    pub(super) fn studio(&mut self) -> Option<super::pictures::Studio> {
        let ready = self.view.is_ready();
        ready.then(|| super::pictures::Studio {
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

    pub fn toggle_section(&mut self) {
        self.section = match self.section {
            Some(_) => None,
            None => Some(Section { axis: 1, at: 0.5, flipped: true }),
        };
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

    pub fn show_layers(&mut self, range: [usize; 2]) {
        self.layers.range = range;
        self.layers.moves = None;
    }

    pub fn layer_range(&self) -> [usize; 2] {
        self.layers.range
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

    fn backdrop(&self, ui: &Ui) -> Backdrop {
        let c = colors(ui);
        let dark = ui.visuals().dark_mode;
        Backdrop {
            top: bytes(c.scene[0]),
            bottom: bytes(c.scene[1]),
            bed: bytes(if dark { c.raised } else { c.panel }),
            grid: bytes(if dark { c.outline } else { c.ink_3 }),
            accent: bytes(c.accent),
        }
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
                    overhang_angle: ((self.overhangs || only_overhangs) && part.is_solid())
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
        let backdrop = {
            let c = colors(ui);
            Backdrop {
                top: bytes(c.scene[0]),
                bottom: bytes(c.scene[1]),
                bed: bytes(c.raised),
                grid: bytes(c.outline),
                accent: bytes(c.outline),
            }
        };
        let bounds = w.filled_bounds(plate);
        let scene = Scene { beds: vec![bed(w, plate, false)], instances, ..Scene::empty(backdrop) };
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
    pub(super) fn viewport_panel(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        self.viewport.rect = rect;
        self.viewport.view.camera.orthographic = self.workspace.prefs.orthographic;
        if let Some(bounds) = self.viewport.pending_frame.take() {
            // Beside the panels of the tool in use, not behind them.
            let has_panel = !matches!(self.workspace.tool, Tool::Select | Tool::PlaceOnFace)
                || self.workspace.matching.is_some();
            let left = match has_panel {
                _ if rect.width() <= 500.0 => 0.0,
                true => 300.0,
                false => 60.0,
            };
            let right =
                if self.workspace.tool == Tool::Layers && left > 0.0 { heights::CURVE + 12.0 } else { 0.0 };
            let view = &mut self.viewport.view;
            let mut to = view.camera;
            to.fit(&bounds, (rect.width() - left - right) / rect.height().max(1.0));
            let ray = to.ray(
                Vec2::new((rect.width() - left + right) / 2.0, rect.height() / 2.0),
                Vec2::new(rect.width(), rect.height()),
            );
            let straight =
                to.ray(Vec2::new(rect.width(), rect.height()) / 2.0, Vec2::new(rect.width(), rect.height()));
            if let Some(target) = ray.plane(to.target, straight.direction) {
                to.target = target;
            }
            let animate = view.redraws() > 0 && !reduced_motion(ui.ctx());
            view.motion.fly(&mut view.camera, to, animate);
        }
        let plate = self.workspace.plate();
        self.follow_result(plate);
        let toolpaths = self.workspace.shows_toolpaths() && self.workspace.result(plate).is_some();

        let medium = self.workspace.medium().filter(|_| !toolpaths);
        let (shift, alt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt));
        let busy = self.viewport.drag.is_some()
            || self.viewport.lasso.is_some()
            || self.viewport.paint.is_painting();
        let orbit = !busy && (!shift || toolpaths || medium.is_some());
        let response = ui.interact(rect, region_id(), egui::Sense::click_and_drag());
        // The brush changes its size with the wheel then.
        let keeps_still = medium.is_some() && alt;
        self.navigate(ui, &response, orbit, keeps_still);
        response.widget_info(|| {
            let count = self.workspace.document().on_plate(plate).count();
            let text = crate::state::workspace::counted(count, "object");
            egui::WidgetInfo::labeled(egui::Role::Image, true, format!("Plate with {text}"))
        });
        self.viewport.cut =
            self.knife_section().filter(|_| !toolpaths).or_else(|| self.section_plane(toolpaths));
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

        let scene = self.scene(ui, toolpaths);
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

        if !toolpaths {
            self.gizmo(ui, rect);
            self.knife_overlay(ui, rect);
            self.measure_overlay(ui, rect, response.hovered());
            self.rest_overlay(ui, rect, response.hovered());
            self.brush_ring(ui);
            self.height_curve(ui, rect);
            self.ears_overlay(ui, rect, response.hovered());
        }
        rslicer_ui::theme::focus_ring(ui, &response, rect.shrink(2.0));

        self.overlay(ui, rect, toolpaths);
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

    /// Shows a new result from its last layer.
    fn follow_result(&mut self, plate: PlateId) {
        let Some(sliced) = self.workspace.result(plate).map(|r| &r.sliced) else {
            self.viewport.layers.of = 0;
            return;
        };
        let of = Arc::as_ptr(&sliced.toolpath) as usize;
        let layers = &mut self.viewport.layers;
        if layers.of != of {
            let last = sliced.toolpath.layers().len().saturating_sub(1);
            // Slicing again keeps the place if there still is one.
            let keep = layers.of != 0 && layers.range[1] < last && layers.range != [0, last];
            *layers = Layers {
                of,
                range: if keep { layers.range } else { [0, last] },
                focus_top: layers.focus_top,
                ..Layers::default()
            };
        }
    }

    fn scene(&mut self, ui: &Ui, toolpaths: bool) -> Scene {
        let w = &self.workspace;
        let active = w.plate();
        let document = w.document().clone();
        let dark = ui.visuals().dark_mode;
        let render = self.viewport.render.clone();
        self.viewport.bed_print.update(&render.device, &render.queue, ui.ctx(), w);
        let mut scene = Scene::empty(self.viewport.backdrop(ui));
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
        if toolpaths && let Some(sliced) = w.result(active).map(|r| r.sliced.clone()) {
            let mode = self.viewport.color_mode;
            let device = &self.viewport.render.device;
            if let Some(path) = self.viewport.paths.get(device, ui.ctx(), &sliced.toolpath, mode) {
                let layers = &self.viewport.layers;
                let moves = sliced.toolpath.layer_moves(layers.range[1]).len();
                scene.toolpaths.push(ToolpathView {
                    path,
                    offset: w.plate_origin(active),
                    layers: layers.range,
                    moves: layers.moves.unwrap_or(moves),
                    visibility: self.viewport.visibility,
                    palette: Arc::new(palette(w, mode)),
                    focus_top: layers.focus_top,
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

    fn section_plane(&self, toolpaths: bool) -> Option<SectionPlane> {
        let (section, w) = (self.viewport.section?, &self.workspace);
        let size = w.bed().size();
        let mut normal = Vec3::ZERO;
        normal[section.axis] = if section.flipped { -1.0 } else { 1.0 };
        let span = [size.x, size.y, self.content_height(toolpaths)];
        let mut point = w.plate_bounds(w.plate()).min;
        point[section.axis] += span[section.axis] * section.at;
        Some(SectionPlane { point, normal })
    }

    /// What is under a place on the screen.
    fn pick(&self, at: Pos2) -> Option<Pick> {
        let ray = self.viewport.view.ray(self.viewport.rect, at);
        pick(&self.workspace, &ray, self.viewport.cut)
    }

    fn content_height(&self, toolpaths: bool) -> f32 {
        let plate = self.workspace.plate();
        if toolpaths && let Some(result) = self.workspace.result(plate) {
            return result.sliced.toolpath.bounds().max.z.max(1.0);
        }
        let copies =
            self.workspace.document().on_plate(plate).map(|(_, c)| self.workspace.world_bounds(c).max.z);
        copies.fold(1.0, f32::max)
    }

    /// Selecting, dragging objects, the lasso, and tools that work by clicking.
    fn point(&mut self, ui: &mut Ui, response: &egui::Response) {
        let rect = self.viewport.rect;
        let Some(pointer) = ui.input(|i| i.pointer.interact_pos()) else { return };
        let (shift, command) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
        if self.slide(ui, response) {
            return;
        }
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
            let c = colors(ui);
            let painter =
                ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, Id::unique("lasso")));
            painter.rect(
                area,
                0.0,
                c.accent.gamma_multiply(0.12),
                Stroke::new(1.0, c.accent),
                StrokeKind::Inside,
            );
            if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
                self.viewport.lasso = None;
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
        let dark = ui.visuals().dark_mode;
        let axes = if dark { [0xFF7A6E, 0x7CCB8A, 0x7FA8FF] } else { [0xC2372B, 0x2F7D42, 0x2F5BD0] };
        GizmoStyle {
            axes: axes.map(|v: u32| egui::Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)),
            ink: c.ink,
            plate: c.raised,
            highlight: c.changed,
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
        let Some(result) = self.workspace.result(self.workspace.plate()) else { return };
        let path = result.sliced.toolpath.clone();
        if shift {
            (x, y) = (x * 10, y * 10);
        }
        let layers = &mut self.viewport.layers;
        if y != 0 {
            let last = path.layers().len().saturating_sub(1) as i32;
            layers.range[1] = (layers.range[1] as i32 + y).clamp(layers.range[0] as i32, last) as usize;
            layers.moves = None;
        } else {
            let count = path.layer_moves(layers.range[1]).len() as i32;
            let at = layers.moves.map_or(count, |m| m as i32);
            layers.moves = Some((at + x).clamp(1, count.max(1)) as usize);
        }
    }

    fn context_menu(&mut self, response: &egui::Response) {
        Popup::context_menu(response).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if self.workspace.selection.is_empty() {
                for command in
                    [Command::Import, Command::Paste, Command::SelectAll, Command::Arrange, Command::Orient]
                {
                    menu_item(ui, &mut self.workspace, command);
                }
                ui.separator();
                for command in SHAPES {
                    menu_item(ui, &mut self.workspace, command);
                }
                return;
            }
            if let Some(part) = self.workspace.selected_lettering() {
                if menu_row(ui, Some(Icon::Type), "Change text or drawing", "", true) {
                    self.workspace.edit_lettering(part);
                }
                ui.separator();
            }
            for command in [Command::Duplicate, Command::FillPlate, Command::Copy, Command::Delete] {
                menu_item(ui, &mut self.workspace, command);
            }
            ui.separator();
            for command in [Command::PlaceOnFace, Command::Orient, Command::DropToPlate, Command::Frame] {
                menu_item(ui, &mut self.workspace, command);
            }
            ui.separator();
            for command in [
                Command::Split,
                Command::Merge,
                Command::MakeIndependent,
                Command::TogglePrintable,
                Command::Inches,
                Command::Meters,
            ] {
                if self.workspace.can(command) {
                    menu_item(ui, &mut self.workspace, command);
                }
            }
        });
    }

    // ---- What floats on top ----

    fn overlay(&mut self, ui: &mut Ui, rect: Rect, toolpaths: bool) {
        let plate = self.workspace.plate();
        let empty = self.workspace.document().on_plate(plate).next().is_none();
        self.mode_switch(ui, rect);
        if !toolpaths {
            self.tool_rail(ui, rect);
            if empty && self.workspace.document().objects.is_empty() {
                self.welcome(ui, rect);
            }
        }
        let radius = 30.0;
        let center = pos2(rect.right() - radius - 26.0, rect.top() + radius + 24.0);
        let style = Self::style(ui);
        let camera = self.viewport.view.camera;
        if let Some(view) = navigator(ui, Id::unique("navigator"), center, radius, &camera, &style) {
            let mut to = camera;
            to.look(view);
            let animate = !reduced_motion(ui.ctx());
            self.viewport.view.motion.fly(&mut self.viewport.view.camera, to, animate);
        }
        if let Some(section) = self.viewport.section {
            self.section_bar(ui, rect, section, toolpaths);
        }
        if toolpaths {
            self.toolpath_controls(ui, rect);
        }
        if self.workspace.shows_toolpaths() && self.workspace.is_slicing(plate) && !toolpaths {
            let job = self.workspace.activity().last().map(|j| (j.progress(), j.label.clone()));
            if let Some((progress, name)) = job {
                let area = Rect::from_center_size(rect.center_bottom() - vec2(0.0, 60.0), vec2(280.0, 62.0));
                floating(ui, Id::unique("slicing"), area, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(4.0);
                        label(ui, &name, Type::Strong);
                        ui.add_space(8.0);
                        progress_bar(ui, progress.fraction, 250.0, &name);
                    });
                });
            }
        }
    }

    fn mode_switch_area(rect: Rect) -> Rect {
        Rect::from_center_size(pos2(rect.center().x, rect.top() + 28.0), vec2(212.0, 28.0))
    }

    /// Where a panel at the left can start without covering the switch.
    fn below_switch(rect: Rect, at: Pos2, width: f32) -> Pos2 {
        let switch = Self::mode_switch_area(rect);
        if at.x + width + 8.0 > switch.left() { pos2(at.x, switch.bottom() + 12.0) } else { at }
    }

    fn mode_switch(&mut self, ui: &mut Ui, rect: Rect) {
        let plate = self.workspace.plate();
        if self.workspace.is_viewing()
            || !self.workspace.has_printable(plate) && !self.workspace.shows_toolpaths()
        {
            return;
        }
        let area = Self::mode_switch_area(rect);
        let builder = egui::UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Center));
        ui.scope_builder(builder, |ui| {
            let mut on = self.workspace.stage().view();
            if segmented(ui, &mut on, &[(Place::Prepare, "Prepare"), (Place::Preview, "Preview")], true) {
                let is_blocked = self.workspace.is_blocked(plate) && self.workspace.result(plate).is_none();
                if on == Place::Preview && is_blocked {
                    self.problems_open = true;
                } else {
                    self.workspace.show(Surface::Place(on));
                }
            }
        });
        if self.workspace.shows_toolpaths()
            && self.workspace.is_stale(plate)
            && !self.workspace.is_slicing(plate)
        {
            let area = Rect::from_center_size(pos2(rect.center().x, rect.top() + 60.0), vec2(270.0, 24.0));
            let builder = egui::UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Center));
            let c = colors(ui);
            ui.scope_builder(builder, |ui| {
                badge(ui, "Out of date: slice again to update", c.changed, c.changed_soft)
            });
        }
    }

    fn tool_rail(&mut self, ui: &mut Ui, rect: Rect) {
        const BUTTONS: f32 = 15.0;
        const RULES: f32 = 2.0 * 9.0 + 8.0;
        // Low windows get smaller buttons.
        let size = ((rect.height() - 24.0 - RULES) / BUTTONS).floor().clamp(26.0, 34.0);
        let tools = [
            (Command::Move, Tool::Move),
            (Command::Rotate, Tool::Rotate),
            (Command::Scale, Tool::Scale),
            (Command::PlaceOnFace, Tool::PlaceOnFace),
            (Command::Measure, Tool::Measure),
            (Command::LayerHeights, Tool::Layers),
            (Command::Cut, Tool::Cut),
        ];
        let height = BUTTONS * size + RULES;
        let area = Rect::from_min_size(rect.min + vec2(12.0, 12.0), vec2(size + 8.0, height));
        floating(ui, Id::unique("tools"), area, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

            let rule = |ui: &mut Ui| {
                ui.add_space(4.0);
                rslicer_ui::hairline(ui);
                ui.add_space(4.0);
            };
            for (command, tool) in tools {
                let on = self.workspace.tool == tool;
                let name = tip(ui, &self.workspace, command);
                let enabled = on || self.workspace.can(command);
                if ui
                    .add_enabled_ui(enabled, |ui| icon_toggle(ui, command.icon(), &name, on, size))
                    .inner
                    .clicked()
                {
                    self.workspace.run(command);
                }
            }
            let medium = self.workspace.medium();
            let has_ears = self.workspace.tool == Tool::Ears;
            let (icon, name) = match medium {
                Some(medium) => (medium.command().icon(), medium.label()),
                None if has_ears => (Icon::BrimEars, "Brim ears"),
                None => (Icon::Paintbrush, "Paint"),
            };
            let can_paint = medium.is_some() || has_ears || self.workspace.can(Command::PaintSupports);
            let paint = ui.add_enabled_ui(can_paint, |ui| {
                icon_toggle(ui, icon, name, medium.is_some() || has_ears, size)
            });
            Popup::menu(&paint.inner).align(egui::RectAlign::RIGHT_START).show(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for medium in Medium::ALL {
                    menu_item(ui, &mut self.workspace, medium.command());
                }
                menu_item(ui, &mut self.workspace, Command::BrimEars);
            });
            let on = matches!(self.workspace.tool, Tool::Simplify | Tool::Combine);
            let can = on || self.workspace.can(Command::Repair);
            let shape =
                ui.add_enabled_ui(can, |ui| icon_toggle(ui, Icon::Shapes, "Change the shape", on, size));
            Popup::menu(&shape.inner).align(egui::RectAlign::RIGHT_START).show(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for command in RESHAPE {
                    menu_item(ui, &mut self.workspace, command);
                }
            });
            rule(ui);
            let add = icon_toggle(ui, Icon::Plus, "Add a model or shape", false, size);
            Popup::menu(&add).align(egui::RectAlign::RIGHT_START).show(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                menu_item(ui, &mut self.workspace, Command::Import);
                ui.separator();
                for command in SHAPES {
                    menu_item(ui, &mut self.workspace, command);
                }
            });
            for command in [Command::Arrange, Command::Orient] {
                let name = tip(ui, &self.workspace, command);
                let enabled = self.workspace.can(command);
                if ui
                    .add_enabled_ui(enabled, |ui| icon_toggle(ui, command.icon(), &name, false, size))
                    .inner
                    .clicked()
                {
                    self.workspace.run(command);
                }
            }
            rule(ui);
            let on = [self.viewport.section.is_some(), self.viewport.overhangs];
            for (command, on) in [Command::Section, Command::Overhangs].into_iter().zip(on) {
                let name = tip(ui, &self.workspace, command);
                if icon_toggle(ui, command.icon(), &name, on, size).clicked() {
                    self.workspace.run(command);
                }
            }
            if icon_toggle(ui, Icon::Maximize, &tip(ui, &self.workspace, Command::Frame), false, size)
                .clicked()
            {
                self.workspace.run(Command::Frame);
            }
        });
        let beside = area.right_top() + vec2(8.0, 0.0);
        match self.workspace.tool {
            Tool::Move | Tool::Rotate | Tool::Scale if !self.workspace.selection.is_empty() => {
                let width = if self.workspace.tool == Tool::Scale { 236.0 } else { 150.0 };
                self.transform_panel(ui, Self::below_switch(rect, beside, width), width);
            }
            Tool::Ears => self.ears_panel(ui, Self::below_switch(rect, beside, ears::WIDTH)),
            Tool::Emboss => {
                self.lettering_panel(ui, Self::below_switch(rect, beside, lettering::WIDTH));
            }
            Tool::Layers => self.heights_panel(ui, Self::below_switch(rect, beside, heights::WIDTH)),
            Tool::Cut => self.knife_panel(ui, Self::below_switch(rect, beside, shaping::WIDTH)),
            Tool::Simplify => self.simplify_panel(ui, Self::below_switch(rect, beside, shaping::WIDTH)),
            Tool::Combine => self.combine_panel(ui, Self::below_switch(rect, beside, shaping::WIDTH)),
            Tool::PlaceOnFace => {
                let text = "Click the face that should lie on the plate.";
                hint(ui, Self::below_switch(rect, beside, 290.0), text);
            }
            Tool::Measure => self.measure_panel(ui, Self::below_switch(rect, beside, measure::WIDTH)),
            Tool::Move | Tool::Rotate | Tool::Scale => hint(ui, beside, "Select something first."),
            Tool::Paint(medium) => self.paint_panel(ui, Self::below_switch(rect, beside, 236.0), medium),
            Tool::Select => self.matching_panel(ui, Self::below_switch(rect, beside, 252.0), 252.0),
        }
    }

    /// Exact numbers for the tool in use.
    fn transform_panel(&mut self, ui: &mut Ui, at: Pos2, width: f32) {
        let Some((transform, bounds)) = self.workspace.first_placed() else { return };
        let size = bounds.size();
        let (scale, _, _) = transform.to_scale_rotation_translation();
        let several = self.workspace.selection.copies.len() > 1;
        let tool = self.workspace.tool;
        let (title, unit) = match tool {
            Tool::Rotate => ("Rotation", "°"),
            Tool::Scale => ("Size", "mm"),
            _ => ("Position", "mm"),
        };
        let height = if tool == Tool::Scale { 202.0 } else { 170.0 };
        let area = Rect::from_min_size(at, vec2(width, height));
        let style = Self::style(ui);
        floating(ui, Id::unique("transform"), area, |ui| {
            egui::Frame::new().inner_margin(8).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                label(ui, title, Type::Strong);
                let shown = match tool {
                    Tool::Rotate => angles(&transform),
                    Tool::Scale => size,
                    _ => bounds.center().with_z(bounds.min.z),
                };
                for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(14.0, 28.0), Sense::hover());
                        ui.painter().text(
                            rect.left_center(),
                            Align2::LEFT_CENTER,
                            name,
                            Type::Strong.font(),
                            style.axes[axis],
                        );
                        // Not that of the last selection, should it change while somebody types.
                        let id = Id::unique(("transform", title, axis, &self.workspace.selection.copies));
                        let mut value = shown[axis];
                        let field =
                            NumberField::new(name, &mut value).unit(unit).step(1.0).decimals(2).width(104.0);
                        let response = field.show(ui, id);
                        let tag = response.dragged().then(|| id.value());
                        if response.changed() {
                            self.set_axis(tool, axis, value, shown, tag);
                        }
                        if response.drag_stopped() {
                            self.workspace.seal();
                        }
                        if tool == Tool::Scale {
                            let mut percent = scale[axis].abs() * 100.0;
                            let id = id.with("percent");
                            let field = NumberField::new("Scale", &mut percent)
                                .unit("%")
                                .step(1.0)
                                .decimals(1)
                                .width(82.0);
                            let response = field.range(1.0, 100_000.0).show(ui, id);
                            if response.changed() {
                                let factor = percent / 100.0 / scale[axis].abs().max(1e-6);
                                let tag = response.dragged().then(|| id.value());
                                self.scale_by(axis, factor, tag);
                            }
                            if response.drag_stopped() {
                                self.workspace.seal();
                            }
                        }
                    });
                }
                if tool == Tool::Scale {
                    ui.horizontal(|ui| {
                        switch(ui, &mut self.viewport.uniform, "Keep proportions");
                        label(ui, "Keep proportions", Type::Body);
                    });
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    // Quiet buttons have no edge: align what is seen.
                    ui.add_space(-8.0);
                    let (command, text) = if tool == Tool::Move {
                        (Command::DropToPlate, "Drop to plate")
                    } else {
                        (Command::ResetTransform, "Reset")
                    };
                    if ui.add(Button::quiet(text).icon(command.icon()).compact()).clicked() {
                        self.workspace.run(command);
                    }
                    if tool == Tool::Scale {
                        for command in [Command::MirrorX, Command::MirrorY, Command::MirrorZ] {
                            let letter = command.id().trim_start_matches("mirror-").to_uppercase();
                            let response = ui.add(Button::quiet(&letter).compact());
                            if response.on_hover_text(command.title()).clicked() {
                                self.workspace.run(command);
                            }
                        }
                    }
                });
                if several {
                    label(ui, "Applies to all selected", Type::Small);
                }
            });
        });
    }

    fn set_axis(&mut self, tool: Tool, axis: usize, value: f64, was: DVec3, tag: Option<u64>) {
        match tool {
            Tool::Rotate => self.workspace.turn_to(axis, value, tag),
            Tool::Scale => {
                if value > 0.0 && was[axis] > 0.0 {
                    self.scale_by(axis, value / was[axis], tag);
                }
            }
            _ => {
                let mut by = DVec3::ZERO;
                by[axis] = value - was[axis];
                self.workspace.transform_selection("Move", tag, false, |placed| {
                    DAffine3::from_translation(by) * placed.transform
                });
            }
        }
    }

    /// Scales along a world axis, or evenly while proportions are kept.
    fn scale_by(&mut self, axis: usize, factor: f64, tag: Option<u64>) {
        let factor = factor as f32;
        let mut factors = Vec3::ONE;
        if self.viewport.uniform {
            factors = Vec3::splat(factor)
        } else {
            factors[axis] = factor
        }
        let (from, center) = (self.workspace.grab(), self.workspace.selection_bounds().center());
        let once = tag.unwrap_or_else(|| {
            self.viewport.drags += 1;
            Id::unique(("scale", self.viewport.drags)).value()
        });
        self.workspace.drag(&from, center, GizmoDrag::Scale(factors), once);
        if tag.is_none() {
            self.workspace.seal();
        }
    }

    /// What to do with an empty plate, below it. The left panel offers more when it is there.
    fn welcome(&mut self, ui: &mut Ui, rect: Rect) {
        let alone = self.workspace.panel(Side::Left).is_none();
        let width = if alone { 390.0 } else { 236.0 };
        let area = Rect::from_center_size(rect.center_bottom() - vec2(0.0, 38.0), vec2(width, 40.0));
        floating(ui, Id::unique("welcome"), area, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(8.0);
                Icon::Import.paint(
                    ui.painter(),
                    ui.cursor().left_center() + vec2(8.0, 0.0),
                    16.0,
                    colors(ui).ink_2,
                );
                ui.add_space(20.0);
                label(
                    ui,
                    if alone { "Drop a model here, or" } else { "Drop models or projects here" },
                    Type::Body,
                );
                if alone {
                    if ui.add(Button::primary("Open…").compact()).clicked() {
                        self.workspace.run(Command::Open);
                    }
                    let add = ui.add(Button::new("Add shape").trailing(Icon::ChevronDown).compact());
                    Popup::menu(&add).align(egui::RectAlign::TOP_START).show(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for command in SHAPES {
                            menu_item(ui, &mut self.workspace, command);
                        }
                    });
                }
            });
        });
    }

    fn section_bar(&mut self, ui: &mut Ui, rect: Rect, mut section: Section, toolpaths: bool) {
        let lift = if toolpaths { 112.0 } else { 36.0 };
        let area = Rect::from_center_size(rect.center_bottom() - vec2(0.0, lift), vec2(420.0, 40.0));
        let kept = floating(ui, Id::unique("section"), area, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_space(6.0);
                label(ui, "Cut away", Type::Body);
                let axes = [(0, "X"), (1, "Y"), (2, "Z")];
                segmented(ui, &mut section.axis, &axes, false);
                let mut at = f64::from(section.at);
                slider(ui, "Position of the section", &mut at, 0.0..=1.0, 150.0);
                section.at = at as f32;
                if icon_button(ui, Icon::FlipHorizontal, "Show the other side").clicked() {
                    section.flipped = !section.flipped;
                }
                if icon_button(ui, Icon::X, "Close section view").clicked() {
                    return None;
                }
                Some(section)
            })
            .inner
        });
        self.viewport.section = kept;
    }

    fn toolpath_controls(&mut self, ui: &mut Ui, rect: Rect) {
        let plate = self.workspace.plate();
        let Some(sliced) = self.workspace.result(plate).map(|r| r.sliced.clone()) else { return };
        let path = &sliced.toolpath;
        let tops: Vec<f32> = path.layers().iter().map(|l| l.z).collect();
        if tops.is_empty() {
            return;
        }
        // Layers.
        let rule = Rect::from_min_max(
            pos2(rect.right() - 12.0 - 58.0, rect.top() + 116.0),
            pos2(rect.right() - 12.0, rect.bottom() - 14.0),
        );
        let document = self.workspace.document().clone();
        let events = document.plate(plate).map(|p| p.custom_gcode.items.as_slice()).unwrap_or_default();
        // None of it is in the G-code on show then.
        let obstacle = self.workspace.why_no_layer_events();
        let events = if obstacle.is_none() { events } else { &[] };
        let layer_of = |z: f32| tops.partition_point(|t| *t < z - 1e-3).min(tops.len() - 1);
        let marks: Vec<Mark> = events
            .iter()
            .map(|e| {
                let (icon, name) = events::look(e.kind);
                Mark { layer: layer_of(e.print_z as f32), icon, name }
            })
            .collect();
        let mut range = self.viewport.layers.range;
        let response = layer_rule(ui, Id::unique("layers"), rule, &tops, &mut range, &marks);
        if response.changed {
            self.viewport.show_layers(range);
        }
        self.layer_menu(ui, &response, &tops, events, obstacle);

        // Moves of the top layer.
        let top = self.viewport.layers.range[1];
        let moves = path.layer_moves(top);
        let count = moves.len();
        let mut at = self.viewport.layers.moves.unwrap_or(count).min(count);
        let width = (rect.width() - 180.0).clamp(260.0, 620.0);
        let area =
            Rect::from_center_size(pos2(rect.center().x - 20.0, rect.bottom() - 44.0), vec2(width, 60.0));
        floating(ui, Id::unique("moves"), area, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let playing = self.viewport.layers.playing;
                let (icon, name) =
                    if playing { (Icon::Pause, "Stop playing") } else { (Icon::Play, "Play this layer") };
                if icon_button(ui, icon, name).clicked() {
                    self.viewport.layers.playing = !playing;
                    if !playing && at == count {
                        at = 0;
                    }
                }
                let c = colors(ui);
                let current = at.checked_sub(1).and_then(|i| path.get(moves.start + i));
                let layer = &path.layers()[top];
                let first = self.viewport.layers.range[0].min(top);
                let (text, height) = if first == 0 {
                    (format!("Layer {} of {}", top + 1, tops.len()), format!("{:.2} mm", layer.z))
                } else {
                    // Cut off below: where the visible part begins matters as much as where it ends.
                    let which = if first == top {
                        format!("Layer {}", top + 1)
                    } else {
                        format!("Layers {}–{}", first + 1, top + 1)
                    };
                    let text = format!("{which} of {}", tops.len());
                    (text, format!("{:.2}–{:.2} mm", bottom_of(&tops, first), layer.z))
                };
                label(ui, &text, Type::Strong);
                label(ui, &format!("{height} · {}", duration(layer.seconds)), Type::ValueSmall);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let name = tip(ui, &self.workspace, Command::GcodeText);
                    if icon_toggle(ui, Icon::Type, &name, self.viewport.gcode, 24.0).clicked() {
                        self.viewport.gcode = !self.viewport.gcode;
                    }
                    if icon_toggle(
                        ui,
                        Icon::Layers2,
                        "Dim the layers below",
                        self.viewport.layers.focus_top,
                        24.0,
                    )
                    .clicked()
                    {
                        self.viewport.layers.focus_top = !self.viewport.layers.focus_top;
                    }
                    if let Some((m, _)) = current.filter(|_| ui.available_width() > 150.0) {
                        let what = if m.kind == Kind::Extrude { m.feature.label() } else { m.kind.label() };
                        let text = if m.speed > 0.0 {
                            format!("{what} · {:.0} mm/s", m.speed)
                        } else {
                            what.to_owned()
                        };
                        label_color(ui, &text, Type::Small, c.ink_2);
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                let width = ui.available_width() - 4.0;
                if move_scrubber(ui, Id::unique("scrubber"), width, &mut at, count, area.top() - 6.0) {
                    self.viewport.layers.playing = false;
                }
            });
        });
        if self.viewport.layers.playing {
            let dt = ui.input(|i| i.stable_dt).min(0.1);
            // Every layer plays in about eight seconds, whatever its number of moves.
            at = (at + ((count as f32 * dt / 8.0).ceil() as usize).max(1)).min(count);
            self.viewport.layers.playing = at < count;
            ui.ctx().request_repaint();
        }
        self.viewport.layers.moves = (at < count).then_some(at);
        if at < count && at > 0 {
            self.nozzle_marker(ui, rect, path.position(moves.start + at - 1));
        }
        if self.viewport.gcode {
            let key = (Arc::as_ptr(path) as usize, top);
            if self.viewport.text.0 != key {
                self.viewport.text = (key, sliced.gcode.layer(top));
            }
            let corner = Self::below_switch(rect, rect.min + vec2(12.0, 12.0), 340.0);
            let area = Rect::from_min_max(corner, pos2(rect.left() + 352.0, rect.bottom() - 92.0));
            let text = &self.viewport.text.1;
            gcode_text(ui, area, text, text.line_of_move(at.saturating_sub(1)));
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

fn hint(ui: &mut Ui, at: Pos2, text: &str) {
    let width = ui.painter().layout_no_wrap(text.into(), Type::Body.font(), egui::Color32::WHITE).size().x;
    let area = Rect::from_min_size(at, vec2(width + 28.0, 36.0));
    floating(ui, Id::unique("hint"), area, |ui| {
        ui.horizontal_centered(|ui| {
            ui.add_space(8.0);
            label(ui, text, Type::Body);
        });
    });
}

/// The program around the current move. Only visible lines are ever made.
/// The commands of a layer, with the one that made the last visible move.
fn gcode_text(ui: &mut Ui, area: Rect, gcode: &LayerText, line: usize) {
    const ROW: f32 = 18.0;
    let c = colors(ui);
    floating(ui, Id::unique("gcode"), area, |ui| {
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
                ui.painter().text(
                    at,
                    Align2::LEFT_CENTER,
                    rslicer_ui::line(text),
                    Type::ValueSmall.font(),
                    ink,
                );
            }
        });
    });
}

fn palette(w: &Workspace, mode: ColorMode) -> Vec<[u8; 3]> {
    match mode {
        ColorMode::Feature => Feature::ALL.iter().map(|f| w.prefs.feature_palette().color(*f)).collect(),
        ColorMode::Filament => w.filament_colors(),
        _ => (0..32).map(|i| w.prefs.ramp().color(i as f32 / 31.0)).collect(),
    }
}
