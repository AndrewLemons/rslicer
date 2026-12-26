//! Rows of settings: label left, value right, and what can be said about both.

use egui::{
    Align, Color32, CursorIcon, Id, Key, Layout, Rect, Response, Role, Sense, Stroke, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};

use super::paint::{self, elided};
use super::structure::{disclosed, disclosure};
use super::toggle::{Segment, Segments};
use crate::Icon;
use crate::theme::{Type, colors, focus_ring, radius, row_height, size, space};

/// Where labels begin: the dot of what is changed has its place before them.
const LABEL: f32 = space::L;

/// A row of settings. Its value is quiet at rest; see `NumberField::quiet` and `Select::quiet`.
#[must_use]
pub struct SettingRow<'a> {
    id: Id,
    name: &'a str,
    is_changed: bool,
    is_inherited: bool,
    note: &'a str,
    pinned: Option<bool>,
    idle: Option<&'a str>,
    is_explained: bool,
    inset: f32,
}

pub struct SettingRowResponse<R> {
    pub inner: R,
    /// All of the row, for a context menu and for scrolling to it.
    pub row: Response,
    /// The name. A click asks where the value is from.
    pub name: Response,
    pub is_reverted: bool,
    /// The star was clicked.
    pub is_pin_toggled: bool,
}

impl<'a> SettingRow<'a> {
    pub fn new(id: Id, name: &'a str) -> Self {
        Self {
            id,
            name,
            is_changed: false,
            is_inherited: false,
            note: "",
            pinned: None,
            idle: None,
            is_explained: false,
            inset: space::XS,
        }
    }

    /// Differs from the preset, or is an object's own: a dot before the name, and a way back.
    pub fn changed(mut self, changed: bool) -> Self {
        self.is_changed = changed;
        self
    }

    /// The value comes from the print and not from the object being edited: it is drawn in the secondary ink.
    pub fn inherited(mut self, inherited: bool) -> Self {
        self.is_inherited = inherited;
        self
    }

    /// What the value was or is elsewhere, such as "was 15%" or "print: 2".
    pub fn note(mut self, note: &'a str) -> Self {
        self.note = note;
        self
    }

