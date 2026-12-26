//! Panels of the tools that change meshes, and the cut plane.

use std::sync::Arc;

use egui::{Id, PointerButton, Rect, Stroke, Ui};
use glam::{DAffine3, DVec2, DVec3, Vec3};
use rslicer_mesh::{BooleanOp, Connector, ConnectorKind, Mesh};
use rslicer_render::{Gizmo, GizmoDrag, GizmoMode, Instance, SectionPlane};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{
    Button, Icon, Select, SelectItem, hairline, icon_toggle, label, label_color, segmented, switch,
};

use super::matrix;
use super::paint::number;
use crate::state::workspace::{Joint, Keep, Thinning, Tool, angles, counted};
use crate::view::{Shell, Slot, fitted};

/// What the cut tool keeps between frames.
#[derive(Default)]
pub(super) struct KnifeView {
    /// Middle and frame of the plane when a drag began.
    from: Option<DAffine3>,
    pin: Option<(Connector, Arc<Mesh>)>,
}

pub(super) const WIDTH: f32 = 252.0;

impl Shell {
    // ---- Cut ----

    /// Hides what is above the cut while pins are placed on it.
    pub(super) fn knife_section(&self) -> Option<SectionPlane> {
        let knife = self.workspace.knife.as_ref()?;
        if self.workspace.tool != Tool::Cut || knife.joint != Joint::Pins {
            return None;
        }
        let frame = self.knife_frame()?;
        Some(SectionPlane { point: frame.translation.as_vec3(), normal: frame.matrix3.z_axis.as_vec3() })
    }

    /// The cut plane in the viewport's world.
    fn knife_frame(&self) -> Option<DAffine3> {
        let knife = self.workspace.knife.as_ref().filter(|_| self.workspace.tool == Tool::Cut)?;
        let plate = self.workspace.document().instance(knife.copy)?.1.plate;
        let origin = plate.map_or(Vec3::ZERO, |plate| self.workspace.plate_origin(plate));
        Some(DAffine3::from_translation(origin.as_dvec3()) * knife.frame())
    }

    /// The plane and the pins, as things in the scene.
    pub(super) fn knife_instances(&mut self, ctx: &egui::Context, accent: [u8; 3]) -> Vec<Instance> {
        let (Some(frame), Some(knife)) = (self.knife_frame(), self.workspace.knife.clone()) else {
            return Vec::new();
        };
        let Some((_, copy)) = self.workspace.document().instance(knife.copy) else { return Vec::new() };
        let size = f64::from(self.workspace.world_bounds(copy).size().length()) * 1.05;
        let mut out = Vec::new();
        let unit = self.viewport.crate_.clone();
        let device = &self.viewport.render.device;
        if let Some(mesh) = self.viewport.meshes.get(device, ctx, &unit) {
            let middle = -unit.bounds().center().as_dvec3();
            let place = frame
                * DAffine3::from_scale(DVec3::new(size, size, 0.02))
                * DAffine3::from_translation(middle - DVec3::Z);
            out.push(Instance { opacity: 0.18, ..Instance::new(mesh, matrix(&place), accent) });
        }
        if knife.joint == Joint::Pins {
            let known = self.viewport.knife.pin.take().filter(|(pin, _)| *pin == knife.pin);
            let (pin, body) = known.unwrap_or_else(|| (knife.pin, Arc::new(knife.pin.body())));
            if let Some(mesh) = self.viewport.meshes.get(device, ctx, &body) {
                for at in &knife.pins {
                    // Just below the plane, where the section leaves the footprint.
                    let shift = if knife.pin.kind == ConnectorKind::Dowel { 0.0 } else { -knife.pin.depth };
                    let place = frame * DAffine3::from_translation(at.extend(shift - 0.03));
                    out.push(Instance::new(mesh.clone(), matrix(&place), accent));
                }
            }
            self.viewport.knife.pin = Some((pin, body));
        }
        out
    }

