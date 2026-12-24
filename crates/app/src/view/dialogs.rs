//! Questions that need an answer first, and lists behind messages.

use egui::{Align, Id, Layout, ScrollArea, Ui};
use rslicer_device::Command as Order;
use rslicer_ui::theme::{RADIUS, Type, colors};
use rslicer_ui::{Button, confirm, dialog, hairline, label, label_color, truncated};

use super::{Shell, SystemRequest};
use crate::state::workspace::{Details, Found, Pending, ScriptAnswer, counted};

const WIDTH: f32 = 440.0;

impl Shell {
    pub(super) fn dialogs(&mut self, ui: &Ui) {
        let ctx = ui.ctx().clone();
        if let Some(pending) = self.confirming.clone() {
            let (title, body, action) = self.question(&pending);
            let is_loss = !matches!(pending, Pending::Large { .. });
            if let Some(yes) = confirm(&ctx, &title, &body, action, is_loss) {
                self.confirming = None;
                if yes {
                    match &pending {
                        Pending::StopPrint { printer, .. } => self.printers.command(printer, Order::Stop),
                        Pending::RemovePrinter { id, .. } => {
                            self.workspace.prefs.connections.retain(|config| config.id != *id);
                            self.workspace.prefs.sent.remove(id);
                            self.printers.forget(id);
                            self.sheets.printers.close();
                        }
                        _ => self.workspace.proceed(&pending),
                    }
                    if pending == Pending::Quit {
                        self.system.push(SystemRequest::Quit);
                    }
                } else {
                    self.workspace.turn_away();
                }
            }
        } else if let Some(details) = &self.explaining {
            if explained(&ctx, details) {
                self.explaining = None;
            }
        } else if self.workspace.script_question.is_some() {
            self.ask_for_scripts(&ctx);
        } else if self.viewport.asking.is_some() {
            self.layer_dialog(&ctx);
        } else if !self.workspace.session.found.is_empty() {
            self.offer_recovery(&ctx);
        }
    }

    fn question(&self, pending: &Pending) -> (String, String, &'static str) {
        let unsaved = || {
            let name = self.workspace.name();
            format!("“{name}” has changes that are not saved. They cannot be brought back.")
        };
        match pending {
            Pending::New => ("Start a new project?".into(), unsaved(), "Discard changes"),
            Pending::Open | Pending::Arrival => {
                ("Open another project?".into(), unsaved(), "Discard changes")
            }
            Pending::Quit => ("Quit without saving?".into(), unsaved(), "Quit"),
            Pending::StopPrint { name, job, .. } => {
                let body = format!("“{job}” cannot be continued after that.");
                (format!("Stop the print on {name}?"), body, "Stop the print")
            }
            Pending::RemovePrinter { name, .. } => {
                let body = "rslicer forgets its address and access code. Nothing changes on the printer.";
                (format!("Remove {name}?"), body.into(), "Remove")
            }
            Pending::Large { name, size } => {
                let millions = size.triangles as f64 / 1e6;
                let body = format!(
                    "It has {} with {millions:.0} million triangles together. Showing it will be slow, and slicing it can \
                     need more memory than this computer has.",
                    counted(size.copies, "model")
                );
                (format!("“{name}” is very large"), body, "Open anyway")
            }
        }
    }

