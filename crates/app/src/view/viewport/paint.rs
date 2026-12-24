//! Painting on parts: the brush under the pointer, what it leaves behind and the panel to set it up.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use egui::{Id, Key, PointerButton, Pos2, Sense, Stroke, Ui, vec2};
use glam::Mat4;
use rslicer_mesh::{Painter, Plane, State};
use rslicer_model::{InstanceId, Part, PartId};
use rslicer_render::{GpuMesh, Instance};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, Icon, NumberField, icon_toggle, label, label_color, swatch, switch, truncated};

use super::{ViewportPanel, matrix};
use crate::state::catalogue::Scope;
use crate::state::settings_list::Target;
use crate::state::workspace::{Area, Brush, Medium, Sight, Tip, Touch, Workspace, brush_band};
use crate::view::gpu::Slot;
use crate::view::{Shell, fitted, rgb};

const YES: [u8; 3] = [0x2E, 0x9E, 0x7B];
const NO: [u8; 3] = [0xD0, 0x45, 0x3A];
const FUZZY: [u8; 3] = [0x9A, 0x5F, 0xC4];

type Skins = Vec<(State, Arc<GpuMesh>)>;

#[derive(Default)]
pub(super) struct PaintView {
    /// The last place of the stroke being painted.
    stroke: Option<Touch>,
    hover: Option<Touch>,
    /// What filling would paint, with what it was computed from.
    preview: Option<Preview>,
    /// Paint on canvases.
    wet: HashMap<PartId, Wet>,
    /// Paint had no room in the graphics memory.
    has_failed: bool,
    told_failure: bool,
}

struct Preview {
    asked: Asked,
    copy: InstanceId,
    area: Area,
    mesh: Slot<Arc<GpuMesh>>,
}

/// The paint of a canvas as it was last seen. A stroke changes few of its blocks, even on a large model.
#[derive(Default)]
struct Wet {
    stamps: Vec<u64>,
    blocks: Vec<Vec<(State, GpuMesh)>>,
    /// All blocks together.
    skins: Skins,
}

impl Wet {
    /// Returns whether all of the paint could be uploaded.
    fn update(&mut self, device: &wgpu::Device, painter: &Painter) -> bool {
        let stamps = painter.stamps();
        if self.stamps == stamps {
            return true;
        }
        let mut is_whole = true;
        self.stamps.resize(stamps.len(), 0);
        self.blocks.resize_with(stamps.len(), Vec::new);
        for (i, block) in self.blocks.iter_mut().enumerate().filter(|(i, _)| self.stamps[*i] != stamps[*i]) {
            let mut corners: Vec<(State, Vec<glam::Vec3>)> = Vec::new();
            painter.visit_block(i, |piece, state| {
                let known = corners.iter().position(|(s, _)| *s == state);
                let at = known.unwrap_or_else(|| {
                    corners.push((state, Vec::new()));
                    corners.len() - 1
                });
                corners[at].1.extend(piece);
            });
            block.clear();
            for (state, corners) in corners {
                match GpuMesh::from_soup(device, &corners) {
                    Ok(mesh) => block.push((state, mesh)),
                    Err(error) => {
                        tracing::error!(%error, "paint was not uploaded");
                        is_whole = false;
                    }
                }
            }
        }
        self.stamps.copy_from_slice(stamps);
        let states: BTreeSet<State> = self.blocks.iter().flatten().map(|(state, _)| *state).collect();
        let of = |state| self.blocks.iter().flatten().filter(move |(s, _)| *s == state).map(|(_, mesh)| mesh);
        self.skins = states.into_iter().map(|state| (state, Arc::new(GpuMesh::joined(of(state))))).collect();
        is_whole
    }
}

/// The part, its revision if that matters, the triangle and the angle in bits.
type Asked = (PartId, u64, u32, u64);

impl PaintView {
    pub fn is_painting(&self) -> bool {
        self.stroke.is_some()
    }

