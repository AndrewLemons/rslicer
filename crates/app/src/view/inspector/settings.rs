//! What stands above the settings: whose they are, the search, how many of them, and what to do with the changes.

use egui::{Id, Ui, vec2};
use rslicer_ui::theme::{Type, colors, row_height, size, space};
use rslicer_ui::{
    Button, FilamentChip, Icon, MenuItem, Segment, Segments, Select, SelectItem, dot_chip, hairline,
    icon_button, label, label_color, menu_divider, search_field, truncated,
};

use super::search_id;
use crate::state::catalogue::Scope;
use crate::state::command::Command;
use crate::state::project::color;
use crate::state::settings_list::Target;
use crate::state::settings_view::Tier;
use crate::state::stage::{InspectorPage, Surface};
use crate::state::workspace::{counted, is_risky};
use crate::view::{Shell, menu_item, rgb};

/// More filaments than this are chosen from a list instead of by their colors.
const SWATCHES: usize = 8;
/// More objects than this are not named one by one.
const RECEIVERS: usize = 8;

impl Shell {
    /// What only this plate or something on it has. The list below shows it only for what is selected.
    pub(super) fn plate_settings(&mut self, ui: &mut Ui) {
        const FEW: usize = 4;
        let own = self.workspace.own_settings();
        if own.is_empty() {
            return;
        }
        let of_plate = own.of_plate();
        // While the settings of an object are on show, they speak for themselves.
        let of_objects = own.owners.iter().filter(|_| !self.workspace.print_target().is_override());
        let others: usize = of_objects.filter(|o| o.name.is_some()).map(|o| o.settings.len()).sum();
        if of_plate.is_empty() && others + own.left_out == 0 {
            return;
        }
        super::padded(ui, |ui| {
            let c = colors(ui);
            ui.spacing_mut().item_spacing.y = 0.0;
            if !of_plate.is_empty() {
                label(ui, "Only on this plate", Type::Heading);
            }
            let shown = if of_plate.len() > FEW + 1 { FEW } else { of_plate.len() };
            for setting in &of_plate[..shown] {
                ui.horizontal(|ui| {
                    ui.set_min_height(size::TARGET);
                    let ink = if is_risky(setting.id) { c.warning } else { c.ink };
                    let back = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(back, |ui| {
                        if icon_button(ui, Icon::Undo2, "Use the setting of the print").clicked() {
                            self.workspace.drop_plate_setting(setting.id);
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            truncated(ui, &setting.text, Type::Body, ink);
                        });
                    });
                });
            }
            let rest = of_plate.len() - shown;
            if rest + others + own.left_out == 0 {
                return;
            }
            ui.horizontal(|ui| {
                let text = match (rest, others + own.left_out) {
                    (0, n) => format!("{} for single objects", counted(n, "setting")),
                    (n, 0) => format!("And {n} more"),
                    (n, m) => format!("And {n} more, {m} for single objects"),
                };
                label_color(ui, &text, Type::Small, c.ink_2);
                if ui.add(Button::link("Show all").compact()).clicked() {
                    self.workspace.explain(own.details());
                }
            });
        });
        hairline(ui);
    }

    pub(super) fn settings_head(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(space::M, space::M);
        let width = ui.available_width();
        if let Some(subjects) = self.workspace.subjects() {
            let overrides = counted(subjects[1].overrides, "override");
            let own = Segment::new(&subjects[1].label);
            let own = if subjects[1].overrides > 0 { own.detail(&overrides) } else { own };
            let items = [Segment::new(&subjects[0].label), own];
            let segments = Segments::new(Id::unique("subject"), "What the settings are for", &items);
            let chosen = subjects.iter().position(|subject| subject.is_current);
            if let Some(picked) = segments.width(width).show(ui, chosen) {
                self.workspace.edit_whole_print(picked == 0);
            }
        }
        let query = &mut self.workspace.settings.query;
        let hint = "Find a setting, or describe a problem";
        let search = search_field(ui, search_id(), "Find a setting", query, hint, width);
        if std::mem::take(&mut self.settings.focus_search) {
            search.request_focus();
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            let items = Tier::ALL.map(|tier| Segment::new(tier.label()));
            let now = Tier::ALL.iter().position(|tier| *tier == self.workspace.prefs.tier);
            let segments = Segments::new(Id::unique("tier"), "How many settings", &items);
            if let Some(picked) = segments.show(ui, now) {
                self.workspace.show_tier(Tier::ALL[picked]);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                let more = icon_button(ui, Icon::Ellipsis, "More about settings");
                self.settings_menu(&more);
                let changed: usize = self.workspace.changes().iter().map(|(_, count)| count).sum();
                if changed > 0 || self.workspace.settings.changed_only {
                    dot_chip(ui, &mut self.workspace.settings.changed_only, "Changed", Some(changed));
                }
            });
        });
        let view = &self.workspace.settings;
        if self.workspace.prefs.tier == Tier::All && view.query.trim().is_empty() && !view.changed_only {
            self.scopes(ui);
        }
    }

    /// Whose settings *All* lists: the preset, the filament and the nozzle.
    fn scopes(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        if !self.workspace.print_target().is_override() {
            let now = self.workspace.settings_scope();
            let item = |scope: Scope| Segment::new(scope.label()).dot(self.workspace.changes_in(scope) > 0);
            let items = Scope::ALL.map(item);
            let segments = Segments::new(Id::unique("scope"), "Settings of", &items);
            let chosen = Scope::ALL.iter().position(|scope| *scope == now);
            if let Some(picked) = segments.width(width).show(ui, chosen) {
                self.workspace.show_scope(Scope::ALL[picked], self.workspace.shown_filament());
            }
        }
        let target = self.workspace.settings_target();
        let count = self.workspace.document().filament_count();
        if let Target::Filament(slot) = target
            && count > 1
        {
            let names: Vec<String> =
                (0..count).map(|i| self.workspace.named(Scope::Filament, i).name).collect();
            let picked = if count > SWATCHES {
                let names: Vec<String> =
                    names.iter().enumerate().map(|(i, name)| format!("{} {name}", i + 1)).collect();
                let items: Vec<_> = names.iter().map(|name| SelectItem::new(name)).collect();
                let select = Select::new("Settings of filament", Id::unique("filament-shown")).width(width);
                select.show(ui, &items, Some(slot)).1
            } else {
                let mut picked = None;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;
                    for (i, name) in names.iter().enumerate() {
                        let id = Id::unique(("filament-shown", i));
                        let shown = rgb(color(self.workspace.document(), i));
                        let chip =
                            FilamentChip::new(id, shown, i + 1, name).swatch_only(true).chosen(i == slot);
                        let response = chip.show(ui);
                        let spoken = format!("Settings of filament {}", i + 1);
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(egui::Role::RadioButton, true, i == slot, &spoken)
                        });
                        if response.clicked() {
                            picked = Some(i);
                        }
                    }
                    truncated(ui, &names[slot], Type::Small, colors(ui).ink_2);
                });
                picked
            };
            if let Some(picked) = picked {
                self.workspace.show_scope(Scope::Filament, picked);
            }
        }
        // Which nozzle the values are for, if any of them depend on it.
        let editor = self.workspace.editor();
        let tools = editor.tools(&target);
        if !tools.is_empty() && editor.any_varies(&target) {
            let items: Vec<_> = tools.iter().map(|name| SelectItem::new(name)).collect();
            let current = Some(self.workspace.nozzle());
            ui.horizontal(|ui| {
                ui.set_min_height(row_height(ui));
                label_color(ui, "Values for", Type::Small, colors(ui).ink_2);
                let room = ui.available_width();
                let select = Select::new("Values for", Id::unique("variant")).width(room);
                if let (_, Some(i)) = select.show(ui, &items, current) {
                    self.workspace.choose_nozzle(i);
                }
            });
        }
    }

    fn settings_menu(&mut self, button: &egui::Response) {
        rslicer_ui::menu(button).show(|ui| {
            ui.set_min_width(220.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            let receivers = self.workspace.override_receivers();
            if !receivers.is_empty() {
                heading(ui, "Copy the overrides to");
                let objects = &self.workspace.document().objects;
                let named = objects.iter().filter(|object| receivers.contains(&object.id));
                let named: Vec<_> = named.map(|object| (object.id, object.name.clone())).collect();
                let mut to = None;
                if named.len() <= RECEIVERS {
                    for (id, name) in &named {
                        if MenuItem::new(name).icon(Icon::Box).show(ui).clicked() {
                            to = Some(vec![*id]);
                        }
                    }
                }
                if named.len() > 1 && MenuItem::new("All other objects").icon(Icon::Boxes).show(ui).clicked()
                {
                    to = Some(receivers.clone());
                }
                if let Some(to) = to {
                    self.workspace.copy_overrides(&to);
                    ui.close();
                }
                menu_divider(ui);
            }
            self.keep_items(ui);
            let has_changes = !self.workspace.changes().is_empty();
            let reset = MenuItem::new("Reset all changes").icon(Icon::Undo2);
            if ui.add_enabled_ui(has_changes, |ui| reset.show(ui).clicked()).inner {
                self.workspace.reset_all_changes();
                ui.close();
            }
            menu_divider(ui);
            menu_item(ui, &mut self.workspace, Command::Library);
        });
    }

    /// The ways to keep the changes.
    fn keep_items(&mut self, ui: &mut Ui) {
        for one in self.workspace.unsaved() {
            heading(ui, &one.title);
            if let Some(own) = &one.own
                && MenuItem::new(&format!("Save to “{own}”")).icon(Icon::Save).show(ui).clicked()
            {
                self.workspace.save_preset(one.scope, one.slot, None);
                ui.close();
            }
            if MenuItem::new("Save as preset…").icon(Icon::FilePlus).show(ui).clicked() {
                self.workspace.show(Surface::Page(InspectorPage::SavePreset(one.scope, one.slot)));
                ui.close();
            }
        }
    }

    /// The end of a list of changes.
    pub(super) fn keep_or_reset(&mut self, ui: &mut Ui) {
        let unsaved = self.workspace.unsaved();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            if ui.add(Button::new("Reset all").compact()).clicked() {
                self.workspace.reset_all_changes();
            }
            match &unsaved[..] {
                [] => {}
                // Nothing to choose from.
                [one] if one.own.is_none() => {
                    if ui.add(Button::new("Save as preset…").compact()).clicked() {
                        self.workspace.show(Surface::Page(InspectorPage::SavePreset(one.scope, one.slot)));
                    }
                }
                _ => {
                    let button = ui.add(Button::new("Save").trailing(Icon::ChevronDown).compact());
                    rslicer_ui::menu(&button).show(|ui| {
                        ui.set_min_width(220.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.keep_items(ui);
                    });
                }
            }
        });
    }
}

/// What the items of a menu below it are about.
fn heading(ui: &mut Ui, text: &str) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(space::M as i8, space::XS as i8)).show(
        ui,
        |ui| {
            truncated(ui, text, Type::Heading, colors(ui).ink_2);
        },
    );
}
