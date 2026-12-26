//! What the widgets share when they draw.

use std::sync::Arc;

use egui::epaint::RectShape;
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Color32, Galley, Id, Painter, Pos2, Rect, Response, Role, Shadow, Stroke, StrokeKind, Ui, UiBuilder,
    pos2, vec2,
};

use crate::theme::{Type, colors, focus_visible, motion, radius, size, space};

/// Where the parts of one control are drawn, such as the choices of one setting: what is in it is told apart by its name.
pub(crate) fn group(ui: &mut Ui, rect: Rect, role: Role, name: &str) -> Ui {
    ui.new_child(UiBuilder::new().max_rect(rect).accessibility_role(role).accessibility_label(name))
}

/// One line in `style`, to be painted in any ink.
pub(crate) fn text(ui: &Ui, text: &str, style: Type) -> Arc<Galley> {
    elided(ui, text, style, Color32::PLACEHOLDER, f32::INFINITY)
}

/// One line that ends in an ellipsis where it would be wider than `width`.
pub(crate) fn elided(ui: &Ui, text: &str, style: Type, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(crate::line(text).into(), style.font(), color);
    if width.is_finite() {
        job.wrap = TextWrapping::truncate_at_width(width.max(8.0));
    }
    ui.painter().layout_job(job)
}

/// One line that leaves out its middle where it would be wider than `width`: names often differ only at their end.
pub(crate) fn elided_middle(ui: &Ui, name: &str, style: Type, width: f32) -> Arc<Galley> {
    let whole = text(ui, name, style);
    if whole.size().x <= width {
        return whole;
    }
    let letters: Vec<char> = crate::line(name).chars().collect();
    let kept = |count: usize| {
        let (start, end) = (count.div_ceil(2), count / 2);
        let start: String = letters[..start].iter().collect();
        let end: String = letters[letters.len() - end..].iter().collect();
        text(ui, &format!("{}…{}", start.trim_end(), end.trim_start()), style)
    };
    let (mut fits, mut too_many) = (0, letters.len());
    while fits + 1 < too_many {
        let count = usize::midpoint(fits, too_many);
        if kept(count).size().x <= width { fits = count } else { too_many = count }
    }
    kept(fits)
}

/// Paints a line that begins at `at`, centered on its height. Returns where it ends.
pub(crate) fn put(painter: &Painter, galley: Arc<Galley>, at: Pos2, ink: Color32) -> f32 {
    let end = at.x + galley.size().x;
    painter.galley(pos2(at.x, at.y - galley.size().y / 2.0), galley, ink);
    end
}

/// The same, ending at `at`. Returns where it begins.
pub(crate) fn put_right(painter: &Painter, galley: Arc<Galley>, at: Pos2, ink: Color32) -> f32 {
    let start = at.x - galley.size().x;
    painter.galley(pos2(start, at.y - galley.size().y / 2.0), galley, ink);
    start
}

/// The same, centered on `at`.
pub(crate) fn put_center(painter: &Painter, galley: Arc<Galley>, at: Pos2, ink: Color32) {
    painter.galley(at - galley.size() / 2.0, galley, ink);
}

/// How much lower a small text has to be centered to share the base line of a larger one beside it. Capitals of Inter are
/// 0.73 em high and in the middle of its lines.
pub(crate) fn base_shift(large: Type, small: Type) -> f32 {
    (large.font().size - small.font().size) * 0.364
}

/// A fill that fades between rest and hover, and answers a press at once.
pub(crate) fn fill(ui: &Ui, response: &Response, rest: Color32, hover: Color32, press: Color32) -> Color32 {
    if response.is_pointer_button_down_on() {
        return press;
    }
    let t = motion::toggled(ui.ctx(), response.id.with("hover"), response.hovered(), motion::QUICK);
    rest.lerp_to_gamma(hover, t)
}

/// For controls with a look of their own for being disabled: without the fading that egui does to everything disabled.
pub(crate) fn undimmed(ui: &Ui) -> Painter {
    let mut painter = ui.painter().clone();
    if !ui.is_enabled() {
        painter.set_opacity(painter.opacity() / ui.visuals().disabled_alpha());
    }
    painter
}

/// What a field says while it is empty. It begins where a value would, but beside the cursor, not under it.
pub(crate) fn hint(ui: &Ui, field: Id, text: &str, style: Type) -> LayoutJob {
    let mut job = LayoutJob::default();
    let beside = if ui.memory(|m| m.has_focus(field)) { space::HAIR } else { 0.0 };
    job.append(text, beside, TextFormat::simple(style.font(), colors(ui).ink_3));
    job
}

/// The dot of what is changed.
pub(crate) fn dot(painter: &Painter, at: Pos2, color: Color32) {
    painter.circle_filled(at, size::DOT / 2.0, color);
}

/// The raised piece of a segmented control.
pub(crate) fn thumb(ui: &Ui, rect: Rect, corner: u8) {
    let c = colors(ui);
    let shadow = Shadow { offset: [0, 1], blur: 3, spread: 0, color: c.resting.color.gamma_multiply(1.4) };
    ui.painter().add(shadow.as_shape(rect, corner));
    ui.painter().rect(rect, corner, c.thumb, Stroke::new(1.0, c.edge), StrokeKind::Inside);
}

/// What a field looks like behind its text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    /// Stands alone: a well that says "write here".
    Well,
    /// In a row of settings: nothing at rest.
    Quiet,
}

pub(crate) fn field(ui: &Ui, rect: Rect, look: Look, response: &Response, is_invalid: bool) -> RectShape {
    let c = colors(ui);
    let is_active = response.has_focus();
    let stroke = if is_invalid {
        Stroke::new(1.5, c.danger)
    } else if is_active {
        Stroke::new(if focus_visible(ui.ctx()) { 2.0 } else { 1.5 }, c.accent)
    } else if response.hovered() && ui.is_enabled() {
        Stroke::new(1.0, c.outline)
    } else {
        Stroke::new(1.0, c.edge)
    };
    let fill = match look {
        _ if is_active => c.raised,
        Look::Quiet if response.hovered() && ui.is_enabled() => c.raised,
        Look::Quiet => Color32::TRANSPARENT,
        Look::Well => c.sunken,
    };
    RectShape::new(rect, radius::CONTROL, fill, stroke, StrokeKind::Inside)
}

/// The part of `rect` from `left` on, as wide as a square around an icon.
pub(crate) fn square_at(left: f32, rect: Rect, side: f32) -> Rect {
    Rect::from_center_size(pos2(left + side / 2.0, rect.center().y), vec2(side, side))
}
