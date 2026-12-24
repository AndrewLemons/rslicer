use egui::{
    Align2, Id, Key, Margin, Modifiers, Response, Role, Sense, Stroke, TextEdit, Ui, WidgetInfo, vec2,
};
use egui::{CursorIcon, StrokeKind};

use crate::expr;
use crate::theme::{CONTROL_HEIGHT, RADIUS, Type, colors, focus_visible};

/// A number with a unit. Click or Tab to type (expressions work), drag sideways to scrub, arrow keys to step.
///
/// Changes from typing arrive once, on Enter or when focus leaves; Esc abandons them.
#[must_use]
pub struct NumberField<'a> {
    value: &'a mut f64,
    percent: Option<&'a mut bool>,
    name: &'a str,
    unit: &'a str,
    min: f64,
    max: f64,
    step: f64,
    decimals: usize,
    width: f32,
}

#[derive(Clone)]
pub(crate) struct Edit {
    text: String,
    invalid: bool,
}

impl<'a> NumberField<'a> {
    pub fn new(name: &'a str, value: &'a mut f64) -> Self {
        Self {
            value,
            percent: None,
            name,
            unit: "",
            min: f64::NEG_INFINITY,
            max: f64::INFINITY,
            step: 1.0,
            decimals: 3,
            width: 92.0,
        }
    }

    pub fn unit(mut self, unit: &'a str) -> Self {
        self.unit = unit;
        self
    }

    /// Lets the user switch to and from percent by typing `%`.
    pub fn percent(mut self, percent: &'a mut bool) -> Self {
        self.percent = Some(percent);
        self
    }

    pub fn range(mut self, min: f64, max: f64) -> Self {
        (self.min, self.max) = (min, max);
        self
    }

