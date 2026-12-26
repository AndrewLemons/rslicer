//! Looking at toolpaths: layers at the right, the moves of the top layer below, and what the pointer rests on.

use std::sync::Arc;
use std::time::Duration;

use egui::{
    Align, Align2, Id, Layout as Lay, PopupAnchor, Pos2, Rect, ScrollArea, Shape, Stroke, Tooltip, Ui, pos2,
    vec2,
};
use glam::Vec3;
use rslicer_render::Ray;
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{
    Button, Icon, Mark, Surface, icon_button, icon_toggle, label, label_color, layer_rule, move_scrubber,
    truncated,
};

use crate::engine::LayerText;
use crate::state::command::Command;
use crate::state::layers::{LayersOnShow, LineFacts, SPEEDS};
use crate::view::shell::cover;
use crate::view::{Layout, Shell, rgb, tip};

/// For how long the pointer rests on a line before it is explained.
const REST: f32 = 0.35;
/// Of the panel with G-code.
const CODE: f32 = 340.0;
const ROW: f32 = Type::Code.line_height();

/// The line under the pointer, which is only searched when the pointer or the picture changed.
#[derive(Default)]
pub(super) struct Rested {
    of: Option<(Pos2, u64)>,
    facts: Option<LineFacts>,
}

impl Shell {
    pub(super) fn toolpath_controls(&mut self, ui: &mut Ui, layout: &Layout) {
        let Some(shown) = self.workspace.layers_on_show() else { return };
        self.layers(ui, layout, &shown);
        // They may be others now.
        let Some(shown) = self.workspace.layers_on_show() else { return };
        self.moves(ui, layout, &shown);
        if self.workspace.play(ui.input(|i| i.stable_dt).min(0.1)) {
            ui.ctx().request_repaint();
        }
        self.gcode(ui, layout, &shown);
    }

    fn layers(&mut self, ui: &mut Ui, layout: &Layout, shown: &LayersOnShow) {
        let mark = |event: &crate::state::layers::LayerEvent| Mark {
            layer: event.layer,
            icon: event.icon,
            name: event.name,
        };
        let marks: Vec<Mark> = shown.events.iter().map(mark).collect();
        let mut range = shown.range;
        cover(ui, Id::unique("layer rule"), layout.layer_rule);
        let response =
            layer_rule(ui, Id::unique("layers"), layout.layer_rule, &shown.tops, &mut range, &marks);
        if response.changed {
            self.workspace.show_layers(range);
        }
        self.layer_menu(ui, &response);
    }

