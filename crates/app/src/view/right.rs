//! How it is printed: printer, filament and quality on top, their settings below.

use egui::{Id, Popup, Rect, ScrollArea, Ui, pos2, vec2};
use rslicer_ui::theme::{Type, colors, reduced_motion};
use rslicer_ui::{
    Button, Icon, Select, SelectItem, chip, empty_state, hairline, icon_button, label, label_color, notice,
    search_field, swatch, tabs, text_field, truncated,
};

use super::setting_row::{ROW, RowAction, SettingRow, TALL_ROW, is_typed_in as types_in};
use super::{Shell, SystemRequest, bytes, menu_row, rgb};
use crate::state::catalogue::{Level, Scope, catalogue};
use crate::state::command::Command;
use crate::state::project::FILAMENT_COLORS;
use crate::state::settings_list::{Filter, Line, Target};
use crate::state::workspace::{Offer, Request, Sheet, Workspace, counted, is_risky, plate_label};

pub struct SettingsPanel {
    scope: Scope,
    pub slot: usize,
    pub filter: Filter,
    pub focus_search: bool,
    /// A setting to scroll to and highlight, and since when.
    reveal: Option<(String, Option<f64>)>,
    /// Long text being edited.
    block: Option<(Target, String, String)>,
    /// Name typed for a new preset.
    naming: Option<String>,
    /// What the list was last about.
    shown: Option<Target>,
}

/// Lists of many filaments are searched, so they get room for whole names.
const LONG_LIST: f32 = 380.0;

impl Default for SettingsPanel {
    fn default() -> Self {
        Self {
            scope: Scope::Print,
            slot: 0,
            filter: Filter::default(),
            focus_search: false,
            reveal: None,
            block: None,
            naming: None,
            shown: None,
        }
    }
}

pub fn region_id() -> Id {
    Id::unique("settings-search")
}

impl SettingsPanel {
    /// Lists the setting wherever it lives, scrolls to it and makes it glow.
    pub fn reveal(&mut self, workspace: &Workspace, key: &str) {
        let Some(setting) = workspace.catalogue.get(key) else { return };
        self.scope = setting.scope;
        self.filter.query.clear();
        self.filter.changed_only = false;
        let essential = crate::state::guide::plain(key).is_some();
        if !(essential && self.filter.level == Level::Essentials) {
            self.filter.level = self.filter.level.max(setting.level);
        }
        self.reveal = Some((key.to_owned(), None));
        self.block = None;
    }

    pub fn close_editor(&mut self) -> bool {
        (self.naming, self.shown) = (None, None);
        self.block.take().is_some()
    }

    pub fn target(&self, workspace: &Workspace) -> Target {
        match self.scope {
            Scope::Print => workspace.print_target(),
            Scope::Filament => Target::Filament(self.slot.min(workspace.presets().filaments.len() - 1)),
            Scope::Printer => Target::Printer,
        }
    }
}

const LEVELS: [(Level, &str, &str); 4] = [
    (Level::Essentials, "Essentials", "The few that matter most"),
    (Level::Standard, "Standard", "Everyday choices"),
    (Level::Advanced, "Advanced", "Fine tuning"),
    (Level::Expert, "Everything", "Including experiments"),
];

