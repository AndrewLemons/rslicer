use egui::text::LayoutJob;
use egui::{Align, Align2, Area, Context, Id, Layout, Margin, Modal, Order, Response, Role, Sense, Ui, vec2};

use super::text::{keys, label, label_color};
use super::{Button, ButtonKind, Surface, icon_button};
use crate::Icon;
use crate::theme::{Type, colors, current, size, space};

/// The content of a rich tooltip.
#[derive(Default)]
pub struct Explanation<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// Short facts, such as ("Higher", "stronger, slower").
    pub facts: &'a [(&'a str, String)],
    pub shortcut: &'a str,
}

/// Shows `explanation` when `response` is hovered.
pub fn explain(response: Response, explanation: &Explanation) -> Response {
    response.on_hover_ui(|ui| explanation_ui(ui, explanation))
}

/// The content of the tooltip, for showing it by other means than hovering.
pub fn explanation_ui(ui: &mut Ui, e: &Explanation) {
    let c = colors(ui);
    ui.set_max_width(280.0);
    ui.spacing_mut().item_spacing = vec2(space::S, space::XS);
    ui.horizontal(|ui| {
        label(ui, e.title, Type::Strong);
        if !e.shortcut.is_empty() {
            ui.add_space(6.0);
            keys(ui, e.shortcut);
        }
    });
    if !e.body.is_empty() {
        label_color(ui, e.body, Type::Small, c.ink_2);
    }
    if !e.facts.is_empty() {
        ui.add_space(4.0);
        let grid = egui::Grid::new("facts").num_columns(2).min_row_height(Type::Small.line_height());
        grid.striped(false).spacing(vec2(12.0, 3.0)).show(ui, |ui| {
            for (name, text) in e.facts {
                label(ui, name, Type::Small);
                label_color(ui, text, Type::Small, c.ink);
                ui.end_row();
            }
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

/// A brief message with at most one action. Errors stay until dismissed.
pub struct Toast<A> {
    pub kind: ToastKind,
    pub text: String,
    pub action: Option<(String, A)>,
}

/// So many messages are on the screen at once.
const ROOM: usize = 3;
/// So many wait at most.
const MOST: usize = 20;

struct Shown<A> {
    toast: Toast<A>,
    /// As drawn last, to center it above narrower and wider ones.
    width: f32,
    id: u64,
    remaining: f32,
}

pub struct Toasts<A> {
    shown: Vec<Shown<A>>,
    next: u64,
    /// How wide the line about messages without room was.
    rest: f32,
}

impl<A> Default for Toasts<A> {
    fn default() -> Self {
        Self { shown: Vec::new(), next: 0, rest: 0.0 }
    }
}

impl<A: Clone> Toasts<A> {
    pub fn push(&mut self, toast: Toast<A>) {
        // Long enough to read and reach the button; hovering pauses the clock.
        let remaining = if toast.kind == ToastKind::Error { f32::INFINITY } else { 7.0 };
        self.shown.retain(|s| s.toast.text != toast.text);
        self.shown.push(Shown { toast, width: 0.0, id: self.next, remaining });
        self.next += 1;
        if self.shown.len() > ROOM {
            // Errors stay. Those that have no room come back when others are dismissed.
            let is_brief = |s: &Shown<A>| s.toast.kind != ToastKind::Error;
            let last = self.shown.len() - 1;
            if let Some(at) = self.shown[..last].iter().position(is_brief) {
                self.shown.remove(at);
            } else if last >= MOST {
                self.shown.remove(0);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    /// Takes the buttons off messages that nothing can be done about any more.
    pub fn drop_actions(&mut self, is_over: impl Fn(&A) -> bool) {
        for shown in &mut self.shown {
            shown.toast.action.take_if(|(_, action)| is_over(action));
        }
    }

    /// Shows the stack centered above `bottom`, `most` wide at most, and returns an action that was chosen.
    pub fn show(&mut self, ctx: &Context, bottom: egui::Pos2, most: f32) -> Option<A> {
        if self.shown.is_empty() {
            return None;
        }
        let mut chosen = None;
        let mut dismissed = None;
        let (mut hovered, mut is_cleared) = (false, false);
        Area::new(Id::unique("toasts"))
            .order(Order::Foreground)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(bottom)
            .role(Role::Status)
            .accessible_name("Notifications")
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    let hidden = self.shown.len().saturating_sub(ROOM);
                    let widest = self.shown[hidden..].iter().map(|s| s.width).fold(0.0, f32::max);
                    if hidden > 0 {
                        let margin = Margin { left: 12, right: 6, top: 6, bottom: 6 };
                        let inner = centered(ui, widest, &mut self.rest, |ui| {
                            let surface = Surface::popover().margin(margin);
                            surface.show(ui, |ui| ui.horizontal(|ui| rest_ui(ui, hidden)).inner)
                        });
                        hovered |= inner.response.contains_pointer();
                        is_cleared = inner.inner;
                    }
                    for shown in &mut self.shown[hidden..] {
                        let (id, toast) = (shown.id, &shown.toast);
                        let inner =
                            centered(ui, widest, &mut shown.width, |ui| toast_ui(ui, id, toast, most));
                        hovered |= inner.response.contains_pointer();
                        match inner.inner {
                            Some(Pressed::Action) => chosen = Some(shown.id),
                            Some(Pressed::Dismiss) => dismissed = Some(shown.id),
                            None => {}
                        }
                    }
                });
            });
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        if !hovered {
            for shown in &mut self.shown {
                shown.remaining -= dt;
            }
            if let Some(next) =
                self.shown.iter().map(|s| s.remaining).filter(|r| r.is_finite()).reduce(f32::min)
            {
                // Waking up a few times a second keeps the clock honest without a constant frame rate.
                ctx.request_repaint_after_secs(next.clamp(0.02, 0.1));
            }
        }
        let action = chosen
            .and_then(|id| self.shown.iter().find(|s| s.id == id))
            .and_then(|s| s.toast.action.as_ref().map(|(_, action)| action.clone()));
        self.shown.retain(|s| s.remaining > 0.0 && Some(s.id) != chosen && Some(s.id) != dismissed);
        if is_cleared {
            self.shown.clear();
        }
        action
    }
}

/// One message in the middle of the `widest`. Its own width is known once it was shown.
fn centered<R>(
    ui: &mut Ui,
    widest: f32,
    width: &mut f32,
    add: impl FnOnce(&mut Ui) -> egui::InnerResponse<R>,
) -> egui::InnerResponse<R> {
    let shown = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(((widest - *width) / 2.0).max(0.0));
        add(ui)
    });
    let now = shown.inner.response.rect.width();
    if (now - *width).abs() > 0.5 {
        *width = now;
        ui.ctx().request_discard("width of a message");
    }
    shown.inner
}

/// Says how many messages have no room. Returns whether the user wants to see none of them.
fn rest_ui(ui: &mut Ui, hidden: usize) -> bool {
    let what = if hidden == 1 { "message" } else { "messages" };
    label(ui, &format!("{hidden} more {what}"), Type::Small);
    ui.add(Button::quiet("Dismiss all").compact()).clicked()
}

enum Pressed {
    Action,
    Dismiss,
}

fn toast_ui<A>(ui: &mut Ui, id: u64, toast: &Toast<A>, most: f32) -> egui::InnerResponse<Option<Pressed>> {
    /// For the sign, the buttons and what is between them.
    const BESIDE: f32 = 176.0;
    /// Wider lines are hard to read.
    const WIDTH: f32 = 420.0;
    /// All of a longer text is a hover away.
    const LINES: usize = 2;
    let c = colors(ui);
    ui.push_id(id, |ui| {
        ui.spacing_mut().item_spacing.x = space::S;
        let frame = Surface::popover().margin(Margin { left: 12, right: 8, top: 8, bottom: 8 });
        frame
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut pressed = None;
                    let (icon, ink) = match toast.kind {
                        ToastKind::Info => (Icon::Info, c.ink_2),
                        ToastKind::Success => (Icon::CircleCheck, c.success),
                        ToastKind::Error => (Icon::OctagonX, c.danger),
                    };
                    let (rect, _) = ui.allocate_exact_size(vec2(size::ICON, size::TARGET), Sense::hover());
                    icon.paint(ui.painter(), rect.center(), size::ICON, ink);
                    ui.vertical(|ui| {
                        let width = (most - BESIDE).clamp(BESIDE, WIDTH);
                        ui.add_space((size::TARGET - Type::Body.line_height()) / 2.0);
                        let text = super::text::line(&toast.text);
                        let mut job = LayoutJob::simple(text.into_owned(), Type::Body.font(), c.ink, width);
                        job.wrap.max_rows = LINES;
                        let height = Type::Body.line_height();
                        job.sections.iter_mut().for_each(|part| part.format.line_height = Some(height));
                        let galley = ui.painter().layout_job(job);
                        let is_cut = galley.elided;
                        let shown = ui.add(egui::Label::new(galley));
                        ui.ctx().accesskit_node_builder(shown.id, |node| node.set_value(&*toast.text));
                        if is_cut {
                            shown.on_hover_text(&toast.text);
                        }
                    });
                    ui.add_space(space::M);
                    if let Some((text, _)) = &toast.action
                        && ui.add(Button::new(text).compact()).clicked()
                    {
                        pressed = Some(Pressed::Action);
                    }
                    if icon_button(ui, Icon::X, "Dismiss").clicked() {
                        pressed = Some(Pressed::Dismiss);
                    }
                    pressed
                })
                .inner
            })
            .inner
    })
}

