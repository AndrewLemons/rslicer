//! What is printed with and how, or what slicing came to: the right panel in Prepare and Preview, and the pages on top of it.

mod filament_picker;
mod list;
mod pages;
mod pictures;
mod printer_picker;
mod problems;
mod provenance;
mod result;
mod setting_row;
mod settings;
mod setup;

use egui::{Id, Margin, ScrollArea, Sense, Stroke, Ui, UiBuilder};
use rslicer_config::OptionId;
use rslicer_ui::theme::{colors, radius, size, space};
use rslicer_ui::{hairline, page_header};

pub(super) use self::printer_picker::nozzle_choice;
use crate::state::settings_list::Target;
use crate::state::stage::InspectorPage;
use crate::state::workspace::Offered;
use crate::view::images::Images;
use crate::view::{Region, Shell};

/// Below this height, what stands above the settings scrolls along with them, or there would be no room for them.
const LOW: f32 = 480.0;

#[derive(Default)]
pub struct SettingsPanel {
    pub focus_search: bool,
    /// A setting to scroll to and highlight, and since when.
    reveal: Option<(OptionId, Option<f64>)>,
    /// Long text being edited.
    text: Option<(Target, OptionId, String)>,
    /// What is looked for among the placeholders of G-code.
    placeholder: String,
    naming: Naming,
    /// What the list was last about.
    shown: Option<Target>,
    images: Images,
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
        let send;
        let title = match &page {
            InspectorPage::Tool => self.workspace.hint().map_or(page.title(), |hint| hint.title),
            InspectorPage::Send => {
                send = self.workspace.send_title();
                &send
            }
            page => page.title(),
        };
        let back = page_header(ui, title, |_| {});
        self.begins(Region::Inspector, back.id);
        if back.clicked() {
            self.workspace.back();
        }
        match &page {
            InspectorPage::Problems => scrolled(ui, page.title(), |ui| self.problems(ui)),
            InspectorPage::Tool => scrolled(ui, title, |ui| self.tool_page(ui)),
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
        let is_result = self.workspace.shows_result();
        if is_result || ui.available_height() < LOW {
            let scroll = to_the_corners(ui).id_salt(("inspector", is_result));
            scroll.show(ui, |ui| {
                self.above_settings(ui, is_result);
                if !self.workspace.is_viewing() {
                    self.quiet_while_empty(ui);
                    padded(ui, |ui| self.settings_head(ui));
                    listed(ui, |ui| self.setting_list(ui));
                }
            });
            return;
        }
        self.above_settings(ui, false);
        self.quiet_while_empty(ui);
        padded(ui, |ui| self.settings_head(ui));
        let about = (self.workspace.settings_target(), self.workspace.prefs.tier);
        let scroll = to_the_corners(ui).id_salt(("settings", about));
        scroll.show(ui, |ui| listed(ui, |ui| self.setting_list(ui)));
    }

    /// Settings are pale until there is something that they are for.
    fn quiet_while_empty(&self, ui: &mut Ui) {
        if self.workspace.document().objects.is_empty() {
            ui.multiply_opacity(0.6);
        }
    }

    /// What to print with and what is wrong with it, or what came of it.
    fn above_settings(&mut self, ui: &mut Ui, is_result: bool) {
        if is_result {
            self.begins(Region::Inspector, search_id());
            padded(ui, |ui| self.result(ui));
            if self.workspace.is_viewing() {
                return;
            }
            hairline(ui);
            listed(ui, |ui| self.changes_below(ui));
        } else {
            padded(ui, |ui| self.setup(ui));
            hairline(ui);
            self.problems_line(ui);
        }
        self.calibration_card(ui);
        self.plate_settings(ui);
    }
}

/// With the inner distance of panels on all sides.
fn padded(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().inner_margin(space::INSET).show(ui, add);
}

/// For rows of settings, which reach a bit beyond the text in them on both sides.
fn listed(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().inner_margin(Margin::symmetric(space::XS as i8, 0)).show(ui, add);
}

/// Something else among rows of settings, as far from the sides as what stands above the rows.
fn beside(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().inner_margin(Margin::symmetric((space::INSET - space::XS) as i8, 0)).show(ui, add);
}

/// Divides what is left of a page into its body and, at the bottom below a line, the place of its buttons.
fn footed(ui: &mut Ui) -> (Ui, Ui) {
    const FOOT: f32 = size::PRIMARY + 2.0 * space::INSET;
    let all = ui.available_rect_before_wrap();
    ui.allocate_rect(all, Sense::hover());
    let edge = (all.bottom() - FOOT).max(all.top());
    ui.painter().hline(all.x_range(), edge, Stroke::new(1.0, colors(ui).line));
    let body = ui.new_child(UiBuilder::new().max_rect(all.with_max_y(edge)).id_salt("body"));
    let foot = all.with_min_y(edge).shrink(space::INSET);
    let row = egui::Layout::left_to_right(egui::Align::Center);
    let mut foot = ui.new_child(UiBuilder::new().max_rect(foot).layout(row).id_salt("foot"));
    foot.spacing_mut().item_spacing.x = space::M;
    (body, foot)
}

/// What scrolls down to the lower edge of the panel ends above its round corners: the fade at its end is square.
fn to_the_corners(ui: &Ui) -> ScrollArea {
    let height = (ui.available_height() - f32::from(radius::PANEL)).max(0.0);
    ScrollArea::vertical().max_height(height).auto_shrink([false, false])
}

/// The body of a page that may be higher than the inspector.
fn scrolled(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    to_the_corners(ui).id_salt(title).show(ui, |ui| {
        padded(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::M;
            add(ui);
        });
    });
}
