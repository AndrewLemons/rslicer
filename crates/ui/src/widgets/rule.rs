//! The steel rules: engraved scales for choosing layers and moves.

use egui::{
    Align2, Color32, CursorIcon, Id, Key, Rect, Response, Role, Sense, Stroke, Ui, WidgetInfo, pos2, vec2,
};

use super::paint;
use crate::Icon;
use crate::theme::{Type, colors, focus_visible};

/// An event on the rule, such as a pause or color change.
pub struct Mark<'a> {
    pub layer: usize,
    pub icon: Icon,
    pub name: &'a str,
}

pub struct RuleResponse {
    pub changed: bool,
    pub hovered_layer: Option<usize>,
    /// The layer under a secondary click, for adding a pause or color change there.
    pub context: Response,
}

/// The scale of [`layer_rule`] for a print that grows by itself: `begun` of its layers are there. It is only looked at.
pub fn growing_rule(ui: &mut Ui, id: Id, rect: Rect, tops: &[f32], begun: usize) -> Response {
    let c = colors(ui);
    let (places, starts) = stacked(tops);
    let total = places.last().copied().unwrap_or(1.0).max(0.01);
    let scale = scale_in(ui, rect);
    let y_of = |z: f32| scale.bottom() - z / total * scale.height();
    let reached = begun.checked_sub(1).and_then(|last| places.get(last)).copied().unwrap_or(0.0);
    let ends = [y_of(0.0), y_of(reached)];
    graduations(ui, scale, &starts, total, &y_of, (&[], Some(ends[1])), ends);
    let x = rect.left() + TRACK;
    groove(ui, x, [scale.bottom(), scale.top()], c.press);
    groove(ui, x, ends, c.solid);
    ui.painter().hline(x - HANDLE.x / 2.0..=rect.right() - EDGE, ends[1], Stroke::new(1.5, c.accent));
    let response = ui.interact(rect, id, Sense::hover());
    let value = format!("{begun} of {} layers", tops.len());
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, "How far the print is"));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_value(&*value));
    response.on_hover_text(value)
}

/// Where the graduations go, with the unit above them.
fn scale_in(ui: &Ui, rect: Rect) -> Rect {
    let unit = paint::text(ui, "mm", Type::Caption);
    paint::put_right(ui.painter(), unit, pos2(rect.right() - EDGE, rect.top() + 14.0), colors(ui).ink_3);
    let mut scale = rect.shrink2(vec2(0.0, 14.0));
    scale.min.y += 14.0;
    scale
}

fn groove(ui: &Ui, x: f32, [from, to]: [f32; 2], color: Color32) {
    let place = Rect::from_x_y_ranges(x - GROOVE / 2.0..=x + GROOVE / 2.0, to..=from);
    ui.painter().rect_filled(place, GROOVE / 2.0, color);
}

