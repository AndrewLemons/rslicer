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
use crate::state::settings_view::Tier;
use crate::state::stage::{InspectorPage, Surface};
use crate::state::workspace::{OwnSettings, counted, is_risky};
use crate::view::{Shell, menu_item, rgb};

/// More objects than this are not named one by one.
const RECEIVERS: usize = 8;
const SAVE: &str = "Save as preset…";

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
            // A test comes with many, and nobody who prints it wants to read them.
            if self.workspace.trial().is_some() {
                let text =
                    format!("{} for this test", counted(of_plate.len() + others + own.left_out, "setting"));
                return self.own_line(ui, &text, &own);
            }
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
                            let line = truncated(ui, &setting.text, Type::Body, ink);
                            if ink == c.warning {
                                line.on_hover_text("Check this one: a wrong value can harm the printer.");
                            }
                        });
                    });
                });
            }
            let rest = of_plate.len() - shown;
            if rest + others + own.left_out == 0 {
                return;
            }
            let of_objects = if others + own.left_out > 0 { own.of_objects() } else { String::new() };
            let text = match (rest, of_objects) {
                (0, text) => text,
                (n, text) if text.is_empty() => format!("And {n} more"),
                (n, text) => format!("And {n} more. {text}"),
            };
            self.own_line(ui, &text, &own);
        });
        hairline(ui);
    }

    /// How many there are, in as many lines as that takes, and a way to all of them.
    fn own_line(&mut self, ui: &mut Ui, text: &str, own: &OwnSettings) {
        let c = colors(ui);
        ui.horizontal(|ui| {
            let show = Button::link("Show").compact();
            let room = ui.available_width() - show.natural_width(ui) - space::S;
            ui.allocate_ui(vec2(room, size::TARGET), |ui| {
                ui.set_width(room);
                label_color(ui, text, Type::Small, c.ink_2);
            });
            // Its text ends where values do. It has a place of its own: what is below would grow with one beyond the edge.
            let mut place = ui.available_rect_before_wrap();
            place.max.x += space::M;
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            let mut end = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(layout));
            if end.add(show).clicked() {
                self.workspace.explain(own.details());
            }
        });
    }

    pub(super) fn settings_head(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(space::M, space::M);
        let width = ui.available_width();
        if let Some(subjects) = self.workspace.subjects() {
            // While it is on show, its rows and *Changed* say it.
            let has_hidden = subjects[1].overrides > 0 && !subjects[1].is_current;
            let own = Segment::new(&subjects[1].label).dot(has_hidden);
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
        // A search goes through all of them.
        let is_search = !self.workspace.settings.query.trim().is_empty();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            let is_changed = self.workspace.settings.changed_only;
            let items = Tier::ALL.map(|tier| Segment::new(tier.label()));
            let now = Tier::ALL.iter().position(|tier| *tier == self.workspace.prefs.tier);
            let segments = Segments::new(Id::unique("tier"), "How many settings", &items);
            if is_search {
                label_color(ui, "In all settings", Type::Small, colors(ui).ink_2);
            } else if let Some(picked) = segments.show(ui, now.filter(|_| !is_changed)) {
                self.workspace.show_tier(Tier::ALL[picked]);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                let more = icon_button(ui, Icon::Ellipsis, "More about settings");
                self.settings_menu(&more);
                let changed: usize = self.workspace.changes().iter().map(|(_, count)| count).sum();
                // Below a result there is a list of them.
                let is_listed = self.workspace.shows_result();
                if changed > 0 && !is_listed || self.workspace.settings.changed_only {
                    dot_chip(ui, &mut self.workspace.settings.changed_only, "Changed", Some(changed));
                }
            });
        });
        if self.workspace.settings.changed_only && !is_search {
            self.compared(ui);
        }
        let view = &self.workspace.settings;
        if self.workspace.prefs.tier == Tier::All && view.query.trim().is_empty() && !view.changed_only {
            self.scopes(ui);
        }
    }

    /// What the changes are measured against.
    fn compared(&mut self, ui: &mut Ui) {
        let rivals = self.workspace.rivals();
        if rivals.is_empty() {
            return;
        }
        let usual =
            if self.workspace.print_target().is_override() { "The whole print" } else { "The presets" };
        let now = self.workspace.rival_name();
        let chosen =
            now.map_or(Some(0), |now| rivals.iter().position(|(_, name)| name == now).map(|at| at + 1));
        let names = rivals.iter().map(|(_, name)| SelectItem::new(name));
        let items: Vec<_> = [SelectItem::new(usual)].into_iter().chain(names).collect();
        ui.horizontal(|ui| {
            ui.set_min_height(row_height(ui));
            label_color(ui, "Compared with", Type::Small, colors(ui).ink_2);
            let select = Select::new("Compared with", Id::unique("rival")).width(ui.available_width());
            if let (_, Some(picked)) = select.show(ui, &items, chosen) {
                let rival = picked.checked_sub(1).and_then(|at| rivals.get(at)).cloned();
                self.workspace.compare_with(rival);
            }
        });
    }

    /// Whose settings *All* lists: of the quality, a filament, which is chosen in the setup above, or the printer; and for
    /// which nozzle.
    fn scopes(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        if !self.workspace.print_target().is_override() {
            let now = self.workspace.settings_scope();
            let item = |scope: Scope| {
                // What is on show has the dots at its rows.
                Segment::new(scope.label()).dot(scope != now && self.workspace.changes_in(scope) > 0)
            };
            let items = Scope::ALL.map(item);
            let segments = Segments::new(Id::unique("scope"), "Settings of", &items);
            let chosen = Scope::ALL.iter().position(|scope| *scope == now);
            if let Some(picked) = segments.width(width).show(ui, chosen) {
                self.workspace.show_scope(Scope::ALL[picked], self.workspace.shown_filament());
            }
        }
        let target = self.workspace.settings_target();
        if let Some(slot) = self.workspace.listed_filament().filter(|_| self.workspace.shows_result()) {
            self.filaments_listed(ui, slot);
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

    /// Which filament the list is about. In Prepare the setup above has them already.
    fn filaments_listed(&mut self, ui: &mut Ui, slot: usize) {
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::XS, space::XS);
            let w = &self.workspace;
            for i in 0..w.document().filament_count() {
                let (id, name) = (Id::unique(("filament-shown", i)), w.named(Scope::Filament, i).name);
                let shown = rgb(color(w.document(), i));
                // The one in question with its name, the others by their colors.
                let chip = FilamentChip::new(id, shown, i + 1, &name).swatch_only(i != slot);
                let chip = chip.chosen(i == slot).changed(w.change_count(Scope::Filament, i) > 0);
                if i == slot && chip.width(ui) > ui.available_size_before_wrap().x {
                    ui.end_row();
                }
                let response = chip.show(ui);
                let spoken = format!("Settings of filament {}", i + 1);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::RadioButton, true, i == slot, &spoken)
                });
                if response.clicked() {
                    picked = Some(i);
                }
            }
        });
        if let Some(picked) = picked {
            self.workspace.show_scope(Scope::Filament, picked);
        }
    }

    fn settings_menu(&mut self, button: &egui::Response) {
        rslicer_ui::menu(button).show(|ui| {
            ui.set_min_width(220.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            let receivers = self.workspace.override_receivers();
            if !receivers.is_empty() {
                heading(ui, "Copy the changes to");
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
            if MenuItem::new(SAVE).icon(Icon::FilePlus).show(ui).clicked() {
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
                    if ui.add(Button::new(SAVE).compact()).clicked() {
                        self.workspace.show(Surface::Page(InspectorPage::SavePreset(one.scope, one.slot)));
                    }
                }
                _ => {
                    let button = ui.add(Button::new(SAVE).trailing(Icon::ChevronDown).compact());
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