    /// Whether it is among the pinned settings. Without this there is no star.
    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = Some(pinned);
        self
    }

    /// Why it does nothing right now. The row is dimmed but stays where it is, and can still be changed.
    pub fn idle(mut self, reason: Option<&'a str>) -> Self {
        self.idle = reason;
        self
    }

    /// The caller explains the row on hover, and says there why it is idle.
    pub fn explained(mut self) -> Self {
        self.is_explained = true;
        self
    }

    /// For a control without a padding of its own, such as a switch, so that it ends where the other values do.
    pub fn padded(mut self) -> Self {
        self.inset = space::L;
        self
    }

    /// `value` adds the control, right to left, and gets the ink that values have in this row.
    pub fn show<R>(self, ui: &mut Ui, value: impl FnOnce(&mut Ui, Color32) -> R) -> SettingRowResponse<R> {
        let c = colors(ui);
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), row_height(ui)));
        let mut row = ui.interact(rect, self.id, Sense::click() - Sense::FOCUSABLE);
        let is_hovered = ui.is_enabled() && ui.rect_contains_pointer(rect);
        if is_hovered {
            ui.painter().rect_filled(rect, radius::CONTROL, c.hover);
        }
        let layout = Layout::right_to_left(Align::Center);
        let place = rect.with_max_x(rect.right() - self.inset).with_min_x(rect.left() + rect.width() * 0.3);
        let mut child = ui.new_child(UiBuilder::new().id_salt(self.id).max_rect(place).layout(layout));
        if self.idle.is_some() {
            child.multiply_opacity(0.5);
        }
        let inner = value(&mut child, if self.is_inherited { c.ink_2 } else { c.ink });
        let end = child.min_rect().left().min(place.right()) - space::M;

        // The name, what is said about it, and the buttons that come with the pointer.
        let y = rect.center().y;
        let left = rect.left() + LABEL;
        let has_star = self.pinned.is_some() && is_hovered;
        let side = size::TARGET - 2.0;
        let revert_id = self.id.with("revert");
        let has_revert = self.is_changed && (is_hovered || ui.memory(|m| m.has_focus(revert_id)));
        let buttons = f32::from(u8::from(has_star) + u8::from(has_revert)) * side;
        let ink = if self.idle.is_some() { c.ink_3 } else { c.ink };
        let galley = elided(ui, self.name, Type::Body, ink, end - left - buttons);
        let name_rect = Rect::from_min_max(
            pos2(left - 4.0, rect.top()),
            pos2(left + galley.size().x + 4.0, rect.bottom()),
        );
        let mut name = ui.interact(name_rect, self.id.with("name"), Sense::click() - Sense::FOCUSABLE);
        let spoken = format!("About {}", self.name);
        name.widget_info(|| WidgetInfo::labeled(Role::Link, true, &spoken));
        if name.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            let line = y + galley.size().y / 2.0 - 1.0;
            ui.painter().hline(left..=left + galley.size().x, line, Stroke::new(1.0, c.ink_3));
        }
        if self.is_changed {
            paint::dot(ui.painter(), pos2(rect.left() + 5.0, y), c.accent);
        }
        let mut x = paint::put(ui.painter(), galley, pos2(left, y), ink) + space::S;
        if !self.note.is_empty() {
            let note = paint::text(ui, self.note, Type::Caption);
            // Without room for all of it, it would only be a riddle.
            if x + note.size().x + buttons <= end {
                let at = pos2(x + 2.0, y + paint::base_shift(Type::Body, Type::Caption));
                x = paint::put(ui.painter(), note, at, c.ink_3) + space::XS;
            }
        }
        let mut is_reverted = false;
        if self.is_changed {
            let place = paint::square_at(x, rect, side);
            let button = ui.interact(place, revert_id, Sense::click());
            let spoken = format!("Reset {}", self.name);
            button.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
            if has_revert {
                small_icon(ui, &button, place, Icon::Undo2);
                x += side;
            }
            is_reverted = button.clicked();
            focus_ring(ui, &button, place);
            button.on_hover_text("Back to the preset's value");
        }
        let mut is_pin_toggled = false;
        if let Some(is_pinned) = self.pinned {
            let place = paint::square_at(x, rect, side);
            // No stop for Tab: hundreds of rows would have two. Context menus and commands pin by keyboard.
            let button = ui.interact(place, self.id.with("pin"), Sense::click() - Sense::FOCUSABLE);
            let what = if is_pinned { "Unpin" } else { "Pin" };
            let spoken = format!("{what} {}", self.name);
            button.widget_info(|| WidgetInfo::selected(Role::Button, true, is_pinned, &spoken));
            if has_star {
                small_icon(ui, &button, place, if is_pinned { Icon::StarFilled } else { Icon::Star });
            }
            is_pin_toggled = button.clicked();
            button.on_hover_text(if is_pinned { "Unpin" } else { "Pin to the top of Essentials" });
        }
        if let Some(reason) = self.idle {
            if !self.is_explained {
                row = row.on_hover_text(reason);
                name = name.on_hover_text(reason);
            }
            ui.ctx().accesskit_node_builder(name.id, |node| node.set_description(reason));
        }
        SettingRowResponse { inner, row, name, is_reverted, is_pin_toggled }
    }
}

fn small_icon(ui: &Ui, response: &Response, place: Rect, icon: Icon) {
    let c = colors(ui);
    if response.hovered() {
        ui.painter().rect_filled(place, radius::MARK, c.press);
    }
    let ink = if response.hovered() { c.ink } else { c.ink_2 };
    icon.paint(ui.painter(), place.center(), size::ICON_SMALL, ink);
}

/// An outcome to choose, that opens into the settings behind it.
#[must_use]
pub struct DialRow<'a> {
    id: Id,
    name: &'a str,
    choices: &'a [&'a str],
    changed: usize,
    force: Option<bool>,
}

pub struct DialResponse<R> {
    /// The choice that was made, if it is another one than before.
    pub picked: Option<usize>,
    /// What the settings below returned, while they are shown.
    pub inner: Option<R>,
    pub header: Response,
}