    pub fn memory(&self) -> u64 {
        self.wet.values().flat_map(|wet| &wet.skins).map(|(_, mesh)| mesh.memory()).sum()
    }

    pub fn is_settled(&self) -> bool {
        self.preview.as_ref().is_none_or(|preview| !preview.mesh.is_pending())
    }

    /// Whether paint could not be shown, once until painting ends.
    pub fn take_failure(&mut self) -> bool {
        self.has_failed |= self.preview.as_mut().is_some_and(|preview| preview.mesh.take_failure());
        self.has_failed && !std::mem::replace(&mut self.told_failure, true)
    }
}

/// What a kind of paint looks like.
fn ink(w: &Workspace, medium: Medium, state: State) -> [u8; 3] {
    match (medium, state) {
        (Medium::Color, state) => w.project().color(usize::from(state).saturating_sub(1)),
        (Medium::Fuzzy, _) => FUZZY,
        (_, 1) => YES,
        _ => NO,
    }
}

impl ViewportPanel {
    /// The paint of a part to draw over it. Colours are part of the model; other paint shows while its tool is in use.
    pub(super) fn paint_instances(
        &mut self,
        ctx: &egui::Context,
        w: &Workspace,
        medium: Medium,
        part: &Part,
        of: &Instance,
        into: &mut Vec<Instance>,
    ) {
        let device = &self.render.device;
        let skins = match w.easel.canvas(part.id).filter(|_| w.medium() == Some(medium)) {
            Some(canvas) => {
                let wet = self.paint.wet.entry(part.id).or_default();
                if !wet.update(device, canvas.painter()) {
                    self.paint.has_failed = true;
                }
                &wet.skins
            }
            None => self.skins.get(device, ctx, &part.mesh, medium.of(&part.paint)),
        };
        into.extend(skins.iter().map(|(state, mesh)| Instance {
            mesh: mesh.clone(),
            color: ink(w, medium, *state),
            selected: false,
            skin: true,
            ..of.clone()
        }));
    }

    /// Drops what the tool needed once it is put away.
    pub(super) fn sweep_paint(&mut self, w: &Workspace) {
        self.paint.wet.retain(|part, _| w.easel.canvas(*part).is_some());
        if w.medium().is_none() {
            self.paint = PaintView::default();
        }
    }

    pub(super) fn fill_preview(&self, w: &Workspace) -> Option<Instance> {
        let medium = w.medium()?;
        let Preview { asked: (part, ..), copy, mesh, .. } = self.paint.preview.as_ref()?;
        let mesh = mesh.ready()?;
        let (_, part) = w.document().part(*part)?;
        let (_, copy) = w.document().instance(*copy)?;
        let place: Mat4 = matrix(&(w.placement(copy) * part.transform));
        let color = ink(w, medium, w.easel.brush.state(medium));
        Some(Instance { skin: true, opacity: 0.55, ..Instance::new(mesh.clone(), place, color) })
    }

    /// The heights that the band would paint.
    pub(super) fn band(&self, w: &Workspace) -> Option<[f32; 2]> {
        let brush = &w.easel.brush;
        let hover = self.paint.hover.filter(|_| w.medium().is_some() && brush.tip == Tip::Band)?;
        Some(brush_band(brush, hover.at.z).map(|z| z as f32))
    }

    pub(super) fn sight(&self) -> Sight {
        let camera = &self.view.camera;
        // Without perspective the eye is infinitely far away.
        let far = if camera.orthographic { 1e5 } else { 0.0 };
        Sight {
            eye: (camera.eye() + camera.backward() * far).as_dvec3(),
            section: self.cut.map(|s| Plane::through(s.point.as_dvec3(), s.normal.as_dvec3())),
        }
    }
}

