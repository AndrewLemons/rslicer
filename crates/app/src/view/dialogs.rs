//! Questions that need an answer first, and lists behind messages.

use egui::{Align, Frame, Id, Layout, Margin, ModalResponse, Rect, Response, ScrollArea, Ui, vec2};
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{
    Button, ButtonKind, NumberField, code_area, dialog, hairline, label, label_color, section_header,
    truncated,
};

use super::Shell;
use crate::state::layers::LayerQuestion;
use crate::state::questions::{Choice, Question, Reply, pause_left};
use crate::state::workspace::{Details, RiskQuestion, ScriptAnswer, ScriptQuestion};

/// Of a question with a few words.
const NARROW: f32 = 420.0;
/// Of one with a list or commands.
const WIDTH: f32 = 480.0;
/// Height of the longest list of commands that can run.
const LIST: f32 = 300.0;

/// A card in the middle: what is asked, what that means, and what `add` puts below it.
fn question<R>(
    ctx: &egui::Context,
    id: Id,
    width: f32,
    title: &str,
    body: &str,
    add: impl FnOnce(&mut Ui) -> R,
) -> ModalResponse<R> {
    dialog(ctx, id).show(ctx, |ui| {
        // In a window that is hardly wider, a bit of the scene stays around it.
        ui.set_width(width.min(ctx.content_rect().width() - 4.0 * space::XXL));
        ui.spacing_mut().item_spacing.y = space::S;
        label(ui, title, Type::Title);
        if !body.is_empty() {
            label_color(ui, body, Type::Body, colors(ui).ink_2);
        }
        ui.add_space(space::S);
        add(ui)
    })
}

/// The answers, from right to left.
fn answers<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(space::M);
    let line = vec2(ui.available_width(), size::PRIMARY);
    let layout = Layout::right_to_left(Align::Center);
    ui.allocate_ui_with_layout(line, layout, |ui| {
        ui.spacing_mut().item_spacing.x = space::M;
        add(ui)
    })
    .inner
}

fn answer(text: &str, kind: ButtonKind) -> Button<'_> {
    Button::new(text).kind(kind).height(size::PRIMARY)
}

/// Enter takes this one unless the user goes to another.
fn focused_first(ui: &Ui, response: &Response) {
    if ui.memory(|m| m.focused().is_none()) {
        response.request_focus();
    }
}

/// The ground of a list or of commands.
fn sunken<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let frame = Frame::new().fill(colors(ui).sunken).corner_radius(radius::CARD);
    frame.inner_margin(Margin::same(10)).show(ui, add)
}

/// Asks one of the simple questions. The way that loses nothing has the focus.
fn choose(ctx: &egui::Context, choice: &Choice) -> Option<Reply> {
    let mut reply = None;
    let id = Id::unique(("question", &choice.title));
    let modal = question(ctx, id, NARROW, &choice.title, &choice.body, |ui| {
        answers(ui, |ui| {
            let kind = if choice.is_loss { ButtonKind::Danger } else { ButtonKind::Primary };
            if let Some(can_save) = choice.save {
                let save = ui.add_enabled(can_save, answer(choice.save_text, ButtonKind::Primary));
                focused_first(ui, &save);
                if save.clicked() {
                    reply = Some(Reply::Save);
                }
            } else if ui.add(answer(choice.action, kind)).clicked() {
                reply = Some(Reply::Yes);
            }
            let stay = ui.add(answer(choice.stay, ButtonKind::Secondary));
            focused_first(ui, &stay);
            if stay.clicked() {
                reply = Some(Reply::No);
            }
            if choice.save.is_some() {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if ui.add(answer(choice.action, kind)).clicked() {
                        reply = Some(Reply::Yes);
                    }
                });
            }
        });
    });
    if modal.should_close() { reply.or(Some(Reply::No)) } else { reply }
}

