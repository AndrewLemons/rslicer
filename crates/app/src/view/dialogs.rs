//! Questions that need an answer first, and lists behind messages.

use egui::{Align, Id, Layout, Rect, ScrollArea, Ui, vec2};
use rslicer_device::{Command as Order, Link};
use rslicer_ui::theme::{RADIUS, Type, colors};
use rslicer_ui::{Button, confirm, dialog, hairline, label, label_color, truncated};

use super::{Shell, SystemRequest};
use crate::state::workspace::{Details, Found, NoteKind, Pending, ScriptAnswer, counted};

const WIDTH: f32 = 440.0;
/// Height of the longest list of commands that can run.
const LIST: f32 = 300.0;
/// Nobody reads more than this, in bytes.
const READABLE: usize = 2_000;
/// It takes so many seconds without a click before commands can run, so that a click meant for something else never does it.
const PAUSE: f64 = 1.0;
const MOST_RISKS: usize = 100;

impl Shell {
    pub(super) fn dialogs(&mut self, ui: &Ui) {
        let ctx = ui.ctx().clone();
        if let Some(at) = self.confirming.iter().position(|pending| self.is_over(pending))
            && let Some(Pending::StopPrint { job, .. }) = self.confirming.remove(at)
        {
            self.workspace.note(NoteKind::Info, format!("“{job}” is not being printed any more"), None);
        }
        while self.confirming.front().is_some_and(|pending| self.is_moot(pending)) {
            if let Some(pending) = self.confirming.pop_front() {
                self.confirmed(&pending);
            }
        }
        if let Some(pending) = self.confirming.front().cloned() {
            let (title, body, action) = self.question(&pending);
            let is_loss = !matches!(pending, Pending::Large { .. });
            if let Some(yes) = confirm(&ctx, &title, &body, action, is_loss) {
                self.confirming.pop_front();
                if yes {
                    self.confirmed(&pending);
                } else {
                    self.workspace.turn_away(&pending);
                }
            }
        } else if let Some(details) = &self.explaining {
            if explained(&ctx, details) {
                self.explaining = None;
            }
        } else if self.workspace.risk_question.is_some() {
            self.warn_of_risks(&ctx);
        } else if self.workspace.script_question.is_some() {
            self.ask_for_scripts(&ctx);
        } else if self.viewport.asking.is_some() {
            self.layer_dialog(&ctx);
        } else if !self.workspace.session.found.is_empty() {
            self.offer_recovery(&ctx);
        }
    }

    fn confirmed(&mut self, pending: &Pending) {
        match pending {
            Pending::StopPrint { printer, print, .. } => {
                self.printers.command_on(printer, print.clone(), Order::Stop);
            }
            Pending::Home { printer } => self.printers.command(printer, Order::Home),
            Pending::RemovePrinter { id, .. } => {
                self.workspace.prefs.connections.retain(|config| config.id != *id);
                self.workspace.prefs.sent.remove(id);
                self.printers.forget(id);
                self.sheets.printers.close();
            }
            Pending::Quit => self.system.push(SystemRequest::Quit),
            _ => self.workspace.proceed(pending),
        }
    }

    /// Whether there is nothing left to lose, so that a question needs no answer: the work was saved, or is gone since an
    /// earlier question.
    pub(super) fn is_moot(&self, pending: &Pending) -> bool {
        match pending {
            Pending::New | Pending::Open => !self.workspace.has_unsaved_work(),
            Pending::Quit => {
                !self.workspace.has_unsaved_work()
                    && !self.workspace.is_writing()
                    && !self.printers.is_sending()
            }
            _ => false,
        }
    }

