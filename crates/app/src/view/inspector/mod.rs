//! How it is printed: printer, filament and quality on top, their settings below.

mod pages;
mod provenance;
mod setting_row;
mod settings;
pub(super) mod setup;

use egui::{Id, Ui};
use rslicer_config::OptionId;
use rslicer_ui::hairline;

use crate::state::settings_list::Target;
use crate::state::stage::InspectorPage;
use crate::state::workspace::Offered;
use crate::view::Shell;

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

pub fn region_id() -> Id {
    Id::unique("settings-search")
}

impl Shell {
    pub(super) fn right_panel(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        if let Some(sheet) = self.sheet() {
            return self.show_sheet(ui, sheet);
        }
        self.leave_sheet(ui);
        match self.workspace.stage().page().clone() {
            InspectorPage::Text(target, id) => return self.text_page(ui, &target, id),
            InspectorPage::SavePreset(scope, slot) => return self.name_preset(ui, scope, slot),
            _ => (self.settings.text, self.settings.naming) = Default::default(),
        }
        let frame =
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 10, bottom: 12 });
        frame.show(ui, |ui| self.setup(ui));
        hairline(ui);
        self.calibration_card(ui);
        self.plate_settings(ui);
        self.settings_panel(ui);
    }
}
