//! Questions that need an answer first, and lists behind messages.

use egui::{Align, Id, Layout, ScrollArea, Ui};
use rslicer_device::{Command as Order, Link};
use rslicer_ui::theme::{RADIUS, Type, colors};
use rslicer_ui::{Button, Icon, confirm, dialog, hairline, label, label_color, truncated};

use super::{Shell, SystemRequest};
use crate::state::workspace::{Details, Found, NoteKind, Pending, ScriptAnswer, counted};

const WIDTH: f32 = 440.0;
/// Height of the list of commands that want to run.
const LIST: f32 = 180.0;
/// Nobody reads more than this, in bytes.
const READABLE: usize = 20_000;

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

    /// Nothing that a file brings along runs unseen.
    fn ask_for_scripts(&mut self, ctx: &egui::Context) {
        let Some(question) = &mut self.workspace.script_question else { return };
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
            let commands = question.scripts.to_string();
            let is_readable = commands.len() <= READABLE;
            let list = Id::unique("scripts-list");
            let page = ui.data_mut(|d| d.remove_temp::<f32>(list));
            egui::Frame::new().fill(c.sunken).corner_radius(RADIUS).inner_margin(8).show(ui, |ui| {
                let mut scroll = ScrollArea::vertical().id_salt(list).max_height(LIST);
                if let Some(to) = page {
                    scroll = scroll.vertical_scroll_offset(to);
                }
                let shown = scroll.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (index, line) in commands.trim_matches('\n').lines().enumerate() {
                        if !is_readable {
                            break;
                        }
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            // Tells a new command from a line that goes on.
                            label_color(ui, &format!("{}", index + 1), Type::Value, c.ink_3);
                            ui.vertical(|ui| {
                                // As it is, not cut like other labels.
                                let text = egui::RichText::new(line.trim_start()).font(Type::Value.font()).color(c.ink);
                                ui.add(egui::Label::new(text).wrap());
                            });
                        });
                    }
                });
                let bottom = shown.state.clamped_offset().y + shown.inner_rect.height();
                // It grows into its size during the first frames.
                question.is_seen |= is_readable && bottom + 2.0 >= shown.content_size.y && shown.content_size.y > 10.0;
                ui.data_mut(|d| d.insert_temp(list.with("next"), shown.state.clamped_offset().y + LIST * 0.9));
            });
            if !is_readable {
                ui.add_space(6.0);
                label_color(ui, "This is too long to check, so it cannot run.", Type::Body, c.danger);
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
                    if question.is_seen {
                        let run = ui.add(Button::quiet("Run and remember"));
                        if run.on_hover_text("Does not ask again for exactly these commands").clicked() {
                            answer = Some(ScriptAnswer::Run);
                        }
                    } else if is_readable {
                        // In the place of the other, so that the keyboard and VoiceOver find out why they cannot run yet.
                        let more = ui.add(Button::quiet("Show the rest").icon(Icon::ChevronDown));
                        if more.on_hover_text("They can run once you have seen all of them").clicked() {
                            let next = ui.data(|d| d.get_temp::<f32>(list.with("next"))).unwrap_or_default();
                            ui.data_mut(|d| d.insert_temp(list, next));
                            ui.ctx().request_repaint();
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
