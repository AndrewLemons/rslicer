//! Tasks that take over the right panel and leave the viewport usable.

pub(super) mod calibrating;
pub(super) mod libraries;
mod preferences;
pub(super) mod presets;
mod shortcuts;

use egui::{Id, ScrollArea, Ui};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Icon, hairline, label, label_color, switch};

use self::calibrating::Calibrating;
use self::libraries::LibrarySheet;
use self::presets::PresetSheet;
use crate::state::command::Command;
use crate::state::stage::{InspectorPage, Place, PrinterPage, Sheet, Surface};
use crate::view::Shell;
use crate::view::printers::PrinterSheet;

#[derive(Default)]
pub struct Sheets {
    query: String,
    recording: Option<Command>,
    /// The title of the one that was drawn last, and the button that closes it.
    shown: Option<(&'static str, Id)>,
    /// What had the focus before a sheet took it.
    before: Option<Id>,
    pub presets: PresetSheet,
    pub printers: PrinterSheet,
    pub calibrating: Calibrating,
    pub libraries: LibrarySheet,
}

/// What takes the place of the settings at the right.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Shown {
    Send,
    Printers,
    Sheet(Sheet),
}

/// See [`Shell::follow_stage`].
pub(super) type Followed = (Option<Shown>, PrinterPage);

impl Sheets {
    /// The next key press is a new shortcut, not a command.
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }
}

impl Shell {
    pub(super) fn sheet(&self) -> Option<Shown> {
        let stage = self.workspace.stage();
        match (stage.sheet(), stage.page(), stage.place()) {
            (Some(sheet), ..) => Some(Shown::Sheet(sheet)),
            (_, _, Place::Printers) => Some(Shown::Printers),
            (_, InspectorPage::Send, _) => Some(Shown::Send),
            _ => None,
        }
    }

    /// Ends what belongs to a page once another one is on show, however that came about.
    pub(super) fn follow_stage(&mut self) {
        let now = (self.sheet(), self.workspace.stage().printer().clone());
        if now == self.followed {
            return;
        }
        let (before, page_before) = std::mem::replace(&mut self.followed, now.clone());
        let (now, page) = now;
        let is_library = |shown| matches!(shown, Some(Shown::Sheet(Sheet::Library(_) | Sheet::FirstRun)));
        if before != now {
            self.sheets.recording = None;
            if before == Some(Shown::Printers) {
                self.sheets.printers.close();
            }
            if is_library(before) && !is_library(now) {
                self.sheets.presets.close();
                self.sheets.libraries = LibrarySheet::default();
            }
        }
        let is_on = |shown, page: &PrinterPage, wanted| shown == Some(Shown::Printers) && *page == wanted;
        if is_on(now, &page, PrinterPage::Adding) {
            self.printers.start_search();
        } else if is_on(before, &page_before, PrinterPage::Adding) {
            self.printers.stop_search();
        }
        if is_on(before, &page_before, PrinterPage::Connection) {
            self.printers.stop_attempt();
        }
    }

    pub(super) fn show_sheet(&mut self, ui: &mut Ui, sheet: Shown) {
        let title = match sheet {
            Shown::Send => InspectorPage::Send.title(),
            Shown::Printers => Place::Printers.label(),
            Shown::Sheet(sheet) => sheet.title(),
        };
        let focused = ui.memory(|m| m.focused());
        let header = egui::Margin { left: 16, right: 10, top: 12, bottom: 10 };
        let close =
            egui::Frame::new().inner_margin(header).show(ui, |ui| rslicer_ui::sheet_header(ui, title)).inner;
        hairline(ui);
        let body = egui::Margin { left: 16, right: 16, top: 14, bottom: 16 };
        let is_presets = match sheet {
            Shown::Sheet(Sheet::FirstRun) => true,
            Shown::Sheet(Sheet::Library(tab)) => tab.scope().is_some(),
            _ => false,
        };
        if sheet == Shown::Sheet(Sheet::Shortcuts) || is_presets {
            // These bring their own scrolling list.
            egui::Frame::new().inner_margin(body).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                if is_presets { self.presets_sheet(ui) } else { self.shortcuts_sheet(ui) }
            });
        } else {
            ScrollArea::vertical().id_salt(title).auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::new().inner_margin(body).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    match sheet {
                        Shown::Send => self.print_sheet(ui),
                        Shown::Printers => self.printers_sheet(ui),
                        Shown::Sheet(Sheet::Calibrate) => self.calibration_sheet(ui),
                        Shown::Sheet(Sheet::Library(_)) => self.libraries_sheet(ui),
                        _ => self.preferences_sheet(ui),
                    }
                });
            });
        }
        if self.sheets.shown.is_none_or(|(shown, _)| shown != title) {
            // Who works with the keyboard is in the sheet now, unless a field in it has asked for the focus already.
            let now = ui.memory(|m| m.focused());
            if self.sheets.shown.is_none() {
                self.sheets.before = focused;
            }
            if now == focused {
                close.request_focus();
            }
            self.sheets.shown = Some((title, close.id));
        }
        if close.clicked() {
            match sheet {
                Shown::Sheet(_) => _ = self.workspace.close_sheet(),
                Shown::Send => _ = self.workspace.back(),
                Shown::Printers => {
                    let view = self.workspace.stage().view();
                    self.workspace.show(Surface::Place(view));
                }
            }
        }
    }

    /// Gives the focus back after a sheet was closed.
    pub(super) fn leave_sheet(&mut self, ui: &Ui) {
        let Some((_, close)) = self.sheets.shown.take() else { return };
        let before = self.sheets.before.take().filter(|id| ui.ctx().read_response(*id).is_some());
        ui.memory_mut(|m| match (m.focused(), before) {
            (Some(now), Some(before)) if now == close => m.request_focus(before),
            (None, Some(before)) => m.request_focus(before),
            (Some(now), None) if now == close => m.surrender_focus(close),
            _ => {}
        });
    }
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
