//! Drawing layer heights along an object, and its height ranges.

use egui::{Align2, Color32, CursorIcon, Id, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use rslicer_model::ObjectId;
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, Icon, NumberField, hairline, icon_button, label, label_color, segmented, slider};

use super::paint::number;
use crate::state::stage::{InspectorPage, Surface};
use crate::state::workspace::{Pull, Tool, counted};
use crate::view::shell::cover;
use crate::view::{Layout, Shell, Slot, fitted};

pub(super) const WIDTH: f32 = 252.0;
/// Of the curve, with room for the numbers beside it.
pub(super) const CURVE: f32 = 140.0;
const NUMBERS: f32 = 34.0;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Pen {
    #[default]
    Draw,
    Smooth,
    Erase,
}

pub(super) struct HeightView {
    pen: Pen,
    /// How much of the height a stroke changes at once, in mm.
    band: f64,
    /// From fine to fast, in percent.
    speed: f64,
    /// Where the pointer is on the curve, in mm.
    hover: Option<f64>,
    stroke: u64,
}

impl Default for HeightView {
    fn default() -> Self {
        Self { pen: Pen::Draw, band: 4.0, speed: 50.0, hover: None, stroke: 0 }
    }
}

impl Shell {
    /// What the model shows as a band: the place on the curve, or the selected range.
    pub(super) fn height_band(&self) -> Option<(ObjectId, [f32; 2])> {
        let w = &self.workspace;
        if let Some((id, index)) = w.selected_range() {
            let range = &w.document().object(id)?.height_ranges[index];
            return Some((id, [range.from as f32, range.to as f32]));
        }
        let ladder = w.ladder.as_ref().filter(|_| w.tool == Tool::Layers)?;
        let z = self.viewport.heights.hover?;
        let half = self.viewport.heights.band / 2.0;
        Some((ladder.object, [(z - half) as f32, (z + half) as f32]))
    }

