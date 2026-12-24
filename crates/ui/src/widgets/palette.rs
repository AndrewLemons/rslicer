use egui::{
    Align2, Area, Color32, Context, Frame, Id, Key, Order, Role, ScrollArea, Sense, Stroke, WidgetInfo, pos2,
    vec2,
};

use super::select::elided;
use super::text::{keys, label, search_field};
use crate::theme::{FLOATING_RADIUS, RADIUS, Type, colors};
use crate::{Icon, fuzzy};

/// Something the command palette can find.
pub struct PaletteItem {
    pub icon: Icon,
    pub title: String,
    /// Where it lives or what it is now, such as "Strength · 15%".
    pub detail: String,
    /// Extra words that should find it.
    pub keywords: String,
    pub shortcut: String,
}

/// Search over every action, setting and object. The owner keeps the items; the palette keeps the query.
#[derive(Default)]
pub struct CommandPalette {
    open: bool,
    query: String,
    highlighted: usize,
    /// Results of the last query, so an idle palette does no searching.
    results: Vec<usize>,
    searched: Option<String>,
}

const MAX_RESULTS: usize = 60;
const ROW: f32 = 34.0;

impl CommandPalette {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, query: &str) {
        *self = Self { open: true, query: query.into(), ..Self::default() };
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    fn search(&mut self, items: &[PaletteItem]) {
        if self.searched.as_ref() == Some(&self.query) {
            return;
        }
        self.searched = Some(self.query.clone());
        self.highlighted = 0;
        if self.query.trim().is_empty() {
            self.results = (0..items.len().min(MAX_RESULTS)).collect();
            return;
        }
        let mut scored: Vec<(i32, usize)> = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| Some((fuzzy::score_with(&self.query, &item.title, &item.keywords)?, i)))
            .collect();
        scored.sort_by_key(|&(score, i)| (-score, i));
        self.results = scored.into_iter().take(MAX_RESULTS).map(|(_, i)| i).collect();
    }

    /// Shows the palette if open. Returns the index of the chosen item.
    pub fn show(&mut self, ctx: &Context, items: &[PaletteItem]) -> Option<usize> {
        if !self.open {
            return None;
        }
        let first_frame = self.searched.is_none();
        self.search(items);
        let (up, down, enter, escape) = ctx.input_mut(|i| {
            let mut take = |key| i.consume_key(egui::Modifiers::NONE, key);
            (take(Key::ArrowUp), take(Key::ArrowDown), take(Key::Enter), take(Key::Escape))
        });
        let last = self.results.len().saturating_sub(1);
        if up {
            self.highlighted = self.highlighted.checked_sub(1).unwrap_or(last);
        }
        if down {
            self.highlighted = if self.highlighted >= last { 0 } else { self.highlighted + 1 };
        }
        let mut picked = enter.then(|| self.results.get(self.highlighted).copied()).flatten();
        let screen = ctx.content_rect();
        let width = 600.0_f32.min(screen.width() - 48.0);
        let area = Area::new(Id::unique("command-palette"))
            .order(Order::Foreground)
            .pivot(Align2::CENTER_TOP)
            .fixed_pos(pos2(screen.center().x, screen.top() + 52.0))
            .role(Role::Dialog)
            .accessible_name("Command palette")
            .show(ctx, |ui| {
                let c = colors(ui);
                Frame::new()
                    .fill(c.raised)
                    .stroke(Stroke::new(1.0, c.line))
                    .corner_radius(FLOATING_RADIUS)
                    .shadow(ui.visuals().window_shadow)
                    .inner_margin(8)
                    .show(ui, |ui| {
                        ui.set_width(width - 16.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let id = Id::unique("command-palette-query");
                        let hint = "Search actions, settings, objects and presets";
                        let field = search_field(ui, id, "Command", &mut self.query, hint, width - 16.0);
                        if first_frame || !field.has_focus() {
                            field.request_focus();
                        }
                        ui.add_space(6.0);
                        if self.results.is_empty() {
                            ui.add_space(20.0);
                            ui.vertical_centered(|ui| {
                                label(ui, "Nothing found. Try another word.", Type::Body)
                            });
                            ui.add_space(20.0);
                        }
                        let height = (screen.height() - 160.0).clamp(120.0, ROW * 11.0);
                        ScrollArea::vertical().max_height(height).auto_shrink([false, true]).show_rows(
                            ui,
                            ROW,
                            self.results.len(),
                            |ui, rows| {
                                if up || down {
                                    let y = ui.min_rect().top()
                                        + (self.highlighted as f32 - rows.start as f32) * ROW;
                                    let row = egui::Rect::from_min_size(
                                        pos2(ui.min_rect().left(), y),
                                        vec2(1.0, ROW),
                                    );
                                    ui.scroll_to_rect(row, None);
                                }
                                for row in rows {
                                    let index = self.results[row];
                                    if item_row(ui, &items[index], row == self.highlighted) {
                                        picked = Some(index);
                                    }
                                }
                            },
                        );
                    });
            });
        if escape || picked.is_some() || (!first_frame && area.response.clicked_elsewhere()) {
            self.close();
        }
        picked
    }
}

fn item_row(ui: &mut egui::Ui, item: &PaletteItem, highlighted: bool) -> bool {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::ListBoxOption, true, highlighted, &item.title));
    let fill = match (highlighted, response.hovered()) {
        (true, _) => c.accent_soft,
        (_, true) => c.hover,
        _ => Color32::TRANSPARENT,
    };
    ui.painter().rect_filled(rect, RADIUS, fill);
    item.icon.paint(ui.painter(), rect.left_center() + vec2(18.0, 0.0), 16.0, c.ink_2);
    let mut right = rect.right() - 10.0;
    if !item.shortcut.is_empty() {
        right = super::structure::right_strip(ui, rect.with_max_x(right), |ui| {
            keys(ui, &item.shortcut);
            ui.min_rect().left() - 10.0
        });
    }
    let title = elided(ui, &item.title, Type::Body, c.ink, (right - rect.left() - 40.0) * 0.68);
    let title_right = rect.left() + 38.0 + title.size().x;
    ui.painter().galley(pos2(rect.left() + 38.0, rect.center().y - title.size().y / 2.0), title, c.ink);
    let detail = elided(ui, &item.detail, Type::Small, c.ink_3, right - title_right - 12.0);
    ui.painter().galley(
        pos2(right - detail.size().x, rect.center().y - detail.size().y / 2.0),
        detail,
        c.ink_3,
    );
    response.clicked()
}
