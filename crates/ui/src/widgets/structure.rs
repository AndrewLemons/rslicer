use egui::{
    Color32, CursorIcon, Id, InnerResponse, Key, Rect, Response, Role, Sense, Stroke, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};

use super::paint::{self, elided};
use crate::Icon;
use crate::theme::{COMPACT_HEIGHT, Type, colors, focus_ring, motion, radius, row_height, size, space};

/// A full-width hairline.
pub fn hairline(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, colors(ui).line);
}

/// A collapsible block with a heading. Left/Right close and open it.
#[must_use]
pub struct Section<'a> {
    title: &'a str,
    id: Id,
    detail: &'a str,
    default_open: bool,
    force: Option<bool>,
}

impl<'a> Section<'a> {
    pub fn new(title: &'a str, id: Id) -> Self {
        Self { title, id, detail: "", default_open: true, force: None }
    }

    /// Small text at the right end of the heading, such as a count of changes.
    pub fn detail(mut self, detail: &'a str) -> Self {
        self.detail = detail;
        self
    }

    pub fn default_open(mut self, open: bool) -> Self {
        self.default_open = open;
        self
    }

    /// Overrides the remembered state, for "show me".
    pub fn force(mut self, open: Option<bool>) -> Self {
        self.force = open;
        self
    }

    pub fn show<R>(self, ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>> {
        let c = colors(ui);
        let mut open =
            self.force.unwrap_or_else(|| ui.data(|d| d.get_temp(self.id)).unwrap_or(self.default_open));
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), row_height(ui)));
        let response = ui.interact(rect, self.id, Sense::click());
        if response.clicked() {
            open = !open;
        }
        if response.has_focus() {
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft) {
                    open = false;
                } else if i.consume_key(egui::Modifiers::NONE, Key::ArrowRight) {
                    open = true;
                }
            });
        }
        ui.data_mut(|d| d.insert_temp(self.id, open));
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, self.title));
        ui.ctx().accesskit_node_builder(self.id, |node| node.set_expanded(open));
        if ui.is_rect_visible(rect) {
            if response.hovered() {
                ui.painter().rect_filled(rect, radius::CONTROL, c.hover);
            }
            disclosure(ui, self.id, rect.left() + 10.0, rect.center().y, open);
            let detail = paint::text(ui, self.detail, Type::Caption);
            let right = paint::put_right(ui.painter(), detail, rect.right_center() - vec2(8.0, 0.0), c.ink_3);
            let left = rect.left() + 22.0;
            let galley = elided(ui, self.title, Type::Heading, c.ink_2, right - 8.0 - left);
            paint::put(ui.painter(), galley, pos2(left, rect.center().y), c.ink_2);
            focus_ring(ui, &response, rect);
        }
        let inner = disclosed(ui, self.id, open, body);
        InnerResponse::new(inner, response)
    }
}

/// The arrow of what opens and closes. It turns.
pub(super) fn disclosure(ui: &Ui, id: Id, x: f32, y: f32, open: bool) {
    let t = motion::toggled(ui.ctx(), id.with("arrow"), open, motion::PANEL);
    Icon::ChevronRight.paint_turned(
        ui.painter(),
        pos2(x, y),
        size::ICON_SMALL,
        colors(ui).ink_3,
        t * std::f32::consts::FRAC_PI_2,
    );
}

/// Shows `body` while open, and lets it grow and shrink on the way.
pub fn disclosed<R>(ui: &mut Ui, id: Id, open: bool, body: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let id = id.with("body");
    let t = motion::toggled(ui.ctx(), id, open, motion::PANEL);
    if t <= 0.0 {
        return None;
    }
    let known: Option<f32> = ui.data(|d| d.get_temp(id));
    let (t, known) = match known {
        Some(height) if t < 1.0 => (t, height),
        // How high it is, is known after the first time.
        _ => (1.0, 0.0),
    };
    let outer = ui.available_rect_before_wrap();
    let mut child = ui.new_child(UiBuilder::new().max_rect(outer));
    if t < 1.0 {
        let visible = Rect::from_min_size(outer.min, vec2(outer.width(), known * t)).expand2(vec2(8.0, 0.0));
        child.set_clip_rect(ui.clip_rect().intersect(visible));
    }
    let inner = body(&mut child);
    let content = child.min_rect();
    ui.data_mut(|d| d.insert_temp(id, content.height()));
    ui.allocate_rect(
        Rect::from_min_size(content.min, vec2(content.width(), content.height() * t)),
        Sense::hover(),
    );
    Some(inner)
}

/// A row of a tree or list.
#[must_use]
pub struct TreeRow<'a> {
    id: Id,
    text: &'a str,
    depth: usize,
    expanded: Option<bool>,
    selected: bool,
    icon: Option<(Icon, Color32)>,
    detail: &'a str,
    muted: bool,
    trailing: f32,
    flat: bool,
    is_stop: bool,
}