    pub(super) fn heights_panel(&mut self, ui: &mut Ui, slot: Slot) {
        let object = self.workspace.ladder.as_ref().map(|l| l.object);
        let object = object.and_then(|id| self.workspace.document().object(id)).cloned();
        let has_curve = self.workspace.has_curve();
        let chosen = self.workspace.selected_range();
        fitted(ui, Id::unique("heights"), slot, WIDTH, |ui| {
            let c = colors(ui);
            label(ui, "Layer heights", Type::Strong);
            let (Some(object), Some(ladder)) = (&object, &self.workspace.ladder) else {
                let text = if self.workspace.selection.is_empty() {
                    "Select an object first."
                } else {
                    "Its settings have to be fixed first."
                };
                label_color(ui, text, Type::Body, c.ink_2);
                return;
            };
            let [low, high] = ladder.extremes();
            let layers = counted(ladder.layers, "layer");
            let text = if high - low < 0.005 {
                format!("{layers}, {high:.2} mm each")
            } else {
                format!("{layers}, {low:.2} to {high:.2} mm")
            };
            label_color(ui, &text, Type::Small, c.ink_2);
            let view = &mut self.viewport.heights;
            let pens = [(Pen::Draw, "Draw"), (Pen::Smooth, "Smooth"), (Pen::Erase, "Reset")];
            segmented(ui, &mut view.pen, &pens, true);
            number(ui, "Width of the brush", &mut view.band, "mm", (0.5, 100.0));
            hairline(ui);
            label(ui, "Follow the shape", Type::Body);
            let mut speed = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                label_color(ui, "Fine", Type::Small, c.ink_3);
                let width = ui.available_width() - 40.0;
                let response = slider(ui, "From fine to fast", &mut view.speed, 0.0..=100.0, width);
                label_color(ui, "Fast", Type::Small, c.ink_3);
                if response.changed() {
                    speed = Some((view.speed, response.dragged().then(|| response.id.value())));
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let adapt = ui.add(Button::new("Adapt").compact());
                if adapt.on_hover_text("Thin layers on shallow slopes, thick ones on steep walls").clicked() {
                    speed = Some((view.speed, None));
                }
                if ui.add_enabled(has_curve, Button::new("Smooth all").compact()).clicked() {
                    self.workspace.smooth_curve();
                }
                if ui.add_enabled(has_curve, Button::quiet("Reset all").compact()).clicked() {
                    self.workspace.drop_curve();
                }
            });
            if let Some((speed, tag)) = speed {
                self.workspace.adapt_curve(speed / 100.0, tag);
            }
            hairline(ui);
            ui.horizontal(|ui| {
                label(ui, "Height ranges", Type::Body);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, Icon::Plus, "Add a height range").clicked() {
                        self.workspace.add_range(object.id);
                    }
                });
            });
            if object.height_ranges.is_empty() {
                label_color(
                    ui,
                    "Settings for a part of the height, such as more walls.",
                    Type::Small,
                    c.ink_3,
                );
            }
            for (index, range) in object.height_ranges.iter().enumerate() {
                let is_on = chosen == Some((object.id, index));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (mut from, mut to) = (range.from, range.to);
                    let mut changed = false;
                    let mut tag = None;
                    for (value, name) in [(&mut from, "From"), (&mut to, "To")] {
                        let id = Id::unique(("range", object.id, index, name));
                        let field =
                            NumberField::new(name, value).unit("mm").step(0.2).decimals(2).width(82.0);
                        let response = field.range(0.0, 1e4).show(ui, id);
                        changed |= response.changed();
                        tag = tag.or(response.dragged().then(|| id.value()));
                        if response.drag_stopped() {
                            self.workspace.seal();
                        }
                    }
                    if changed {
                        self.workspace.move_range(object.id, index, from, to, tag);
                    }
                    let look = rslicer_ui::icon_toggle(
                        ui,
                        Icon::SlidersHorizontal,
                        "Settings of this range",
                        is_on,
                        24.0,
                    );
                    if look.clicked() {
                        self.workspace.select_range(object.id, index);
                        self.workspace.show(Surface::Page(InspectorPage::Settings));
                    }
                    if icon_button(ui, Icon::Trash2, "Remove this range").clicked() {
                        self.workspace.remove_range(object.id, index);
                    }
                });
            }
        });
    }

    /// The curve beside the model, to be drawn on.
    // Orca: GLCanvas3D.cpp::LayersEditing::render_overlay
    pub(super) fn height_curve(&mut self, ui: &mut Ui, layout: &Layout) {
        self.viewport.heights.hover = None;
        if self.workspace.tool != Tool::Layers {
            return;
        }
        let Some(ladder) = &self.workspace.ladder else { return };
        let (params, top, profile) = (ladder.params, ladder.top(), ladder.profile.clone());
        let ranges: Vec<[f64; 2]> = self
            .workspace
            .document()
            .object(ladder.object)
            .map(|object| object.height_ranges.iter().map(|r| [r.from, r.to]).collect())
            .unwrap_or_default();
        // Down to the dock, which may be as wide as the stage.
        let area = layout.stage.with_min_x(layout.stage.right() - CURVE).with_max_y(layout.strip().at.y);
        if area.height() < 120.0 || top <= 0.0 {
            return;
        }
        let c = colors(ui);
        cover(ui, Id::unique("height-curve"), area);
        rslicer_ui::Surface::panel().backdrop(layout.backdrop).paint(ui, area);
        // From no height at all, so that lengths can be compared.
        let widest = params.max_layer_height.max(params.layer_height).max(ladder.extremes()[1]) * 1.05;
        let graph = Rect::from_min_max(
            pos2(area.left() + NUMBERS, area.top() + 30.0),
            pos2(area.right() - 10.0, area.bottom() - 10.0),
        );
        let x = |height: f64| graph.left() + (height / widest) as f32 * graph.width();
        let y = |z: f64| graph.bottom() - (z / top) as f32 * graph.height();
        let painter = ui.painter_at(area);
        painter.rect_filled(graph, 2.0, c.sunken);
        for [from, to] in &ranges {
            let band = Rect::from_x_y_ranges(graph.x_range(), y(*to)..=y(*from));
            painter.rect_filled(band, 0.0, c.accent_soft);
        }
        // One line of pixels at a time: the curve may have thousands of knots.
        let mut line = Vec::with_capacity(graph.height() as usize + 2);
        for row in 0..=graph.height() as usize {
            let z = f64::from(row as f32 / graph.height()) * top;
            line.push(pos2(x(profile.height_at(z.min(top))), y(z)));
        }
        let fill = c.accent.gamma_multiply(0.22);
        let mut mesh = egui::Mesh::default();
        for (i, p) in line.iter().enumerate() {
            mesh.colored_vertex(pos2(graph.left(), p.y), fill);
            mesh.colored_vertex(*p, fill);
            if i > 0 {
                let at = i as u32 * 2;
                mesh.add_triangle(at - 2, at - 1, at);
                mesh.add_triangle(at - 1, at, at + 1);
            }
        }
        painter.add(Shape::mesh(mesh));
        painter.add(Shape::dashed_line(
            &[pos2(x(params.layer_height), graph.top()), pos2(x(params.layer_height), graph.bottom())],
            Stroke::new(1.0, c.ink_3),
            3.0,
            3.0,
        ));
        painter.add(Shape::line(line, Stroke::new(2.0, c.accent)));
        let small = Type::Small.font();
        let normal = format!("{:.2}", params.layer_height);
        painter.text(
            pos2(x(params.layer_height), graph.top() - 4.0),
            Align2::CENTER_BOTTOM,
            normal,
            small.clone(),
            c.ink_2,
        );
        for z in ticks(top, graph.height()) {
            painter.hline(graph.left() - 4.0..=graph.left(), y(z), Stroke::new(1.0, c.ink_3));
            let at = pos2(graph.left() - 6.0, y(z));
            painter.text(at, Align2::RIGHT_CENTER, format!("{z:.0}"), small.clone(), c.ink_3);
        }

        let response = ui.interact(graph.expand(6.0), Id::unique("height-graph"), Sense::drag());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Image, true, "Layer heights from the bottom to the top")
        });
        let Some(pointer) = response.interact_pointer_pos().or(response.hover_pos()) else { return };
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        let z = (f64::from((graph.bottom() - pointer.y) / graph.height()) * top).clamp(0.0, top);
        self.viewport.heights.hover = Some(z);
        let half = (self.viewport.heights.band / 2.0 / top) as f32 * graph.height();
        let band = Rect::from_x_y_ranges(graph.x_range(), y(z) - half..=y(z) + half).intersect(graph);
        painter.rect(band, 2.0, Color32::TRANSPARENT, Stroke::new(1.0, c.ink_2), StrokeKind::Inside);
        let text = format!("{:.2} mm at {z:.1}", profile.height_at(z));
        painter.text(area.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, text, small, c.ink);

        if response.drag_started() {
            self.viewport.heights.stroke += 1;
        }
        if response.dragged() {
            let (shift, alt, dt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt, i.stable_dt.min(0.1)));
            let height = f64::from((pointer.x - graph.left()) / graph.width()) * widest;
            let pen = match (shift, alt) {
                (true, _) => Pen::Smooth,
                (_, true) => Pen::Erase,
                _ => self.viewport.heights.pen,
            };
            let pull = match pen {
                Pen::Draw => Pull::To(height.clamp(params.min_layer_height, params.max_layer_height)),
                Pen::Smooth => Pull::Smooth,
                // All the way back within half a second.
                Pen::Erase => Pull::Back(params.max_layer_height * 2.0 * f64::from(dt)),
            };
            let tag = Id::unique(("height-stroke", self.viewport.heights.stroke)).value();
            self.workspace.pull_curve(z, pull, self.viewport.heights.band, tag);
            ui.ctx().request_repaint();
        }
        if response.drag_stopped() {
            self.workspace.seal();
        }
    }
}

/// Round heights to write beside the curve, not too close to each other.
fn ticks(top: f64, room: f32) -> impl Iterator<Item = f64> {
    let least = top * 28.0 / f64::from(room);
    let step = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0];
    let step = step.into_iter().find(|step| *step >= least).unwrap_or(1000.0);
    (0..=(top / step) as usize).map(move |i| i as f64 * step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_are_round_and_apart() {
        assert_eq!(ticks(30.0, 300.0).collect::<Vec<_>>(), [0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0]);
        assert!(ticks(400.0, 300.0).count() < 11);
    }
}