/// Vertical layer range slider, on a surface that is there already. `tops` holds the top height of every layer in mm; `range` holds inclusive layer indices.
///
/// The scale is linear in height, so its graduations are true millimeters even with variable layer heights. The handles sit
/// exactly on the heights they mark and tell their value only while they are used.
///
/// Heights start over where objects are printed one after the other. Their scales are then stacked.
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
    let (places, starts) = stacked(tops);
    let total = places.last().copied().unwrap_or(1.0).max(0.01);
    let scale = scale_in(ui, rect);
    let y_of = |z: f32| scale.bottom() - z / total * scale.height();
    let layer_at = |y: f32| {
        let z = (scale.bottom() - y) / scale.height() * total;
        places.partition_point(|&t| t < z).min(last)
    };
    // The lower handle marks where the range begins, the upper one where it ends.
    let place_of = |range: &[usize; 2], handle: usize| match (handle, range[0]) {
        (1, _) => places.get(range[1]).copied().unwrap_or(0.0),
        (_, 0) => 0.0,
        (_, first) => places[first - 1],
    };
    let height_of = |range: &[usize; 2], handle: usize| match handle {
        1 => tops.get(range[1]).copied().unwrap_or(0.0),
        _ => bottom_of(tops, range[0]),
    };

    let mut changed = false;
    let track = ui.interact(rect, id, Sense::click_and_drag() - Sense::FOCUSABLE);
    let grabbed = id.with("grabbed");
    let mut dragged = None;
    if let Some(pos) = track.interact_pointer_pos() {
        let pressed = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
        // With a single layer in between, the handles touch: the way the pointer goes tells which one it took.
        let together = range[0] == range[1];
        let nearest = || {
            let middle = (y_of(place_of(range, 0)) + y_of(place_of(range, 1))) / 2.0;
            usize::from(if together && track.dragged() { pos.y < pressed.y } else { pressed.y <= middle })
        };
        let handle = match ui.data(|d| d.get_temp(grabbed)) {
            Some(handle) if !track.drag_started() => handle,
            _ => nearest(),
        };
        if track.dragged() {
            ui.data_mut(|d| d.insert_temp(grabbed, handle));
            dragged = Some(handle);
        }
        if track.dragged() || track.clicked() {
            changed |= set(range, handle, layer_at(pos.y));
        }
    } else {
        ui.data_mut(|d| d.remove_temp::<usize>(grabbed));
    }
    let hovered = track.hover_pos().and_then(|p| {
        let distance = |handle| (y_of(place_of(range, handle)) - p.y).abs();
        let handle = usize::from(distance(1) <= distance(0));
        (distance(handle) <= HANDLE.y / 2.0 + 3.0).then_some(handle)
    });
    if track.hovered() || dragged.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
    }

    let mut told = dragged.or(hovered);
    let mut focused = [false; 2];
    for handle in [1usize, 0] {
        let name = if handle == 1 { "Top layer" } else { "Bottom layer" };
        let at = pos2(rect.left() + TRACK, y_of(place_of(range, handle)));
        let response = ui.interact(
            Rect::from_center_size(at, HANDLE),
            id.with(handle),
            Sense::focusable_noninteractive(),
        );
        if response.has_focus() {
            let step = arrow_steps(ui, Key::ArrowUp, Key::ArrowDown);
            changed |= set(range, handle, range[handle].saturating_add_signed(step).min(last));
            if let Some(layer) = typed_layer(ui, response.id) {
                changed |= set(range, handle, layer.min(last));
            }
            focused[handle] = focus_visible(ui.ctx());
        }
        let step = spoken_steps(ui, response.id);
        changed |= set(range, handle, range[handle].saturating_add_signed(step).min(last));
        let value = value_text(range[handle], height_of(range, handle));
        response.widget_info(|| WidgetInfo::slider(true, (range[handle] + 1) as f64, name));
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_min_numeric_value(1.0);
            node.set_max_numeric_value((last + 1) as f64);
            node.set_value(value);
        });
    }
    if told.is_none() {
        told = [1, 0].into_iter().find(|h| focused[*h]);
    }

    let ends = [y_of(place_of(range, 0)), y_of(place_of(range, 1))];
    let taken: Vec<f32> = marks.iter().filter_map(|m| places.get(m.layer)).map(|z| y_of(*z)).collect();
    graduations(ui, scale, &starts, total, &y_of, (&taken, told.map(|handle| ends[handle])), ends);
    let x = rect.left() + TRACK;
    groove(ui, x, [scale.bottom(), scale.top()], c.press);
    groove(ui, x, ends, c.solid);
    for mark in marks {
        let y = y_of(places.get(mark.layer).copied().unwrap_or(0.0));
        let at = pos2(rect.left() + 30.0, y);
        mark.icon.paint(ui.painter(), at, 14.0, c.accent);
        let hit = Rect::from_center_size(at, vec2(16.0, 16.0));
        ui.interact(hit, id.with(("mark", mark.layer)), Sense::hover()).on_hover_text(mark.name);
    }
    // The one in use lies on top where they meet.
    let front = told.unwrap_or(1);
    let is_single = range[0] == range[1];
    for handle in [1 - front, front] {
        let at = pos2(x, ends[handle]);
        if is_single && handle != front {
            continue;
        }
        if told == Some(handle) {
            // The line that a caliper has: from the handle to its place on the scale.
            ui.painter().hline(x..=rect.right() - 1.0, at.y, Stroke::new(1.0, c.accent));
        }
        let is_active = dragged == Some(handle) || focused[handle];
        if is_single {
            // One layer: both handles as one, with a line for it in the middle.
            let at = pos2(x, (ends[0] + ends[1]) / 2.0);
            let size = vec2(HANDLE.x, (ends[0] - ends[1]).abs() + HANDLE.y + 4.0);
            knob(ui, at, size, told.is_some(), is_active);
            ui.painter().hline(x - 5.0..=x + 5.0, at.y, Stroke::new(1.0, c.panel));
        } else {
            knob(ui, at, HANDLE, told == Some(handle), is_active);
        }
    }
    if let Some(handle) = told {
        value_tip(
            ui,
            pos2(rect.left() - 8.0, ends[handle]),
            Align2::RIGHT_CENTER,
            [&format!("Layer {}", range[handle] + 1), &format!("{:.2} mm", height_of(range, handle))],
            ui.ctx().content_rect().shrink(4.0),
        );
    }
    let hovered_layer = track.hover_pos().filter(|p| scale.contains(*p)).map(|p| layer_at(p.y));
    RuleResponse { changed, hovered_layer, context: track }
}

