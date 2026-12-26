//! How it is printed: printer, filament and quality on top, their settings below.

mod pages;
mod problems;
mod provenance;
mod setting_row;
mod settings;
pub(super) mod setup;

use egui::{Id, ScrollArea, Ui};
use rslicer_config::OptionId;
use rslicer_ui::theme::space;
use rslicer_ui::{hairline, page_header};

use crate::state::settings_list::Target;
use crate::state::stage::InspectorPage;
use crate::state::workspace::Offered;
use crate::view::{Region, Shell};

#[derive(Default)]
pub struct SettingsPanel {
    pub focus_search: bool,
    /// A setting to scroll to and highlight, and since when.
    reveal: Option<(OptionId, Option<f64>)>,
    /// Long text being edited.
    text: Option<(Target, OptionId, String)>,
    naming: Naming,
    /// What the list was last about.
    shown: Option<Target>,
}

/// A new preset that is being saved.
#[derive(Default)]
struct Naming {
    name: String,
    offered: Offered,
}

/// The field that searches the settings.
fn search_id() -> Id {
    Id::unique("settings-search")
}

impl Shell {
    pub(super) fn inspector(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let page = self.workspace.stage().page().clone();
        if !matches!(page, InspectorPage::Text(..)) {
            self.settings.text = None;
        }
        if !matches!(page, InspectorPage::SavePreset(..)) {
            self.settings.naming = Naming::default();
        }
        if page == InspectorPage::Settings {
            self.page_visit.leave(ui);
            if !self.workspace.stage().place().is_of_project() {
                return self.printer_inspector(ui);
            }
            return self.settings_page(ui);
        }
        let focused = ui.memory(|m| m.focused());
        let back = page_header(ui, page.title(), |_| {});
        self.begins(Region::Inspector, back.id);
        if back.clicked() {
            self.workspace.back();
        }
        match &page {
            InspectorPage::Problems => scrolled(ui, page.title(), |ui| self.problems(ui)),
            InspectorPage::Provenance(target, id) => {
                scrolled(ui, page.title(), |ui| self.provenance(ui, target, *id));
            }
            // These use the height that is left.
            InspectorPage::Send => self.send_page(ui),
            InspectorPage::SavePreset(scope, slot) => self.name_preset(ui, *scope, *slot),
            InspectorPage::Text(target, id) => self.text_page(ui, target, *id),
            InspectorPage::Settings => {}
        }
        self.page_visit.enter(ui, Id::unique(&page), focused, &back);
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        self.begins(Region::Inspector, search_id());
        let margin = egui::Margin { left: 12, right: 12, top: 10, bottom: 12 };
        egui::Frame::new().inner_margin(margin).show(ui, |ui| self.setup(ui));
        hairline(ui);
        self.problems_entry(ui);
        self.calibration_card(ui);
        self.plate_settings(ui);
        self.settings_panel(ui);
    }
}

/// The body of a page that may be higher than the inspector.
fn scrolled(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical().id_salt(title).auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(space::INSET).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::M;
            add(ui);
        });
    });
}
