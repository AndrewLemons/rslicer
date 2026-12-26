//! Placing brim ears around what touches the bed.

use egui::{CursorIcon, Id, PointerButton, Pos2, Rect, Sense, Shape, Stroke, Ui, vec2};
use glam::DVec2;
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, NumberField, hairline, label, label_color};

use super::paint::number;
use crate::state::workspace::{NoteKind, Tool, counted};
use crate::view::{Shell, Slot, fitted};

pub(super) const WIDTH: f32 = 252.0;
/// Pieces that ears are drawn with.
const PIECES: usize = 32;
/// Screen distance at which corners attract the pointer, and the outline does.
const CORNER: f32 = 12.0;
const REACH: f32 = 60.0;

pub(super) struct EarView {
    diameter: f64,
    angle: f64,
    detail: f64,
    /// The ear being moved, and the number of the drag.
    moving: Option<(usize, u64)>,
    drags: u64,
}

impl Default for EarView {
    fn default() -> Self {
        // Orca: GLGizmoBrimEars.hpp
        Self { diameter: 16.0, angle: 125.0, detail: 1.0, moving: None, drags: 0 }
    }
}

impl Shell {
    fn mm_per_point(&self, rect: Rect, at: DVec2) -> f64 {
        f64::from(self.viewport.view.camera.mm_per_point(at.extend(0.0).as_vec3(), rect.height()))
    }