impl Shell {
    pub(super) fn right_panel(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        if let Some(sheet) = self.sheet {
            return self.show_sheet(ui, sheet);
        }
        self.leave_sheet(ui);
        if self.settings.block.is_some() {
            return self.block_editor(ui);
        }
        let frame =
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 10, bottom: 12 });
        frame.show(ui, |ui| self.setup(ui));
        hairline(ui);
        self.calibration_card(ui);
        self.plate_settings(ui);
        self.settings_panel(ui);
    }

    /// What only this plate or something on it has. The list below shows it only for what is selected.
    fn plate_settings(&mut self, ui: &mut Ui) {
        const FEW: usize = 4;
        let own = self.workspace.own_settings();
        if own.is_empty() {
            return;
        }
        let of_plate = own.of_plate();
        let frame = egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 8 });
        frame.show(ui, |ui| {
            let c = colors(ui);
            let others: usize =
                own.owners.iter().filter(|o| o.name.is_some()).map(|o| o.settings.len()).sum();
            if !of_plate.is_empty() {
                label(ui, "Only on this plate", Type::Strong);
                ui.add_space(2.0);
            }
            let shown = if of_plate.len() > FEW + 1 { FEW } else { of_plate.len() };
            for setting in &of_plate[..shown] {
                ui.horizontal(|ui| {
                    ui.set_min_height(24.0);
                    let ink = if is_risky(setting.id) { c.changed } else { c.ink_2 };
                    let back = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(back, |ui| {
                        let name = "Use the setting of the print";
                        if icon_button(ui, Icon::RotateCcw, name).clicked() {
                            self.workspace.drop_plate_setting(setting.id);
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            rslicer_ui::truncated(ui, &setting.text, Type::Body, ink);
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
                if ui.add(Button::quiet("Show all").compact()).clicked() {
                    self.workspace.requests.push(Request::Explain(own.details()));
                }
            });
        });
        hairline(ui);
    }

    fn setup(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 6.0;
        let project = self.workspace.project().clone();
        let presets = &project.presets;
        let offers = self.workspace.offers();
        let width = ui.available_width();
        let named = |ui: &mut Ui, name: &str| {
            let (rect, _) = ui.allocate_exact_size(vec2(62.0, 28.0), egui::Sense::hover());
            let ink = colors(ui).ink_2;
            ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, name, Type::Body.font(), ink);
        };

        ui.horizontal(|ui| {
            named(ui, "Printer");
            let mut items = choices(&offers.printers);
            items.push(SelectItem { group: "More", ..SelectItem::new("Add a printer…") });
            let name = &presets.printer.preset.name;
            let current = offers.printers.iter().position(|p| *p.name == **name);
            let placeholder = if self.workspace.needs_printer() { "Choose your printer" } else { name };
            let select = Select::new("Printer", Id::unique("printer")).width(width - 70.0).strong();
            if let (_, Some(i)) = select.placeholder(placeholder).show(ui, &items, current) {
                match offers.printers.get(i) {
                    Some(printer) => self.workspace.choose_printer(&printer.name),
                    None => self.workspace.requests.push(Request::Sheet(Sheet::Presets)),
                }
            }
        });
        if let Some(origin) = self.workspace.printer_origin() {
            ui.horizontal(|ui| {
                ui.add_space(70.0);
                truncated(ui, &origin, Type::Small, colors(ui).ink_3).on_hover_text(&origin);
            });
        }

        let (plates, plate) = self.workspace.build_plates();
        if !plates.is_empty() {
            ui.horizontal(|ui| {
                named(ui, "Plate");
                let items: Vec<_> = plates.iter().map(|p| SelectItem::new(plate_label(*p))).collect();
                let current = plates.iter().position(|p| *p == plate);
                let select = Select::new("Build plate", Id::unique("build-plate")).width(width - 70.0);
                if let (_, Some(i)) = select.placeholder(plate_label(plate)).show(ui, &items, current) {
                    self.workspace.choose_build_plate(plates[i]);
                }
            });
        }

        let filaments = choices(&offers.filaments);
        // Many of them must not push the settings out of the window.
        let list = ScrollArea::vertical().id_salt("filaments").max_height(8.5 * 34.0);
        list.show(ui, |ui| {
            for (slot, filament) in presets.filaments.iter().enumerate() {
                ui.horizontal(|ui| {
                    named(ui, if slot == 0 { "Filament" } else { "" });
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let color = rgb(project.color(slot));
                    let name = format!("Colour of filament {}", slot + 1);
                    let picker = swatch(ui, color, &(slot + 1).to_string(), &name, 28.0);
                    self.color_menu(&picker, slot);
                    let name = &filament.preset.name;
                    let current = offers.filaments.iter().position(|p| *p.name == **name);
                    let select = Select::new("Filament", Id::unique(("filament", slot)))
                        .width(width - 70.0 - 28.0 - 6.0 - 30.0)
                        .list_width(LONG_LIST);
                    if let (_, Some(i)) = select.placeholder(name).show(ui, &filaments, current) {
                        self.workspace.choose_filament(slot, &offers.filaments[i].name);
                    }
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if slot == 0 {
                        if icon_button(ui, Icon::Plus, "Add another filament").clicked() {
                            self.workspace.add_filament();
                        }
                    } else if icon_button(ui, Icon::X, "Remove this filament").clicked() {
                        self.workspace.remove_filament(slot);
                    }
                });
                if let Some(origin) = self.workspace.filament_origin(slot) {
                    ui.horizontal(|ui| {
                        ui.add_space(70.0 + 28.0 + 6.0);
                        let color = colors(ui).ink_3;
                        truncated(ui, &origin, Type::Small, color).on_hover_text(&origin);
                    });
                }
            }
        });

        ui.horizontal(|ui| {
            named(ui, "Quality");
            let items = choices(&offers.processes);
            let name = &presets.process.preset.name;
            let current = offers.processes.iter().position(|p| *p.name == **name);
            let select = Select::new("Quality", Id::unique("quality")).width(width - 70.0);
            if let (_, Some(i)) = select.placeholder(name).show(ui, &items, current) {
                self.workspace.choose_quality(&offers.processes[i].name);
            }
        });
    }

    fn color_menu(&mut self, picker: &egui::Response, slot: usize) {
        Popup::menu(picker).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(196.0);
            label(ui, "Colour", Type::Small);
            ui.add_space(4.0);
            let mut chosen = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (i, color) in FILAMENT_COLORS.into_iter().enumerate() {
                    if swatch(ui, rgb(color), "", &format!("Colour {}", i + 1), 28.0).clicked() {
                        chosen = Some((color, true));
                    }
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let mut color = rgb(self.workspace.project().color(slot));
                if ui.color_edit_button_srgba(&mut color).changed() {
                    chosen = Some((bytes(color), false));
                }
                label(ui, "Any colour", Type::Body);
            });
            if let Some((color, close)) = chosen {
                let tag = (!close).then_some(0xC0_10_2E + slot as u64);
                self.workspace.set_color(slot, color, tag);
                if close {
                    ui.close();
                }
            }
        });
    }

    fn settings_panel(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let inset = egui::Margin { left: 12, right: 12, top: 4, bottom: 8 };
        egui::Frame::new().inner_margin(inset).show(ui, |ui| {
            ui.horizontal(|ui| {
                let scopes =
                    [(Scope::Print, "Print"), (Scope::Filament, "Filament"), (Scope::Printer, "Printer")];
                tabs(ui, &mut self.settings.scope, &scopes);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let more = icon_button(ui, Icon::Ellipsis, "Preset actions");
                    self.preset_menu(&more);
                });
            });
            ui.add_space(6.0);
            if self.settings.naming.is_some() {
                self.name_preset(ui);
                ui.add_space(8.0);
            }
            self.whose(ui);
            ui.spacing_mut().item_spacing.x = 8.0;
            let search = search_field(
                ui,
                region_id(),
                "Find a setting",
                &mut self.settings.filter.query,
                "Find a setting, or type a problem",
                ui.available_width(),
            );
            if std::mem::take(&mut self.settings.focus_search) {
                search.request_focus();
            }
            ui.add_space(8.0);
            let target = self.settings.target(&self.workspace);
            let changed = self.workspace.editor().changed(&target).len();
            ui.horizontal(|ui| {
                let items = LEVELS.map(|(_, label, detail)| SelectItem { label, detail, group: "" });
                let current = LEVELS.iter().position(|(l, ..)| *l == self.settings.filter.level);
                let select =
                    Select::new("Level of detail", Id::unique("level")).width(124.0).list_width(280.0);
                if let (_, Some(i)) = select.show(ui, &items, current) {
                    self.settings.filter.level = LEVELS[i].0;
                    self.workspace.prefs.level = LEVELS[i].0;
                }
                // Which nozzle the values are for, if any of them depend on it.
                let editor = self.workspace.editor();
                let variants = editor.variants(&target);
                if variants.len() > 1 && editor.any_varies(&target) {
                    let items: Vec<_> = variants.iter().map(|(_, name)| SelectItem::new(name)).collect();
                    let current = variants.iter().position(|(v, _)| *v == self.workspace.variant);
                    let select =
                        Select::new("Values for", Id::unique("variant")).width(104.0).list_width(160.0);
                    if let (_, Some(i)) = select.show(ui, &items, current) {
                        self.workspace.variant = variants[i].0;
                    }
                }
                if changed > 0 || self.settings.filter.changed_only {
                    chip(ui, &mut self.settings.filter.changed_only, "Changed", Some(changed));
                    if self.settings.filter.changed_only
                        && changed > 0
                        && ui.add(Button::quiet("Revert all").compact()).clicked()
                    {
                        self.workspace.revert_all(&target);
                    }
                }
            });
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), egui::Stroke::new(1.0, c.line));
        self.found_elsewhere(ui);
        self.setting_list(ui);
    }

    /// A search that also matches settings behind the other tabs says so, since a cure for "stringing" is mostly there.
    fn found_elsewhere(&mut self, ui: &mut Ui) {
        let query = self.settings.filter.query.trim();
        if query.is_empty() {
            return;
        }
        let found = self.workspace.editor().search(query);
        let settings = &self.workspace.catalogue.settings;
        let places: Vec<(Scope, String)> =
            [(Scope::Print, "Print"), (Scope::Filament, "Filament"), (Scope::Printer, "Printer")]
                .into_iter()
                .filter(|(scope, _)| *scope != self.settings.scope)
                .map(|(scope, name)| {
                    (scope, name, found.iter().filter(|(i, _)| settings[*i].scope == scope).count())
                })
                .filter(|(.., count)| *count > 0)
                .map(|(scope, name, count)| (scope, format!("{name} {count}")))
                .collect();
        if places.is_empty() {
            return;
        }
        egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                label_color(ui, "Also found in", Type::Small, colors(ui).ink_3);
                for (scope, text) in places {
                    if ui.add(Button::new(&text).compact()).clicked() {
                        self.settings.scope = scope;
                    }
                }
            });
        });
    }

    /// Says so when the panel edits less than the whole print.
    fn whose(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let target = self.settings.target(&self.workspace);
        let project = self.workspace.project().clone();
        let document = &project.document;
        let text = match &target {
            Target::Objects(ids) if ids.len() == 1 => {
                document.object(ids[0]).map(|o| format!("Only for “{}”", o.name))
            }
            Target::Objects(ids) => Some(format!("Only for {} objects", ids.len())),
            Target::Part(id) => document.part(*id).map(|(_, p)| format!("Only inside “{}”", p.name)),
            Target::Range(id, index) => document.object(*id).and_then(|object| {
                let range = object.height_ranges.get(*index)?;
                Some(format!("Only from {:.2} to {:.2} mm of “{}”", range.from, range.to, object.name))
            }),
            Target::Filament(slot) if project.presets.filaments.len() > 1 => {
                ui.horizontal(|ui| {
                    for i in 0..project.presets.filaments.len() {
                        let name = format!("Settings of filament {}", i + 1);
                        let response = swatch(ui, rgb(project.color(i)), &(i + 1).to_string(), &name, 26.0);
                        if i == *slot {
                            let bar = Rect::from_min_size(
                                response.rect.left_bottom() + vec2(3.0, 2.0),
                                vec2(20.0, 2.0),
                            );
                            ui.painter().rect_filled(bar, 1.0, c.ink);
                        }
                        if response.clicked() {
                            self.settings.slot = i;
                        }
                    }
                });
                ui.add_space(8.0);
                None
            }
            _ => None,
        };
        if let Some(text) = text {
            notice(ui, Icon::Box, c.accent, c.accent_soft, &text, |ui| {
                ui.add_space(4.0);
                if ui.add(Button::new("Edit the whole print instead").compact()).clicked() {
                    self.workspace.run(Command::Deselect);
                }
            });
            ui.add_space(8.0);
        }
    }

    fn preset_menu(&mut self, button: &egui::Response) {
        let scope = self.settings.scope;
        let target = match scope {
            Scope::Print => Target::Print,
            _ => self.settings.target(&self.workspace),
        };
        let w = &mut self.workspace;
        let changed = !w.editor().changed(&target).is_empty();
        let slot = target.slot();
        let can_save = w.can_save_preset(scope, slot);
        let name = w.preset_name(scope, slot);
        let own = w.has_own_preset(scope, &name);
        let nothing = w.needs_printer();
        let mut naming = false;
        Popup::menu(button).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            label_color(ui, &name, Type::Small, colors(ui).ink_3);
            ui.add_space(4.0);
            if own && menu_row(ui, Some(Icon::Save), "Save changes to the preset", "", can_save) {
                w.save_preset(scope, slot, None);
            }
            if menu_row(ui, Some(Icon::Save), "Save as a new preset…", "", !nothing) {
                naming = true;
            }
            if menu_row(ui, Some(Icon::RotateCcw), "Revert all changes", "", changed) {
                w.revert_all(&target);
            }
            if menu_row(ui, Some(Icon::Download), "Export preset…", "", true) {
                self.system.push(SystemRequest::ExportPreset(scope, slot));
            }
            super::menu_item(ui, w, Command::Presets);
        });
        if naming {
            self.settings.naming = Some(String::new());
        }
    }

    fn name_preset(&mut self, ui: &mut Ui) {
        let (scope, slot) = (self.settings.scope, self.settings.target(&self.workspace).slot());
        let Some(name) = &mut self.settings.naming else { return };
        let replaces = self.workspace.has_own_preset(scope, name);
        let (mut save, mut close) = (false, false);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let width = ui.available_width() - 92.0;
            let field = Id::unique("preset-name");
            let response =
                text_field(ui, field, "Name of the new preset", name, "Name of the new preset", width);
            if ui.memory(|m| m.focused().is_none()) {
                response.request_focus();
            }
            save = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let button = Button::new(if replaces { "Replace" } else { "Save" });
            save |= ui.add_enabled(!name.trim().is_empty(), button).clicked();
            close = icon_button(ui, Icon::X, "Cancel").clicked()
                || response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if save {
            let name = std::mem::take(name);
            self.workspace.save_preset(scope, slot, Some(&name));
        }
        if save || close {
            self.settings.naming = None;
        }
    }

    fn setting_list(&mut self, ui: &mut Ui) {
        let mut target = self.settings.target(&self.workspace);
        let field = ui.memory(|m| m.focused()).filter(|_| ui.ctx().text_edit_focused());
        let is_typed_in = |key: &str, target: &Target| field.is_some_and(|id| types_in(id, key, target));
        // Something else may come into view while somebody types, such as a file that was opened. What was typed is for what
        // was on show then.
        if let Some(shown) = self.settings.shown.replace(target.clone())
            && shown != target
            && catalogue().settings.iter().any(|setting| is_typed_in(setting.key, &shown))
        {
            rslicer_ui::finish_typing(ui.ctx());
            self.settings.shown = Some(shown.clone());
            target = shown;
        }
        let filter = self.settings.filter.clone();
        let searching = !filter.query.trim().is_empty();
        let catalogue = catalogue();
        let mut actions = Vec::new();
        let mut everything = false;
        let editor = self.workspace.editor();
        let lines = editor.list(&target, &filter);
        if lines.is_empty() {
            ui.add_space(24.0);
            let (title, body) = match (searching, filter.changed_only) {
                (true, _) => {
                    ("No setting matches", "Try another word, or what goes wrong: “stringing”, “warping”.")
                }
                (_, true) => ("Nothing changed", "All settings are as the preset has them."),
                _ => ("Nothing to set here", "Choose a higher level of detail to see more."),
            };
            empty_state(ui, Icon::Search, title, body, |ui| {
                if filter.changed_only && ui.add(Button::new("Show all settings")).clicked() {
                    everything = true;
                }
            });
            self.settings.filter.changed_only &= !everything;
            return;
        }
        // Rows are measured first and drawn only near the visible part, so 600 settings cost as much as 20.
        let alone = searching || filter.level == Level::Essentials && !filter.changed_only;
        let place = |index: usize, level: Option<Level>| -> String {
            if !searching {
                return String::new();
            }
            let setting = &catalogue.settings[index];
            let page = &catalogue.pages[setting.place.0];
            let place = format!("{} · {}", page.title, page.groups[setting.place.1].title);
            match level.and_then(|l| LEVELS.iter().find(|(level, ..)| *level == l)) {
                Some((_, name, _)) => format!("{name} · {place}"),
                None => place,
            }
        };
        let rows: Vec<_> = lines
            .iter()
            .map(|line| match line {
                Line::Setting { index, .. } => Some(editor.row(&target, &catalogue.settings[*index])),
                Line::Heading { .. } => None,
            })
            .collect();
        let invalid = |i: usize| match lines[i] {
            Line::Setting { index, .. } => self.workspace.invalid(catalogue.settings[index].id),
            Line::Heading { .. } => None,
        };
        let height = |i: usize| match (&lines[i], &rows[i]) {
            (Line::Heading { depth: 0, .. }, _) => 40.0,
            (Line::Heading { .. }, _) => 32.0,
            (_, Some(row)) if row.changed || searching || invalid(i).is_some() => TALL_ROW,
            _ => ROW,
        };
        let mut tops = Vec::with_capacity(lines.len() + 1);
        let mut y = 4.0;
        for i in 0..lines.len() {
            tops.push(y);
            y += height(i);
        }
        let total = y + 16.0;
        let now = ui.input(|i| i.time);
        let wanted = self.settings.reveal.as_ref().and_then(|(key, _)| {
            lines.iter().position(
                |l| matches!(l, Line::Setting { index, .. } if catalogue.settings[*index].key == *key),
            )
        });
        let calm = reduced_motion(ui.ctx());
        let scroll =
            ScrollArea::vertical().id_salt(("settings", &target, filter.level)).auto_shrink([false, false]);
        scroll.show_viewport(ui, |ui, visible| {
            ui.set_height(total);
            let origin = ui.min_rect().min;
            let width = ui.max_rect().width();
            if let (Some(i), Some((_, since @ None))) = (wanted, &mut self.settings.reveal) {
                let rect = Rect::from_min_size(origin + vec2(0.0, tops[i]), vec2(width, height(i)));
                ui.scroll_to_rect(rect, Some(egui::Align::Center));
                *since = Some(now);
            }
            // A few rows beyond the edge stay alive, so that Tab can walk out of view and take the list along.
            let first = tops.partition_point(|t| *t < visible.top() - 3.0 * TALL_ROW).saturating_sub(1);
            let end = tops.partition_point(|t| *t <= visible.bottom() + 3.0 * TALL_ROW);
            // And the one that somebody types in, wherever it is, or what they typed would be lost.
            let typed = field.and_then(|_| {
                lines.iter().position(
                    |l| matches!(l, Line::Setting { index, .. } if is_typed_in(catalogue.settings[*index].key, &target)),
                )
            });
            let typed = typed.filter(|i| !(first..end).contains(i));
            for i in (first..end).chain(typed) {
                let rect = Rect::from_min_size(origin + vec2(0.0, tops[i]), vec2(width, height(i)));
                match (&lines[i], &rows[i]) {
                    (Line::Heading { title, depth, changed }, _) => {
                        heading(ui, rect, title, *depth, *changed)
                    }
                    (Line::Setting { index, level }, Some(row)) => {
                        let setting = &catalogue.settings[*index];
                        let place = place(*index, *level);
                        let mut glow = 0.0;
                        if wanted == Some(i)
                            && let Some((_, since)) = &self.settings.reveal
                        {
                            let age = (now - since.unwrap_or(now)) as f32;
                            glow = (1.0 - (age - 0.8).max(0.0) / 0.6).clamp(0.0, 1.0);
                            if glow > 0.0 {
                                let wait = if calm || age < 0.8 { 0.1 } else { 0.0 };
                                ui.ctx().request_repaint_after_secs(wait);
                            }
                        }
                        let (target, place, invalid) = (&target, &place, invalid(i));
                        let shown = SettingRow { setting, row, target, alone, place, invalid, glow };
                        if let Some(action) = shown.show(ui, rect) {
                            actions.push((setting.key, action));
                        }
                    }
                    _ => {}
                }
            }
        });
        if self.settings.reveal.as_ref().is_some_and(|(_, since)| since.is_some_and(|s| now - s > 1.5)) {
            self.settings.reveal = None;
        }
        for (key, action) in actions {
            match action {
                RowAction::Set(value) => self.workspace.set_setting(&target, key, Some(&value), None),
                RowAction::Own => {
                    let printers = key.strip_prefix("filament_").and_then(|key| catalogue.get(key));
                    let value = printers.map(|s| self.workspace.editor().row(&Target::Printer, s).value);
                    self.workspace.set_setting(&target, key, Some(value.as_deref().unwrap_or("0")), None);
                }
                RowAction::Drag(value) => {
                    let tag = Id::unique((key, &target)).value();
                    self.workspace.set_setting(&target, key, Some(&value), Some(tag));
                }
                RowAction::DragEnded => self.workspace.seal(),
                RowAction::Revert => self.workspace.set_setting(&target, key, None, None),
                RowAction::Edit => {
                    let setting = catalogue.get(key);
                    let text =
                        setting.map(|s| self.workspace.editor().row(&target, s).value).unwrap_or_default();
                    self.settings.block = Some((target.clone(), key.to_owned(), text));
                }
            }
        }
    }

    /// Long text takes the whole panel instead of a dialog.
    fn block_editor(&mut self, ui: &mut Ui) {
        let Some((target, key, text)) = &mut self.settings.block else { return };
        let Some(setting) = self.workspace.catalogue.get(key) else { return };
        let (title, tip) = (setting.title.as_str(), setting.tip);
        let mut done = None;
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            if rslicer_ui::sheet_header(ui, title).clicked() {
                done = Some(false);
            }
            if !tip.is_empty() {
                label_color(ui, tip, Type::Body, colors(ui).ink_2);
            }
            if text.len() > LONGEST_TEXT {
                // An editor lays out all of it, which can take more memory than there is.
                label_color(
                    ui,
                    "This text is too long to edit here. It begins with:",
                    Type::Body,
                    colors(ui).changed,
                );
                let height = ui.available_height() - 44.0;
                ScrollArea::vertical()
                    .id_salt("block")
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| label(ui, text, Type::Value));
                return;
            }
            let height = ui.available_height() - 44.0;
            ScrollArea::vertical().id_salt("block").max_height(height).auto_shrink([false, false]).show(
                ui,
                |ui| {
                    let edit = egui::TextEdit::multiline(text)
                        .id(Id::unique("block-text"))
                        .font(Type::Value.font())
                        .desired_width(f32::INFINITY)
                        .desired_rows((height / 18.0) as usize);
                    let name = title.to_owned();
                    let response = ui.add(edit);
                    ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(name));
                },
            );
            ui.horizontal(|ui| {
                if ui.add(Button::primary("Apply")).clicked() {
                    done = Some(true);
                }
                if ui.add(Button::quiet("Cancel")).clicked() {
                    done = Some(false);
                }
            });
        });
        if let Some(apply) = done {
            if apply {
                let (target, key, text) = (target.clone(), key.clone(), text.clone());
                self.workspace.set_setting(&target, &key, Some(&text), None);
            }
            self.settings.block = None;
        }
    }
}