pub struct TreeRowResponse {
    pub row: Response,
    /// The chevron was used, or Left/Right pressed on the focused row.
    pub toggled: bool,
    /// Space at the right end reserved with [`TreeRow::trailing`].
    pub trailing: Rect,
}

impl<'a> TreeRow<'a> {
    pub fn new(id: Id, text: &'a str) -> Self {
        Self {
            id,
            text,
            depth: 0,
            expanded: None,
            selected: false,
            icon: None,
            detail: "",
            muted: false,
            trailing: 0.0,
            flat: false,
            is_stop: true,
        }
    }

    pub fn depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }

    /// `Some` makes the row a branch.
    pub fn expanded(mut self, expanded: Option<bool>) -> Self {
        self.expanded = expanded;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn icon(mut self, icon: Icon, color: Color32) -> Self {
        self.icon = Some((icon, color));
        self
    }

    pub fn detail(mut self, detail: &'a str) -> Self {
        self.detail = detail;
        self
    }

    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Reserves room for buttons at the right end.
    pub fn trailing(mut self, width: f32) -> Self {
        self.trailing = width;
        self
    }

    /// Whether Tab stops here. In a long list it does at one row, from which the arrows lead to the others.
    pub fn tab_stop(mut self, is_stop: bool) -> Self {
        self.is_stop = is_stop;
        self
    }

    /// For lists without branches: no room for the chevron.
    pub fn flat(mut self) -> Self {
        self.flat = true;
        self
    }

    pub fn show(self, ui: &mut Ui) -> TreeRowResponse {
        let c = colors(ui);
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), row_height(ui)));
        let sense = Sense::click_and_drag();
        let row = ui.interact(rect, self.id, if self.is_stop { sense } else { sense - Sense::FOCUSABLE });
        let text = crate::line(self.text);
        row.widget_info(|| WidgetInfo::selected(Role::TreeItem, ui.is_enabled(), self.selected, &*text));
        ui.ctx().accesskit_node_builder(self.id, |node| {
            node.set_level(self.depth + 1);
            if let Some(expanded) = self.expanded {
                node.set_expanded(expanded);
            }
        });
        let trailing = Rect::from_min_max(
            pos2(rect.right() - self.trailing - space::S, rect.top()),
            rect.max - vec2(space::S, 0.0),
        );
        let mut toggled = false;
        let fill = match (self.selected, row.hovered()) {
            (true, _) => c.accent_soft,
            (_, true) => c.hover,
            _ => Color32::TRANSPARENT,
        };
        ui.painter().rect_filled(rect, radius::CONTROL, fill);
        let mut x = rect.left() + 4.0 + self.depth as f32 * 14.0;
        if let Some(expanded) = self.expanded {
            let hit = Rect::from_center_size(pos2(x + 8.0, rect.center().y), vec2(18.0, COMPACT_HEIGHT));
            let chevron = ui.interact(hit, self.id.with("chevron"), Sense::click() - Sense::FOCUSABLE);
            if chevron.hovered() {
                ui.painter().circle_filled(hit.center(), 9.0, c.press);
            }
            disclosure(ui, self.id, hit.center().x, hit.center().y, expanded);
            toggled = chevron.clicked();
            if row.has_focus() {
                let key = if expanded { Key::ArrowLeft } else { Key::ArrowRight };
                toggled |= ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
            }
        }
        x += if self.flat { 4.0 } else { 18.0 };
        if let Some((icon, color)) = self.icon {
            let color = if self.selected { c.accent } else { color };
            icon.paint(ui.painter(), pos2(x + 8.0, rect.center().y), size::ICON, color);
            x += size::ICON + space::S;
        }
        let right = trailing.left() - 4.0;
        let mut detail = paint::text(ui, self.detail, Type::Caption);
        // The name comes first: beside a few letters of it, the detail is worth nothing.
        const NAME: f32 = 64.0;
        if right - detail.size().x - 6.0 - x < NAME {
            detail = paint::text(ui, "", Type::Caption);
        }
        let end = paint::put_right(
            ui.painter(),
            detail,
            pos2(right, rect.center().y),
            if self.selected { c.ink_2 } else { c.ink_3 },
        );
        let ink = if self.muted { c.ink_3 } else { c.ink };
        let style = if self.selected { Type::Strong } else { Type::Body };
        let galley = elided(ui, &text, style, ink, end - 6.0 - x);
        paint::put(ui.painter(), galley, pos2(x, rect.center().y), ink);
        focus_ring(ui, &row, rect.shrink(1.0));
        TreeRowResponse { row, toggled, trailing }
    }
}