impl Shell {
    /// Whether the pointer paints instead of turning the view.
    pub(super) fn paint_pointer(&mut self, ui: &Ui, response: &egui::Response) {
        let pointer = response.hover_pos().or(response.interact_pointer_pos());
        let touch = pointer.and_then(|at| self.touch(at));
        let (pressed, down, erase, zoomed) = ui.input(|i| {
            let zoomed = if i.modifiers.alt { i.smooth_scroll_delta().y } else { 0.0 };
            let primary = PointerButton::Primary;
            (i.pointer.button_pressed(primary), i.pointer.button_down(primary), i.modifiers.shift, zoomed)
        });
        let brush = &mut self.workspace.easel.brush;
        if zoomed != 0.0 && response.hovered() {
            resize(brush, f64::from(zoomed * 0.004).exp());
        }
        let sight = self.viewport.sight();
        if pressed && response.is_pointer_button_down_on() && self.viewport.paint.stroke.is_none() {
            if let Some(touch) = touch {
                self.workspace.stroke(None, &touch, &sight, erase);
            }
            self.viewport.paint.stroke = touch;
        } else if let (true, Some(last), Some(touch)) = (down, self.viewport.paint.stroke, touch) {
            let moved = last.part != touch.part || last.at.distance(touch.at) > 1e-3;
            // A fill is one click: dragging it around would paint far more than was pointed at.
            if moved && self.workspace.easel.brush.tip != Tip::Fill {
                self.workspace.stroke(Some(&last), &touch, &sight, erase);
                self.viewport.paint.stroke = Some(touch);
            }
        }
        if !down && self.viewport.paint.stroke.take().is_some() {
            self.workspace.end_stroke();
        }
        self.viewport.paint.hover = touch.filter(|_| response.contains_pointer());
        self.preview_fill(ui.ctx());
        if self.viewport.paint.hover.is_some() && response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
    }

    fn touch(&self, at: Pos2) -> Option<Touch> {
        let hit = self.pick(at).filter(|hit| hit.is_front)?;
        Some(Touch { part: hit.part, copy: hit.copy, triangle: hit.triangle, at: hit.at.as_dvec3() })
    }

    fn preview_fill(&mut self, ctx: &egui::Context) {
        let brush = self.workspace.easel.brush;
        let painting = self.viewport.paint.is_painting();
        let Some(touch) = self.viewport.paint.hover.filter(|_| brush.tip == Tip::Fill && !painting) else {
            self.viewport.paint.preview = None;
            return;
        };
        // Paint divides triangles, but does not stop a fill that takes whole ones.
        let canvas = self.workspace.easel.canvas(touch.part).filter(|_| brush.angle <= 0.0);
        let revision = canvas.map_or(0, |canvas| canvas.revision);
        let asked = (touch.part, revision, touch.triangle, brush.angle.to_bits());
        let known = self.viewport.paint.preview.take();
        self.viewport.paint.preview = match known {
            Some(mut known) if (known.asked, known.copy) == (asked, touch.copy) => {
                known.mesh.get();
                Some(known)
            }
            known => self.workspace.would_fill(&touch, &self.viewport.sight()).map(|area| {
                let same = known.filter(|known| match (&known.area, &area) {
                    (Area::Triangles(_, a), Area::Triangles(_, b)) => Arc::ptr_eq(a, b),
                    _ => false,
                });
                let mesh = same.map(|known| known.mesh).unwrap_or_else(|| {
                    let (device, area) = (self.viewport.render.device.clone(), area.clone());
                    Slot::start(ctx, move || GpuMesh::from_soup(&device, &area.corners()).map(Arc::new))
                });
                Preview { asked, copy: touch.copy, area, mesh }
            }),
        };
    }

    /// Numbers choose what to paint with, as they do for filaments elsewhere.
    pub(super) fn paint_keys(&mut self, ui: &Ui, medium: Medium) {
        const DIGITS: [Key; 10] = [
            Key::Num0,
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];
        let known = states(&self.workspace, medium).len();
        for (digit, key) in DIGITS.into_iter().enumerate() {
            if digit <= known && ui.input(|i| i.modifiers.is_none() && i.key_pressed(key)) {
                self.workspace.easel.brush.load(medium, digit as State);
            }
        }
    }

