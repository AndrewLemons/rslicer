use egui::{CursorIcon, Key, Response, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};

use super::rule::{arrow_steps, spoken_steps};
use crate::theme::{COMPACT_HEIGHT, colors, focus_ring_with};

/// A handle on a rail, for values where the feel matters more than the number. Arrow keys move it by a hundredth.
pub fn slider(
    ui: &mut Ui,
    name: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    width: f32,
) -> Response {
    const KNOB: f32 = 7.0;
    let c = colors(ui);
    let (low, high) = (*range.start(), *range.end());
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, COMPACT_HEIGHT), Sense::click_and_drag());
    let rail = rect.shrink2(vec2(KNOB, COMPACT_HEIGHT / 2.0 - 2.0));
    let old = *value;
    if let Some(at) = response.interact_pointer_pos() {
        let t = ((at.x - rail.left()) / rail.width()).clamp(0.0, 1.0);
        *value = low + (high - low) * f64::from(t);
    }
    let mut steps = spoken_steps(ui, response.id);
    if response.has_focus() {
        steps +=
            arrow_steps(ui, Key::ArrowRight, Key::ArrowLeft) + arrow_steps(ui, Key::ArrowUp, Key::ArrowDown);
    }
    if steps != 0 {
        *value = (*value + steps as f64 * (high - low) / 100.0).clamp(low, high);
    }
    if *value != old {
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::slider(enabled, *value, name));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(Role::Slider);
        node.set_min_numeric_value(low);
        node.set_max_numeric_value(high);
    });
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    let t = if high > low { ((*value - low) / (high - low)).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let knob = pos2(egui::lerp(rail.left()..=rail.right(), t), rail.center().y);
    let painter = ui.painter();
    painter.rect(rail, 2.0, c.press, Stroke::new(1.0, c.edge), StrokeKind::Outside);
    painter.rect_filled(rail.with_max_x(knob.x), 2.0, c.ink_2);
    let rim = if response.hovered() || response.dragged() { c.ink } else { c.ink_2 };
    painter.circle(knob, KNOB - 0.75, c.thumb, Stroke::new(1.5, rim));
    let around = egui::Rect::from_center_size(knob, vec2(KNOB, KNOB) * 2.0);
    focus_ring_with(ui, &response, around, KNOB as u8);
    response
}