/// Size of the handles of the layer rule. The scrubber's is the same, turned.
const HANDLE: egui::Vec2 = vec2(18.0, 10.0);
/// Distance of the track from the left edge of the rule.
const TRACK: f32 = 14.0;
const GROOVE: f32 = 4.0;
/// Distance of the graduations from the right edge of the rule.
const EDGE: f32 = 8.0;

/// How far up the rule each layer ends, and where the scales of the objects begin.
fn stacked(tops: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let (mut starts, mut below) = (vec![0.0], 0.0);
    let places = tops.iter().map(|&top| {
        if top < below {
            starts.push(starts[starts.len() - 1] + below);
        }
        below = top;
        starts[starts.len() - 1] + top
    });
    (places.collect(), starts)
}

/// The height at which a layer begins, mm: on the plate if it is the first of its object.
pub fn bottom_of(tops: &[f32], layer: usize) -> f32 {
    let below = layer.checked_sub(1).and_then(|below| tops.get(below)).copied().unwrap_or(0.0);
    if tops.get(layer).is_some_and(|top| *top < below) { 0.0 } else { below }
}

fn value_text(layer: usize, z: f32) -> String {
    format!("Layer {} · {z:.2} mm", layer + 1)
}

/// A handle centered on the value it marks, with a rim that keeps two of them apart.
fn knob(ui: &Ui, at: egui::Pos2, size: egui::Vec2, is_told: bool, is_active: bool) {
    let c = colors(ui);
    let rect = Rect::from_center_size(at, size);
    let corner = HANDLE.y / 2.0;
    if is_active {
        ui.painter().rect_filled(rect.expand(4.0), corner + 4.0, c.accent.gamma_multiply(0.25));
    }
    let rim = if is_told || is_active { c.accent } else { c.panel };
    ui.painter().rect_filled(rect.expand(2.0), corner + 2.0, rim);
    ui.painter().rect_filled(rect, corner, c.solid);
}