    pub(super) fn brush_ring(&self, ui: &Ui) {
        let brush = &self.workspace.easel.brush;
        let Some(hover) = self.viewport.paint.hover else { return };
        if !matches!(brush.tip, Tip::Round | Tip::Ball) {
            return;
        }
        let rect = self.viewport.rect;
        let at = hover.at.as_vec3();
        let Some(center) = self.project(at) else { return };
        let radius = brush.radius as f32 / self.viewport.view.camera.mm_per_point(at, rect.height());
        let c = colors(ui);
        let painter = ui.painter_at(rect);
        // Two lines, so that it shows on any colour.
        painter.circle_stroke(center, radius + 1.0, Stroke::new(1.0, c.raised));
        painter.circle_stroke(center, radius, Stroke::new(1.0, c.ink));
        if brush.tip == Tip::Ball {
            painter.circle_filled(center, 1.5, c.ink);
        }
    }

    pub(super) fn paint_panel(&mut self, ui: &mut Ui, at: Pos2, medium: Medium) {
        const WIDTH: f32 = 236.0;
        fitted(ui, Id::unique("paint"), at, WIDTH, |ui| {
            label(ui, medium.label(), Type::Strong);
            self.inks(ui, medium);
            rslicer_ui::hairline(ui);
            let brush = &mut self.workspace.easel.brush;
            let tips = [
                (Tip::Round, Icon::Paintbrush, "Brush: what you see inside the circle"),
                (Tip::Ball, Icon::Circle, "Ball: all surfaces within reach, also those facing away"),
                (Tip::Fill, Icon::PaintBucket, "Fill: a whole face, up to its edges"),
                (Tip::Band, Icon::Layers, "Band: everything between two heights"),
            ];
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (tip, icon, name) in tips {
                    if icon_toggle(ui, icon, name, brush.tip == tip, 32.0).clicked() {
                        brush.tip = tip;
                    }
                }
            });
            match brush.tip {
                Tip::Round | Tip::Ball => {
                    let mut size = brush.radius * 2.0;
                    let range = (*Brush::RADIUS.start() * 2.0, *Brush::RADIUS.end() * 2.0);
                    if number(ui, "Size", &mut size, "mm", range) {
                        brush.radius = size / 2.0;
                    }
                }
                Tip::Fill => {
                    number(ui, "Stop at edges over", &mut brush.angle, "°", (0.0, 90.0));
                }
                Tip::Band => {
                    number(ui, "Height", &mut brush.height, "mm", (0.05, 500.0));
                }
            }
            if medium == Medium::Supports {
                ui.horizontal(|ui| {
                    switch(ui, &mut brush.only_overhangs, "Only on overhangs");
                    label(ui, "Only on overhangs", Type::Body);
                });
                self.supports_off(ui);
            }
            ui.horizontal(|ui| {
                let clear = Button::quiet("Remove all").icon(Icon::Trash2).compact();
                let painted = self.workspace.is_painted(medium);
                let clear = ui.add_enabled(painted, clear);
                if clear.on_hover_text("From what is selected, or from the whole plate").clicked() {
                    self.workspace.remove_paint(medium);
                }
            });
            label(
                ui,
                "Hold Shift to erase. Alt and scroll changes the size. Drag beside the model to turn it.",
                Type::Small,
            );
        });
    }

    /// What to paint with.
    fn inks(&mut self, ui: &mut Ui, medium: Medium) {
        let w = &mut self.workspace;
        let current = w.easel.brush.state(medium);
        let mut chosen = None;
        let c = colors(ui);
        if medium == Medium::Color {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (state, name) in (1..).zip(states(w, medium)) {
                    let color = rgb(ink(w, medium, state));
                    let response = swatch(ui, color, &state.to_string(), &name, 28.0);
                    if state == current {
                        let ring = response.rect.expand(2.5);
                        let stroke = Stroke::new(2.0, c.accent);
                        ui.painter().rect_stroke(ring, 6.0, stroke, egui::StrokeKind::Middle);
                    }
                    if response.on_hover_text(name).clicked() {
                        chosen = Some(state);
                    }
                }
            });
            if let Some(name) = states(w, medium).get(usize::from(current).wrapping_sub(1)) {
                truncated(ui, name, Type::Small, c.ink_2);
            }
        } else {
            for (state, name) in (1..).zip(states(w, medium)) {
                chosen = ink_row(ui, &name, Some(ink(w, medium, state)), state == current)
                    .then_some(state)
                    .or(chosen);
            }
        }
        chosen = ink_row(ui, "Eraser", None, current == 0).then_some(0).or(chosen);
        if let Some(state) = chosen {
            w.easel.brush.load(medium, state);
        }
    }

    /// Painted supports are not printed while supports are off.
    fn supports_off(&mut self, ui: &mut Ui) {
        if self.workspace.number(Scope::Print, 0, "enable_support") != 0.0 {
            return;
        }
        let c = colors(ui);
        ui.horizontal(|ui| {
            label_color(ui, "Supports are off", Type::Body, c.changed);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(Button::new("Turn on").compact()).clicked() {
                    self.workspace.set_setting(&Target::Print, "enable_support", Some("1"), None);
                }
            });
        });
    }
}

