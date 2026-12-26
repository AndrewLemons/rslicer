use std::ops::Range;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Align2, Area, Color32, Context, Id, Key, Order, Pos2, Rect, Response, Role, Sense, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};

use super::paint::{self, elided};
use super::structure::{hairline, right_strip};
use super::text::{keys, search_field};
use super::{ScrollArea, Surface};
use crate::Icon;
use crate::theme::{Type, colors, radius, row_height, size, space};

/// A line of the command palette.
pub struct PaletteRow<'a> {
    /// Above the first row of a section.
    pub heading: Option<&'a str>,
    pub icon: Icon,
    pub title: &'a str,
    /// The bytes of the title that were asked for.
    pub matches: &'a [Range<usize>],
    /// Where it lives or what it is now, such as "15% · Whole print".
    pub detail: String,
    pub shortcut: &'a str,
}

/// Search over everything there is. The owner finds the rows for [`query`](Self::query); the palette only shows them.
#[derive(Default)]
pub struct CommandPalette {
    is_open: bool,
    is_new: bool,
    query: String,
    highlighted: usize,
    /// What had the focus before.
    before: Option<Id>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct PaletteResponse {
    pub picked: Option<usize>,
    pub is_query_changed: bool,
}

const HEADING: f32 = 28.0;

impl CommandPalette {
    pub const WIDTH: f32 = 600.0;

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub fn open(&mut self, query: &str) {
        *self = Self { is_open: true, is_new: true, query: query.into(), ..Self::default() };
    }

    pub fn close(&mut self) {
        self.is_open = false;
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// The row that Enter takes.
    pub fn highlighted(&self) -> usize {
        self.highlighted
    }

    /// Shows the palette if it is open, with the middle of its upper edge at `top` and all of it in `room`. While it `is_held`
    /// the keys are for something else, which `footer` tells about.
    pub fn show(
        &mut self,
        ctx: &Context,
        top: Pos2,
        room: Rect,
        rows: &[PaletteRow],
        is_held: bool,
        footer: impl FnOnce(&mut Ui),
    ) -> PaletteResponse {
        let mut result = PaletteResponse::default();
        if !self.is_open {
            return result;
        }
        let is_new = std::mem::take(&mut self.is_new);
        if is_new {
            self.before = ctx.memory(|m| m.focused());
        }
        let [mut up, mut down, mut enter, mut escape] = [false; 4];
        // The key that opened it is not for it.
        if !is_held && !is_new {
            [up, down, enter, escape] = ctx.input_mut(|i| {
                let keys = [Key::ArrowUp, Key::ArrowDown, Key::Enter, Key::Escape];
                keys.map(|key| i.consume_key(egui::Modifiers::NONE, key))
            });
        }
        let last = rows.len().saturating_sub(1);
        self.highlighted = self.highlighted.min(last);
        if up {
            self.highlighted = self.highlighted.checked_sub(1).unwrap_or(last);
        }
        if down {
            self.highlighted = if self.highlighted >= last { 0 } else { self.highlighted + 1 };
        }
        if enter && !rows.is_empty() {
            result.picked = Some(self.highlighted);
        }
        let width = Self::WIDTH.min(room.width() - 2.0 * space::XL);
        let left = (top.x - width / 2.0).clamp(room.left() + space::XL, room.right() - space::XL - width);
        let area = Area::new(Id::unique("command-palette"))
            .order(Order::Foreground)
            .pivot(Align2::LEFT_TOP)
            .fixed_pos(pos2(left, top.y))
            .role(Role::Dialog)
            .accessible_name("Search anything")
            .show(ctx, |ui| {
                Surface::popover().margin(space::M as i8).show(ui, |ui| {
                    let width = width - 2.0 * space::M;
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let id = Id::unique("command-palette-query");
                    let hint = "Search actions, settings, objects, presets";
                    let field = ui.add_enabled_ui(!is_held, |ui| {
                        search_field(ui, id, "Search anything", &mut self.query, hint, width)
                    });
                    let field = field.inner;
                    if !is_held && (is_new || !field.has_focus()) {
                        field.request_focus();
                    }
                    result.is_query_changed = field.changed();
                    if result.is_query_changed {
                        self.highlighted = 0;
                    }
                    ui.ctx().accesskit_node_builder(id, |node| {
                        if !rows.is_empty() {
                            node.set_active_descendant(row_id(self.highlighted).accesskit_id());
                        }
                    });
                    ui.add_space(space::XS);
                    let below = row_height(ui) + 2.0 * space::M;
                    let height = (room.bottom() - space::XL - ui.cursor().top() - below).clamp(80.0, 420.0);
                    let height = whole_rows(rows, row_height(ui) + space::XS, height);
                    // The bar has the margin of the palette for itself.
                    let place = Rect::from_min_size(ui.cursor().min, vec2(width + space::M, height));
                    let mut inner = ui.new_child(UiBuilder::new().max_rect(place));
                    let scroll = ScrollArea::vertical().max_height(height).min_scrolled_height(height);
                    let scroll =
                        if result.is_query_changed { scroll.vertical_scroll_offset(0.0) } else { scroll };
                    scroll.auto_shrink([false, true]).show(&mut inner, |ui| {
                        ui.set_max_width(width);
                        for (index, row) in rows.iter().enumerate() {
                            if let Some(heading) = row.heading {
                                let (rect, _) = ui.allocate_exact_size(vec2(width, HEADING), Sense::hover());
                                let text = paint::text(ui, heading, Type::Heading);
                                let at = pos2(rect.left() + space::M, rect.bottom() - 10.0);
                                paint::put(ui.painter(), text, at, colors(ui).ink_2);
                            }
                            let is_highlighted = index == self.highlighted;
                            let response = item_row(ui, row, index, is_highlighted);
                            if is_highlighted && (up || down) {
                                // With the heading, or the first one would never be seen again.
                                let above = if row.heading.is_some() { HEADING } else { 0.0 };
                                let rect = response.rect.with_min_y(response.rect.top() - above);
                                ui.scroll_to_rect(rect, None);
                            }
                            if response.clicked() && !is_held {
                                result.picked = Some(index);
                            } else if response.clicked_by(egui::PointerButton::Secondary) && !is_held {
                                self.highlighted = index;
                            }
                        }
                    });
                    ui.allocate_space(vec2(width, height));
                    ui.add_space(space::XS);
                    hairline(ui);
                    ui.add_space(space::XS);
                    let row = egui::Layout::left_to_right(Align::Center);
                    ui.allocate_ui_with_layout(vec2(width, row_height(ui)), row, |ui| {
                        ui.set_min_height(row_height(ui));
                        ui.spacing_mut().item_spacing.x = space::L;
                        ui.add_space(space::XS);
                        footer(ui);
                    });
                });
            });
        let is_left = !is_new && !is_held && area.response.clicked_elsewhere();
        if escape || is_left || result.picked.is_some() {
            self.close();
            if let Some(before) = self.before.take()
                && !is_left
            {
                ctx.memory_mut(|m| m.request_focus(before));
            }
        }
        result
    }
}

/// How high the list is with at most `room`: all of it, or as many rows as fit and half of the next one, which tells
/// that there are more.
fn whole_rows(rows: &[PaletteRow], row: f32, room: f32) -> f32 {
    let mut height = 0.0;
    let mut whole = room;
    for item in rows {
        height += row + if item.heading.is_some() { HEADING } else { 0.0 };
        if height - row / 2.0 <= room {
            whole = height - row / 2.0;
        }
    }
    if height <= room { height } else { whole }
}

fn row_id(index: usize) -> Id {
    Id::unique(("command-palette-row", index))
}

fn item_row(ui: &mut Ui, item: &PaletteRow, index: usize, is_highlighted: bool) -> Response {
    let c = colors(ui);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), row_height(ui) + space::XS));
    // The field keeps the focus: up and down choose, and Tab has nowhere to go.
    let response = ui.interact(rect, row_id(index), Sense::click() - Sense::FOCUSABLE);
    response.widget_info(|| WidgetInfo::selected(Role::ListBoxOption, true, is_highlighted, item.title));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let spoken = [&item.detail, item.shortcut].join(" ");
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(spoken.trim()));
    let fill = match (is_highlighted, response.hovered()) {
        (true, _) => c.accent_soft,
        (_, true) => c.hover,
        _ => Color32::TRANSPARENT,
    };
    ui.painter().rect_filled(rect, radius::CONTROL, fill);
    let ink = if is_highlighted { c.accent } else { c.ink_2 };
    item.icon.paint(ui.painter(), rect.left_center() + vec2(16.0, 0.0), size::ICON, ink);
    let mut right = rect.right() - space::M;
    if !item.shortcut.is_empty() {
        right = right_strip(ui, rect.with_max_x(right), |ui| {
            keys(ui, item.shortcut);
            ui.min_rect().left() - space::L
        });
    }
    let left = rect.left() + 34.0;
    let y = rect.center().y;
    // The title comes first where there is not enough room for both.
    let title = highlighted_text(ui, item.title, item.matches, right - left);
    let end = paint::put(ui.painter(), title, pos2(left, y), c.ink);
    if right - end > 60.0 {
        let detail = elided(ui, &item.detail, Type::Small, c.ink_2, right - end - space::L);
        paint::put_right(ui.painter(), detail, pos2(right, y), c.ink_2);
    }
    response
}