/// The value of a handle in use, beside it, above everything and always inside `room`.
fn value_tip(ui: &Ui, at: egui::Pos2, align: Align2, [name, value]: [&str; 2], room: Rect) {
    const PADDING: egui::Vec2 = vec2(10.0, 6.0);
    let c = colors(ui);
    let name = paint::text(ui, name, Type::ValueStrong);
    let value = paint::text(ui, value, Type::ValueSmall);
    let gap = if value.size().x > 0.0 { 8.0 } else { 0.0 };
    let wanted = vec2(name.size().x + gap + value.size().x, name.size().y) + PADDING * 2.0;
    let plate = align.anchor_size(at, wanted);
    let shift = (room.min - plate.min).max(vec2(0.0, 0.0)) + (room.max - plate.max).min(vec2(0.0, 0.0));
    let plate = plate.translate(shift);
    let layer = egui::LayerId::new(egui::Order::Tooltip, ui.scope_id().with("value-tip"));
    let painter = ui.ctx().layer_painter(layer);
    painter.add(c.resting.as_shape(plate, 8));
    painter.rect(plate, 8, c.raised, Stroke::new(1.0, c.inner_line), egui::StrokeKind::Inside);
    // The bubble stays in the window, but it points at the handle.
    let (tip, side) = if align == Align2::CENTER_BOTTOM {
        let x = at.x.clamp(plate.left() + 12.0, plate.right() - 12.0);
        (
            pos2(at.x, plate.bottom() + 5.0),
            [pos2(x - 5.0, plate.bottom() - 1.0), pos2(x + 5.0, plate.bottom() - 1.0)],
        )
    } else {
        let y = at.y.clamp(plate.top() + 12.0, plate.bottom() - 12.0);
        (
            pos2(plate.right() + 5.0, at.y),
            [pos2(plate.right() - 1.0, y - 5.0), pos2(plate.right() - 1.0, y + 5.0)],
        )
    };
    painter.add(egui::Shape::convex_polygon(vec![side[0], tip, side[1]], c.raised, Stroke::NONE));
    for end in side {
        painter.line_segment([end, tip], Stroke::new(1.0, c.inner_line));
    }
    let end = paint::put(&painter, name, pos2(plate.left() + PADDING.x, plate.center().y), c.ink);
    let shift = paint::base_shift(Type::ValueStrong, Type::ValueSmall);
    paint::put(&painter, value, pos2(end + gap, plate.center().y + shift), c.ink_2);
}

/// Steps asked for by a screen reader.
pub(super) fn spoken_steps(ui: &Ui, id: Id) -> isize {
    use egui::accesskit::Action;
    ui.input(|i| {
        let count = |action| i.num_accesskit_action_requests(id, action) as isize;
        count(Action::Increment) - count(Action::Decrement)
    })
}

/// The layer whose number is being typed, counted from zero. Digits that follow each other soon belong together.
fn typed_layer(ui: &Ui, id: Id) -> Option<usize> {
    const SOON: f64 = 1.2;
    let memory = id.with("typed");
    let (now, digits) = ui.input(|i| {
        let texts = i.events.iter().filter_map(|event| match event {
            egui::Event::Text(text) => Some(text.as_str()),
            _ => None,
        });
        (i.time, texts.flat_map(str::chars).filter_map(|c| c.to_digit(10)).collect::<Vec<_>>())
    });
    if digits.is_empty() {
        return None;
    }
    let (number, at): (usize, f64) = ui.data(|d| d.get_temp(memory)).unwrap_or_default();
    let number = if now - at < SOON { number } else { 0 };
    let number = digits.iter().fold(number, |n, digit| n.saturating_mul(10).saturating_add(*digit as usize));
    ui.data_mut(|d| d.insert_temp(memory, (number, now)));
    number.checked_sub(1)
}

fn set(range: &mut [usize; 2], handle: usize, layer: usize) -> bool {
    let layer = if handle == 1 { layer.max(range[0]) } else { layer.min(range[1]) };
    std::mem::replace(&mut range[handle], layer) != layer
}

pub(super) fn arrow_steps(ui: &Ui, more: Key, less: Key) -> isize {
    ui.input_mut(|i| {
        let scale = if i.modifiers.shift { 10 } else { 1 };
        let mut count = |key| {
            let n = i.count_and_consume_key(egui::Modifiers::NONE, key);
            (n + i.count_and_consume_key(egui::Modifiers::SHIFT, key)) as isize
        };
        (count(more) - count(less)) * scale
    })
}

