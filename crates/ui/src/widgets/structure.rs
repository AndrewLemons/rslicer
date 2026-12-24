use egui::{
    Align2, Color32, CursorIcon, Id, InnerResponse, Key, Rect, Response, Role, Sense, Stroke, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};

use super::select::elided;
use crate::Icon;
use crate::theme::{COMPACT_HEIGHT, CONTROL_HEIGHT, RADIUS, Type, colors, focus_ring};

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
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), CONTROL_HEIGHT));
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
                ui.painter().rect_filled(rect, RADIUS, c.hover);
            }
            let chevron = if open { Icon::ChevronDown } else { Icon::ChevronRight };
            chevron.paint(ui.painter(), rect.left_center() + vec2(8.0, 0.0), 14.0, c.ink_3);
            let detail = rect.right_center() - vec2(6.0, 0.0);
            let detail = ui.painter().text(
                detail,
                Align2::RIGHT_CENTER,
                crate::line(self.detail),
                Type::Small.font(),
                c.ink_3,
            );
            let galley = elided(ui, self.title, Type::Strong, c.ink, rect.width() - detail.width() - 34.0);
            ui.painter().galley(
                pos2(rect.left() + 19.0, rect.center().y - galley.size().y / 2.0),
                galley,
                c.ink,
            );
            focus_ring(ui, &response, rect);
        }
        let inner = open.then(|| body(ui));
        InnerResponse::new(inner, response)
    }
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

    /// For lists without branches: no room for the chevron.
    pub fn flat(mut self) -> Self {
        self.flat = true;
        self
    }

    pub fn show(self, ui: &mut Ui) -> TreeRowResponse {
        let c = colors(ui);
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), CONTROL_HEIGHT));
        let row = ui.interact(rect, self.id, Sense::click_and_drag());
        let text = crate::line(self.text);
        row.widget_info(|| WidgetInfo::selected(Role::TreeItem, ui.is_enabled(), self.selected, &*text));
        ui.ctx().accesskit_node_builder(self.id, |node| {
            node.set_level(self.depth + 1);
            if let Some(expanded) = self.expanded {
                node.set_expanded(expanded);
            }
        });
        let trailing = Rect::from_min_max(pos2(rect.right() - self.trailing - 2.0, rect.top()), rect.max);
        let mut toggled = false;
        let fill = match (self.selected, row.hovered()) {
            (true, _) => c.accent_soft,
            (_, true) => c.hover,
            _ => Color32::TRANSPARENT,
        };
        ui.painter().rect_filled(rect, RADIUS, fill);
        let mut x = rect.left() + 4.0 + self.depth as f32 * 14.0;
        if let Some(expanded) = self.expanded {
            let hit = Rect::from_center_size(pos2(x + 8.0, rect.center().y), vec2(18.0, COMPACT_HEIGHT));
            let chevron = ui.interact(hit, self.id.with("chevron"), Sense::click() - Sense::FOCUSABLE);
            let icon = if expanded { Icon::ChevronDown } else { Icon::ChevronRight };
            icon.paint(ui.painter(), hit.center(), 14.0, if chevron.hovered() { c.ink } else { c.ink_3 });
            toggled = chevron.clicked();
            if row.has_focus() {
                let key = if expanded { Key::ArrowLeft } else { Key::ArrowRight };
                toggled |= ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
            }
        }
        x += if self.flat { 4.0 } else { 18.0 };
        if let Some((icon, color)) = self.icon {
            icon.paint(ui.painter(), pos2(x + 8.0, rect.center().y), 16.0, color);
            x += 21.0;
        }
        let right = trailing.left() - 4.0;
        let detail = pos2(right, rect.center().y);
        let detail = ui.painter().text(
            detail,
            Align2::RIGHT_CENTER,
            crate::line(self.detail),
            Type::Small.font(),
            c.ink_3,
        );
        let ink = if self.muted { c.ink_3 } else { c.ink };
        let style = if self.selected { Type::Strong } else { Type::Body };
        let galley = elided(ui, &text, style, ink, right - detail.width() - 6.0 - x);
        ui.painter().galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, ink);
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
            let galley = ui.painter().layout_no_wrap((*text).into(), style.font(), Color32::PLACEHOLDER);
            let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, 32.0), Sense::click());
            response.widget_info(|| WidgetInfo::selected(Role::Tab, true, selected, text));
            let ink = if selected || response.hovered() { c.ink } else { c.ink_2 };
            ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
            if selected {
                let bar = Rect::from_min_max(
                    pos2(rect.left() + 8.0, rect.bottom() - 2.0),
                    rect.max - vec2(8.0, 0.0),
                );
                ui.painter().rect_filled(bar, 0.0, c.ink);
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
