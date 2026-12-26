//! The result and the next step.

use egui::{Align, Id, Layout, Popup, RectAlign, ScrollArea, Ui, WidgetInfo, vec2};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, Icon, icon_button, label, label_color, notice, progress_bar};

use super::{Shell, duration, menu_item, menu_row, severity_look};
use crate::engine::Severity;
use crate::state::command::Command;
use crate::state::customizing::money;
use crate::state::workspace::counted;

pub fn region_id() -> Id {
    Id::unique("next-step")
}

/// As much of a text as fits.
fn shortened(ui: &Ui, text: &str, room: f32) -> String {
    let text = &*rslicer_ui::line(text);
    let width = |text: &str| {
        let galley = ui.painter().layout_no_wrap(text.into(), Type::Body.font(), egui::Color32::PLACEHOLDER);
        galley.size().x
    };
    if width(text) <= room {
        return text.to_owned();
    }
    let mut end = 0;
    for (at, _) in text.match_indices(' ') {
        if width(&text[..at]) + 12.0 > room {
            break;
        }
        end = at;
    }
    format!("{}…", text[..end].trim_end_matches([',', '.', ':']))
}

impl Shell {
    pub(super) fn bottom_bar(&mut self, ui: &mut Ui) {
        let bar = ui.max_rect().shrink2(vec2(12.0, 0.0));
        let wide = bar.width() > 1000.0;
        let right = egui::UiBuilder::new().max_rect(bar).layout(Layout::right_to_left(Align::Center));
        let used = ui.scope_builder(right, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            self.next_step(ui);
            ui.add_space(16.0);
            self.estimate(ui, wide);
            ui.min_rect().left()
        });
        let mut rest = bar;
        rest.max.x = used.inner - 16.0;
        let left = egui::UiBuilder::new().max_rect(rest).layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(left, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            self.problems(ui);
            self.activity(ui);
        });
    }

    fn problems(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let plate = self.workspace.plate();
        let problems: Vec<_> = self.workspace.problems(plate).cloned().collect();
        let worst = problems.iter().map(|p| p.severity).max();
        let (icon, ink, text) = match worst {
            None => (Icon::CircleCheck, c.ink_3, "No problems".to_owned()),
            Some(Severity::Note) => (Icon::Info, c.ink_2, counted(problems.len(), "note")),
            Some(severity) => (
                severity_look(c, severity).0,
                severity_look(c, severity).1,
                counted(problems.len(), "problem"),
            ),
        };
        // The worst one right here, if there is room for it.
        let room = ui.available_width() - 90.0;
        let first = problems.iter().find(|p| Some(p.severity) == worst && p.severity > Severity::Note);
        let text = match first {
            Some(first) if room > 260.0 && self.workspace.activity().next().is_none() => {
                let more = if problems.len() > 1 {
                    format!(" (and {} more)", problems.len() - 1)
                } else {
                    String::new()
                };
                format!(
                    "{}{more}",
                    shortened(ui, &first.text, room - if more.is_empty() { 0.0 } else { 90.0 })
                )
            }
            _ => text,
        };
        let button = ui.add_enabled_ui(!problems.is_empty(), |ui| {
            let response = ui.add(Button::quiet(&text).icon(icon));
            // Tinted on top of the button's own icon, which follows the text colour.
            if !problems.is_empty() {
                icon.paint(ui.painter(), response.rect.left_center() + vec2(18.0, 0.0), 16.0, ink);
            }
            response
        });
        let response = button.inner;
        if std::mem::take(&mut self.problems_open) {
            Popup::open_id(ui.ctx(), Popup::default_response_id(&response));
        }
        let popup = Popup::menu(&response)
            .align(RectAlign::TOP_START)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        popup.show(|ui| {
            ui.set_width(380.0);
            // Without a least height the list opens as high as its first item.
            ScrollArea::vertical().max_height(320.0).min_scrolled_height(320.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for problem in &problems {
                    let (icon, ink, fill) = severity_look(c, problem.severity);
                    notice(ui, icon, ink, fill, &problem.text, |ui| {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if let Some(fix) = problem.fix
                                && ui.add(Button::new(fix.label()).compact()).clicked()
                            {
                                self.workspace.apply_fix(problem);
                                ui.close();
                            }
                            if (problem.object.is_some() || problem.setting.is_some())
                                && ui.add(Button::quiet("Show me").compact()).clicked()
                            {
                                self.workspace.show_problem(problem);
                                ui.close();
                            }
                        });
                    });
                }
            });
        });
    }

    fn activity(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let mut stop = None;
        if let Some(job) = self.workspace.activity().last() {
            let progress = job.progress();
            let more = self.workspace.activity().count() - 1;
            let text = if more > 0 { format!("{} (and {more} more)", job.label) } else { job.label.clone() };
            ui.add_space(8.0);
            label(ui, &text, Type::Body);
            progress_bar(ui, progress.fraction, 120.0, &job.label);
            if ui.available_width() > 160.0 && !progress.text.is_empty() {
                label_color(ui, &progress.text, Type::Small, c.ink_3);
            }
            if icon_button(ui, Icon::X, "Stop").clicked() {
                stop = Some(job.id());
            }
        }
        if let Some(id) = stop {
            self.workspace.stop_job(id);
        }
    }

    /// Time, material and cost of the plate. Laid out from the right.
    fn estimate(&mut self, ui: &mut Ui, wide: bool) {
        let c = colors(ui);
        let plate = self.workspace.plate();
        let Some(sliced) = self.workspace.result(plate).map(|r| r.sliced.clone()) else {
            if self.workspace.has_printable(plate) && !self.workspace.is_slicing(plate) && wide {
                label_color(ui, "Slice to see time and material", Type::Small, c.ink_3);
            }
            return;
        };
        let stale = self.workspace.is_stale(plate);
        let ink = if stale { c.ink_3 } else { c.ink };
        let grams: f32 = sliced.filaments.iter().map(|f| f.grams).sum();
        let meters: f32 = sliced.filaments.iter().map(|f| f.meters).sum();
        let cost: f32 = sliced.filaments.iter().map(|f| f.cost).sum();
        let fact = |ui: &mut Ui, icon: Icon, text: String, about: &str| {
            let response = label_color(ui, &text, Type::Value, ink);
            ui.add_space(5.0);
            let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
            icon.paint(ui.painter(), rect.center(), 15.0, c.ink_3);
            ui.add_space(14.0);
            response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, format!("{about}: {text}")));
            response.on_hover_text(about);
        };
        if wide && cost > 0.0 {
            fact(
                ui,
                Icon::Coins,
                money(cost, &self.workspace.prefs.currency),
                "Cost of the filament, in the currency of the prices in the filament settings",
            );
        }
        fact(ui, Icon::Spool, format!("{grams:.0} g"), &format!("Filament: {grams:.1} g, {meters:.2} m"));
        // Often longer than the printing itself, which nobody expects who has not seen it.
        let changing = sliced.toolpath.kind_seconds(rslicer_render::Kind::ToolChange);
        let mut about = format!("Printing time of {} layers", sliced.toolpath.layers().len());
        if changing >= 60.0 {
            about += &format!(", {} of it for changing filaments", duration(changing));
        }
        if sliced.waiting() >= 60.0 {
            about += &format!(", {} for heating and waiting", duration(sliced.waiting()));
        }
        fact(ui, Icon::Clock, duration(sliced.seconds), &about);
        if stale {
            rslicer_ui::badge(ui, "Out of date", c.changed, c.changed_soft)
                .on_hover_text("Something changed since this plate was sliced");
        }
    }

    /// The one primary button: always the next thing to do. Laid out from the right.
    fn next_step(&mut self, ui: &mut Ui) {
        const HEIGHT: f32 = 34.0;
        if self.workspace.is_viewing() {
            let print = ui.add(Button::primary("Print…").icon(Icon::Printer).height(HEIGHT).min_width(128.0));
            ui.interact(print.rect, region_id(), egui::Sense::hover());
            if print.clicked() {
                self.workspace.run(Command::Print);
            }
            return;
        }
        let plate = self.workspace.plate();
        let sliced = self.workspace.is_sliced(plate);
        let slicing = self.workspace.is_slicing(plate);
        let blocked = self.workspace.is_blocked(plate);

        let more = ui.scope(|ui| {
            let button = Button::new("").icon(Icon::ChevronUp).height(HEIGHT);
            let response = ui.add(button);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, "More ways to slice and export")
            });
            response
        });
        Popup::menu(&more.inner).align(RectAlign::TOP_END).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for command in [Command::Slice, Command::SliceAll] {
                menu_item(ui, &mut self.workspace, command);
            }
            let icon = if self.workspace.prefs.auto_slice { Icon::SquareCheck } else { Icon::Square };
            if menu_row(ui, Some(icon), "Slice automatically", "", true) {
                self.workspace.run(Command::AutoSlice);
            }
            ui.separator();
            for command in [Command::Print, Command::ExportGcode, Command::GcodeText] {
                menu_item(ui, &mut self.workspace, command);
            }
        });
        ui.add_space(6.0);
        let (text, icon, command) = if slicing {
            ("Stop", Icon::X, Command::StopSlicing)
        } else if sliced {
            ("Print…", Icon::Printer, Command::Print)
        } else {
            ("Slice plate", Icon::Layers, Command::Slice)
        };
        let enabled = slicing || sliced || self.workspace.has_printable(plate);
        let kind = if slicing { Button::new(text) } else { Button::primary(text) };
        let response = ui.add_enabled(enabled, kind.icon(icon).height(HEIGHT).min_width(128.0));
        ui.interact(response.rect, region_id(), egui::Sense::hover());
        if response.clicked() {
            if blocked && !slicing && !sliced {
                self.problems_open = true;
            } else {
                self.workspace.run(command);
            }
        }
        let keys = super::keys_text(ui.ctx(), self.workspace.shortcuts.keys(command));
        let hint = match (enabled, blocked) {
            (false, _) => "Add something to print first".to_owned(),
            (_, true) if !sliced => "Fix the problems first".to_owned(),
            _ if keys.is_empty() => text.to_owned(),
            _ => format!("{} ({keys})", command.title()),
        };
        response.on_hover_text(&hint).on_disabled_hover_text(hint);
    }
}
