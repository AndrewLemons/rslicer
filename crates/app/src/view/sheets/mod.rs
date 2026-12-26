//! Pages that need room: a sheet over the dimmed scene.

mod adding;
mod calibrating;
mod libraries;
mod library;
mod pages;
mod preferences;
mod shortcuts;

use egui::{
    EventFilter, Id, Key, Margin, Modifiers, Rect, ScrollArea, Sense, Stroke, Ui, UiBuilder, Vec2, vec2,
};
use rslicer_ui::theme::{Type, colors, size, space};
use rslicer_ui::{Icon, TreeRow, icon_toggle, label_color, truncated};

use crate::state::adding::Adding;
use crate::state::navigation::Gesture;
use crate::state::stage::{Place, PrinterPage, Sheet};
use crate::view::printers::PrinterSheet;
use crate::view::{Layout, Shell};

/// What the bar of a page that scrolls takes of the margin of the sheet.
const BAR: f32 = size::ICON_SMALL;
/// Width of the list of pages.
const PAGES: f32 = 184.0;
/// The same with icons only, where the sheet is narrower than this.
const RAIL: f32 = size::PRIMARY;
const NARROW: f32 = 600.0;

#[derive(Default)]
pub struct Sheets {
    /// What is looked for among the shortcuts.
    shortcut: String,
    pub printers: PrinterSheet,
}

/// See [`Shell::follow_stage`].
pub(super) type Followed = (Option<Sheet>, Place, PrinterPage);

impl Shell {
    /// Ends what belongs to a page once another one is on show, however that came about.
    pub(super) fn follow_stage(&mut self) {
        let stage = self.workspace.stage();
        let now = (stage.sheet(), stage.place(), stage.printer().clone());
        if now == self.followed {
            return;
        }
        let before = std::mem::replace(&mut self.followed, now.clone());
        if before.0 != now.0 {
            self.workspace.stop_recording();
            self.sheets.shortcut.clear();
            if before.0 == Some(Sheet::Preferences) {
                (self.workspace.preferences.query, self.workspace.preferences.sought) = (String::new(), None);
            }
            if matches!(before.0, Some(Sheet::FirstRun | Sheet::AddPrinter)) {
                self.workspace.adding = Adding::default();
            }
            match (before.0, now.0) {
                (Some(Sheet::Library(_)), Some(Sheet::Library(_) | Sheet::AddPrinter)) => {
                    self.workspace.library.renaming = None;
                }
                (Some(Sheet::Library(_)), _) => self.workspace.library.close(),
                _ => {}
            }
        }
        if before.1 == Place::Printers && now.1 != Place::Printers {
            self.sheets.printers.close();
        }
        let is_on = |(_, place, page): &Followed, wanted| *place == Place::Printers && *page == wanted;
        if is_on(&now, PrinterPage::Adding) {
            self.printers.start_search();
        } else if is_on(&before, PrinterPage::Adding) {
            self.printers.stop_search();
        }
        if is_on(&before, PrinterPage::Connection) && !is_on(&now, PrinterPage::Connection) {
            self.printers.stop_attempt();
        }
    }

    /// The sheet that is open.
    pub(super) fn sheets(&mut self, ui: &mut Ui, layout: &Layout) {
        let Some(sheet) = self.workspace.stage().sheet() else { return self.sheet_visit.leave(ui) };
        let ctx = ui.ctx().clone();
        let focused = ctx.memory(|m| m.focused());
        let id = Id::unique("sheet");
        let place = layout.sheet(ROOM);
        let shown = rslicer_ui::sheet(&ctx, id, sheet.title(), place, |ui| match sheet {
            Sheet::FirstRun | Sheet::AddPrinter => self.adding_sheet(ui),
            Sheet::Library(tab) => self.library_sheet(ui, tab),
            Sheet::Preferences => self.preferences_sheet(ui),
            Sheet::Calibrate => self.calibration_sheet(ui),
            Sheet::Code => self.code_sheet(ui),
        });
        self.sheet_visit.enter(ui, id.with(sheet.title()), focused, &shown.close);
        let has_changed = self.workspace.stage().sheet() != Some(sheet);
        if shown.is_closed && !has_changed {
            self.workspace.close_sheet();
        }
    }
}

/// How large a sheet is at most.
const ROOM: Vec2 = vec2(880.0, 640.0);

