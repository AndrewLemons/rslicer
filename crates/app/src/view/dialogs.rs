//! Questions that need an answer first, and lists behind messages.

use egui::{Align, Id, Layout, Rect, ScrollArea, Ui, vec2};
use rslicer_ui::theme::{RADIUS, Type, colors};
use rslicer_ui::{Button, ButtonKind, confirm, dialog, hairline, label, label_color, truncated};

use super::Shell;
use crate::state::questions::{Choice, Question, Reply, pause_left};
use crate::state::workspace::{Details, RiskQuestion, ScriptAnswer, ScriptQuestion};

const WIDTH: f32 = 440.0;
/// Height of the longest list of commands that can run.
const LIST: f32 = 300.0;
/// Asks before unsaved work is lost.
fn save_first(ctx: &egui::Context, choice: &Choice, can_save: bool) -> Option<Reply> {
    let mut answer = None;
    let modal = dialog(ctx, Id::unique(("unsaved", &choice.title))).show(ctx, |ui| {
        ui.set_width(380.0);
        label(ui, &choice.title, Type::Heading);
        ui.add_space(2.0);
        label_color(ui, &choice.body, Type::Body, colors(ui).ink_2);
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let save = ui.add_enabled(can_save, Button::primary("Save"));
            if ui.memory(|m| m.focused().is_none()) {
                save.request_focus();
            }
            if save.clicked() {
                answer = Some(Reply::Save);
            }
            if ui.add(Button::new("Cancel")).clicked() {
                answer = Some(Reply::No);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if ui.add(Button::new(choice.action).kind(ButtonKind::Danger)).clicked() {
                    answer = Some(Reply::Yes);
                }
            });
        });
    });
    if modal.should_close() { answer.or(Some(Reply::No)) } else { answer }
}

impl Shell {
    pub(super) fn dialogs(&mut self, ui: &Ui) {
        let ctx = ui.ctx().clone();
        match self.workspace.next_question(&mut self.printers) {
            Some(Question::Choice(choice)) => {
                let answer = match choice.save {
                    Some(can_save) => save_first(&ctx, &choice, can_save),
                    None => confirm(&ctx, &choice.title, &choice.body, choice.action, choice.is_loss)
                        .map(|is_yes| if is_yes { Reply::Yes } else { Reply::No }),
                };
                if let Some(answer) = answer {
                    self.workspace.reply(&mut self.printers, answer);
                }
            }
            Some(Question::Details(details)) => {
                if explained(&ctx, &details) {
                    self.workspace.close_details();
                }
            }
            Some(Question::Risks) => self.warn_of_risks(&ctx),
            Some(Question::Scripts) => self.ask_for_scripts(&ctx),
            Some(Question::Layer) => self.layer_dialog(&ctx),
            Some(Question::Recovery) => self.offer_recovery(&ctx),
            None => {}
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
            label(ui, &question.title(), Type::Heading);
            ui.add_space(2.0);
            label_color(ui, &question.about(), Type::Body, c.ink_2);
            ui.add_space(8.0);
            let shown = question.text().and_then(|text| listed(ui, &text));
            let is_shown = shown.is_some_and(|list| ctx.content_rect().contains_rect(list));
            if !is_shown {
                label_color(ui, ScriptQuestion::TOO_LONG, Type::Body, c.danger);
            }
            let is_ready = is_calm(ctx, &mut question.since);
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
        let Some(question) = &mut self.workspace.risk_question else { return };
        let mut answer = None;
        // Nothing but a button answers it: a click beside it is no decision.
        dialog(ctx, Id::unique(("risks", question.number))).show(ctx, |ui| {
            let c = colors(ui);
            ui.set_width(WIDTH);
            label(ui, RiskQuestion::TITLE, Type::Heading);
            ui.add_space(2.0);
            label_color(ui, RiskQuestion::ABOUT, Type::Body, c.ink_2);
            ui.add_space(8.0);
            let height = (ctx.content_rect().height() - 300.0).clamp(160.0, 420.0);
            let frame = egui::Frame::new().fill(c.sunken).corner_radius(RADIUS).inner_margin(8);
            frame.show(ui, |ui| {
                ScrollArea::vertical().max_height(height).show(ui, |ui| {
                    ui.set_width(ui.available_width() - 8.0);
                    risk_list(ui, question);
                });
            });
            let is_ready = is_calm(ctx, &mut question.since);
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (name, about) = question.way_out();
                let safe = ui.add(Button::primary(&name));
                if ui.memory(|m| m.focused().is_none()) {
                    safe.request_focus();
                }
                if safe.on_hover_text(about).clicked() {
                    answer = Some(false);
                }
                let keep = ui.add_enabled(is_ready, Button::new("Keep them"));
                if keep.on_hover_text("Does not ask again for this file").clicked() {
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
                            label_color(ui, &found.when(), Type::Small, c.ink_3);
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

/// Whether a question has been on the screen for long enough without a click.
fn is_calm(ctx: &egui::Context, since: &mut Option<f64>) -> bool {
    let left = pause_left(since, ctx.input(|i| i.time), ctx.input(|i| i.pointer.any_down()));
    if left > 0.0 {
        ctx.request_repaint_after_secs(left as f32);
    }
    left <= 0.0
}

/// What a project does to the printer.
fn risk_list(ui: &mut Ui, question: &mut RiskQuestion) {
    let c = colors(ui);
    ui.spacing_mut().item_spacing.y = 4.0;
    let mut opened = None;
    for (index, group) in question.groups().into_iter().enumerate() {
        if index > 0 {
            ui.add_space(6.0);
        }
        label_color(ui, &group.heading, Type::Strong, c.ink_2);
        for risk in group.risks {
            // As it is, not cut like other labels.
            let text = egui::RichText::new(&risk.text).font(Type::Body.font()).color(c.ink);
            ui.add(egui::Label::new(text).wrap());
            let (lines, is_cut) = question.lines(risk);
            for line in lines {
                let text = egui::RichText::new(line).font(Type::Value.font()).color(c.ink);
                ui.add(egui::Label::new(text).wrap());
            }
            if is_cut {
                let more = format!("Show all {} lines", risk.lines.len());
                if ui.push_id(&risk.text, |ui| ui.add(Button::new(&more).compact())).inner.clicked() {
                    opened = Some(risk.text.clone());
                }
            }
        }
        if group.hidden > 0 && ui.add(Button::new(&format!("Show {} more", group.hidden)).compact()).clicked()
        {
            opened = Some(group.title.into());
        }
    }
    question.open.extend(opened);
}

/// Shows commands as they are, not cut like other labels. Returns where, unless there are too many.
fn listed(ui: &mut Ui, commands: &str) -> Option<Rect> {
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
