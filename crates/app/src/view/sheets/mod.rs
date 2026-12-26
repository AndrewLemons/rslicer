//! Pages that need room: a sheet over the dimmed scene.

mod adding;
mod calibrating;
mod libraries;
mod library;
mod pages;
mod preferences;
mod shortcuts;

use egui::{EventFilter, Id, Key, Modifiers, Rect, Sense, Stroke, Ui, UiBuilder, Vec2, vec2};
use rslicer_ui::theme::{colors, space};
use rslicer_ui::{Icon, TreeRow};

use crate::state::adding::Adding;
use crate::state::stage::{Place, PrinterPage, Sheet};
use crate::view::printers::PrinterSheet;
use crate::view::{Layout, Shell};

/// Width of the list of pages.
const PAGES: f32 = 184.0;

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
        let place = layout.sheet(room(sheet));
        let shown = rslicer_ui::sheet(&ctx, id, sheet.title(), place, |ui| match sheet {
            Sheet::FirstRun | Sheet::AddPrinter => self.adding_sheet(ui),
            Sheet::Library(tab) => self.library_sheet(ui, tab),
            Sheet::Shortcuts => self.shortcuts_sheet(ui),
            Sheet::Preferences => self.preferences_sheet(ui),
            Sheet::Calibrate => self.calibration_sheet(ui),
        });
        self.sheet_visit.enter(ui, id.with(sheet.title()), focused, &shown.close);
        let has_changed = self.workspace.stage().sheet() != Some(sheet);
        if shown.is_closed && !has_changed {
            self.workspace.close_sheet();
        }
    }
}

/// How large a sheet is at most.
fn room(sheet: Sheet) -> Vec2 {
    match sheet {
        Sheet::Shortcuts => vec2(720.0, 640.0),
        _ => vec2(880.0, 640.0),
    }
}

/// Puts a list of pages at the left and what is on them at the right.
fn beside_pages(ui: &mut Ui) -> (Ui, Ui) {
    let all = ui.available_rect_before_wrap();
    let left = all.with_max_x(all.left() + PAGES);
    let right = all.with_min_x(left.right() + space::XXL);
    ui.painter().vline(left.right() + space::L, all.y_range(), Stroke::new(1.0, colors(ui).line));
    ui.allocate_rect(all, Sense::hover());
    let mut child = |rect: Rect| ui.new_child(UiBuilder::new().max_rect(rect));
    (child(left), child(right))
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
        let row = TreeRow::new(id(index), text).flat().selected(is_on).tab_stop(is_on);
        if row.icon(*icon, colors(ui).ink_2).show(ui).row.clicked() {
            chosen = Some(index);
        }
    }
    chosen
}
