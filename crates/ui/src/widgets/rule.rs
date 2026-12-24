//! The steel rules: engraved scales for choosing layers and moves.

use egui::{
    Align2, Color32, CursorIcon, Id, Key, Rect, Response, Role, Sense, Stroke, Ui, WidgetInfo, pos2, vec2,
};

use crate::Icon;
use crate::theme::{RADIUS, Type, colors, focus_visible};

/// An event on the rule, such as a pause or colour change.
pub struct Mark<'a> {
    pub layer: usize,
    pub icon: Icon,
    pub name: &'a str,
}

pub struct RuleResponse {
    pub changed: bool,
    pub hovered_layer: Option<usize>,
    /// The layer under a secondary click, for adding a pause or colour change there.
    pub context: Response,
}

/// Vertical layer range slider. `tops` holds the top height of every layer in mm; `range` holds inclusive layer indices.
///
/// The scale is linear in height, so its graduations are true millimetres even with variable layer heights.
pub fn layer_rule(
    ui: &mut Ui,
    id: Id,
    rect: Rect,
    tops: &[f32],
    range: &mut [usize; 2],
    marks: &[Mark],
) -> RuleResponse {
    let c = colors(ui);
    let last = tops.len().saturating_sub(1);
    let total = tops.last().copied().unwrap_or(1.0).max(0.01);
    ui.painter().rect(rect, RADIUS, c.raised, Stroke::new(1.0, c.line), egui::StrokeKind::Inside);
    // Room for the two value plates, which sit just outside the range they mark.
    let scale = Rect::from_min_max(rect.min + vec2(0.0, 26.0), rect.max - vec2(0.0, 26.0));
    let y_of = |z: f32| scale.bottom() - z / total * scale.height();
    let layer_at = |y: f32| {
        let z = (scale.bottom() - y) / scale.height() * total;
        tops.partition_point(|&t| t < z).min(last)
    };
    graduations(ui, scale, total, &y_of);

    let bottom_of = |layer: usize| if layer == 0 { 0.0 } else { tops[layer - 1] };
    let mut changed = false;
    let track = ui.interact(rect, id, Sense::click_and_drag() - Sense::FOCUSABLE);
    let which = id.with("grabbed");
    if let Some(pos) = track.interact_pointer_pos() {
        let layer = layer_at(pos.y);
        if track.drag_started() || track.clicked() || track.is_pointer_button_down_on() && !track.dragged() {
            let to =
                |i: usize| (y_of(if i == 0 { bottom_of(range[0]) } else { tops[range[1]] }) - pos.y).abs();
            let handle = usize::from(to(1) <= to(0));
            ui.data_mut(|d| d.insert_temp(which, handle));
        }
        if track.dragged() || track.clicked() {
            let handle = ui.data(|d| d.get_temp(which)).unwrap_or(1usize);
            changed |= set(range, handle, layer);
        }
    }

    // Handles after the track, so they win focus and pointer.
    for handle in [1usize, 0] {
        let z = if handle == 1 { tops.get(range[1]).copied().unwrap_or(0.0) } else { bottom_of(range[0]) };
        let y = y_of(z);
        let plate = Rect::from_min_max(
            pos2(rect.left() + 3.0, if handle == 1 { y - 22.0 } else { y + 2.0 }),
            pos2(rect.right() - 3.0, if handle == 1 { y - 2.0 } else { y + 22.0 }),
        );
        let response = ui.interact(plate, id.with(handle), Sense::click_and_drag());
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
        }
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let offset = if handle == 1 { 12.0 } else { -12.0 };
            changed |= set(range, handle, layer_at(pos.y + offset));
        }
        if response.has_focus() {
            let step = arrow_steps(ui, Key::ArrowUp, Key::ArrowDown);
            changed |= set(range, handle, range[handle].saturating_add_signed(step).min(last));
        }
        let name = if handle == 1 { "Top layer" } else { "Bottom layer" };
        response.widget_info(|| WidgetInfo::slider(true, (range[handle] + 1) as f64, name));
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_min_numeric_value(1.0);
            node.set_max_numeric_value((last + 1) as f64);
        });
        let focused = response.has_focus() && focus_visible(ui.ctx());
        let fill = if focused || response.dragged() { c.accent } else { c.solid };
        let ink = if focused || response.dragged() { c.on_accent } else { c.on_solid };
        ui.painter().hline(rect.x_range(), y, Stroke::new(2.0, fill));
        ui.painter().rect_filled(plate, 3.0, fill);
        let text = format!("{z:.2}");
        ui.painter().text(plate.center(), Align2::CENTER_CENTER, text, Type::ValueSmall.font(), ink);
        response.on_hover_text(format!("{name}: {} of {}, {z:.2} mm", range[handle] + 1, last + 1));
    }

    for mark in marks {
        let y = y_of(tops.get(mark.layer).copied().unwrap_or(0.0));
        let at = pos2(rect.left() + 9.0, y);
        ui.painter().circle_filled(at, 8.0, c.raised);
        mark.icon.paint(ui.painter(), at, 12.0, c.changed);
        let hit = Rect::from_center_size(at, vec2(16.0, 16.0));
        ui.interact(hit, id.with(("mark", mark.layer)), Sense::hover()).on_hover_text(mark.name);
    }
    let hovered_layer = track.hover_pos().filter(|p| scale.contains(*p)).map(|p| layer_at(p.y));
    RuleResponse { changed, hovered_layer, context: track }
}