    pub fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    pub fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = decimals;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn show(self, ui: &mut Ui, id: Id) -> Response {
        let c = colors(ui);
        let unit = if self.percent.as_ref().is_some_and(|p| **p) { "%" } else { self.unit };
        let unit_galley = ui.painter().layout_no_wrap(unit.into(), Type::Small.font(), c.ink_3);
        let unit_width = if unit.is_empty() { 0.0 } else { unit_galley.size().x + 5.0 };
        let shown = expr::format(*self.value, self.decimals);

        let editing: Option<Edit> = ui.data(|d| d.get_temp(id));
        let had_focus = ui.memory(|m| m.has_focus(id));
        // Kept in the frame after the focus went elsewhere, in which it is handed over below.
        let mut edit = editing.unwrap_or(Edit { text: shown.clone(), invalid: false });

        // Steps must be taken before the text field sees the arrows.
        let steps = if had_focus { take_steps(ui) } else { 0.0 };

        let background = ui.painter().add(egui::Shape::Noop);
        let mut response = ui.add(
            TextEdit::singleline(&mut edit.text)
                .id(id)
                .font(egui::FontSelection::from(Type::Value.font()))
                .text_color(if edit.invalid { c.danger } else { c.ink })
                .frame(egui::Frame::new().inner_margin(Margin {
                    left: 8,
                    right: 8 + unit_width as i8,
                    top: 0,
                    bottom: 0,
                }))
                .align(Align2::RIGHT_CENTER)
                .desired_width(self.width - 16.0 - unit_width)
                .min_size(vec2(self.width, CONTROL_HEIGHT)),
        );
        let rect = response.rect;
        let mut changed = false;

        // Scrubbing: an overlay that takes drags while the field is not being edited, and passes clicks on as focus.
        if !response.has_focus() {
            let drag = ui.interact(rect, id.with("scrub"), Sense::click_and_drag() - Sense::FOCUSABLE);
            if drag.hovered() || drag.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            if drag.clicked() {
                response.request_focus();
            }
            if drag.dragged() {
                let start = if drag.drag_started() {
                    *self.value
                } else {
                    ui.data(|d| d.get_temp(id.with("start"))).unwrap_or(*self.value)
                };
                ui.data_mut(|d| d.insert_temp(id.with("start"), start));
                let moved = drag.total_drag_delta().map_or(0.0, |d| d.x as f64);
                let speed = step_scale(ui.input(|i| i.modifiers));
                let value = (start + (moved / 6.0).round() * self.step * speed).clamp(self.min, self.max);
                changed |= value != *self.value;
                *self.value = value;
                edit.invalid = false;
            }
            response = response.union(drag);
        }

        if response.gained_focus() {
            select_all(ui, id, &edit.text);
        }
        if response.changed() {
            edit.invalid = expr::evaluate(&edit.text).is_none();
        }
        if steps != 0.0 {
            let base = expr::evaluate(&edit.text).map_or(*self.value, |q| q.value);
            *self.value = (base + steps * self.step).clamp(self.min, self.max);
            edit = Edit { text: expr::format(*self.value, self.decimals), invalid: false };
            select_all(ui, id, &edit.text);
            changed = true;
        }
        if response.lost_focus() {
            let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
            if let Some(quantity) = expr::evaluate(&edit.text).filter(|_| !cancelled && edit.text != shown) {
                *self.value = quantity.value.clamp(self.min, self.max);
                if let Some(percent) = self.percent {
                    // A bare number keeps the current unit; `%` or a length unit switches it.
                    let has_unit = edit.text.contains(|c: char| c.is_alphabetic());
                    *percent = quantity.percent || (*percent && !has_unit);
                }
                changed = true;
            }
            ui.data_mut(|d| d.remove::<Edit>(id));
        } else if response.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, edit.clone()));
        } else {
            // It was not on the screen when the focus went.
            ui.data_mut(|d| d.remove::<Edit>(id));
        }

        let stroke = match (edit.invalid, response.has_focus(), response.hovered()) {
            (true, ..) => Stroke::new(1.5, c.danger),
            (_, true, _) => Stroke::new(if focus_visible(ui.ctx()) { 2.0 } else { 1.5 }, c.accent),
            (.., true) => Stroke::new(1.0, c.ink_3),
            _ => Stroke::new(1.0, c.outline),
        };
        let shape = egui::epaint::RectShape::new(rect, RADIUS, c.raised, stroke, StrokeKind::Inside);
        ui.painter().set(background, shape);
        let at = rect.right_center() - vec2(8.0 + unit_galley.size().x, unit_galley.size().y / 2.0 - 0.5);
        ui.painter().galley(at, unit_galley, c.ink_3);

        let (value, name, enabled) = (*self.value, self.name, ui.is_enabled());
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_role(Role::SpinButton);
            node.set_label(name);
            node.set_numeric_value(value);
            if self.min.is_finite() {
                node.set_min_numeric_value(self.min);
            }
            if self.max.is_finite() {
                node.set_max_numeric_value(self.max);
            }
        });
        ui.ctx().register_widget_info(id, || WidgetInfo {
            label: Some(name.into()),
            ..WidgetInfo::drag_value(enabled, value)
        });
        // Keystrokes are not changes yet, so replace the text field's flag with ours.
        response.flags.set(egui::response::Flags::CHANGED, changed);
        response
    }
}

fn step_scale(modifiers: Modifiers) -> f64 {
    match (modifiers.shift, modifiers.alt) {
        (true, _) => 10.0,
        (_, true) => 0.1,
        _ => 1.0,
    }
}

fn take_steps(ui: &Ui) -> f64 {
    ui.input_mut(|i| {
        let scale = step_scale(i.modifiers);
        let mut count = |key| {
            let before = i.events.len();
            i.events.retain(|e| !matches!(e, egui::Event::Key { key: k, pressed: true, .. } if *k == key));
            (before - i.events.len()) as f64
        };
        (count(Key::ArrowUp) - count(Key::ArrowDown)) * scale
    })
}

fn select_all(ui: &Ui, id: Id, text: &str) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let end = CCursor::new(text.chars().count());
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), end)));
    TextEdit::store_state(ui.ctx(), id, state);
}