/// The distance of the graduations in mm, and where they are: the start of a scale and their number on it. There are never
/// more than fit, whatever the file says about its layers.
fn ticks(starts: &[f32], total: f32, per_mm: f32) -> (f32, Vec<(f32, usize)>) {
    /// Points between two graduations.
    const APART: f32 = 5.0;
    let steps = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0];
    let step = steps.into_iter().find(|s| s * per_mm >= APART).unwrap_or_else(|| (APART / per_mm).max(200.0));
    if starts.len() as f32 * APART > total * per_mm {
        // So many objects that only some of the lines between them have room.
        let mut last = f32::NEG_INFINITY;
        let apart = starts.iter().filter(|start| {
            let is_free = (**start - last) * per_mm >= APART;
            if is_free {
                last = **start;
            }
            is_free
        });
        return (step, apart.map(|start| (*start, 0)).collect());
    }
    let ends = starts.iter().skip(1).copied().chain([total]);
    let on_each = starts
        .iter()
        .zip(ends)
        .flat_map(|(&start, end)| (0..=((end - start) / step + 0.001) as usize).map(move |i| (start, i)));
    (step, on_each.collect())
}

/// Engraves mm graduations along the right edge, choosing a step that keeps ticks at least 5 pt apart. Numbers make way for
/// marks at the heights `taken` and for the handle in use, whose line would cross them out; what lies outside the two `ends` of the range is paler.
fn graduations(
    ui: &Ui,
    scale: Rect,
    starts: &[f32],
    total: f32,
    y_of: &dyn Fn(f32) -> f32,
    (taken, told): (&[f32], Option<f32>),
    ends: [f32; 2],
) {
    let c = colors(ui);
    let per_mm = scale.height() / total;
    let (step, ticks) = ticks(starts, total, per_mm);
    let painter = ui.painter();
    let mut last_label = f32::INFINITY;
    for (start, i) in ticks {
        let y = y_of(start + i as f32 * step);
        if i == 0 && start > 0.0 {
            // The next object.
            let edge = scale.right() - EDGE;
            painter.hline(edge - 24.0..=edge, y, Stroke::new(1.0, c.ink_3));
        }
        let inside = y <= ends[0] + 0.5 && y >= ends[1] - 0.5;
        let color = if inside { c.ink_2 } else { c.outline };
        let length = match i {
            _ if i % 10 == 0 => 11.0,
            _ if i % 5 == 0 => 8.0,
            _ => 5.0,
        };
        painter.hline(scale.right() - EDGE - length..=scale.right() - EDGE, y, Stroke::new(1.0, color));
        let free = taken.iter().chain(&told).all(|t| (t - y).abs() > 14.0)
            // The line between two objects would cross out the number.
            && starts.iter().skip(1).all(|start| (y_of(*start) - y).abs() > 8.0);
        if i % 10 == 0 && i > 0 && last_label - y > 16.0 && free {
            let text = crate::expr::format((i as f32 * step) as f64, 1);
            let at = pos2(scale.right() - EDGE - 14.0, y);
            painter.text(
                at,
                Align2::RIGHT_CENTER,
                text,
                Type::ValueSmall.font(),
                if inside { c.ink_2 } else { c.ink_3 },
            );
            last_label = y;
        }
    }
}