fn set(range: &mut [usize; 2], handle: usize, layer: usize) -> bool {
    let layer = if handle == 1 { layer.max(range[0]) } else { layer.min(range[1]) };
    std::mem::replace(&mut range[handle], layer) != layer
}

fn arrow_steps(ui: &Ui, more: Key, less: Key) -> isize {
    ui.input_mut(|i| {
        let scale = if i.modifiers.shift { 10 } else { 1 };
        let mut count = |key| {
            let n = i.count_and_consume_key(egui::Modifiers::NONE, key);
            (n + i.count_and_consume_key(egui::Modifiers::SHIFT, key)) as isize
        };
        (count(more) - count(less)) * scale
    })
}

/// Engraves mm graduations along the right edge, choosing a step that keeps ticks at least 5 pt apart.
fn graduations(ui: &Ui, scale: Rect, total: f32, y_of: &dyn Fn(f32) -> f32) {
    let c = colors(ui);
    let per_mm = scale.height() / total;
    let step = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0]
        .into_iter()
        .find(|s| s * per_mm >= 5.0)
        .unwrap_or(200.0);
    let painter = ui.painter();
    let mut last_label = f32::INFINITY;
    for i in 0..=(total / step + 0.001) as usize {
        let y = y_of(i as f32 * step);
        let (length, color) = match i {
            _ if i % 10 == 0 => (12.0, c.ink_2),
            _ if i % 5 == 0 => (8.0, c.outline),
            _ => (5.0, c.outline),
        };
        painter.hline(scale.right() - 1.0 - length..=scale.right() - 1.0, y, Stroke::new(1.0, color));
        if i % 10 == 0 && i > 0 && last_label - y > 16.0 && y > scale.top() + 8.0 {
            let text = crate::expr::format((i as f32 * step) as f64, 1);
            let at = pos2(scale.right() - 16.0, y);
            painter.text(at, Align2::RIGHT_CENTER, text, Type::ValueSmall.font(), c.ink_3);
            last_label = y;
        }
    }
}

/// Horizontal scrubber through the moves of the top layer. Returns true when `position` changed.
pub fn move_scrubber(ui: &mut Ui, id: Id, width: f32, position: &mut usize, count: usize) -> bool {
    let c = colors(ui);
    let (_, rect) = ui.allocate_space(vec2(width, 28.0));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let last = count.saturating_sub(1);
    let line =
        Rect::from_min_max(pos2(rect.left() + 8.0, rect.top()), pos2(rect.right() - 8.0, rect.bottom()));
    let old = *position;
    if let Some(pos) = response.interact_pointer_pos() {
        let t = ((pos.x - line.left()) / line.width()).clamp(0.0, 1.0);
        *position = (t * last as f32).round() as usize;
    }
    if response.has_focus() {
        let step = arrow_steps(ui, Key::ArrowRight, Key::ArrowLeft);
        *position = position.saturating_add_signed(step).min(last);
    }
    response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), *position as f64, "Move within layer"));
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_role(Role::Slider);
        node.set_max_numeric_value(last as f64);
    });
    let painter = ui.painter();
    let t = if last == 0 { 1.0 } else { *position as f32 / last as f32 };
    let x = egui::lerp(line.x_range().min..=line.x_range().max, t);
    for i in 0..=50 {
        let tick = egui::lerp(line.left()..=line.right(), i as f32 / 50.0);
        let length = if i % 10 == 0 { 9.0 } else { 5.0 };
        let color = if tick <= x { c.ink_2 } else { c.outline };
        painter.vline(tick, rect.bottom() - 4.0 - length..=rect.bottom() - 4.0, Stroke::new(1.0, color));
    }
    let focused = response.has_focus() && focus_visible(ui.ctx());
    let color: Color32 = if focused || response.dragged() { c.accent } else { c.solid };
    painter.vline(x, rect.top() + 4.0..=rect.bottom() - 4.0, Stroke::new(2.0, color));
    let knob = [pos2(x - 6.0, rect.top() + 2.0), pos2(x + 6.0, rect.top() + 2.0), pos2(x, rect.top() + 11.0)];
    painter.add(egui::Shape::convex_polygon(knob.to_vec(), color, Stroke::NONE));
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    *position != old
}
