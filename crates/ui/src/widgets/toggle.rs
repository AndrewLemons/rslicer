use egui::{Color32, Response, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};

use crate::theme::{COMPACT_HEIGHT, CONTROL_HEIGHT, RADIUS, Type, colors, focus_ring, readable_on};

/// An on/off switch. The knob position and a tick mark carry the state, not only colour.
pub fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let c = colors(ui);
    let (rect, mut response) = ui.allocate_exact_size(vec2(36.0, COMPACT_HEIGHT), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, *on, name));
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let track = egui::Rect::from_center_size(rect.center(), vec2(34.0, 18.0));
    let fill = if *on { c.solid } else { c.raised };
    let border = if *on {
        c.solid
    } else if response.hovered() {
        c.ink_2
    } else {
        c.outline
    };
    let painter = ui.painter();
    painter.rect(track, 9.0, fill, Stroke::new(1.0, border), StrokeKind::Inside);
    let knob = pos2(egui::lerp(track.left() + 9.0..=track.right() - 9.0, t), track.center().y);
    painter.circle_filled(knob, 6.0, if *on { c.on_solid } else { c.ink_3 });
    if *on {
        crate::Icon::Check.paint(painter, knob, 9.0, c.solid);
    }
    if response.has_focus() {
        focus_ring(ui, &response, track.expand(2.0));
    }
    response
}

/// One choice out of a few. Arrow keys move between segments.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str)],
    fill_width: bool,
) -> bool {
    let c = colors(ui);
    let mut changed = false;
    let galleys: Vec<_> = options
        .iter()
        .map(|(option, text)| {
            let style = if option == value { Type::Strong } else { Type::Body };
            ui.painter().layout_no_wrap((*text).into(), style.font(), Color32::PLACEHOLDER)
        })
        .collect();
    let natural: f32 = galleys.iter().map(|g| g.size().x + 20.0).sum::<f32>() + 4.0;
    let width = if fill_width { ui.available_width() } else { natural };
    let extra = (width - natural) / options.len() as f32;
    let (track, _) = ui.allocate_exact_size(vec2(width, CONTROL_HEIGHT), Sense::hover());
    ui.painter().rect_filled(track, RADIUS + 1, c.sunken);
    let base = ui.auto_id_with("segments");
    let mut x = track.left() + 2.0;
    for (index, ((option, text), galley)) in options.iter().zip(galleys).enumerate() {
        let size = vec2(galley.size().x + 20.0 + extra, CONTROL_HEIGHT - 4.0);
        let rect = egui::Rect::from_min_size(pos2(x, track.top() + 2.0), size);
        x += size.x;
        let response = ui.interact(rect, base.with(index), Sense::click());
        let arrow = response.gained_focus() && response.focused_via().is_some_and(is_arrow);
        if (response.clicked() || arrow) && option != value {
            *value = *option;
            changed = true;
        }
        let selected = option == value;
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, text));
        if selected {
            ui.painter().rect(rect, RADIUS, c.raised, Stroke::new(1.0, c.outline), StrokeKind::Inside);
        } else if response.hovered() {
            ui.painter().rect_filled(rect, RADIUS, c.press);
        }
        let ink = if selected || response.hovered() { c.ink } else { c.ink_2 };
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
        focus_ring(ui, &response, rect);
    }
    changed
}

fn is_arrow(direction: egui::FocusDirection) -> bool {
    use egui::FocusDirection::*;
    matches!(direction, Left | Right)
}

/// A small filter toggle with an optional count.
pub fn chip(ui: &mut Ui, on: &mut bool, text: &str, count: Option<usize>) -> Response {
    let c = colors(ui);
    let text = match count {
        Some(count) => format!("{text} {count}"),
        None => text.to_owned(),
    };
    let galley = ui.painter().layout_no_wrap(text.clone(), Type::Small.font(), Color32::PLACEHOLDER);
    let (rect, mut response) =
        ui.allocate_exact_size(vec2(galley.size().x + 16.0, COMPACT_HEIGHT), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, &text));
    let (fill, border, ink) = match (*on, response.hovered()) {
        (true, _) => (c.accent_soft, c.accent, c.accent),
        (_, true) => (c.hover, c.ink_3, c.ink),
        _ => (Color32::TRANSPARENT, c.outline, c.ink_2),
    };
    ui.painter().rect(rect, COMPACT_HEIGHT / 2.0, fill, Stroke::new(1.0, border), StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
    focus_ring(ui, &response, rect);
    response
}

/// A filament colour with its slot number, as a button.
pub fn swatch(ui: &mut Ui, color: Color32, text: &str, name: &str, size: f32) -> Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), name));
    let inner = rect.shrink(2.0);
    let border = if response.hovered() { c.ink } else { c.outline };
    ui.painter().rect(inner, RADIUS, color, Stroke::new(1.0, border), StrokeKind::Inside);
    let font = Type::ValueSmall.font();
    ui.painter().text(inner.center(), egui::Align2::CENTER_CENTER, text, font, readable_on(color));
    focus_ring(ui, &response, inner);
    response.on_hover_text(name)
}
