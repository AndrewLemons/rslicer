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

/// In all lists of settings one column at the left is for marks: the arrow of what opens, and the dot of what is changed. This
/// is its middle.
const MARK: f32 = space::L;
/// Where all names begin, those of settings as those of what holds them.
const LABEL: f32 = space::XXL;
/// The hover fill reaches so far beyond the values, which line up with what stands above and below the rows.
const END: f32 = space::M;

/// A row of settings. Its value is quiet at rest; see `NumberField::quiet` and `Select::quiet`.
#[must_use]
pub struct SettingRow<'a> {
    id: Id,
    name: &'a str,
    is_changed: bool,
    is_inherited: bool,
    note: &'a str,
    back: &'a str,
    pinned: Option<bool>,
    idle: Option<&'a str>,
    is_explained: bool,
    is_stacked: bool,
    inset: f32,
}

pub struct SettingRowResponse<R> {
    pub inner: R,
    /// All of the row, for a context menu and for scrolling to it.
    pub row: Response,
    /// The name. A click asks where the value is from.
    pub name: Response,
    pub is_reverted: bool,
    /// The pin was clicked.
    pub is_pin_toggled: bool,
}

impl<'a> SettingRow<'a> {
    /// From the left edge of a row to its name, for what stands among rows.
    pub const LABEL: f32 = LABEL;
    /// From there to the middle of an arrow or a dot.
    pub const MARK: f32 = MARK;

    pub fn new(id: Id, name: &'a str) -> Self {
        Self {
            id,
            name,
            is_changed: false,
            is_inherited: false,
            note: "",
            back: "Back to the preset’s value",
            pinned: None,
            idle: None,
            is_explained: false,
            is_stacked: false,
            inset: 0.0,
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

    /// What the arrow does that takes the value back.
    pub fn back(mut self, back: &'a str) -> Self {
        self.back = back;
        self
    }

    /// What the value was or is elsewhere, such as "was 15%" or "print: 2".
    pub fn note(mut self, note: &'a str) -> Self {
        self.note = note;
        self
    }

    /// Whether it is among the pinned settings. Without this there is no pin.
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
        self.inset = END;
        self
    }

    /// The value stands below the name, because both do not fit side by side. See [`SettingRow::height`].
    pub fn stacked(mut self, stacked: bool) -> Self {
        self.is_stacked = stacked;
        self
    }

    pub fn height(ui: &Ui, is_stacked: bool) -> f32 {
        row_height(ui) + if is_stacked { Type::Body.line_height() + space::HAIR } else { 0.0 }
    }

    /// The room for a name and its value side by side in a row of this width.
    pub fn room(width: f32) -> f32 {
        width - LABEL - END
    }

    /// What of a row its name and its value take, from edge to edge.
    pub fn inside(row: Rect) -> Rect {
        Rect::from_min_max(row.min + vec2(LABEL, 0.0), row.max - vec2(END, 0.0))
    }

    /// `value` adds the control, right to left, and gets the ink that values have in this row.
    pub fn show<R>(self, ui: &mut Ui, value: impl FnOnce(&mut Ui, Color32) -> R) -> SettingRowResponse<R> {
        let c = colors(ui);
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), Self::height(ui, self.is_stacked)));
        let mut row = ui.interact(rect, self.id, Sense::click() - Sense::FOCUSABLE);
        let is_hovered = ui.is_enabled() && ui.rect_contains_pointer(rect);
        if is_hovered {
            ui.painter().rect_filled(rect, radius::CONTROL, c.hover);
        }
        let layout = Layout::right_to_left(Align::Center);
        let high = row_height(ui);
        let (first, last) = (rect.with_max_y(rect.top() + high), rect.with_min_y(rect.bottom() - high));
        let least = if self.is_stacked { LABEL } else { rect.width() * 0.3 };
        let place = last.with_max_x(rect.right() - self.inset).with_min_x(rect.left() + least);
        let mut child = ui.new_child(UiBuilder::new().id_salt(self.id).max_rect(place).layout(layout));
        if self.idle.is_some() {
            child.multiply_opacity(0.5);
        }
        let inner = value(&mut child, if self.is_inherited { c.ink_2 } else { c.ink });
        let end = match self.is_stacked {
            true => rect.right() - END,
            false => child.min_rect().left().min(place.right()) - space::M,
        };

        // The name, what is said about it, and the buttons that come with the pointer.
        let rect = first;
        let y = rect.center().y;
        let left = rect.left() + LABEL;
        let has_pin = self.pinned.is_some() && is_hovered;
        let side = size::TARGET - 2.0;
        let revert_id = self.id.with("revert");
        let has_revert = self.is_changed && (is_hovered || ui.memory(|m| m.has_focus(revert_id)));
        let buttons = f32::from(u8::from(has_pin) + u8::from(has_revert)) * side;
        let ink = if self.idle.is_some() { c.ink_3 } else { c.ink };
        let galley = elided(ui, self.name, Type::Body, ink, end - left - buttons);
        // The buttons that come with the pointer take their part of a long name.
        let most = if self.pinned.is_some() { rect.right() - side } else { rect.right() };
        let name_rect = Rect::from_min_max(
            pos2(left - 4.0, rect.top()),
            // The control below keeps its full height.
            pos2(
                (left + galley.size().x + 4.0).min(most),
                rect.bottom().min(last.center().y - size::TARGET / 2.0).max(y),
            ),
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
            paint::dot(ui.painter(), pos2(rect.left() + MARK, y), c.accent);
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
        // While they are not drawn, a long name leaves them no room.
        x = x.min(rect.right() - if buttons > 0.0 { buttons } else { side });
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
            button.on_hover_text(self.back);
        }
        let mut is_pin_toggled = false;
        if let Some(is_pinned) = self.pinned {
            let place = paint::square_at(x, rect, side);
            // No stop for Tab: hundreds of rows would have two. Context menus and commands pin by keyboard.
            let button = ui.interact(place, self.id.with("pin"), Sense::click() - Sense::FOCUSABLE);
            let what = if is_pinned { "Unpin" } else { "Pin" };
            let spoken = format!("{what} {}", self.name);
            button.widget_info(|| WidgetInfo::selected(Role::Button, true, is_pinned, &spoken));
            if has_pin {
                small_icon(ui, &button, place, if is_pinned { Icon::PinFilled } else { Icon::Pin });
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
    tips: &'a [String],
    changed: usize,
    force: Option<bool>,
    tracks: Option<DialTracks>,
}

pub struct DialResponse<R> {
    /// The choice that was made, if it is another one than before.
    pub picked: Option<usize>,
    /// The settings behind it should be as before.
    pub is_reverted: bool,
    /// What the settings below returned, while they are shown.
    pub inner: Option<R>,
    pub header: Response,
}

/// Where the choices of dials stand: in one column of the same width, with thirds of the same width.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DialTracks {
    width: f32,
    /// Below the names, where there is no room beside them.
    is_below: bool,
}