    /// Nothing that a file brings along runs unseen.
    fn ask_for_scripts(&mut self, ctx: &egui::Context) {
        let Some(question) = &self.workspace.script_question else { return };
        let mut answer = None;
        let modal = dialog(ctx, Id::unique("scripts")).show(ctx, |ui| {
            let c = colors(ui);
            ui.set_width(WIDTH);
            let count = question.scripts.commands().len();
            label(ui, &format!("Run {} on this computer?", counted(count, "command")), Type::Heading);
            ui.add_space(2.0);
            let text = format!(
                "This comes from {} and would change the finished G-code. A command can do everything that you can, such \
                 as reading and deleting your files. Run only what you know.",
                question.source
            );
            label_color(ui, &text, Type::Body, c.ink_2);
            ui.add_space(8.0);
            egui::Frame::new().fill(c.sunken).corner_radius(RADIUS).inner_margin(8).show(ui, |ui| {
                ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for line in question.scripts.to_string().trim_matches('\n').lines() {
                        label(ui, line.trim_start(), Type::Value);
                    }
                });
            });
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let skip = ui.add(Button::primary("Don’t run"));
                if ui.memory(|m| m.focused().is_none()) {
                    skip.request_focus();
                }
                if skip.on_hover_text("Goes on with the G-code as it was sliced").clicked() {
                    answer = Some(ScriptAnswer::Skip);
                }
                if ui.add(Button::new("Cancel")).clicked() {
                    answer = Some(ScriptAnswer::Cancel);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let run = ui.add(Button::quiet("Run and remember"));
                    if run.on_hover_text("Does not ask again for exactly these commands").clicked() {
                        answer = Some(ScriptAnswer::Run);
                    }
                });
            });
        });
        if modal.should_close() {
            answer = answer.or(Some(ScriptAnswer::Cancel));
        }
        if let Some(answer) = answer {
            self.workspace.answer_scripts(answer);
        }
    }

    fn offer_recovery(&mut self, ctx: &egui::Context) {
        enum Answer {
            Open(usize),
            Delete(usize),
            Later,
        }
        let mut answer = None;
        let modal = dialog(ctx, Id::unique("recovery")).show(ctx, |ui| {
            let c = colors(ui);
            ui.set_width(WIDTH);
            label(ui, "Bring back unsaved work?", Type::Heading);
            ui.add_space(2.0);
            let text = "rslicer did not close as it should. This is what was not saved then.";
            label_color(ui, text, Type::Body, c.ink_2);
            ui.add_space(10.0);
            for (index, found) in self.workspace.session.found.iter().enumerate() {
                hairline(ui);
                ui.horizontal(|ui| {
                    ui.set_min_height(48.0);
                    ui.vertical(|ui| {
                        ui.set_width(WIDTH - 160.0);
                        ui.spacing_mut().item_spacing.y = 1.0;
                        truncated(ui, &found.name, Type::Strong, c.ink);
                        label_color(ui, &when(found), Type::Small, c.ink_3);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let open =
                            ui.add(if index == 0 { Button::primary("Open") } else { Button::new("Open") });
                        if index == 0 && ui.memory(|m| m.focused().is_none()) {
                            open.request_focus();
                        }
                        if open.clicked() {
                            answer = Some(Answer::Open(index));
                        }
                        if ui.add(Button::quiet("Delete")).clicked() {
                            answer = Some(Answer::Delete(index));
                        }
                    });
                });
            }
            hairline(ui);
            ui.add_space(10.0);
            if ui.add(Button::new("Ask again next time")).clicked() {
                answer = Some(Answer::Later);
            }
        });
        match answer {
            Some(Answer::Open(index)) => self.workspace.recover(index),
            Some(Answer::Delete(index)) => self.workspace.forget_found(index),
            Some(Answer::Later) => self.workspace.session.found.clear(),
            None if modal.should_close() => self.workspace.session.found.clear(),
            None => {}
        }
    }
}

/// Shows a list. Returns whether it was closed.
fn explained(ctx: &egui::Context, details: &Details) -> bool {
    let modal = dialog(ctx, Id::unique("details")).show(ctx, |ui| {
        let c = colors(ui);
        ui.set_width(WIDTH);
        label(ui, &details.title, Type::Heading);
        ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing.y = 3.0;
            for (title, lines) in &details.sections {
                ui.add_space(8.0);
                label_color(ui, title, Type::Strong, c.ink_2);
                for line in lines {
                    label(ui, line, Type::Body);
                }
            }
        });
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let close = ui.add(Button::new("Close"));
            if ui.memory(|m| m.focused().is_none()) {
                close.request_focus();
            }
            close.clicked()
        })
        .inner
    });
    modal.inner || modal.should_close()
}

fn when(found: &Found) -> String {
    let time = chrono::DateTime::<chrono::Local>::from(found.time);
    let days = chrono::Local::now().date_naive().signed_duration_since(time.date_naive()).num_days();
    let day = match days {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => time.format("%-d %B %Y").to_string(),
    };
    format!("{day}, {}", time.format("%H:%M"))
}