impl Shell {
    pub(super) fn dialogs(&mut self, ui: &Ui) {
        let ctx = ui.ctx().clone();
        match self.workspace.next_question(&mut self.printers) {
            Some(Question::Choice(choice)) => {
                if let Some(reply) = choose(&ctx, &choice) {
                    self.workspace.reply(&mut self.printers, reply);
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
        let Some(asked) = &mut self.workspace.script_question else { return };
        let mut reply = None;
        // Each question is a new one, so that neither the focus nor a second click carries over from the last.
        let id = Id::unique(("scripts", asked.number));
        let modal = question(ctx, id, WIDTH, &asked.title(), &asked.about(), |ui| {
            let c = colors(ui);
            let shown = asked.text().and_then(|text| listed(ui, &text));
            let is_shown = shown.is_some_and(|list| ctx.content_rect().contains_rect(list));
            if !is_shown {
                label_color(ui, ScriptQuestion::TOO_LONG, Type::Body, c.danger);
            }
            let is_ready = is_calm(ctx, &mut asked.since);
            answers(ui, |ui| {
                let skip = ui.add(answer("Don’t run", ButtonKind::Primary));
                focused_first(ui, &skip);
                if skip.on_hover_text("Goes on with the G-code as it was sliced").clicked() {
                    reply = Some(ScriptAnswer::Skip);
                }
                if ui.add(answer("Cancel", ButtonKind::Secondary)).clicked() {
                    reply = Some(ScriptAnswer::Cancel);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if is_shown {
                        let run = ui.add_enabled(is_ready, answer("Run and remember", ButtonKind::Quiet));
                        if run.on_hover_text("Does not ask again for exactly these commands").clicked() {
                            reply = Some(ScriptAnswer::Run);
                        }
                    }
                });
            });
        });
        if modal.should_close() {
            reply = reply.or(Some(ScriptAnswer::Cancel));
        }
        if let Some(reply) = reply {
            self.workspace.answer_scripts(reply);
        }
    }

    /// Before anything is sliced with settings of a stranger that can damage the printer.
    fn warn_of_risks(&mut self, ctx: &egui::Context) {
        let Some(asked) = &mut self.workspace.risk_question else { return };
        let mut reply = None;
        let id = Id::unique(("risks", asked.number));
        // Nothing but a button answers it: a click beside it is no decision.
        question(ctx, id, WIDTH, RiskQuestion::TITLE, RiskQuestion::ABOUT, |ui| {
            let height = (ctx.content_rect().height() - 300.0).clamp(160.0, 420.0);
            sunken(ui, |ui| {
                ScrollArea::vertical().max_height(height).show(ui, |ui| {
                    ui.set_width(ui.available_width() - space::M);
                    risk_list(ui, asked);
                });
            });
            let is_ready = is_calm(ctx, &mut asked.since);
            answers(ui, |ui| {
                let (name, about) = asked.way_out();
                let safe = ui.add(answer(&name, ButtonKind::Primary));
                focused_first(ui, &safe);
                if safe.on_hover_text(about).clicked() {
                    reply = Some(false);
                }
                let keep = ui.add_enabled(is_ready, answer("Keep them", ButtonKind::Secondary));
                if keep.on_hover_text("Does not ask again for this file").clicked() {
                    reply = Some(true);
                }
            });
        });
        if let Some(is_kept) = reply {
            self.workspace.answer_risks(is_kept);
        }
    }

    fn offer_recovery(&mut self, ctx: &egui::Context) {
        enum Answer {
            Open(usize),
            Delete(usize),
            Later,
        }
        let mut reply = None;
        let title = "Bring back unsaved work?";
        let body = "rslicer did not close as it should. This is what was not saved then.";
        let modal = question(ctx, Id::unique("recovery"), WIDTH, title, body, |ui| {
            const LINE: f32 = 48.0;
            let c = colors(ui);
            let most = (ctx.content_rect().height() - 280.0).max(2.0 * LINE);
            ScrollArea::vertical().max_height(most).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (index, found) in self.workspace.session.found.iter().enumerate() {
                    hairline(ui);
                    let line = vec2(ui.available_width(), LINE);
                    let layout = Layout::right_to_left(Align::Center);
                    // When one is deleted, the next takes its place. A second click must not delete that too.
                    let shown = ui.push_id(found.folder(), |ui| {
                        ui.allocate_ui_with_layout(line, layout, |ui| {
                            ui.spacing_mut().item_spacing.x = space::S;
                            let kind = if index == 0 { ButtonKind::Primary } else { ButtonKind::Secondary };
                            let open = ui.add(Button::new("Open").kind(kind));
                            if index == 0 {
                                focused_first(ui, &open);
                            }
                            let delete = ui.add(Button::quiet("Delete"));
                            let is_one = !delete.double_clicked() && !delete.triple_clicked();
                            let is_deleted = delete.clicked() && is_one;
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.add_space(space::S);
                                truncated(ui, &found.name, Type::Strong, c.ink);
                                truncated(ui, &found.when(), Type::Small, c.ink_2);
                            });
                            (open.clicked(), is_deleted)
                        })
                        .inner
                    });
                    match shown.inner {
                        (true, _) => reply = Some(Answer::Open(index)),
                        (_, true) => reply = Some(Answer::Delete(index)),
                        _ => {}
                    }
                }
                hairline(ui);
            });
            answers(ui, |ui| {
                if ui.add(answer("Ask again next time", ButtonKind::Secondary)).clicked() {
                    reply = Some(Answer::Later);
                }
            });
        });
        match reply {
            Some(Answer::Open(index)) => self.workspace.recover(index),
            Some(Answer::Delete(index)) => self.workspace.forget_found(index),
            Some(Answer::Later) => self.workspace.session.found.clear(),
            None if modal.should_close() => self.workspace.session.found.clear(),
            None => {}
        }
    }

    /// G-code between two layers, or the layer to go to.
    fn layer_dialog(&mut self, ctx: &egui::Context) {
        const NUMBER: f32 = 280.0;
        let Some(asked) = self.workspace.layer_question_mut() else { return };
        let mut reply = None;
        let width = if matches!(asked, LayerQuestion::Code { .. }) { WIDTH } else { NUMBER };
        let (title, body, action) = (asked.title(), asked.about(), asked.action());
        let modal = question(ctx, Id::unique("layer-question"), width, &title, &body, |ui| {
            let field = match asked {
                LayerQuestion::Code { text, .. } => {
                    let width = ui.available_width();
                    let scroll = ScrollArea::vertical().max_height(220.0);
                    scroll
                        .show(ui, |ui| code_area(ui, Id::unique("layer-code"), "G-code", text, width, 8))
                        .inner
                }
                LayerQuestion::GoTo { layer, count } => {
                    let field =
                        NumberField::new("Layer", layer).range(1.0, *count as f64).step(1.0).decimals(0);
                    let width = ui.available_width();
                    let field = field.width(width).show(ui, Id::unique("layer-number"));
                    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        reply = Some(true);
                    }
                    field
                }
            };
            focused_first(ui, &field);
            answers(ui, |ui| {
                if ui.add_enabled(asked.is_complete(), answer(action, ButtonKind::Primary)).clicked() {
                    reply = Some(true);
                }
                if ui.add(answer("Cancel", ButtonKind::Secondary)).clicked() {
                    reply = Some(false);
                }
            });
        });
        if modal.should_close() {
            reply = reply.or(Some(false));
        }
        if let Some(is_yes) = reply {
            self.workspace.answer_layer_question(is_yes);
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
    ui.spacing_mut().item_spacing.y = space::XS;
    let mut opened = None;
    for (index, group) in question.groups().into_iter().enumerate() {
        if index > 0 {
            ui.add_space(space::M);
        }
        label_color(ui, &group.heading, Type::Strong, c.ink_2);
        for risk in group.risks {
            // As it is, not cut like other labels.
            let text = egui::RichText::new(&risk.text).font(Type::Body.font()).color(c.ink);
            ui.add(egui::Label::new(text).wrap());
            let (lines, is_cut) = question.lines(risk);
            for line in lines {
                let text = egui::RichText::new(line).font(Type::Code.font()).color(c.ink);
                ui.add(egui::Label::new(text).wrap());
            }
            if is_cut {
                let more = format!("Show all {} lines", risk.lines.len());
                if ui.push_id(&risk.text, |ui| ui.add(Button::new(&more))).inner.clicked() {
                    opened = Some(risk.text.clone());
                }
            }
        }
        if group.hidden > 0 && ui.add(Button::new(&format!("Show {} more", group.hidden))).clicked() {
            opened = Some(group.title.into());
        }
    }
    question.open.extend(opened);
}