/// What can be painted with, from state 1 on.
fn states(w: &Workspace, medium: Medium) -> Vec<String> {
    match medium {
        Medium::Supports => vec!["Support here".into(), "No support here".into()],
        Medium::Seam => vec!["Seam here".into(), "No seam here".into()],
        Medium::Fuzzy => vec!["Fuzzy here".into()],
        Medium::Color => {
            w.presets().filaments.iter().map(|f| rslicer_presets::alias(&f.preset.name).to_owned()).collect()
        }
    }
}

fn resize(brush: &mut Brush, factor: f64) {
    match brush.tip {
        Tip::Round | Tip::Ball => {
            brush.radius = (brush.radius * factor).clamp(*Brush::RADIUS.start(), *Brush::RADIUS.end());
        }
        Tip::Band => brush.height = (brush.height * factor).clamp(0.05, 500.0),
        Tip::Fill => {}
    }
}

/// A row to choose what to paint with. Returns whether it was chosen.
fn ink_row(ui: &mut Ui, name: &str, color: Option<[u8; 3]>, on: bool) -> bool {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name));
    if on || response.hovered() {
        ui.painter().rect_filled(rect, 4.0, if on { c.accent_soft } else { c.hover });
    }
    let mark = rect.left_center() + vec2(14.0, 0.0);
    match color {
        Some(color) => {
            ui.painter().circle_filled(mark, 6.5, rgb(color));
        }
        None => Icon::X.paint(ui.painter(), mark, 15.0, c.ink_2),
    }
    let at = rect.left_center() + vec2(28.0, 0.0);
    ui.painter().text(at, egui::Align2::LEFT_CENTER, name, Type::Body.font(), c.ink);
    rslicer_ui::theme::focus_ring(ui, &response, rect);
    response.clicked()
}

/// A named number that fills a row.
pub(super) fn number(ui: &mut Ui, name: &str, value: &mut f64, unit: &str, range: (f64, f64)) -> bool {
    ui.horizontal(|ui| {
        label(ui, name, Type::Body);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let field = NumberField::new(name, value).unit(unit).decimals(2).step(0.5).width(96.0);
            field.range(range.0, range.1).show(ui, Id::unique(("tool number", name))).changed()
        })
        .inner
    })
    .inner
}
