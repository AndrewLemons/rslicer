//! How it is printed: printer, filament and quality on top, their settings below.

use egui::{Id, Popup, Rect, ScrollArea, Ui, pos2, vec2};
use rslicer_ui::theme::{Type, colors, reduced_motion};
use rslicer_ui::{
    Button, Icon, Select, SelectItem, chip, empty_state, hairline, icon_button, label, label_color, notice,
    search_field, swatch, tabs, text_field,
};

use super::setting_row::{ROW, RowAction, SettingRow, TALL_ROW};
use super::{Shell, bytes, menu_row, rgb};
use crate::engine::{Level, Scope};
use crate::state::command::Command;
use crate::state::settings_list::{Filter, Line, Target};
use crate::state::workspace::{Request, Sheet, Workspace};

pub struct SettingsPanel {
    scope: Scope,
    slot: usize,
    pub filter: Filter,
    pub focus_search: bool,
    /// A setting to scroll to and highlight, and since when.
    reveal: Option<(String, Option<f64>)>,
    /// Long text being edited.
    block: Option<(Target, String, String)>,
    /// Name typed for a new preset.
    naming: Option<String>,
}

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
        self.block.take().is_some()
    }

    pub fn target(&self, workspace: &Workspace) -> Target {
        match self.scope {
            Scope::Print => workspace.print_target(),
            Scope::Filament => Target::Filament(self.slot.min(workspace.document().filaments.len() - 1)),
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
        if self.settings.block.is_some() {
            return self.block_editor(ui);
        }
        let frame =
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 10, bottom: 12 });
        frame.show(ui, |ui| self.setup(ui));
        hairline(ui);
        self.settings_panel(ui);
    }

    fn setup(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 6.0;
        let document = self.workspace.document().clone();
        let width = ui.available_width();
        let named = |ui: &mut Ui, name: &str| {
            let (rect, _) = ui.allocate_exact_size(vec2(62.0, 28.0), egui::Sense::hover());
            let ink = colors(ui).ink_2;
            ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, name, Type::Body.font(), ink);
        };

        ui.horizontal(|ui| {
            named(ui, "Printer");
            let mine = self.workspace.prefs.printers.clone();
            let names: Vec<String> = mine.iter().map(|p| format!("{} {}", p.model, p.nozzle)).collect();
            let mut items: Vec<SelectItem> = names.iter().map(|n| SelectItem::new(n)).collect();
            items.push(SelectItem { group: "More", ..SelectItem::new("Choose another printer…") });
            let current = mine
                .iter()
                .position(|p| p.model == document.printer.model && p.nozzle == document.printer.nozzle);
            let select = Select::new("Printer", Id::unique("printer")).width(width - 70.0).strong();
            let placeholder = document.printer.model.clone();
            if let (_, Some(i)) = select.placeholder(&placeholder).show(ui, &items, current) {
                match mine.get(i) {
                    Some(printer) => self.workspace.choose_printer(&printer.model, &printer.nozzle),
                    None => self.workspace.requests.push(Request::Sheet(Sheet::Presets)),
                }
            }
        });

        let library = self.workspace.library.clone();
        for (slot, filament) in document.filaments.iter().enumerate() {
            ui.horizontal(|ui| {
                named(ui, if slot == 0 { "Filament" } else { "" });
                ui.spacing_mut().item_spacing.x = 6.0;
                let color = rgb(filament.color);
                let name = format!("Colour of filament {}", slot + 1);
                let picker = swatch(ui, color, &(slot + 1).to_string(), &name, 28.0);
                self.color_menu(&picker, slot);
                let items: Vec<SelectItem> = library
                    .filaments
                    .iter()
                    .map(|p| SelectItem {
                        label: &p.name,
                        detail: p.values.get("filament_type").unwrap_or(""),
                        group: if p.own { "Yours" } else { "Generic" },
                    })
                    .collect();
                let current = library.filaments.iter().position(|p| p.name == filament.preset);
                let select = Select::new("Filament", Id::unique(("filament", slot)))
                    .width(width - 70.0 - 28.0 - 6.0 - 30.0);
                if let (_, Some(i)) = select.placeholder(&filament.preset).show(ui, &items, current) {
                    self.workspace.choose_filament(slot, &library.filaments[i].name);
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
        }

        ui.horizontal(|ui| {
            named(ui, "Quality");
            let items: Vec<SelectItem> = library
                .qualities
                .iter()
                .map(|p| SelectItem {
                    label: &p.name,
                    detail: &p.about,
                    group: if p.own { "Yours" } else { "Built in" },
                })
                .collect();
            let current = library.qualities.iter().position(|p| p.name == document.quality);
            let select = Select::new("Quality", Id::unique("quality")).width(width - 70.0).list_width(400.0);
            if let (_, Some(i)) = select.placeholder(&document.quality).show(ui, &items, current) {
                self.workspace.choose_quality(&library.qualities[i].name);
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
                for (i, color) in crate::state::document::FILAMENT_COLORS.into_iter().enumerate() {
                    if swatch(ui, rgb(color), "", &format!("Colour {}", i + 1), 28.0).clicked() {
                        chosen = Some((color, true));
                    }
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let mut color = rgb(self.workspace.document().filaments[slot].color);
                if ui.color_edit_button_srgba(&mut color).changed() {
                    chosen = Some((bytes(color), false));
                }
                label(ui, "Any colour", Type::Body);
            });
            if let Some((color, close)) = chosen {
                let tag = (!close).then_some(0xC0_10_2E + slot as u64);
                self.workspace.edit("Change colour", tag, |d| d.filaments[slot].color = color);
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
        let document = self.workspace.document().clone();
        let text = match &target {
            Target::Objects(ids) if ids.len() == 1 => {
                document.object(ids[0]).map(|o| format!("Only for “{}”", o.name))
            }
            Target::Objects(ids) => Some(format!("Only for {} objects", ids.len())),
            Target::Part(id) => document.part(*id).map(|(_, p)| format!("Only inside “{}”", p.name)),
            Target::Filament(slot) if document.filaments.len() > 1 => {
                ui.horizontal(|ui| {
                    for (i, filament) in document.filaments.iter().enumerate() {
                        let name = format!("Settings of filament {}", i + 1);
                        let response = swatch(ui, rgb(filament.color), &(i + 1).to_string(), &name, 26.0);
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
        let changed = !self.workspace.editor().changed(&target).is_empty();
        Popup::menu(button).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if scope != Scope::Printer && menu_row(ui, Some(Icon::Save), "Save as preset…", "", true) {
                self.settings.naming = Some(String::new());
            }
            if menu_row(ui, Some(Icon::RotateCcw), "Revert all changes", "", changed) {
                self.workspace.revert_all(&target);
            }
            super::menu_item(ui, &mut self.workspace, Command::Presets);
        });
    }

    fn name_preset(&mut self, ui: &mut Ui) {
        let (scope, slot) = (self.settings.scope, self.settings.target(&self.workspace).slot());
        let Some(name) = &mut self.settings.naming else { return };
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
            save |= ui.add_enabled(!name.trim().is_empty(), Button::new("Save")).clicked();
            close = icon_button(ui, Icon::X, "Cancel").clicked()
                || response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if save {
            let name = std::mem::take(name);
            self.workspace.save_preset(scope, slot, &name);
        }
        if save || close {
            self.settings.naming = None;
        }
    }

    fn setting_list(&mut self, ui: &mut Ui) {
        let target = self.settings.target(&self.workspace);
        let filter = self.settings.filter.clone();
        let searching = !filter.query.trim().is_empty();
        let catalogue = self.workspace.catalogue.clone();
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
        let height = |i: usize| match (&lines[i], &rows[i]) {
            (Line::Heading { depth: 0, .. }, _) => 40.0,
            (Line::Heading { .. }, _) => 32.0,
            (_, Some(row)) if row.changed || searching => TALL_ROW,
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
            let first = tops.partition_point(|t| *t < visible.top() - 3.0 * TALL_ROW);
            for i in first.saturating_sub(1)..lines.len() {
                // A few rows beyond the edge stay alive, so that Tab can walk out of view and take the list along.
                if tops[i] > visible.bottom() + 3.0 * TALL_ROW {
                    break;
                }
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
                        let shown = SettingRow { setting, row, target: &target, alone, place: &place, glow };
                        if let Some(action) = shown.show(ui, rect) {
                            actions.push((setting.key.clone(), action));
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
                RowAction::Set(value) => self.workspace.set_setting(&target, &key, Some(&value), None),
                RowAction::Drag(value) => {
                    let tag = Id::unique((&key, &target)).value();
                    self.workspace.set_setting(&target, &key, Some(&value), Some(tag));
                }
                RowAction::DragEnded => self.workspace.seal(),
                RowAction::Revert => self.workspace.set_setting(&target, &key, None, None),
                RowAction::Edit => {
                    let setting = catalogue.get(&key);
                    let text =
                        setting.map(|s| self.workspace.editor().row(&target, s).value).unwrap_or_default();
                    self.settings.block = Some((target.clone(), key, text));
                }
            }
        }
    }

    /// Long text takes the whole panel instead of a dialog.
    fn block_editor(&mut self, ui: &mut Ui) {
        let Some((target, key, text)) = &mut self.settings.block else { return };
        let Some(setting) = self.workspace.catalogue.get(key) else { return };
        let (title, tip) = (setting.title.clone(), setting.tip.clone());
        let mut done = None;
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            if rslicer_ui::sheet_header(ui, &title) {
                done = Some(false);
            }
            if !tip.is_empty() {
                label_color(ui, &tip, Type::Body, colors(ui).ink_2);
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
                    let name = title.clone();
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