impl<'a> DialRow<'a> {
    pub fn new(id: Id, name: &'a str, choices: &'a [&'a str]) -> Self {
        Self { id, name, choices, changed: 0, force: None }
    }

    /// How many of the settings behind it are changed.
    pub fn changed(mut self, count: usize) -> Self {
        self.changed = count;
        self
    }

    /// Overrides the remembered state, for "show me".
    pub fn force(mut self, open: Option<bool>) -> Self {
        self.force = open;
        self
    }

    /// `chosen` is `None` when the settings match no choice, which shows as *Custom*. `settings` adds the rows below.
    pub fn show<R>(
        self,
        ui: &mut Ui,
        chosen: Option<usize>,
        settings: impl FnOnce(&mut Ui) -> R,
    ) -> DialResponse<R> {
        const NAME: f32 = 24.0;
        let c = colors(ui);
        let mut open = self.force.unwrap_or_else(|| ui.data(|d| d.get_temp(self.id)).unwrap_or(false));
        let height = row_height(ui) + space::XS;

        // The same width for all, so that the tracks of several dials line up.
        let mut items: Vec<Segment> = self.choices.iter().map(|text| Segment::new(text)).collect();
        let room = ui.available_width();
        let mut width = (room * 0.58).clamp(160.0, 260.0);
        let mut tight = 7.0;
        if chosen.is_none() {
            items.push(Segment::new("Custom"));
            (width, tight) = (width + 26.0, 3.0);
        }
        // What the texts need. Below the name where they do not fit beside it.
        let texts = items.iter().map(|item| paint::text(ui, item.text, Type::Heading).size().x + 6.0);
        let needed = texts.sum::<f32>() + 4.0;
        let name = paint::text(ui, self.name, Type::Strong).size().x;
        let dot = if self.changed > 0 { size::DOT + 5.0 } else { 0.0 };
        let beside = room - NAME - name - dot - space::S - space::M;
        let is_below = needed > beside;
        width = if is_below { room - NAME - space::M } else { width.max(needed).min(beside) };
        let needed = if is_below { height * 2.0 } else { height };
        let (_, all) = ui.allocate_space(vec2(room, needed));
        let rect = all.with_max_y(all.top() + height);
        let y = rect.center().y;
        let right = rect.right() - space::M;
        let track = Rect::from_min_max(
            pos2(right - width, all.bottom() - height / 2.0 - row_height(ui) / 2.0),
            pos2(right, all.bottom() - height / 2.0 + row_height(ui) / 2.0),
        );

        let end = if is_below { rect.right() } else { track.left() - space::XS };
        let place = rect.with_max_x(end);
        let header = ui.interact(place, self.id, Sense::click());
        if header.clicked() {
            open = !open;
        }
        if header.has_focus() {
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft) {
                    open = false;
                } else if i.consume_key(egui::Modifiers::NONE, Key::ArrowRight) {
                    open = true;
                }
            });
        }
        ui.data_mut(|d| d.insert_temp(self.id, open));
        header.widget_info(|| WidgetInfo::labeled(Role::Button, true, self.name));
        ui.ctx().accesskit_node_builder(self.id, |node| {
            node.set_expanded(open);
            if self.changed > 0 {
                node.set_description(format!("{} changed", self.changed));
            }
        });
        if header.hovered() {
            ui.painter().rect_filled(place, radius::CONTROL, c.hover);
        }
        disclosure(ui, self.id, rect.left() + 13.0, y, open);
        let galley = elided(ui, self.name, Type::Strong, c.ink, place.width() - NAME);
        let end = paint::put(ui.painter(), galley, pos2(rect.left() + NAME, y), c.ink);
        if self.changed > 0 {
            paint::dot(ui.painter(), pos2(end + 5.0 + size::DOT / 2.0, y), c.accent);
        }
        focus_ring(ui, &header, place);

        let mut child = ui.new_child(UiBuilder::new().id_salt(self.id).max_rect(track));
        let segments = Segments::new(self.id.with("choices"), self.name, &items).width(track.width());
        let picked = segments
            .small(tight)
            .show(&mut child, chosen.or(Some(self.choices.len())))
            .filter(|picked| *picked < self.choices.len());

        let inner = disclosed(ui, self.id, open, |ui| {
            let top = ui.cursor().top();
            let inside = ui.available_rect_before_wrap();
            let inside = inside.with_min_x(inside.left() + space::XL);
            let mut child = ui.new_child(UiBuilder::new().max_rect(inside));
            child.spacing_mut().item_spacing.y = 0.0;
            let inner = settings(&mut child);
            let used = child.min_rect();
            ui.allocate_rect(used, Sense::hover());
            let line = top + 2.0..=used.bottom() - 2.0;
            ui.painter().vline(rect.left() + 13.0, line, Stroke::new(1.0, c.line));
            ui.add_space(space::XS);
            inner
        });
        DialResponse { picked, inner, header }
    }
}