/// What can be edited, in bytes.
pub(super) const LONGEST_TEXT: usize = 200_000;

fn choices(offers: &[Offer]) -> Vec<SelectItem<'_>> {
    offers.iter().map(|o| SelectItem { label: &o.label, detail: &o.detail, group: &o.group }).collect()
}

fn heading(ui: &mut Ui, rect: Rect, title: &str, depth: usize, changed: usize) {
    let c = colors(ui);
    let (style, ink) = if depth == 0 { (Type::Heading, c.ink) } else { (Type::Small, c.ink_3) };
    let at = pos2(rect.left() + 14.0, rect.bottom() - if depth == 0 { 14.0 } else { 9.0 });
    ui.painter().text(at, egui::Align2::LEFT_CENTER, title, style.font(), ink);
    if depth == 0 {
        ui.painter().hline(rect.x_range(), rect.top() + 2.0, egui::Stroke::new(1.0, c.line));
    }
    if changed > 0 && depth == 0 {
        let at = pos2(rect.right() - 14.0, at.y);
        ui.painter().text(
            at,
            egui::Align2::RIGHT_CENTER,
            format!("{changed} changed"),
            Type::Small.font(),
            c.changed,
        );
    }
    // Screen readers jump between headings.
    let response = ui.interact(rect, Id::unique(("heading", title, rect.top() as i32)), egui::Sense::hover());
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(egui::accesskit::Role::Heading);
        node.set_label(title);
    });
}