/// A line in which what was asked for stands out by its weight.
fn highlighted_text(
    ui: &Ui,
    text: &str,
    matches: &[Range<usize>],
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let ink = colors(ui).ink;
    // Line breaks would shift the places of the matches.
    if matches.is_empty() || crate::line(text) != text {
        return elided(ui, text, Type::Body, ink, width);
    }
    let mut job = LayoutJob::default();
    let mut add = |range: Range<usize>, style: Type| {
        if let Some(part) = text.get(range).filter(|part| !part.is_empty()) {
            job.append(part, 0.0, TextFormat::simple(style.font(), ink));
        }
    };
    let mut at = 0;
    for range in matches {
        add(at..range.start, Type::Body);
        add(range.clone(), Type::Strong);
        at = range.end;
    }
    add(at..text.len(), Type::Body);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(8.0));
    ui.painter().layout_job(job)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_ends_with_half_a_row_if_it_goes_on() {
        let row = |heading| PaletteRow {
            heading,
            icon: Icon::Box,
            title: "",
            matches: &[],
            detail: String::new(),
            shortcut: "",
        };
        let rows = [row(Some("A")), row(None), row(None), row(None)];
        let all = HEADING + 4.0 * 30.0;
        assert_eq!(whole_rows(&rows, 30.0, 400.0), all);
        assert_eq!(whole_rows(&rows, 30.0, all), all);
        assert_eq!(whole_rows(&rows, 30.0, all - 1.0), all - 15.0);
        assert_eq!(whole_rows(&rows, 30.0, HEADING + 40.0), HEADING + 15.0);
        assert_eq!(whole_rows(&[], 30.0, 400.0), 0.0);
    }
}