    /// Whether a question about a printer came too late.
    fn is_over(&self, pending: &Pending) -> bool {
        let status = |id: &str| self.printers.status(id).filter(|status| status.link == Link::Online);
        match pending {
            Pending::StopPrint { printer, print, .. } => status(printer).is_some_and(|status| {
                let running = status.job.as_ref().filter(|_| status.activity.is_busy());
                running.is_none_or(|job| print.is_some() && job.id != *print)
            }),
            Pending::Home { printer } => {
                status(printer).is_some_and(|status| Order::Home.check(status.activity).is_err())
            }
            _ => false,
        }
    }

    fn question(&self, pending: &Pending) -> (String, String, &'static str) {
        let unsaved = || {
            let name = self.workspace.project_name();
            format!("“{name}” has changes that are not saved. They cannot be brought back.")
        };
        match pending {
            Pending::New => ("Start a new project?".into(), unsaved(), "Discard changes"),
            Pending::Open => ("Open another project?".into(), unsaved(), "Discard changes"),
            Pending::Quit if self.workspace.has_unsaved_work() => {
                let more =
                    if self.printers.is_sending() { " A file is on its way to a printer." } else { "" };
                ("Quit without saving?".into(), unsaved() + more, "Quit")
            }
            Pending::Quit if self.printers.is_sending() => {
                let body =
                    "A file is on its way to a printer. It would not arrive, and nothing would be printed.";
                ("Quit while sending?".into(), body.into(), "Quit")
            }
            Pending::Quit => {
                let body = "A file is being written. It would be missing or stay as it was.";
                ("Quit while saving?".into(), body.into(), "Quit")
            }
            Pending::StopPrint { name, job, .. } => {
                let body = format!("“{job}” cannot be continued after that.");
                (format!("Stop the print on {name}?"), body, "Stop the print")
            }
            Pending::Home { .. } => {
                let body = "The printer moves the nozzle down to the bed. If the last print is still there, they collide.";
                ("Is the bed clear?".into(), body.into(), "It is clear")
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

    /// Nothing that a file brings along runs unseen. The commands are either on the screen all at once, or they do not run:
    /// with a list to scroll there is always something that nobody looked at.
    fn ask_for_scripts(&mut self, ctx: &egui::Context) {
        let Some(question) = &mut self.workspace.script_question else { return };
        let mut answer = None;
        // Each question is a new one, so that neither the focus nor a second click carries over from the last.
        let modal = dialog(ctx, Id::unique(("scripts", question.number))).show(ctx, |ui| {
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
            let shown = listed(ui, &question.scripts.to_string());
            let is_shown = shown.is_some_and(|list| ctx.content_rect().contains_rect(list));
            if !is_shown {
                let text = "This is more than fits on the screen, so nobody could check it, and it cannot run. The commands \
                            are in the settings of the process, under “Post-processing scripts”.";
                label_color(ui, text, Type::Body, c.danger);
            }
            let now = ctx.input(|i| i.time);
            let since = question.since.get_or_insert(now);
            // Who goes on clicking has not read it.
            if now - *since < PAUSE && ctx.input(|i| i.pointer.any_down()) {
                *since = now;
            }
            let age = now - *since;
            let is_ready = age >= PAUSE;
            if !is_ready {
                ctx.request_repaint_after_secs((PAUSE - age) as f32);
            }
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
                    if is_shown {
                        let run = ui.add_enabled(is_ready, Button::quiet("Run and remember"));
                        if run.on_hover_text("Does not ask again for exactly these commands").clicked() {
                            answer = Some(ScriptAnswer::Run);
                        }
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

    /// Before anything is sliced with settings of a stranger that can damage the printer.
    fn warn_of_risks(&mut self, ctx: &egui::Context) {
        let Some(question) = &self.workspace.risk_question else { return };
        let mut answer = None;
        let moment = self.workspace.moment();
        // Nothing but a button answers it: a click beside it is no decision.
        dialog(ctx, Id::unique(("risks", format!("{moment:?}")))).show(ctx, |ui| {
            let c = colors(ui);
            ui.set_width(WIDTH);
            label(ui, "This project could damage your printer", Type::Heading);
            ui.add_space(2.0);
            let text = "It changes settings far from what your presets have. Keep them only if you know why they are there.";
            label_color(ui, text, Type::Body, c.ink_2);
            ui.add_space(8.0);
            let frame = egui::Frame::new().fill(c.sunken).corner_radius(RADIUS).inner_margin(8);
            frame.show(ui, |ui| {
                ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for risk in question.risks.iter().take(MOST_RISKS) {
                        label(ui, &risk.text, Type::Body);
                    }
                    if question.risks.len() > MOST_RISKS {
                        label(ui, &format!("And {} more", question.risks.len() - MOST_RISKS), Type::Body);
                    }
                });
            });
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let usual = ui.add(Button::primary("Use the preset’s values"));
                if ui.memory(|m| m.focused().is_none()) {
                    usual.request_focus();
                }
                if usual.on_hover_text("Everything else stays as it is in the project").clicked() {
                    answer = Some(false);
                }
                if ui.add(Button::new("Keep them")).on_hover_text("Does not ask again for these values").clicked() {
                    answer = Some(true);
                }
            });
        });
        if let Some(is_kept) = answer {
            self.workspace.answer_risks(is_kept);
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
                // When one is deleted, the next takes its place. A second click must not delete that too.
                ui.push_id(found.folder(), |ui| {
                    ui.horizontal(|ui| {
                        ui.set_min_height(48.0);
                        ui.vertical(|ui| {
                            ui.set_width(WIDTH - 160.0);
                            ui.spacing_mut().item_spacing.y = 1.0;
                            truncated(ui, &found.name, Type::Strong, c.ink);
                            label_color(ui, &when(found), Type::Small, c.ink_3);
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let open = ui.add(if index == 0 {
                                Button::primary("Open")
                            } else {
                                Button::new("Open")
                            });
                            if index == 0 && ui.memory(|m| m.focused().is_none()) {
                                open.request_focus();
                            }
                            if open.clicked() {
                                answer = Some(Answer::Open(index));
                            }
                            let delete = ui.add(Button::quiet("Delete"));
                            if delete.clicked() && !delete.double_clicked() && !delete.triple_clicked() {
                                answer = Some(Answer::Delete(index));
                            }
                        });
                    })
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

/// Shows commands as they are, not cut like other labels. Returns where, unless there are too many.
fn listed(ui: &mut Ui, commands: &str) -> Option<Rect> {
    if commands.len() > READABLE {
        return None;
    }
    let c = colors(ui);
    let width = ui.available_width() - 16.0;
    let number = |index: usize| egui::RichText::new(format!("{}", index + 1)).font(Type::Value.font());
    let lines: Vec<_> = commands
        .trim_matches('\n')
        .lines()
        .map(|line| ui.painter().layout(line.trim_start().into(), Type::Value.font(), c.ink, width - 28.0))
        .collect();
    let height: f32 = lines.iter().map(|line| line.size().y + 3.0).sum();
    if height > LIST {
        return None;
    }
    let frame = egui::Frame::new().fill(c.sunken).corner_radius(RADIUS).inner_margin(8);
    let shown = frame.show(ui, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing = vec2(8.0, 3.0);
        for (index, line) in lines.into_iter().enumerate() {
            ui.horizontal_top(|ui| {
                // Tells a new command from a line that goes on.
                ui.add_sized([20.0, 0.0], egui::Label::new(number(index).color(c.ink_3)));
                ui.add(egui::Label::new(line));
            });
        }
    });
    Some(shown.response.rect)
}

/// Shows a list. Returns whether it was closed.
fn explained(ctx: &egui::Context, details: &Details) -> bool {
    let modal = dialog(ctx, Id::unique("details")).show(ctx, |ui| {
        let c = colors(ui);
        ui.set_width(WIDTH);
        label(ui, &details.title, Type::Heading);
        ScrollArea::vertical().id_salt(&details.title).max_height(360.0).show(ui, |ui| {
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