impl DialTracks {
    const PADDING: f32 = 5.0;

    /// For dials with these names and choices, in the width that is left.
    pub fn of<'a>(ui: &Ui, dials: impl IntoIterator<Item = (&'a str, &'a [&'a str])>) -> Self {
        let width = |text: &str, style| paint::text(ui, text, style).size().x;
        let (mut name, mut third) = (0.0_f32, 0.0_f32);
        for (title, choices) in dials {
            name = name.max(width(title, Type::Strong));
            let widest = choices.iter().map(|text| width(text, Type::Heading)).fold(0.0, f32::max);
            third = third.max(widest + 2.0 * Self::PADDING);
        }
        let room = ui.available_width() - LABEL - END;
        let needed = 3.0 * third + 4.0;
        let beside = room - name - DialRow::MARKS;
        let is_below = needed > beside;
        let width = if is_below { room } else { (room * 0.64).clamp(needed, beside.clamp(needed, 280.0)) };
        Self { width, is_below }
    }
}

impl<'a> DialRow<'a> {
    /// The buttons that come with a row.
    const SIDE: f32 = size::TARGET - 2.0;
    /// Between a name and the choices beside it: the dot, in whose place comes the arrow that takes a change back.
    const MARKS: f32 = Self::SIDE + space::HAIR;