    pub(super) fn ears_overlay(&mut self, ui: &mut Ui, rect: Rect, is_hovered: bool) {
        if self.workspace.tool != Tool::Ears {
            return;
        }
        let Some(work) = &self.workspace.ears else { return };
        let c = colors(ui);
        let painter = ui.painter_at(rect);
        let ears: Vec<(usize, DVec2, f64)> = self
            .workspace
            .brim_ears()
            .iter()
            .enumerate()
            .filter_map(|(i, ear)| Some((i, work.place(ear)?, ear.radius)))
            .collect();
        for &(_, at, radius) in &ears {
            let shape = self.disc(at, radius);
            painter.add(Shape::convex_polygon(
                shape,
                c.accent.gamma_multiply(0.35),
                Stroke::new(1.5, c.accent),
            ));
        }
        // Handles come last, so that they can be grabbed where ears overlap.
        let mut action = None;
        let mut on_handle = false;
        for &(index, at, _) in &ears {
            let Some(p) = self.project(at.extend(0.0).as_vec3()).filter(|p| rect.contains(*p)) else {
                continue;
            };
            let area = Rect::from_center_size(p, vec2(20.0, 20.0));
            let response = ui.interact(area, Id::unique(("brim ear", index)), Sense::click_and_drag());
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Brim ear {}", index + 1))
            });
            on_handle |= response.hovered() || response.dragged();
            let ink = if response.hovered() { c.ink } else { c.accent };
            painter.circle(p, 5.0, c.raised, Stroke::new(2.0, ink));
            let remove = response.clicked_by(PointerButton::Secondary)
                || response.clicked() && ui.input(|i| i.modifiers.alt);
            if remove {
                action = Some((index, None));
            } else if response.dragged_by(PointerButton::Primary) {
                action = response.interact_pointer_pos().map(|to| (index, Some(to)));
            }
            if response.drag_stopped() {
                self.viewport.ears.moving = None;
                self.workspace.seal();
            }
            if !response.dragged() {
                response.on_hover_text("Drag to move, right-click to remove");
            }
        }
        match action {
            Some((index, None)) => self.workspace.remove_ear(index),
            Some((index, Some(to))) => {
                if self.viewport.ears.moving.is_none_or(|(moving, _)| moving != index) {
                    self.viewport.ears.drags += 1;
                    self.viewport.ears.moving = Some((index, self.viewport.ears.drags));
                }
                let drag = self.viewport.ears.drags;
                if let Some(to) = self.ear_spot(rect, to, f32::INFINITY) {
                    self.workspace.move_ear(index, to, Id::unique(("ear drag", drag)).value());
                }
            }
            None if is_hovered && !on_handle => {
                let pointer = ui.input(|i| i.pointer.hover_pos());
                if let Some(at) = pointer.and_then(|pointer| self.ear_spot(rect, pointer, REACH)) {
                    let shape = self.disc(at, self.viewport.ears.diameter / 2.0);
                    painter.add(Shape::closed_line(shape, Stroke::new(1.5, c.ink_2)));
                    ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                }
            }
            None => {}
        }
    }

    /// A disc on the plate as it is on the screen.
    fn disc(&self, center: DVec2, radius: f64) -> Vec<Pos2> {
        let points = (0..PIECES).map(|i| {
            let angle = std::f64::consts::TAU * i as f64 / PIECES as f64;
            (center + DVec2::from_angle(angle) * radius).extend(0.0).as_vec3()
        });
        points.filter_map(|p| self.project(p)).collect()
    }

    /// The place on the outline that the pointer means.
    fn ear_spot(&self, rect: Rect, pointer: Pos2, reach: f32) -> Option<DVec2> {
        let work = self.workspace.ears.as_ref()?;
        // On the model, what is below; else the bed.
        let at = match self.pick(pointer).filter(|hit| hit.copy == work.copy) {
            Some(hit) => hit.at.truncate().as_dvec2(),
            None => self.viewport.plate_point(pointer)?.as_dvec2(),
        };
        let scale = self.mm_per_point(rect, at);
        let (spot, distance) = work.snap(at, scale * f64::from(CORNER))?;
        (distance <= scale * f64::from(reach)).then_some(spot)
    }

    /// Returns false if there is no place for an ear there.
    pub(super) fn ear_click(&mut self, pointer: Pos2) -> bool {
        let Some(at) = self.ear_spot(self.viewport.rect, pointer, REACH) else { return false };
        self.workspace.add_ear(at, self.viewport.ears.diameter / 2.0);
        true
    }

    pub(super) fn ears_panel(&mut self, ui: &mut Ui, slot: Slot) {
        let count = self.workspace.brim_ears().len();
        let state = self.workspace.ears.as_ref().map(|work| work.outline.is_empty());
        fitted(ui, Id::unique("ears"), slot, WIDTH, |ui| {
            let c = colors(ui);
            label(ui, "Brim ears", Type::Strong);
            let hint = match state {
                None => "Select an object first.",
                Some(true) => "This object does not touch the plate.",
                Some(false) => {
                    "Click next to a corner that could lift. Drag ears to move them, right-click to remove them."
                }
            };
            label_color(ui, hint, Type::Small, c.ink_2);
            if state != Some(false) {
                return;
            }
            let view = &mut self.viewport.ears;
            let id = Id::unique("ear-diameter");
            let mut size = None;
            ui.horizontal(|ui| {
                label(ui, "Diameter", Type::Body);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let field = NumberField::new("Diameter", &mut view.diameter).unit("mm").step(1.0);
                    let response = field.range(5.0, 100.0).decimals(1).width(96.0).show(ui, id);
                    if response.changed() {
                        size = Some((view.diameter / 2.0, response.dragged().then(|| id.value())));
                    }
                    if response.drag_stopped() {
                        self.workspace.seal();
                    }
                });
            });
            if let Some((radius, tag)) = size {
                self.workspace.resize_ears(radius, tag);
            }
            hairline(ui);
            number(ui, "Corners sharper than", &mut view.angle, "°", (0.0, 180.0));
            number(ui, "Ignore bumps below", &mut view.detail, "mm", (0.0, 10.0));
            let (angle, detail, radius) = (view.angle, view.detail, view.diameter / 2.0);
            if ui.add(Button::new("Add to all corners").compact()).clicked() {
                let new = self.workspace.add_ears_at_corners(angle, detail, radius);
                if new == 0 {
                    self.workspace.note(NoteKind::Info, "No other corner is that sharp", None);
                }
            }
            hairline(ui);
            ui.horizontal(|ui| {
                label_color(ui, &counted(count, "ear"), Type::Small, c.ink_2);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(count > 0, Button::quiet("Remove all").compact()).clicked() {
                        self.workspace.remove_ears();
                    }
                });
            });
        });
    }
}