    /// The moves of the top layer.
    fn moves(&mut self, ui: &mut Ui, layout: &Layout, shown: &LayersOnShow) {
        let area = layout.scrubber;
        cover(ui, Id::unique("moves"), area);
        let ribbon = self.ribbon(ui);
        let surface = Surface::capsule().backdrop(layout.backdrop).margin(egui::Margin::symmetric(8, 0));
        surface.show_in(ui, area, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if icon_button(ui, Icon::SkipBack, "One move back (←)").clicked() {
                self.workspace.step_moves(-1);
            }
            let (icon, name) = if shown.is_playing {
                (Icon::Pause, "Stop playing")
            } else {
                (Icon::Play, "Play this layer")
            };
            if icon_button(ui, icon, name).clicked() {
                self.workspace.toggle_playing();
            }
            if icon_button(ui, Icon::SkipForward, "One move on (→)").clicked() {
                self.workspace.step_moves(1);
            }
            ui.add_space(space::XS);
            ui.with_layout(Lay::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                self.toggles(ui, shown);
                ui.add_space(space::XS);
                ui.with_layout(Lay::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let width = ui.available_width();
                    ui.allocate_ui(vec2(width, 20.0), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = space::M;
                            label(ui, &shown.title, Type::Strong);
                            let more = shown.doing.as_ref().unwrap_or(&shown.detail);
                            truncated(ui, more, Type::Small, colors(ui).ink_2);
                        });
                    });
                    let (mut at, count) = (shown.at, shown.moves.len());
                    let (id, tip) = (Id::unique("scrubber"), area.top() - space::S);
                    if move_scrubber(ui, id, width, &mut at, count, &ribbon, tip) {
                        self.workspace.show_moves(at);
                    }
                });
            });
        });
    }

    /// From right to left.
    fn toggles(&mut self, ui: &mut Ui, shown: &LayersOnShow) {
        let name = tip(ui, &self.workspace, Command::GcodeText);
        let is_on = self.workspace.is_on(Command::GcodeText);
        if icon_toggle(ui, Icon::Type, &name, is_on, size::TARGET).clicked() {
            self.workspace.run(Command::GcodeText);
        }
        if icon_toggle(ui, Icon::Layers2, "Dim the layers below", shown.dims_below, size::TARGET).clicked() {
            self.workspace.toggle_dimming();
        }
        let speed = self.workspace.playing_speed();
        let text = format!("{speed}×");
        let button = ui.add(Button::quiet(&text).min_width(38.0)).on_hover_text("How fast it plays");
        ui.ctx().accesskit_node_builder(button.id, |node| node.set_label(format!("Playing speed {text}")));
        if button.clicked() {
            let now = SPEEDS.iter().position(|one| *one == speed).unwrap_or(0);
            self.workspace.play_at(SPEEDS[(now + 1) % SPEEDS.len()]);
        }
    }

    /// The colors of what the top layer prints, one after the other.
    fn ribbon(&mut self, ui: &Ui) -> Vec<egui::Color32> {
        let palette = self.workspace.prefs.feature_palette();
        let none = colors(ui).line;
        let pieces = self.workspace.ribbon();
        pieces.iter().map(|piece| piece.map_or(none, |feature| rgb(palette.color(feature)))).collect()
    }

    /// The commands of the layer, beside the rule.
    fn gcode(&mut self, ui: &mut Ui, layout: &Layout, shown: &LayersOnShow) {
        if !self.workspace.is_on(Command::GcodeText) {
            self.viewport.text = Default::default();
            return;
        }
        let top = shown.range[1];
        let key = (Arc::as_ptr(&shown.sliced.toolpath) as usize, top);
        if self.viewport.text.0 != key {
            self.viewport.text = (key, shown.sliced.gcode.layer(top));
        }
        let right = layout.layer_rule.left() - space::GAP;
        let left = (right - CODE).max(layout.stage.left());
        let area = Rect::from_min_max(
            pos2(left, layout.stage.top()),
            pos2(right, layout.scrubber.top() - 2.0 * space::GAP),
        );
        let text = &self.viewport.text.1;
        cover(ui, Id::unique("gcode"), area);
        let surface = Surface::panel().backdrop(layout.backdrop).margin(space::M as i8);
        surface.show_in(ui, area, |ui| {
            ui.with_layout(Lay::top_down(Align::Min), |ui| {
                gcode_text(ui, text, text.line_of_move(shown.at.saturating_sub(1)));
            });
        });
    }

    /// The nozzle where the moves on show end, standing on what it prints.
    pub(super) fn nozzle_marker(&mut self, ui: &Ui) {
        let Some(at) = self.workspace.layers_on_show().and_then(|shown| shown.nozzle) else { return };
        let origin = self.workspace.plate_origin(self.workspace.plate());
        let Some(tip) = self.project(at + origin) else { return };
        let c = colors(ui);
        let painter = ui.painter();
        let rim = Stroke::new(1.0, c.ink_2);
        // The heater block's thread, the hexagon and the cone, with light from the left.
        let part = |half: [f32; 2], y: [f32; 2]| {
            let x = tip.x;
            let (low, high) = (tip.y - y[0], tip.y - y[1]);
            let points = |from: f32, to: f32| {
                vec![
                    pos2(x + half[0] * from, low),
                    pos2(x + half[1] * from, high),
                    pos2(x + half[1] * to, high),
                    pos2(x + half[0] * to, low),
                ]
            };
            painter.add(Shape::convex_polygon(points(-1.0, 1.0), c.raised, Stroke::NONE));
            painter.add(Shape::convex_polygon(points(0.3, 1.0), c.line, Stroke::NONE));
            painter.add(Shape::closed_line(points(-1.0, 1.0), rim));
        };
        part([4.0, 4.0], [18.0, 25.0]);
        part([8.0, 8.0], [10.0, 18.0]);
        part([1.5, 6.0], [0.0, 10.0]);
    }

    /// Explains the line that the pointer rests on.
    pub(super) fn line_tip(&mut self, ui: &Ui, response: &egui::Response) {
        let at = response.hover_pos();
        let is_free = !ui.input(|i| i.pointer.any_down()) && !egui::Popup::is_any_open(ui.ctx());
        let Some(at) =
            at.filter(|_| is_free && !self.workspace.layers_on_show().is_some_and(|s| s.is_playing))
        else {
            self.viewport.rested = Rested::default();
            return;
        };
        let since = ui.input(|i| i.pointer.time_since_last_movement());
        if since < REST {
            ui.ctx().request_repaint_after(Duration::from_secs_f32(REST - since));
            return;
        }
        let key = (at, self.viewport.redraws());
        if self.viewport.rested.of != Some(key) {
            let ray = self.viewport.view.ray(self.viewport.rect, at);
            let ray = Ray { origin: ray.origin - self.workspace.plate_origin(self.workspace.plate()), ..ray };
            self.viewport.rested = Rested { of: Some(key), facts: self.workspace.line_under(&ray) };
        }
        let Some(facts) = &self.viewport.rested.facts else { return };
        let anchor = PopupAnchor::Position(at);
        Tooltip::always_open(ui.ctx().clone(), response.layer_id, Id::unique("line"), anchor)
            .gap(space::L)
            .show(|ui| {
                label(ui, facts.title, Type::Strong);
                let grid =
                    egui::Grid::new("line facts").spacing(vec2(space::L, space::HAIR)).min_row_height(0.0);
                grid.show(ui, |ui| {
                    for (name, value) in &facts.rows {
                        label_color(ui, name, Type::Small, colors(ui).ink_2);
                        label(ui, value, Type::ValueSmall);
                        ui.end_row();
                    }
                });
            });
    }

    /// How far the slicing is, at the front edge of the plate. The button at the top tells it as well.
    pub(super) fn slicing_line(&self, ui: &Ui) {
        let w = &self.workspace;
        let Some(progress) = w.slicing_progress(w.plate()) else { return };
        let bounds = w.plate_bounds(w.plate());
        // In front of the plate and what is printed on its edge.
        let front = bounds.min.y - self.viewport.bed_print.front() - bounds.size().y * 0.05;
        let at = |share: f32| {
            let x = bounds.min.x + bounds.size().x * share;
            self.project(Vec3::new(x, front, bounds.min.z))
        };
        let (Some(start), Some(end)) = (at(0.0), at(1.0)) else { return };
        let c = colors(ui);
        let painter = ui.painter();
        painter.line_segment([start, end], Stroke::new(3.0, c.outline));
        if let Some(now) = progress.fraction.and_then(at) {
            painter.line_segment([start, now], Stroke::new(3.0, c.accent));
        }
        let middle = start + (end - start) / 2.0;
        let text = painter.layout_no_wrap(progress.text, Type::Small.font(), c.ink);
        let place = Align2::CENTER_TOP.anchor_size(middle + vec2(0.0, space::M), text.size());
        painter.rect_filled(place.expand2(vec2(space::M, space::HAIR)), radius::MARK, c.panel_fill());
        painter.galley(place.min, text, c.ink);
    }
}