/// A plate in the middle that everything else waits for.
pub fn dialog(ctx: &Context, id: Id) -> Modal {
    Modal::new(id).frame(Surface::sheet().frame(ctx)).backdrop_color(current(ctx).colors().scrim)
}

/// Asks before something undo cannot bring back. Returns the answer once given.
pub fn confirm(ctx: &Context, title: &str, body: &str, action: &str, destructive: bool) -> Option<bool> {
    let mut answer = None;
    let modal = dialog(ctx, Id::unique(("confirm", title))).show(ctx, |ui| {
        ui.set_width(380.0);
        label(ui, title, Type::Title);
        ui.add_space(space::HAIR);
        let c = colors(ui);
        label_color(ui, body, Type::Body, c.ink_2);
        ui.add_space(space::XL);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let kind = if destructive { ButtonKind::Danger } else { ButtonKind::Primary };
            if ui.add(Button::new(action).kind(kind)).clicked() {
                answer = Some(true);
            }
            let cancel = ui.add(Button::new("Cancel"));
            if ui.memory(|m| m.focused().is_none()) {
                cancel.request_focus();
            }
            if cancel.clicked() {
                answer = Some(false);
            }
        });
    });
    if modal.should_close() { answer.or(Some(false)) } else { answer }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_not_pushed_out() {
        let mut toasts = Toasts::<()>::default();
        let mut push = |kind, text: &str| toasts.push(Toast { kind, text: text.into(), action: None });
        push(ToastKind::Error, "lost");
        for n in 0..5 {
            push(ToastKind::Info, &format!("info {n}"));
        }
        push(ToastKind::Error, "failed");
        push(ToastKind::Error, "broken");
        push(ToastKind::Error, "gone");
        push(ToastKind::Success, "saved");
        let texts: Vec<_> = toasts.shown.iter().map(|s| s.toast.text.as_str()).collect();
        assert_eq!(texts, ["lost", "failed", "broken", "gone", "saved"]);
    }
}
