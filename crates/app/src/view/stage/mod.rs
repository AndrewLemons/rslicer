//! The plate: models, toolpaths and the tools that float over them.

mod bed_print;
mod controls;
mod ears;
mod empty;
mod events;
mod gcode;
pub(super) mod gpu;
mod heights;
mod interact;
mod knife;
mod lettering;
mod measure;
mod nozzle;
mod paint;
mod pictures;
mod preview;
mod selection;
mod strip;
mod tools;
mod watching;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Id, Pos2, Rect, Stroke, StrokeKind, Ui, vec2};
use egui_wgpu::RenderState;
use glam::{DAffine3, DVec3, Mat4, UVec2, Vec2, Vec3};
use rslicer_model::{BuildVolume, InstanceId, ObjectId, Outline, PartId, PartKind, PlateId};
use rslicer_render::{
    Aabb, Bed, Camera, Instance, Pose, Ray, Room, Scene, SceneLook, SectionPlane, Target, ToolpathView,
    ValueRange, View, Viewport,
};
use rslicer_ui::theme::{colors, reduced_motion};

use self::bed_print::BedPrintCache;
use self::gpu::{MeshCache, PathCache, SkinCache, survive_errors};
use crate::state::command::Command;
use crate::state::customizing::DockItem;
use crate::state::graphics::Shortage;
use crate::state::picking;
use crate::state::stage::Place;
use crate::state::workspace::{Grab, Medium, Workspace};
use crate::view::{Layout, Region, Shell, bytes, dragged_files};

/// Triangles are shown solid down to this opacity.
const SKIPPED: f32 = 0.35;
/// Of what changes how a part of an object is printed, while it is selected: it also shows through that.
const GHOST: f32 = 0.2;
/// Of support blockers.
const BLOCKED: [u8; 3] = [0xC9, 0x3C, 0x34];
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
    /// How the camera stood at the project while the plate of a printer is on show, and of which one.
    away: Option<(Pose, String)>,
    /// Framed as soon as the size of the viewport is known.
    pending_frame: Option<Frame>,
    /// How the camera stood before it looked from below.
    upright: Option<Pose>,
    listing: gcode::Listing,
    /// How far down the layer is that something is asked about.
    asked_at: f32,
    /// Selected copies as they were when a drag began, and its pivot.
    drag: Option<Drag>,
    drags: u64,
    /// Where a box for selecting began, and what it covers.
    box_from: Option<Pos2>,
    box_area: Option<Rect>,
    /// The camera is being moved by hand.
    is_turning: bool,
    /// The axis of the handle that was used last. Numbers that are typed are for it.
    last_axis: usize,
    probe: measure::Probe,
    rested: preview::Rested,
    heights: heights::HeightView,
    ears: ears::EarView,
    letters: lettering::LetterView,
    /// Triangles that may still be drawn in this frame. What is beyond that shows as a box.
    budget: usize,
    /// Of the theme, in this frame.
    accent: [u8; 3],
    tops: selection::Tops,
    /// Where marks of problems stand on the screen.
    marks: Vec<Rect>,
    knife: knife::KnifeView,
    /// The tool that is being dragged to another place in the dock.
    pub(super) moved_tool: Option<DockItem>,
    /// How many options of the tool its strip has room for.
    options_in_strip: usize,
    /// There is room for words in a strip that are told by icons else.
    is_strip_wide: bool,
    is_strip_narrow: bool,
    is_strip_tight: bool,
    /// The options for scaling are factors and not sizes.
    scales_in_percent: bool,
    /// The settings for simplifying changed, but not for good yet.
    thin_later: bool,
    crate_: Arc<rslicer_mesh::Mesh>,
}