/// The commands of a layer, with the one that made the last visible move.
fn gcode_text(ui: &mut Ui, gcode: &LayerText, line: usize) {
    let c = colors(ui);
    ui.spacing_mut().item_spacing.y = 0.0;
    let id = Id::unique("gcode-line");
    let has_moved = ui.data(|d| d.get_temp::<usize>(id)) != Some(line);
    ui.data_mut(|d| d.insert_temp(id, line));
    let mut scroll = ScrollArea::both().auto_shrink([false, false]).id_salt("gcode");
    if has_moved {
        let top = line as f32 * ROW - ui.available_height() / 2.0;
        scroll = scroll.vertical_scroll_offset(top.max(0.0));
    }
    let digits = gcode.len().max(1).ilog10() as f32 + 1.0;
    let gutter = digits * 8.0 + space::S;
    scroll.show_rows(ui, ROW, gcode.len(), |ui, rows| {
        for i in rows {
            let text = gcode.line(i);
            let ink = if text.starts_with(';') { c.ink_2 } else { c.ink };
            let galley = ui.painter().layout_no_wrap(text.to_owned(), Type::Code.font(), ink);
            let width = (gutter + space::M + galley.size().x).max(ui.available_width());
            let (_, rect) = ui.allocate_space(vec2(width, ROW));
            let is_now = i == line;
            if is_now {
                let whole = rect.with_max_x(rect.right().max(ui.clip_rect().right()));
                ui.painter().rect_filled(whole, radius::MARK, c.accent_soft);
            }
            let at = rect.left_center() + vec2(gutter, 0.0);
            let number = (i + 1).to_string();
            let ink = if is_now { c.accent } else { c.ink_3 };
            ui.painter().text(at, Align2::RIGHT_CENTER, number, Type::ValueSmall.font(), ink);
            let at = Align2::LEFT_CENTER.anchor_size(at + vec2(space::M, 0.0), galley.size());
            ui.painter().galley(at.min, galley, c.ink);
        }
    });
}