    pub fn new(id: Id, name: &'a str, choices: &'a [&'a str]) -> Self {
        Self { id, name, choices, tips: &[], changed: 0, force: None, tracks: None }
    }

    /// What each choice does, for the hover.
    pub fn tips(mut self, tips: &'a [String]) -> Self {
        self.tips = tips;
        self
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

    /// The same for all dials that stand together.
    pub fn tracks(mut self, tracks: DialTracks) -> Self {
        self.tracks = Some(tracks);
        self
    }

    /// `chosen` is `None` when the settings match no choice: the dial says *Custom*, and none is raised. `settings` adds the
    /// rows below.
    pub fn show<R>(
        self,
        ui: &mut Ui,
        chosen: Option<usize>,
        settings: impl FnOnce(&mut Ui) -> R,
    ) -> DialResponse<R> {
        const CUSTOM: &str = "Custom";
        let c = colors(ui);
        let mut open = self.force.unwrap_or_else(|| ui.data(|d| d.get_temp(self.id)).unwrap_or(false));
        let height = row_height(ui) + space::XS;
        let tracks = self.tracks.unwrap_or_else(|| DialTracks::of(ui, [(self.name, self.choices)]));
        let lines = if tracks.is_below { 2.0 } else { 1.0 };
        let (_, all) = ui.allocate_space(vec2(ui.available_width(), lines * height));
        let rect = all.with_max_y(all.top() + height);
        let right = rect.right() - END;
        let track = Rect::from_min_size(
            pos2(right - tracks.width, all.bottom() - (height + row_height(ui)) / 2.0),
            vec2(tracks.width, row_height(ui)),
        );

        let end = if tracks.is_below { rect.right() } else { track.left() - space::HAIR };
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
        let is_custom = chosen.is_none();
        header.widget_info(|| WidgetInfo::labeled(Role::Button, true, self.name));
        ui.ctx().accesskit_node_builder(self.id, |node| {
            node.set_expanded(open);
            let state = is_custom.then(|| CUSTOM.to_owned());
            let changed = (self.changed > 0).then(|| format!("{} changed", self.changed));
            let told: Vec<String> = state.into_iter().chain(changed).collect();
            if !told.is_empty() {
                node.set_description(told.join(", "));
            }
        });
        if header.hovered() {
            ui.painter().rect_filled(place, radius::CONTROL, c.hover);
        }
        disclosure(ui, self.id, rect.left() + MARK, rect.center().y, open);

        let start = rect.left() + LABEL;
        let revert_id = self.id.with("revert");
        let has_revert = self.changed > 0;
        let is_revert_shown = has_revert
            && (is_custom || ui.rect_contains_pointer(all) || ui.memory(|m| m.has_focus(revert_id)));
        // *Custom* stands beside the name, or below it where the choices are beside it.
        let is_two = is_custom && !tracks.is_below;
        let y = rect.center().y - if is_two { space::M } else { 0.0 };
        let name = elided(ui, self.name, Type::Strong, c.ink, place.right() - start);
        let mut x = paint::put(ui.painter(), name, pos2(start, y), c.ink);
        let mut dot = pos2(place.right() - Self::SIDE / 2.0, y);
        if is_custom {
            let custom = paint::text(ui, CUSTOM, Type::Small);
            let shift = paint::base_shift(Type::Strong, Type::Small);
            let at =
                if is_two { pos2(start, y + space::L + space::XS) } else { pos2(x + space::S, y + shift) };
            dot.y = at.y;
            x = paint::put(ui.painter(), custom, at, c.ink_2);
        }
        if is_custom || tracks.is_below {
            dot.x = x + space::XS + size::DOT / 2.0;
            x = dot.x + size::DOT / 2.0;
        }
        // The arrow takes the place of the dot where that has one.
        if has_revert && (is_custom || tracks.is_below || !is_revert_shown) {
            paint::dot(ui.painter(), dot, c.accent);
        }
        focus_ring(ui, &header, place);
        let mut is_reverted = false;
        if has_revert {
            let left = if tracks.is_below { x + space::HAIR } else { place.right() - Self::SIDE };
            let place = paint::square_at(left, rect, Self::SIDE);
            let button = ui.interact(place, revert_id, Sense::click());
            let spoken = format!("Reset {}", self.name);
            button.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
            if is_revert_shown {
                small_icon(ui, &button, place, Icon::Undo2);
            }
            is_reverted = button.clicked();
            focus_ring(ui, &button, place);
            button.on_hover_text("Back to the preset’s values");
        }

        let mut items: Vec<Segment> = self.choices.iter().map(|text| Segment::new(text)).collect();
        for (item, tip) in items.iter_mut().zip(self.tips) {
            item.tip = tip;
        }
        let mut child = ui.new_child(UiBuilder::new().id_salt(self.id).max_rect(track));
        let segments = Segments::new(self.id.with("choices"), self.name, &items).width(track.width());
        let picked = segments.small(DialTracks::PADDING).show(&mut child, chosen);

        let inner = disclosed(ui, self.id, open, |ui| {
            // Their names begin where that of the dial does.
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(space::HAIR);
            let inner = settings(ui);
            ui.add_space(space::XS);
            inner
        });
        DialResponse { picked, is_reverted, inner, header }
    }
}
