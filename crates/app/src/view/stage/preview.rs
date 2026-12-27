//! Looking at toolpaths: layers at the right, the moves of the top layer below, and what the pointer rests on.

use std::time::Duration;

use egui::{Align, Id, Layout as Lay, PopupAnchor, Pos2, Stroke, Tooltip, Ui, vec2};
use glam::Vec3;
use rslicer_render::{Ray, ValueRange};
use rslicer_ui::theme::{Type, colors, size, space};
use rslicer_ui::{
    Button, Icon, Mark, Segment, Segments, Surface, icon_button, icon_toggle, label, label_color, layer_rule,
    move_scrubber, truncated,
};

use crate::state::command::Command;
use crate::state::layers::{LayersOnShow, LineFacts, SPEEDS};
use crate::view::shell::cover;
use crate::view::{Layout, Shell, rgb, tip};

/// What stands out.
const LAYERS: [&str; 2] = ["This layer", "All layers"];
/// For how long the pointer rests on a line before it is explained.
const REST: f32 = 0.35;
/// How wide the scrubber is for both choices of what stands out side by side, for the one in use in words, and for all of its
/// buttons.
const CHOICES: f32 = 700.0;
const WORDS: f32 = 550.0;
const BUTTONS: f32 = 380.0;
/// Of what is said about the layer and the move, so that the track does not change with the words.
const FACTS: f32 = 172.0;
const LEAST_FACTS: f32 = 108.0;
/// How high its two lines are.
const LINES: f32 = 34.0;
/// What shows a print that is not what the settings say any more.
const STALE: f32 = 0.45;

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
        let area = layout.layer_rule;
        cover(ui, Id::unique("layer rule"), area);
        Surface::panel().backdrop(layout.backdrop).paint(ui, area);
        let response = ui.scope(|ui| {
            self.fade_if_stale(ui);
            layer_rule(ui, Id::unique("layers"), area, &shown.tops, &mut range, &marks)
        });
        let response = response.inner;
        if response.changed {
            self.workspace.show_layers(range);
        }
        self.layer_menu(ui, &response);
    }

    /// Like the toolpaths, which are pale then.
    fn fade_if_stale(&self, ui: &mut Ui) {
        if self.workspace.is_stale(self.workspace.plate()) {
            ui.multiply_opacity(STALE);
        }
    }

    /// The moves of the top layer.
    fn moves(&mut self, ui: &mut Ui, layout: &Layout, shown: &LayersOnShow) {
        let area = layout.scrubber;
        cover(ui, Id::unique("moves"), area);
        let ribbon = self.ribbon(ui);
        let surface =
            Surface::capsule().named("Moves").backdrop(layout.backdrop).margin(egui::Margin::symmetric(8, 0));
        surface.show_in(ui, area, |ui| {
            self.fade_if_stale(ui);
            ui.spacing_mut().item_spacing.x = 0.0;
            let has_buttons = area.width() >= BUTTONS;
            if has_buttons && icon_button(ui, Icon::SkipBack, "One move back (←)").clicked() {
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
            if has_buttons && icon_button(ui, Icon::SkipForward, "One move on (→)").clicked() {
                self.workspace.step_moves(1);
            }
            ui.add_space(space::M);
            ui.with_layout(Lay::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                self.toggles(ui, shown, area.width());
                ui.add_space(space::M);
                ui.with_layout(Lay::left_to_right(Align::Center), |ui| {
                    let is_short = area.width() < WORDS;
                    let facts = if is_short { LEAST_FACTS } else { FACTS };
                    ui.allocate_ui_with_layout(vec2(facts, LINES), Lay::top_down(Align::Min), |ui| {
                        ui.set_min_size(vec2(facts, LINES));
                        ui.spacing_mut().item_spacing.y = 0.0;
                        truncated(ui, &shown.title, Type::Strong, colors(ui).ink);
                        let more = shown.doing.as_ref().unwrap_or(if is_short {
                            &shown.height
                        } else {
                            &shown.detail
                        });
                        truncated(ui, more, Type::Small, colors(ui).ink_2);
                    });
                    ui.add_space(space::M);
                    let (mut at, count) = (shown.at, shown.moves.len());
                    let (id, tip) = (Id::unique("scrubber"), area.top() - space::M);
                    if move_scrubber(ui, id, ui.available_width(), &mut at, count, &ribbon, tip) {
                        self.workspace.show_moves(at);
                    }
                });
            });
        });
    }

    /// From right to left, and fewer of them in a narrow scrubber. The menus and the keys have them too.
    fn toggles(&mut self, ui: &mut Ui, shown: &LayersOnShow, width: f32) {
        let name = tip(ui, &self.workspace, Command::GcodeText);
        let is_on = self.workspace.is_on(Command::GcodeText);
        if icon_toggle(ui, Icon::Code, &name, is_on, size::TARGET).clicked() {
            self.workspace.run(Command::GcodeText);
        }
        if width < BUTTONS {
            return;
        }
        ui.add_space(space::XS);
        let speed = self.workspace.playing_speed();
        let text = format!("{speed}×");
        let button = Button::quiet(&text).min_width(38.0);
        let button = ui.add(button).on_hover_text("How fast it plays");
        ui.ctx().accesskit_node_builder(button.id, |node| node.set_label(format!("Playing speed {speed}×")));
        if button.clicked() {
            let now = SPEEDS.iter().position(|one| *one == speed).unwrap_or(0);
            self.workspace.play_at(SPEEDS[(now + 1) % SPEEDS.len()]);
        }
        let mut dims = shown.dims_below;
        let about = ["Dims everything below the top layer", "Shows all layers alike"];
        if width >= CHOICES {
            let [mut layer, mut whole] = LAYERS.map(Segment::new);
            (layer.tip, whole.tip) = (about[0], about[1]);
            ui.add_space(space::S);
            let clicked = Segments::new(Id::unique("dims below"), "What stands out", &[layer, whole])
                .height(size::TARGET)
                .show(ui, Some(usize::from(!dims)));
            dims = clicked.map_or(dims, |choice| choice == 0);
        } else if width >= WORDS {
            let now = usize::from(!dims);
            let widest =
                LAYERS.map(|text| Button::quiet(text).natural_width(ui)).into_iter().fold(0.0, f32::max);
            let button = ui.add(Button::quiet(LAYERS[now]).min_width(widest)).on_hover_text(about[now]);
            dims ^= button.clicked();
        } else if icon_toggle(ui, Icon::Layers2, "Dim the layers below", dims, size::TARGET).clicked() {
            dims = !dims;
        }
        if dims != shown.dims_below {
            self.workspace.toggle_dimming();
        }
    }

    /// The colors of what the top layer prints, one after the other.
    fn ribbon(&mut self, ui: &Ui) -> Vec<egui::Color32> {
        let none = colors(ui).line;
        let range = self.viewport.value_range().unwrap_or(ValueRange { min: 0.0, max: 1.0 });
        self.workspace.ribbon(range).into_iter().map(|piece| piece.map_or(none, rgb)).collect()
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
        let origin = self.workspace.plate_origin(self.workspace.plate());
        let [from, to] = facts.ends.map(|end| end + origin);
        // As wide as it is printed.
        let aside = (to - from).cross(Vec3::Z).normalize_or(Vec3::X) * facts.width / 2.0;
        if let (Some(a), Some(b), Some(rim)) =
            (self.project(from), self.project(to), self.project(to + aside))
        {
            let (c, wide) = (colors(ui), (2.0 * (rim - b).length()).max(3.0));
            for (width, ink) in [(wide + 4.0, c.panel), (wide, c.ink)] {
                ui.painter().line_segment([a, b], Stroke::new(width, ink));
                ui.painter().circle_filled(a, width / 2.0, ink);
                ui.painter().circle_filled(b, width / 2.0, ink);
            }
        }
        let anchor = PopupAnchor::Position(at);
        Tooltip::always_open(ui.ctx().clone(), response.layer_id, Id::unique("line"), anchor)
            .gap(space::L)
            .show(|ui| {
                ui.spacing_mut().item_spacing.y = space::XS;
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
}
