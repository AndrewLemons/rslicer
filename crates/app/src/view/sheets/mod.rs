//! Pages that need room: a sheet over the dimmed scene.

pub(super) mod calibrating;
pub(super) mod libraries;
mod preferences;
pub(super) mod presets;
mod shortcuts;

use egui::{Id, ScrollArea, Ui, Vec2, vec2};
use rslicer_ui::theme::{Type, colors, size, space};
use rslicer_ui::{Icon, Segment, Segments, label, label_color, switch};

use self::calibrating::Calibrating;
use self::libraries::LibrarySheet;
use self::presets::PresetSheet;
use crate::state::command::Command;
use crate::state::stage::{LibraryTab, Place, PrinterPage, Sheet, Surface};
use crate::view::printers::PrinterSheet;
use crate::view::{Layout, Shell};

#[derive(Default)]
pub struct Sheets {
    query: String,
    recording: Option<Command>,
    pub presets: PresetSheet,
    pub printers: PrinterSheet,
    pub calibrating: Calibrating,
    pub libraries: LibrarySheet,
}

/// See [`Shell::follow_stage`].
pub(super) type Followed = (Option<Sheet>, Place, PrinterPage);

impl Sheets {
    /// The next key press is a new shortcut, not a command.
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }
}

impl Shell {
    /// Ends what belongs to a page once another one is on show, however that came about.
    pub(super) fn follow_stage(&mut self) {
        let stage = self.workspace.stage();
        let now = (stage.sheet(), stage.place(), stage.printer().clone());
        if now == self.followed {
            return;
        }
        let before = std::mem::replace(&mut self.followed, now.clone());
        let is_library = |sheet| matches!(sheet, Some(Sheet::Library(_) | Sheet::FirstRun));
        if before.0 != now.0 {
            self.sheets.recording = None;
            if is_library(before.0) && !is_library(now.0) {
                self.sheets.presets.close();
                self.sheets.libraries = LibrarySheet::default();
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
        // Esc then means that no key is wanted after all.
        let is_recording = self.sheets.is_recording();
        let id = Id::unique("sheet");
        let place = layout.sheet(room(sheet));
        let shown = rslicer_ui::sheet(&ctx, id, sheet.title(), place, |ui| match sheet {
            // These bring their own scrolling list.
            Sheet::FirstRun => self.presets_sheet(ui),
            Sheet::Library(tab) if tab.scope().is_some() => self.presets_sheet(ui),
            Sheet::Shortcuts => self.shortcuts_sheet(ui),
            Sheet::Library(_) => scrolled(ui, |ui| self.libraries_sheet(ui)),
            Sheet::Calibrate => scrolled(ui, |ui| self.calibration_sheet(ui)),
            Sheet::Preferences => scrolled(ui, |ui| self.preferences_sheet(ui)),
        });
        self.sheet_visit.enter(ui, id.with(sheet.title()), focused, &shown.close);
        let has_changed = self.workspace.stage().sheet() != Some(sheet);
        let is_kept = has_changed || is_recording && !shown.close.clicked();
        if shown.is_closed && !is_kept {
            self.workspace.close_sheet();
        }
    }

    /// The parts of the library.
    fn library_tabs(&mut self, ui: &mut Ui, tab: LibraryTab) {
        let items = LibraryTab::ALL.map(|tab| Segment::new(tab.label()));
        let chosen = LibraryTab::ALL.iter().position(|one| *one == tab);
        let segments = Segments::new(Id::unique("library tabs"), "Part of the library", &items);
        if let Some(index) = segments.width(ui.available_width().min(440.0)).show(ui, chosen) {
            self.sheets.presets.close();
            self.workspace.show(Surface::Sheet(Sheet::Library(LibraryTab::ALL[index])));
        }
    }
}

/// How large a sheet is at most.
fn room(sheet: Sheet) -> Vec2 {
    match sheet {
        Sheet::Library(_) | Sheet::FirstRun => vec2(880.0, 640.0),
        Sheet::Preferences | Sheet::Shortcuts | Sheet::Calibrate => vec2(600.0, 640.0),
    }
}

fn scrolled(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = space::M;
        // Clear of the bar.
        ui.set_max_width(ui.available_width() - size::ICON_SMALL);
        add(ui);
    });
}

/// A selectable line with a detail on the right.
pub(super) fn choice(ui: &mut Ui, id: Id, on: bool, text: &str, detail: &str, enabled: bool) -> bool {
    ui.add_enabled_ui(enabled, |ui| {
        let icon = if on { Icon::CircleDot } else { Icon::Circle };
        let ink = if on { colors(ui).accent } else { colors(ui).ink_3 };
        rslicer_ui::TreeRow::new(id, text)
            .flat()
            .selected(on)
            .icon(icon, ink)
            .detail(detail)
            .muted(!enabled)
            .show(ui)
            .row
            .clicked()
    })
    .inner
}

pub(super) fn toggle_line(ui: &mut Ui, on: &mut bool, name: &str, about: &str) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(ui.available_width() - 50.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            label(ui, name, Type::Body);
            if !about.is_empty() {
                label_color(ui, about, Type::Small, colors(ui).ink_3);
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| switch(ui, on, name));
    });
}