    /// The handles of the plane, and where grooves run.
    pub(super) fn knife_overlay(&mut self, ui: &mut Ui, rect: Rect) {
        let Some(frame) = self.knife_frame() else { return };
        let Some(knife) = self.workspace.knife.clone() else { return };
        if knife.joint == Joint::Dovetail {
            let c = colors(ui);
            let (_, copy) = match self.workspace.document().instance(knife.copy) {
                Some(found) => found,
                None => return,
            };
            let radius = f64::from(self.workspace.world_bounds(copy).size().length()) / 2.0;
            let step = knife.dovetail.outer_width(radius) + knife.dovetail.gap;
            for groove in 0..knife.dovetail.count {
                let middle = (groove as f64 - (knife.dovetail.count - 1) as f64 / 2.0) * step;
                for side in [-0.5, 0.5] {
                    let x = middle + side * knife.dovetail.width;
                    let end = |y: f64| self.project(frame.transform_point3(DVec3::new(x, y, 0.0)).as_vec3());
                    if let (Some(a), Some(b)) = (end(-radius), end(radius)) {
                        ui.painter_at(rect).line_segment([a, b], Stroke::new(1.5, c.accent));
                    }
                }
            }
        }
        let style = Self::style(ui);
        let camera = self.viewport.view.camera;
        let gizmo = Gizmo {
            mode: if knife.turning { GizmoMode::Rotate } else { GizmoMode::Move },
            center: frame.translation.as_vec3(),
            half_size: Vec3::splat(20.0),
            camera: &camera,
            style: &style,
            typed: None,
        };
        let response = gizmo.show(ui, Id::unique("knife-gizmo"), rect);
        if response.started {
            self.viewport.knife.from = Some(knife.frame());
        }
        if let (Some(drag), Some(from), Some(knife)) =
            (response.drag, self.viewport.knife.from, &mut self.workspace.knife)
        {
            match drag {
                GizmoDrag::Translate(by) => knife.center = from.translation + by.as_dvec3(),
                GizmoDrag::Rotate(axis, angle) => {
                    let turn = DAffine3::from_axis_angle(axis.as_dvec3().normalize(), f64::from(angle));
                    knife.angles = angles(&(turn * DAffine3::from_mat3(from.matrix3)));
                }
                GizmoDrag::Scale(_) => {}
            }
        }
        if response.finished {
            self.viewport.knife.from = None;
        }
    }

    /// Pins go where the user clicks on the cut.
    pub(super) fn knife_pointer(&mut self, ui: &Ui, response: &egui::Response) {
        let wants_pins = self.workspace.knife.as_ref().is_some_and(|k| k.joint == Joint::Pins);
        if !wants_pins || !response.clicked_by(PointerButton::Primary) {
            return;
        }
        let (Some(frame), Some(at)) = (self.knife_frame(), ui.input(|i| i.pointer.interact_pos())) else {
            return;
        };
        let ray = self.viewport.view.ray(self.viewport.rect, at);
        if let Some(hit) = ray.plane(frame.translation.as_vec3(), frame.matrix3.z_axis.as_vec3()) {
            let on_plane = frame.inverse().transform_point3(hit.as_dvec3());
            self.workspace.toggle_pin(DVec2::new(on_plane.x, on_plane.y));
        }
    }