/// Shows commands as they are, not cut like other labels. Returns where, unless there are too many.
fn listed(ui: &mut Ui, commands: &str) -> Option<Rect> {
    let c = colors(ui);
    // What the ground takes at both sides.
    let width = ui.available_width() - 20.0;
    let number = |index: usize| egui::RichText::new(format!("{}", index + 1)).font(Type::Code.font());
    let lines: Vec<_> = commands
        .trim_matches('\n')
        .lines()
        .map(|line| ui.painter().layout(line.trim_start().into(), Type::Code.font(), c.ink, width - 28.0))
        .collect();
    let height: f32 = lines.iter().map(|line| line.size().y + 3.0).sum();
    if height > LIST {
        return None;
    }
    let shown = sunken(ui, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing = vec2(space::M, 3.0);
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
    let modal = question(ctx, Id::unique("details"), WIDTH, &details.title, "", |ui| {
        let most = (ctx.content_rect().height() - 220.0).clamp(120.0, 400.0);
        ScrollArea::vertical().id_salt(&details.title).max_height(most).show(ui, |ui| {
            ui.set_width(ui.available_width() - size::ICON_SMALL);
            ui.spacing_mut().item_spacing.y = space::XS;
            for (title, lines) in &details.sections {
                if !title.is_empty() {
                    section_header(ui, title, None, |_| {});
                }
                for line in lines {
                    label(ui, line, Type::Body);
                }
                ui.add_space(space::S);
            }
        });
        answers(ui, |ui| {
            let close = ui.add(answer("Close", ButtonKind::Primary));
            focused_first(ui, &close);
            close.clicked()
        })
    });
    modal.inner || modal.should_close()
}
