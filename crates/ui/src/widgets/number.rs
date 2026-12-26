use egui::{
    Align2, CursorIcon, Id, Key, Margin, Modifiers, Response, Role, Sense, TextEdit, Ui, WidgetInfo, vec2,
};

use super::paint::{self, Look};
use crate::expr;
use crate::theme::{Type, colors, row_height, size};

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
    look: Look,
    ink: Option<egui::Color32>,
    zero: &'a str,
    word: &'a str,
    is_length: bool,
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
            look: Look::Well,
            ink: None,
            zero: "",
            word: "",
            is_length: false,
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

    /// For rows of settings: no outline at rest, and only as wide as the number, up to `width`.
    pub fn quiet(mut self) -> Self {
        self.look = Look::Quiet;
        self
    }

    /// Another ink than the usual one, such as the secondary one for an inherited value.
    pub fn ink(mut self, ink: egui::Color32) -> Self {
        self.ink = Some(ink);
        self
    }

    /// A word for 0, such as "Off".
    pub fn zero(mut self, zero: &'a str) -> Self {
        self.zero = zero;
        self
    }

    /// What the number stands for now, if it is more than a number, such as "Automatic". The number shows while it is typed.
    pub fn word(mut self, word: &'a str) -> Self {
        self.word = word;
        self
    }

    /// Millimeters: fractions of one have two digits.
    pub fn length(mut self, is_length: bool) -> Self {
        self.is_length = is_length;
        self
    }

    fn text(&self) -> String {
        let is_length = self.is_length && self.percent.as_ref().is_none_or(|percent| !**percent);
        let text = if is_length { expr::shown_length } else { expr::shown };
        text(*self.value, self.decimals)
    }

    pub fn show(self, ui: &mut Ui, id: Id) -> Response {
        let c = colors(ui);
        let had_focus = ui.memory(|m| m.has_focus(id));
        let word = if *self.value == 0.0 && !self.zero.is_empty() { self.zero } else { self.word };
        // Words are not for typing in, except where a field has always begun with one.
        let is_word = !word.is_empty() && (!had_focus || word == self.zero);
        let unit = match &self.percent {
            Some(percent) if **percent => "%",
            _ if is_word && !had_focus => "",
            _ => self.unit,
        };
        let unit_galley = paint::text(ui, unit, Type::Caption);
        let unit_width = match unit {
            "" => 0.0,
            // These belong to the number.
            "%" | "°" => unit_galley.size().x + 1.0,
            _ => unit_galley.size().x + 4.0,
        };
        let shown = if is_word { word.to_owned() } else { self.text() };

        let editing: Option<Edit> = ui.data(|d| d.get_temp(id));
        // Kept in the frame after the focus went elsewhere, in which it is handed over below.
        let mut edit = editing.unwrap_or(Edit { text: shown.clone(), invalid: false });

        let is_quiet = self.look == Look::Quiet;
        let style = if is_quiet { Type::ValueStrong } else { Type::Value };
        let (width, height) = if is_quiet {
            let text = paint::text(ui, &edit.text, style).size().x;
            ((text + unit_width + 20.0).max(48.0).min(self.width), size::TARGET)
        } else {
            (self.width, row_height(ui))
        };

        // Steps must be taken before the text field sees the arrows.
        let steps = if had_focus { take_steps(ui) } else { 0.0 };

        let background = ui.painter().add(egui::Shape::Noop);
        let mut response = ui.add(
            TextEdit::singleline(&mut edit.text)
                .id(id)
                .font(egui::FontSelection::from(style.font()))
                .text_color(if edit.invalid { c.danger } else { self.ink.unwrap_or(c.ink) })
                .frame(egui::Frame::new().inner_margin(Margin {
                    left: 8,
                    right: 8 + unit_width as i8,
                    top: 0,
                    bottom: 0,
                }))
                .align(Align2::RIGHT_CENTER)
                .desired_width(width - 16.0 - unit_width)
                .min_size(vec2(width, height)),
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
            edit = Edit { text: self.text(), invalid: false };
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

        let shape = paint::field(ui, rect, self.look, &response, edit.invalid);
        ui.painter().set(background, shape);
        let shift = paint::base_shift(style, Type::Caption);
        paint::put_right(ui.painter(), unit_galley, rect.right_center() + vec2(-8.0, shift), c.ink_2);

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
