//! What slicing came to: time, filament, cost, and what would make it better. Where the time goes is in the legend.

use egui::accesskit::Role;
use egui::{Align, Id, Layout, Sense, Ui, UiBuilder, WidgetInfo, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Card, Icon, Tone, figures, label_color, number_swatch, paint_swatch, section_header, stat, state_line,
    text_width, truncated,
};

use crate::state::command::Command;
use crate::state::customizing::money;
use crate::state::result::{ResultState, Summary};
use crate::state::units::grams;
use crate::view::{Shell, duration, rgb};

/// Faint enough to be the past, and still readable.
const OUTDATED: f32 = 0.78;
/// A color that only says which it is.
const SWATCH: f32 = 12.0;
/// More filaments than this are not all shown in a line.
const SWATCHES: usize = 6;

impl Shell {
    pub(super) fn result(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = space::M;
        let c = colors(ui);
        let state = self.workspace.result_state();
        // The plate has its name at its thumbnail.
        if state == ResultState::File {
            truncated(ui, &self.workspace.name(), Type::Strong, c.ink);
        }
        if let ResultState::Missing(why) = state {
            label_color(ui, why, Type::Body, c.ink_2);
            return;
        }
        let Some(summary) = self.workspace.summary(self.workspace.plate()) else {
            // The first time. How far it is stands on the button at the top.
            label_color(ui, "Time, filament and cost will be here.", Type::Body, c.ink_2);
            return;
        };
        let is_slicing = state == ResultState::Slicing;
        self.made_with(ui);
        let of_then = ui.scope(|ui| {
            if summary.is_stale || is_slicing {
                ui.multiply_opacity(OUTDATED);
            }
            self.totals(ui, &summary);
            if !summary.headline.is_empty() {
                label_color(ui, &summary.headline, Type::Small, c.ink_2);
            }
            if state == ResultState::File {
                self.file_facts(ui);
            }
        });
        if let ResultState::Stale(changes) = &state {
            let place = of_then.response.rect;
            let place = ui.interact(place, Id::unique("result of then"), Sense::hover());
            place.on_hover_text(format!("Changed since: {changes}"));
        }
        if is_slicing {
            return;
        }
        for suggestion in &summary.suggestions {
            let card = Card::new(Tone::Suggestion, &suggestion.text).actions(&["Apply"]);
            if card.show(ui).is_some() {
                self.workspace.follow_suggestion(suggestion);
            }
        }
        self.spool_lines(ui);
    }

    fn totals(&self, ui: &mut Ui, summary: &Summary) {
        let time = duration(summary.seconds);
        let words: Vec<&str> = time.split(' ').collect();
        let parts: Vec<(&str, &str)> = words.chunks(2).map(|two| (two[0], two[1])).collect();
        row(ui, 34.0, |ui| {
            ui.spacing_mut().item_spacing.x = space::L;
            if let Some(cost) = summary.cost {
                stat(ui, &money(cost, &self.workspace.prefs.currency), "filament");
            }
            let more = if summary.wasted_grams >= 0.5 {
                format!("{} purged", grams(summary.wasted_grams))
            } else {
                format!("{:.1} m", summary.meters)
            };
            stat(ui, &grams(summary.grams), &more);
            fill(ui, |ui| figures(ui, &parts, Type::Display));
        });
    }

    /// What the result was sliced with, in a quiet line that leads back to it.
    fn made_with(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let Some(setup) = self.workspace.result_setup() else { return };
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), size::TARGET));
        let rect = rect.expand2(vec2(space::S, 0.0));
        let response = ui.interact(rect, Id::unique("made with"), Sense::click());
        let used: Vec<usize> = self
            .workspace
            .result(self.workspace.plate())
            .map_or_else(Vec::new, |result| result.sliced.filaments.iter().map(|used| used.slot).collect());
        let filaments: Vec<_> = used.iter().filter_map(|slot| setup.filaments.get(*slot)).collect();
        let names: Vec<&str> = filaments.iter().map(|(_, name)| name.as_str()).collect();
        let spoken = format!("Sliced for {}, {}, {}", setup.printer, names.join(", "), setup.quality);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
        if response.hovered() {
            ui.painter().rect_filled(rect, radius::CONTROL, c.hover);
        }
        focus_ring(ui, &response, rect);
        let layout = Layout::left_to_right(Align::Center);
        let inside = rect.shrink2(vec2(space::S, 0.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(inside).layout(layout));
        child.spacing_mut().item_spacing.x = space::XS;
        // The name of the printer gives way: the rest is what differs from print to print.
        let quality = text_width(&child, &setup.quality, Type::Small);
        let swatches = filaments.len().min(SWATCHES) as f32 * (SWATCH + space::HAIR);
        let dots = 2.0 * (text_width(&child, "·", Type::Small) + 2.0 * space::XS);
        let room = (inside.width() - quality - swatches - dots).max(40.0);
        child.scope(|ui| {
            ui.set_max_width(room);
            truncated(ui, &setup.printer, Type::Small, c.ink_2);
        });
        label_color(&mut child, "·", Type::Small, c.ink_3);
        child.scope(|ui| {
            ui.spacing_mut().item_spacing.x = space::HAIR;
            for (color, _) in filaments.iter().take(SWATCHES) {
                let (place, _) = ui.allocate_exact_size(vec2(SWATCH, SWATCH), Sense::hover());
                paint_swatch(ui, place, rgb(*color), "");
            }
        });
        label_color(&mut child, "·", Type::Small, c.ink_3);
        truncated(&mut child, &setup.quality, Type::Small, c.ink_2);
        if response.on_hover_text(format!("{spoken}. Click to change the setup.")).clicked() {
            self.workspace.run(Command::Prepare);
        }
    }

    fn file_facts(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let facts = self.workspace.file_facts();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            section_header(ui, "About this file", None, |_| {});
            for (name, value) in &facts {
                let height = row_height(ui);
                row(ui, height, |ui| {
                    ui.scope(|ui| {
                        ui.set_max_width(ui.available_width() * 0.6);
                        truncated(ui, value, Type::Body, c.ink);
                    });
                    fill(ui, |ui| truncated(ui, name, Type::Body, c.ink_2));
                });
            }
        });
    }

    /// Which spool each filament will come from.
    fn spool_lines(&self, ui: &mut Ui) {
        let c = colors(ui);
        let supplies = self.workspace.supplies_of_result(&self.printers);
        if supplies.is_empty() {
            return;
        }
        let name = self.workspace.connected_printer(&self.printers).unwrap_or_default();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            section_header(ui, &format!("From {name}"), None, |_| {});
            for supply in &supplies {
                let height = row_height(ui);
                row(ui, height, |ui| {
                    ui.spacing_mut().item_spacing.x = space::M;
                    if supply.is_ready() {
                        state_line(ui, Icon::Check, c.success, &supply.text());
                    } else {
                        state_line(ui, Icon::TriangleAlert, c.warning, &supply.text());
                    }
                    fill(ui, |ui| {
                        number_swatch(ui, rgb(supply.color), supply.slot + 1);
                        truncated(ui, &supply.name, Type::Body, c.ink)
                    });
                });
            }
        });
    }
}

/// A line that is filled from its right end.
fn row(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), height);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_size(size);
        add(ui);
    });
}

/// The rest of such a line, from its left end.
fn fill<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.with_layout(Layout::left_to_right(Align::Center), add).inner
}