/// Underlined tabs.
pub fn tabs<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let c = colors(ui);
    let mut changed = false;
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (option, text) in options {
            let selected = option == value;
            let style = if selected { Type::Strong } else { Type::Body };
            let galley = paint::text(ui, text, style);
            let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, 32.0), Sense::click());
            response.widget_info(|| WidgetInfo::selected(Role::Tab, true, selected, text));
            let ink = if selected || response.hovered() { c.ink } else { c.ink_2 };
            paint::put_center(ui.painter(), galley, rect.center(), ink);
            if selected {
                let bar = Rect::from_min_max(
                    pos2(rect.left() + 8.0, rect.bottom() - 2.0),
                    rect.max - vec2(8.0, 0.0),
                );
                ui.painter().rect_filled(bar, 1.0, c.ink);
            }
            focus_ring(ui, &response, rect.shrink(2.0));
            if response.clicked() && !selected {
                *value = *option;
                changed = true;
            }
        }
    });
    let y = row.response.rect.bottom();
    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, c.line));
    changed
}

/// A horizontal divider that resizes what is above it. Up and Down move it while focused.
pub fn splitter(ui: &mut Ui, id: Id, name: &str, height: &mut f32, min: f32, max: f32) -> Response {
    let c = colors(ui);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 7.0));
    let mut response = ui.interact(rect, id, Sense::click_and_drag());
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
    }
    let mut delta = response.drag_delta().y;
    if response.has_focus() {
        ui.input_mut(|i| {
            delta -= i.count_and_consume_key(egui::Modifiers::NONE, Key::ArrowUp) as f32 * 16.0;
            delta += i.count_and_consume_key(egui::Modifiers::NONE, Key::ArrowDown) as f32 * 16.0;
        });
    }
    if delta != 0.0 {
        *height = (*height + delta).clamp(min, max.max(min));
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::slider(true, *height as f64, name));
    ui.ctx().accesskit_node_builder(id, |node| node.set_role(Role::Splitter));
    let active = response.hovered() || response.dragged() || response.has_focus();
    let stroke = if active { Stroke::new(2.0, c.accent) } else { Stroke::new(1.0, c.line) };
    ui.painter().hline(rect.x_range(), rect.center().y, stroke);
    response
}

/// The edge of a panel that makes it wider and narrower: by dragging, or with Left and Right while focused. A double click
/// brings back the usual width.
#[must_use]
pub struct EdgeHandle<'a> {
    pub id: Id,
    pub name: &'a str,
    /// Dragging it to the right makes the panel wider.
    pub is_right_edge: bool,
    pub usual: f32,
    pub range: std::ops::RangeInclusive<f32>,
}

impl EdgeHandle<'_> {
    /// `rect` is where it can be taken hold of. A line shows then, and nothing else ever.
    pub fn show(self, ui: &mut Ui, rect: Rect, width: &mut f32) -> Response {
        const STEP: f32 = 16.0;
        let c = colors(ui);
        let mut response = ui.interact(rect, self.id, Sense::click_and_drag());
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        let before = *width;
        let grows = if self.is_right_edge { 1.0 } else { -1.0 };
        // By how far the pointer went from where it took hold: past the limits it must come back first.
        let start: f32 = if response.drag_started() {
            ui.data_mut(|d| d.insert_temp(self.id, before));
            before
        } else {
            ui.data(|d| d.get_temp(self.id)).unwrap_or(before)
        };
        if let Some(by) = response.total_drag_delta().filter(|_| response.dragged()) {
            *width = start + by.x * grows;
        }
        if response.has_focus() {
            ui.input_mut(|i| {
                *width +=
                    grows * STEP * i.count_and_consume_key(egui::Modifiers::NONE, Key::ArrowRight) as f32;
                *width -=
                    grows * STEP * i.count_and_consume_key(egui::Modifiers::NONE, Key::ArrowLeft) as f32;
            });
        }
        if response.double_clicked() {
            *width = self.usual;
        }
        *width = width.clamp(*self.range.start(), *self.range.end());
        if *width != before {
            response.mark_changed();
        }
        response.widget_info(|| WidgetInfo::slider(true, f64::from(*width), self.name));
        ui.ctx().accesskit_node_builder(self.id, |node| {
            node.set_role(Role::Splitter);
            node.set_min_numeric_value(f64::from(*self.range.start()));
            node.set_max_numeric_value(f64::from(*self.range.end()));
        });
        if response.hovered() || response.dragged() || response.has_focus() {
            let line = Rect::from_center_size(rect.center(), vec2(3.0, (rect.height() - 32.0).max(16.0)));
            ui.painter().rect_filled(line, 1.5, c.accent);
        }
        response
    }
}

/// Runs `add` in a right-to-left strip inside `rect`, for the trailing buttons of a row.
pub(crate) fn right_strip<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(layout));
    child.spacing_mut().item_spacing.x = 2.0;
    add(&mut child)
}

impl TreeRowResponse {
    /// Adds buttons in the reserved space, right to left.
    pub fn buttons<R>(&self, ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
        right_strip(ui, self.trailing, add)
    }
}