    pub(super) fn knife_panel(&mut self, ui: &mut Ui, slot: Slot) {
        let mut cut = false;
        let mut place = false;
        fitted(ui, Id::unique("knife"), slot, WIDTH, |ui| {
            let Some(knife) = &mut self.workspace.knife else { return };
            let c = colors(ui);
            ui.horizontal(|ui| {
                label(ui, "Cut", Type::Strong);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if icon_toggle(ui, Icon::Rotate3d, "Turn the plane", knife.turning, 28.0).clicked() {
                        knife.turning = true;
                    }
                    if icon_toggle(ui, Icon::Move, "Move the plane", !knife.turning, 28.0).clicked() {
                        knife.turning = false;
                    }
                });
            });
            number(ui, "Height", &mut knife.center.z, "mm", (-1e4, 1e4));
            number(ui, "Tilt to the back", &mut knife.angles.x, "°", (-180.0, 180.0));
            number(ui, "Tilt to the side", &mut knife.angles.y, "°", (-180.0, 180.0));
            hairline(ui);
            let joints = [(Joint::Flat, "Flat"), (Joint::Pins, "Pins"), (Joint::Dovetail, "Dovetail")];
            segmented(ui, &mut knife.joint, &joints, true);
            match knife.joint {
                Joint::Flat => {}
                Joint::Pins => {
                    let kinds = [
                        (ConnectorKind::Plug, "Peg"),
                        (ConnectorKind::Dowel, "Loose"),
                        (ConnectorKind::Snap, "Snap"),
                    ];
                    segmented(ui, &mut knife.pin.kind, &kinds, true);
                    if knife.pin.kind != ConnectorKind::Snap {
                        let shapes = [(60, "Round"), (6, "Hexagon"), (4, "Square"), (3, "Triangle")];
                        let items = shapes.map(|(_, name)| SelectItem::new(name));
                        ui.horizontal(|ui| {
                            label(ui, "Shape", Type::Body);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let now = shapes.iter().position(|(sides, _)| *sides == knife.pin.sides);
                                let select = Select::new("Shape", Id::unique("pin-shape")).width(110.0);
                                if let (_, Some(new)) = select.show(ui, &items, now) {
                                    knife.pin.sides = shapes[new].0;
                                }
                            });
                        });
                    }
                    let mut across = knife.pin.radius * 2.0;
                    if number(ui, "Width", &mut across, "mm", (0.5, 100.0)) {
                        knife.pin.radius = across / 2.0;
                    }
                    number(ui, "Depth", &mut knife.pin.depth, "mm", (0.5, 100.0));
                    if number(ui, "Play", &mut knife.pin.radius_tolerance, "mm", (0.0, 2.0)) {
                        knife.pin.depth_tolerance = knife.pin.radius_tolerance;
                    }
                    let text = match knife.pins.len() {
                        0 => "Click on the cut to place pins.".to_owned(),
                        count => format!("{}. Click one to remove it.", counted(count, "pin")),
                    };
                    label_color(ui, &text, Type::Small, c.ink_3);
                    place = ui.add(Button::new("Place two pins").compact()).clicked();
                }
                Joint::Dovetail => {
                    let dovetail = &mut knife.dovetail;
                    number(ui, "Width", &mut dovetail.width, "mm", (0.5, 500.0));
                    number(ui, "Depth", &mut dovetail.depth, "mm", (0.2, 100.0));
                    let mut flank = dovetail.flank_angle.to_degrees();
                    if number(ui, "Flanks", &mut flank, "°", (30.0, 120.0)) {
                        dovetail.flank_angle = flank.to_radians();
                    }
                    let mut count = dovetail.count as f64;
                    if number(ui, "Grooves", &mut count, "", (1.0, 20.0)) {
                        dovetail.count = count.round() as usize;
                    }
                    if number(ui, "Play", &mut dovetail.width_tolerance, "mm", (0.0, 2.0)) {
                        dovetail.depth_tolerance = dovetail.width_tolerance;
                    }
                    number(ui, "Turn", &mut knife.angles.z, "°", (-180.0, 180.0));
                }
            }
            hairline(ui);
            let sides = [(Keep::Both, "Keep both"), (Keep::Upper, "Top"), (Keep::Lower, "Bottom")];
            segmented(ui, &mut knife.keep, &sides, true);
            if knife.keep == Keep::Both {
                ui.horizontal(|ui| {
                    switch(ui, &mut knife.as_parts, "Stay one object with two parts");
                    label(ui, "Stay one object", Type::Body);
                });
            }
            ui.add_enabled_ui(!knife.as_parts || knife.keep != Keep::Both, |ui| {
                ui.horizontal(|ui| {
                    switch(ui, &mut knife.on_cut, "Lay the cut face on the plate");
                    label(ui, "Cut face down", Type::Body);
                });
            });
            let button = Button::primary("Cut").icon(Icon::Scissors).min_width(ui.available_width());
            cut = ui.add(button).clicked();
        });
        if place {
            self.workspace.place_pins();
        }
        if cut {
            self.workspace.cut();
        }
    }

    // ---- Simplify ----

    pub(super) fn simplify_panel(&mut self, ui: &mut Ui, slot: Slot) {
        let Some(draft) = &self.workspace.draft else { return };
        let ([before, now], old) = (draft.triangles(), draft.thinning);
        let mut new: Thinning = old;
        let (mut done, mut back) = (false, false);
        fitted(ui, Id::unique("simplify"), slot, WIDTH, |ui| {
            let c = colors(ui);
            label(ui, "Simplify", Type::Strong);
            segmented(ui, &mut new.by_count, &[(false, "By accuracy"), (true, "By size")], true);
            if new.by_count {
                number(ui, "Keep", &mut new.percent, "%", (0.1, 100.0));
            } else {
                number(ui, "May move by", &mut new.deviation, "mm", (0.001, 10.0));
            }
            let text = format!("{} of {} triangles", thousands(now), thousands(before));
            label(ui, &text, Type::ValueSmall);
            label_color(ui, "Painting on the model is lost.", Type::Small, c.ink_3);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                done = ui.add(Button::primary("Done")).clicked();
                back = ui.add(Button::new("Leave as it was")).clicked();
            });
        });
        // Not while a number is being dragged past a hundred others.
        if new != old
            && let Some(draft) = &mut self.workspace.draft
        {
            draft.thinning = new;
            self.viewport.thin_later = true;
        }
        if self.viewport.thin_later && !ui.input(|i| i.pointer.any_down()) {
            self.viewport.thin_later = false;
            self.workspace.thin(new);
        }
        if back {
            self.workspace.drop_draft();
        } else if done {
            self.workspace.put_tool_away();
        }
    }

    // ---- Join or subtract ----

    pub(super) fn combine_panel(&mut self, ui: &mut Ui, slot: Slot) {
        let names = self.workspace.combinable();
        let mut apply = false;
        let (op, base) = &mut self.viewport.combine;
        *base = (*base).min(names.len().saturating_sub(1));
        fitted(ui, Id::unique("combine"), slot, WIDTH, |ui| {
            let c = colors(ui);
            label(ui, "Join or subtract", Type::Strong);
            let ops = [
                (BooleanOp::Union, "Join"),
                (BooleanOp::Difference, "Subtract"),
                (BooleanOp::Intersection, "Overlap"),
            ];
            segmented(ui, op, &ops, true);
            if names.len() < 2 {
                label_color(
                    ui,
                    "Select two or more objects that touch, or one with several parts.",
                    Type::Small,
                    c.ink_2,
                );
                return;
            }
            if *op == BooleanOp::Difference {
                label(ui, "Subtract the others from", Type::Body);
                let items: Vec<_> = names.iter().map(|name| SelectItem::new(name)).collect();
                let select =
                    Select::new("Subtract from", Id::unique("combine-base")).width(ui.available_width());
                if let (_, Some(new)) = select.show(ui, &items, Some(*base)) {
                    *base = new;
                }
            } else {
                label_color(ui, &names.join(", "), Type::Small, c.ink_2);
            }
            apply = ui.add(Button::primary("Apply").min_width(ui.available_width())).clicked();
        });
        if apply {
            let (op, base) = self.viewport.combine;
            self.workspace.combine(op, base);
            self.workspace.put_tool_away();
        }
    }
}

/// "12,345".
fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}