/// Horizontal scrubber through the moves of the top layer: `position` of `count` are done. The groove shows in `ribbon` what
/// is printed when, in equal steps. The value shows above `tip_y` while it is used. Returns true when it changed.
pub fn move_scrubber(
    ui: &mut Ui,
    id: Id,
    width: f32,
    position: &mut usize,
    count: usize,
    ribbon: &[Color32],
    tip_y: f32,
) -> bool {
    let c = colors(ui);
    let (_, rect) = ui.allocate_space(vec2(width, 20.0));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let line =
        Rect::from_min_max(pos2(rect.left() + 8.0, rect.top()), pos2(rect.right() - 8.0, rect.bottom()));
    let old = *position;
    if let Some(pos) = response.interact_pointer_pos() {
        let t = ((pos.x - line.left()) / line.width()).clamp(0.0, 1.0);
        *position = (t * count as f32).round() as usize;
    }
    if response.has_focus() {
        let step = arrow_steps(ui, Key::ArrowRight, Key::ArrowLeft);
        *position = position.saturating_add_signed(step).min(count);
    }
    *position = position.saturating_add_signed(spoken_steps(ui, id)).min(count);
    response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), *position as f64, "Move within layer"));
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_role(Role::Slider);
        node.set_max_numeric_value(count as f64);
    });
    let painter = ui.painter();
    let t = if count == 0 { 1.0 } else { (*position as f32 / count as f32).min(1.0) };
    let x = egui::lerp(line.x_range().min..=line.x_range().max, t);
    let focused = response.has_focus() && focus_visible(ui.ctx());
    let y = rect.center().y;
    let groove = |to: f32, color| {
        let place = Rect::from_x_y_ranges(line.left()..=to, y - GROOVE / 2.0..=y + GROOVE / 2.0);
        painter.rect_filled(place, GROOVE / 2.0, color);
    };
    groove(line.right(), c.press);
    if ribbon.is_empty() {
        groove(x, c.solid);
    }
    let piece = line.width() / ribbon.len().max(1) as f32;
    let mut start = 0;
    while start < ribbon.len() {
        // Neighbors of one color are one piece, without a seam between them.
        let same = ribbon[start..].iter().take_while(|color| **color == ribbon[start]).count();
        let from = line.left() + piece * start as f32;
        let to = from + piece * same as f32;
        for (from, to, share) in [(from, to.min(x), 1.0), (from.max(x), to, 0.35)] {
            if to > from {
                let place = Rect::from_x_y_ranges(from..=to, y - GROOVE / 2.0..=y + GROOVE / 2.0);
                painter.rect_filled(place, 0.0, ribbon[start].gamma_multiply(share));
            }
        }
        start += same;
    }
    let told = focused || response.dragged() || response.hovered();
    knob(ui, pos2(x, y), vec2(HANDLE.y, 14.0), told, focused || response.dragged());
    if told {
        value_tip(
            ui,
            pos2(x, tip_y),
            Align2::CENTER_BOTTOM,
            [&format!("Move {position}"), &format!("of {count}")],
            ui.ctx().content_rect().shrink(8.0),
        );
    }
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    *position != old
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graduations_have_room() {
        let height = 500.0;
        let count = |starts: &[f32], total: f32| ticks(starts, total, height / total).1.len();
        assert_eq!(count(&[0.0], 100.0), 101);
        assert_eq!(count(&[0.0, 50.0], 100.0), 102);
        // A file with 100,000 layers at random heights.
        let starts: Vec<f32> = (0..50_000).map(|i| i as f32 * 100.0).collect();
        assert!(count(&starts, 5e6) <= 101);
        assert!(count(&[0.0], 1e7) <= 101);
    }

    #[test]
    fn heights_that_start_over_are_stacked() {
        let tops = [0.2, 0.4, 0.6, 0.2, 0.4, 0.3];
        let (places, starts) = stacked(&tops);
        let rounded = |list: &[f32]| list.iter().map(|z| (z * 10.0).round() as i32).collect::<Vec<_>>();
        assert_eq!(rounded(&places), [2, 4, 6, 8, 10, 13]);
        assert_eq!(rounded(&starts), [0, 6, 10]);
        assert_eq!([0, 1, 3, 4].map(|layer| bottom_of(&tops, layer)), [0.0, 0.2, 0.0, 0.2]);
        assert_eq!(stacked(&[]).0, Vec::<f32>::new());
    }
}
