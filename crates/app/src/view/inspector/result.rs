//! What slicing came to: time, filament, cost, where the time goes, and what would make it better.

use egui::{Align, Color32, Id, Layout, Sense, Ui, vec2};
use rslicer_render::{Feature, Kind};
use rslicer_ui::theme::{Type, colors, row_height, size, space};
use rslicer_ui::{
    Button, Card, Icon, Share, Tone, figures, label, label_color, number_swatch, progress_bar,
    section_header, stacked_bar, stat, state_line, truncated,
};

use crate::state::customizing::money;
use crate::state::result::{Bucket, ResultState, StepState, Summary};
use crate::state::stage::{InspectorPage, Surface};
use crate::view::{Shell, duration, rgb};

/// More problems than this are on their own page.
const PROBLEMS: usize = 2;

impl Shell {
    pub(super) fn result(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = space::M;
        let c = colors(ui);
        let plate = self.workspace.plate();
        let state = self.workspace.result_state();
        let title = self.workspace.result_title();
        row(ui, 20.0, |ui| {
            match &state {
                ResultState::Fresh => _ = state_line(ui, Icon::Check, c.success, "Up to date"),
                ResultState::Stale(_) => _ = state_line(ui, Icon::History, c.warning, "Out of date"),
                ResultState::Slicing { .. } => _ = state_line(ui, Icon::Hourglass, c.ink_2, "Slicing"),
                ResultState::Missing(_) | ResultState::File => {}
            }
            fill(ui, |ui| truncated(ui, &title, Type::Strong, c.ink));
        });
        match &state {
            ResultState::Slicing { steps, fraction, seconds } => {
                return slicing(ui, steps, *fraction, *seconds);
            }
            ResultState::Missing(why) => {
                label_color(ui, why, Type::Body, c.ink_2);
                return self.result_problems(ui);
            }
            ResultState::Stale(changes) => {
                label_color(ui, &format!("Since then: {changes}"), Type::Small, c.ink_2);
            }
            ResultState::Fresh | ResultState::File => {}
        }
        let Some(summary) = self.workspace.summary(plate) else { return };
        ui.scope(|ui| {
            if summary.is_stale {
                ui.multiply_opacity(0.5);
            }
            self.totals(ui, &summary);
            self.where_the_time_goes(ui, &summary);
            if state == ResultState::File {
                self.file_facts(ui);
            }
        });
        for suggestion in &summary.suggestions {
            let card = Card::new(Tone::Suggestion, &suggestion.text).actions(&["Apply"]);
            if card.show(ui).is_some() {
                self.workspace.follow_suggestion(suggestion);
            }
        }
        self.result_problems(ui);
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
            let grams =
                |grams: f32| if grams < 10.0 { format!("{grams:.1} g") } else { format!("{grams:.0} g") };
            let more = if summary.wasted_grams >= 0.5 {
                format!("{} purged", grams(summary.wasted_grams))
            } else {
                format!("{:.1} m", summary.meters)
            };
            stat(ui, &grams(summary.grams), &more);
            fill(ui, |ui| figures(ui, &parts, Type::Display));
        });
    }

    fn where_the_time_goes(&self, ui: &mut Ui, summary: &Summary) {
        let c = colors(ui);
        let color = |bucket: Bucket| self.bucket_color(bucket);
        let shares: Vec<Share> = summary
            .buckets
            .iter()
            .map(|(bucket, seconds)| Share { color: color(*bucket), amount: *seconds, name: bucket.label() })
            .collect();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = space::HAIR;
            section_header(ui, "Where the time goes", None, |_| {});
            stacked_bar(ui, Id::unique("time"), "Where the time goes", &shares);
            ui.add_space(space::XS);
            for (bucket, seconds) in &summary.buckets {
                row(ui, 22.0, |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    column(ui, 36.0, &format!("{:.0}%", summary.share(*seconds) * 100.0), c.ink_3);
                    column(ui, 72.0, &duration(*seconds), c.ink);
                    fill(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = space::M;
                        let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                        ui.painter().rect_filled(dot, 3.0, color(*bucket));
                        truncated(ui, bucket.label(), Type::Body, c.ink)
                    });
                });
            }
        });
    }

    fn bucket_color(&self, bucket: Bucket) -> Color32 {
        let palette = self.workspace.prefs.feature_palette();
        rgb(match bucket {
            Bucket::FilamentChanges => palette.color(Feature::PrimeTower),
            Bucket::Walls => palette.color(Feature::OuterWall),
            Bucket::Infill => palette.color(Feature::SparseInfill),
            Bucket::Other => Kind::Travel.color(),
        })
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

    fn result_problems(&mut self, ui: &mut Ui) {
        let problems = self.workspace.problem_list();
        for problem in problems.iter().take(PROBLEMS) {
            self.problem_card(ui, problem);
        }
        if problems.len() > PROBLEMS {
            let text = format!("All {} problems", problems.len());
            if ui.add(Button::link(&text).compact()).clicked() {
                self.workspace.show(Surface::Page(InspectorPage::Problems));
            }
        }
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

/// The steps of the slicer, with a check mark behind those that are done.
fn slicing(ui: &mut Ui, steps: &[(&'static str, StepState)], fraction: f32, seconds: f32) {
    let c = colors(ui);
    let width = ui.available_width();
    progress_bar(ui, Some(fraction), width, "Slicing");
    for (title, state) in steps {
        row(ui, 20.0, |ui| {
            fill(ui, |ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                let (sign, _) = ui.allocate_exact_size(vec2(size::ICON, size::ICON), Sense::hover());
                let (style, ink) = match state {
                    StepState::Done => {
                        Icon::Check.paint(ui.painter(), sign.center(), size::ICON_SMALL, c.success);
                        (Type::Body, c.ink_2)
                    }
                    StepState::Now => {
                        ui.painter().circle_filled(sign.center(), size::DOT / 2.0 + 1.0, c.accent);
                        (Type::Strong, c.ink)
                    }
                    StepState::Ahead => {
                        let line = egui::Stroke::new(1.0, c.ink_3);
                        ui.painter().circle_stroke(sign.center(), size::DOT / 2.0, line);
                        (Type::Body, c.ink_3)
                    }
                };
                truncated(ui, title, style, ink)
            });
        });
    }
    let so_far = if seconds < 1.0 { "Just started".into() } else { format!("{} so far", duration(seconds)) };
    label(ui, &so_far, Type::Small);
    // The clock goes on although nobody moves the pointer.
    ui.ctx().request_repaint_after_secs(0.5);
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

/// A number in a column that ends where those above it do.
fn column(ui: &mut Ui, width: f32, text: &str, ink: Color32) {
    ui.allocate_ui_with_layout(
        vec2(width, Type::Small.line_height()),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.set_min_width(width);
            label_color(ui, text, Type::ValueSmall, ink);
        },
    );
}