/// Puts a list of pages at the left and what is on them at the right.
fn beside_pages(ui: &mut Ui) -> (Ui, Ui) {
    let all = ui.available_rect_before_wrap();
    let pages = if all.width() < NARROW { RAIL } else { PAGES };
    let left = all.with_max_x(all.left() + pages);
    let right = all.with_min_x(left.right() + space::XXL);
    ui.painter().vline(left.right() + space::L, all.y_range(), Stroke::new(1.0, colors(ui).line));
    ui.allocate_rect(all, Sense::hover());
    let mut child = |rect: Rect| ui.new_child(UiBuilder::new().max_rect(rect));
    (child(left), child(right))
}

/// What the hand does at the left, and what follows at the right.
fn gesture(ui: &mut Ui, gesture: &Gesture) {
    if !gesture.held.keys().is_empty() {
        rslicer_ui::keys(ui, gesture.held.keys());
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        label_color(ui, gesture.does, Type::Body, colors(ui).ink_2);
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            truncated(ui, gesture.hand, Type::Body, colors(ui).ink);
        });
    });
}

fn is_rail(ui: &Ui) -> bool {
    ui.max_rect().width() <= RAIL
}

/// The part of a page that scrolls. What is in it lines up with what is above it, at both sides. The fill of rows and the
/// bar are in the margin of the sheet, see [`scrolled_place`].
fn page_scroll<R>(ui: &mut Ui, salt: impl egui::AsIdSalt, content: impl FnOnce(&mut Ui) -> R) -> R {
    let all = ui.available_rect_before_wrap();
    let mut outer = ui.new_child(UiBuilder::new().max_rect(scrolled_place(all)));
    let margin = Margin { left: space::M as i8, right: BAR as i8, ..Margin::ZERO };
    let shown = ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink([false, false])
        .show(&mut outer, |ui| egui::Frame::new().inner_margin(margin).show(ui, content).inner);
    ui.allocate_rect(all, Sense::hover());
    shown.inner
}

/// Where a part of a page scrolls: wider than the page by the fill of rows at the left, and by the bar at the right.
fn scrolled_place(page: Rect) -> Rect {
    Rect::from_min_max(page.min - vec2(space::M, 0.0), page.max + vec2(BAR, 0.0))
}

/// Rows whose content lines up with what is above them, while their fill reaches out at both sides.
fn reaching_out<R>(ui: &mut Ui, rows: impl FnOnce(&mut Ui) -> R) -> R {
    let place = ui.available_rect_before_wrap().expand2(vec2(space::M, 0.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(place));
    let result = rows(&mut child);
    ui.allocate_rect(child.min_rect().shrink2(vec2(space::M, 0.0)), Sense::hover());
    result
}

/// The list of pages. Tab stops at the one on show, and the arrows lead to the others. Returns the one that was chosen.
fn page_list(ui: &mut Ui, name: &str, pages: &[(Icon, &str)], mut now: usize) -> Option<usize> {
    let id = |page: usize| Id::unique((name, page));
    let mut chosen = None;
    ui.spacing_mut().item_spacing.y = space::HAIR;
    if ui.memory(|m| m.has_focus(id(now))) {
        let filter = EventFilter { vertical_arrows: true, ..EventFilter::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(id(now), filter));
        let count = |key| ui.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key)) as isize;
        let by = count(Key::ArrowDown) - count(Key::ArrowUp);
        let to = now.saturating_add_signed(by).min(pages.len() - 1);
        if to != now {
            // Drawn as chosen at once: only the chosen one keeps the focus.
            now = to;
            chosen = Some(to);
            ui.memory_mut(|m| m.request_focus(id(to)));
        }
    }
    for (index, (icon, text)) in pages.iter().enumerate() {
        let is_on = now == index;
        if is_rail(ui) {
            let button = ui.push_id(id(index), |ui| icon_toggle(ui, *icon, text, is_on, RAIL));
            chosen = button.inner.clicked().then_some(index).or(chosen);
            continue;
        }
        let row = TreeRow::new(id(index), text).flat().selected(is_on).tab_stop(is_on);
        if row.icon(*icon, colors(ui).ink_2).show(ui).row.clicked() {
            chosen = Some(index);
        }
    }
    chosen
}