/// What the camera should show.
enum Frame {
    Fit(Aabb),
    /// Only if it is not well in sight.
    Approach(Aabb),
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
            away: None,
            pending_frame: Some(Frame::Fit(workspace.plate_bounds(workspace.plate()))),
            upright: None,
            listing: Default::default(),
            asked_at: 0.0,
            drag: None,
            drags: 0,
            box_from: None,
            box_area: None,
            is_turning: false,
            last_axis: 0,
            probe: Default::default(),
            rested: Default::default(),
            heights: heights::HeightView::default(),
            ears: ears::EarView::default(),
            letters: Default::default(),
            object_band: None,
            budget: BUDGET,
            accent: [0; 3],
            tops: HashMap::new(),
            marks: Vec::new(),
            knife: Default::default(),
            moved_tool: None,
            options_in_strip: 0,
            is_strip_wide: false,
            is_strip_narrow: false,
            is_strip_tight: false,
            scales_in_percent: false,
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
        self.pending_frame = Some(Frame::Fit(*bounds));
    }

    pub fn approach(&mut self, bounds: &Aabb) {
        self.pending_frame = Some(Frame::Approach(*bounds));
    }

    pub fn camera(&mut self) -> &mut Camera {
        &mut self.view.camera
    }

    pub fn look(&mut self, view: View) {
        self.view.look(view, true);
    }

    /// Looks at `bounds` from below, or as before that. Somebody who turned the view since stays there.
    pub fn look_beneath(&mut self, bounds: Option<Aabb>) {
        let is_below = self.view.motion.goal(&self.view.camera).pitch < 0.0;
        match (bounds, self.upright.take()) {
            (Some(bounds), _) if !is_below => {
                self.upright = Some(self.view.pose());
                self.view.look(View::Beneath, true);
                if !bounds.is_empty() {
                    self.pending_frame = Some(Frame::Fit(bounds));
                }
            }
            (None, Some(pose)) if is_below => self.view.go_back(pose, true),
            _ => {}
        }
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

    /// Of the column with G-code.
    pub fn code_width(&self) -> f32 {
        self.listing.width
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

    /// What the graphics card had no room for, once each.
    fn take_shortages(&mut self) -> Vec<Shortage> {
        let has_error =
            self.has_errors.swap(false, Ordering::Relaxed) && !std::mem::replace(&mut self.told_errors, true);
        let shortages = [
            (self.meshes.take_failure(), Shortage::Model),
            (self.skins.take_failure() | self.paint.take_failure(), Shortage::Paint),
            (self.paths.take_failure(), Shortage::Toolpaths),
            (has_error, Shortage::Unknown),
        ];
        shortages.into_iter().filter(|(is_short, _)| *is_short).map(|(_, shortage)| shortage).collect()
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
        // The color of the filament would mix with that of the paint.
        let plain = medium.filter(|m| *m != Medium::Color).map(|_| if dark { [0x9A; 3] } else { [0xC4; 3] });
        let misplaced = if as_printed || medium.is_some() { Vec::new() } else { w.misplaced() };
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
                    PartKind::SupportBlocker => (BLOCKED, 0.4),
                    PartKind::SupportEnforcer => ([0x2E, 0x9E, 0x7B], 0.4),
                    PartKind::Seam(_) => ([0xB9, 0x6A, 0xD9], 0.4),
                };
                // The outline would hide what is painted at the edges.
                let is_selected = medium.is_none()
                    && match w.selection.part {
                        Some(id) => id == part.id,
                        None => selected,
                    };
                let is_ghost = !part.is_solid() && w.selection.part == Some(part.id) && is_selected;
                let wrong = misplaced.iter().find(|(id, _)| *id == copy.id).filter(|_| part.is_solid());
                let shown = Instance {
                    opacity: if is_ghost { GHOST } else { opacity },
                    selected: is_selected,
                    is_ghost,
                    is_wrong: wrong.is_some(),
                    hatch: wrong.map(|(_, hatch)| *hatch),
                    overhang_angle: ((w.is_on(Command::Overhangs) || only_overhangs) && part.is_solid())
                        .then_some(overhang),
                    band: band
                        .or(self.object_band.filter(|(id, _)| *id == object.id).map(|(_, band)| band))
                        .filter(|_| part.is_solid()),
                    ..Instance::new(mesh, matrix(&place), if is_ghost { self.accent } else { color })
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
            (instance.is_ghost, instance.is_wrong, instance.hatch) = (false, false, None);
        }
        let renderer = self.view.renderer(&self.render.device).clone();
        let thumbnail = self.thumbnails.entry(plate).or_insert_with(|| {
            let target = renderer.target(&self.render.device, THUMBNAIL);
            let mut egui = self.render.renderer.write();
            let texture =
                egui.register_native_texture(&self.render.device, target.view(), wgpu::FilterMode::Linear);
            Thumbnail { key, target, texture }
        });
        thumbnail.key = key;
        let bounds = framed(w, plate);
        let scene = Scene { beds: vec![bed(w, plate, false)], instances, ..Scene::new(look(ui)) };
        let mut camera = Camera::default();
        camera.fit(&bounds, THUMBNAIL.x as f32 / THUMBNAIL.y as f32, pictures::FILLED);
        renderer.render(&self.render.device, &self.render.queue, &scene, &camera, &thumbnail.target, 1.0);
        Some(thumbnail.texture)
    }

    /// Where a whole plate is to be seen, all of it is: also its rim, and what is written in front of it.
    fn with_rim(&self, w: &Workspace, bounds: Aabb) -> (Aabb, f32) {
        let is_in = |plate: &Aabb| {
            let (low, high) = (bounds.min.truncate() - 0.1, bounds.max.truncate() + 0.1);
            plate.min.truncate().cmpge(low).all() && plate.max.truncate().cmple(high).all()
        };
        let mut plates = w.document().plates.iter().map(|plate| w.plate_bounds(plate.id));
        if !plates.any(|plate| is_in(&plate)) {
            return (bounds, BESIDE_TOOLS);
        }
        let rim = Vec3::new(Bed::MARGIN, Bed::MARGIN, 0.0);
        let front = Vec3::Y * self.bed_print.front();
        (Aabb { min: bounds.min - rim - front, max: bounds.max + rim }, pictures::FILLED)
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

/// What the picture of a plate shows: what is on it with some room around, never less than a part of the plate that can be
/// told as one, and never more than all of it. Something far beside it would make the rest too small to see.
fn framed(w: &Workspace, plate: PlateId) -> Aabb {
    let whole = w.plate_bounds(plate);
    // Room for the rim, and more in front, where the camera is closest.
    let size = whole.size();
    let mut most = whole;
    most.min -= Vec3::new(size.x * 0.02, size.y * 0.12, 0.0);
    most.max.x += size.x * 0.02;
    let filled =
        w.document().on_plate(plate).map(|(_, copy)| w.world_bounds(copy)).fold(Aabb::EMPTY, Aabb::union);
    if filled.is_empty() {
        return most;
    }
    let half = (filled.size() * 0.6).max(size * 0.28);
    let (min, max) = ((filled.center() - half).max(most.min), (filled.center() + half).min(most.max));
    if min.x >= max.x || min.y >= max.y {
        return most;
    }
    Aabb { min: min.with_z(whole.min.z), max: max.with_z(filled.max.z.max(whole.min.z)) }
}

/// As large as the widest card on a screen with two pixels to a point, and of its shape.
const THUMBNAIL: UVec2 = UVec2::new(384, 240);

/// How much of the free room something has that is worked on. The rest is for what stands at it.
const BESIDE_TOOLS: f32 = 0.75;

/// The scene in the colors of the theme.
fn look(ui: &Ui) -> SceneLook {
    let c = colors(ui);
    let base = if ui.visuals().dark_mode { SceneLook::dark() } else { SceneLook::light() };
    SceneLook {
        top: bytes(c.scene[0]),
        bottom: bytes(c.scene[1]),
        outline: bytes(c.accent),
        wrong: bytes(c.danger),
        ..base
    }
}

pub(super) fn matrix(by: &DAffine3) -> Mat4 {
    Mat4::from(by.as_affine3a())
}

fn bed(w: &Workspace, plate: PlateId, active: bool) -> Bed {
    bed_of(w.volume(), w.plate_origin(plate), active)
}

fn bed_of(volume: &BuildVolume, origin: Vec3, active: bool) -> Bed {
    let bed = volume.bounds();
    let (min, size) = (bed.min.as_vec3(), (bed.max - bed.min).as_vec3());
    Bed {
        origin: (origin + min).truncate(),
        size: size.truncate(),
        round: matches!(volume.outline, Outline::Circle { .. }),
        active,
        excluded: volume.excluded.first().map(|area| {
            let points = area.outline.iter().map(|p| p.as_vec2() - min.truncate());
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
            // Not normalized, so distances mean the same for every part.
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
        if self.workspace.stage().place().is_of_project() {
            self.come_back();
            let room = Room { free: layout.free, corner: layout.cluster };
            self.viewport.view.make_room(rect, room, animate && !is_resizing);
            match self.viewport.pending_frame.take() {
                Some(Frame::Fit(bounds)) => {
                    let (bounds, share) = self.viewport.with_rim(&self.workspace, bounds);
                    self.viewport.view.frame(&bounds, share, animate);
                }
                Some(Frame::Approach(bounds)) => self.viewport.view.approach(&bounds, BESIDE_TOOLS, animate),
                None => {}
            }
            self.project_scene(ui, layout);
        } else {
            self.printer_scene(ui, layout, animate && !is_resizing);
        }
        let behind = self.viewport.view.frosted(rect, rect);
        layout.backdrop = behind.map(|(texture, _)| rslicer_ui::Backdrop { texture, covers: rect });
    }

    fn project_scene(&mut self, ui: &mut Ui, layout: &Layout) {
        let rect = layout.window;
        let plate = self.workspace.plate();
        let toolpaths = self.workspace.shows_toolpaths() && self.workspace.result(plate).is_some();

        let medium = self.workspace.medium().filter(|_| !toolpaths);
        let alt = ui.input(|i| i.modifiers.alt);
        let is_busy = self.viewport.drag.is_some()
            || self.viewport.box_from.is_some()
            || self.viewport.paint.is_painting();
        let is_free = !is_busy && (!interact::is_boxing(ui) || toolpaths || medium.is_some());
        let response = ui.interact(rect, region_id(), egui::Sense::click_and_drag());
        self.begins(Region::Stage, region_id());
        // The brush changes its size with the wheel then.
        let keeps_still = medium.is_some() && alt;
        self.viewport.is_turning = self.navigate(ui, &response, is_free, keeps_still);
        response.widget_info(|| {
            let count = self.workspace.document().on_plate(plate).count();
            let text = crate::state::workspace::counted(count, "object");
            egui::WidgetInfo::labeled(egui::Role::Image, true, format!("Plate with {text}"))
        });
        self.viewport.cut =
            self.knife_section().filter(|_| !toolpaths).or_else(|| self.workspace.section_plane());
        match medium {
            Some(_) => self.paint_pointer(ui, &response),
            None if !toolpaths => self.point(ui, &response),
            None => {}
        }
        match medium {
            Some(_) if ui.ctx().text_edit_focused() => {}
            Some(medium) => self.paint_keys(ui, medium),
            None => self.arrow_keys(ui, toolpaths),
        }

        let scene = self.contents(ui, toolpaths);
        self.viewport.view.paint(ui, rect, &self.viewport.render, scene);
        self.viewport.meshes.sweep();
        self.viewport.sweep_paint(&self.workspace);
        if !toolpaths {
            self.viewport.skins.sweep();
        }
        self.viewport.forget_thumbnails(&self.workspace);
        self.workspace.tell_shortages(self.viewport.take_shortages());
        self.thin_at_rest(ui);

        if let Some(area) = self.viewport.box_area {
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
            self.ears_overlay(ui, rect, response.hovered());
        } else if toolpaths {
            self.line_tip(ui, &response);
        }
        // Numbers that are typed take the focus, but show where they go by themselves.
        if self.workspace.typing().is_none() {
            rslicer_ui::theme::focus_ring(ui, &response, layout.stage);
        }

        if !toolpaths && medium.is_none() {
            self.context_menu(&response);
        }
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
        self.viewport.accent = bytes(colors(ui).accent);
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
        if toolpaths && let Some(shown) = &shown {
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
        if let Some(shown) = &shown {
            scene.instances.extend(self.nozzle(ui, shown));
        }
        scene.instances.extend(self.viewport.fill_preview(&self.workspace).filter(|_| !toolpaths));
        if !toolpaths {
            let accent = bytes(colors(ui).accent);
            scene.instances.extend(self.knife_instances(ui.ctx(), accent));
        }
        scene.section = self.viewport.cut;
        scene
    }

    // ---- What floats on top ----

    /// Whether the project can be worked on, rather than looked at.
    fn is_preparing(&self) -> bool {
        self.workspace.stage().place() == Place::Prepare && !self.workspace.is_viewing()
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
        if self.is_preparing() {
            if let Some(files) = dragged_files(ui.ctx()) {
                self.drop_here(ui, layout, &files);
            } else if self.has_drop_target() {
                self.empty_project(ui, layout);
            } else {
                self.empty_plate(ui, layout);
                self.problem_marks(ui, layout);
            }
        }
        self.view_controls(ui, layout);
        self.lasting_pills(ui, layout);
        if self.is_preparing() {
            self.tool_strip(ui, layout);
        }
        if self.is_preparing() {
            self.height_curve(ui, layout);
            self.selection_bar(ui, layout);
            self.dock(ui, layout);
        } else if self.workspace.stage().place() == Place::Preview {
            self.toolpath_controls(ui, layout);
            self.layer_question(ui, layout);
        }
    }
}
