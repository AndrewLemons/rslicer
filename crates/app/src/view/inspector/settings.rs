//! The settings: of the print, of a filament, of the printer, or of what is selected.

use egui::{Id, Popup, Rect, ScrollArea, Ui, pos2, vec2};
use rslicer_presets::OwnLibrary;
use rslicer_ui::theme::{Type, colors, reduced_motion};
use rslicer_ui::{
    Button, Icon, Select, SelectItem, chip, empty_state, hairline, icon_button, label, label_color,
    search_field, segmented, swatch, tabs,
};

use super::provenance::FileAction;
use super::region_id;
use super::setting_row::{ROW, RowAction, SettingRow, TALL_ROW, is_typed_in as types_in};
use crate::state::catalogue::{Scope, catalogue};
use crate::state::command::Command;
use crate::state::guide::dials::{Dial, Reading};
use crate::state::origins::Origin;
use crate::state::project::color;
use crate::state::settings_list::Target;
use crate::state::settings_view::{Line, Section, Tier};
use crate::state::stage::{InspectorPage, Surface};
use crate::state::workspace::{counted, is_risky, open_text, reveal};
use crate::view::{Shell, menu_item, menu_row, rgb};

impl Shell {
    /// What only this plate or something on it has. The list below shows it only for what is selected.
    pub(super) fn plate_settings(&mut self, ui: &mut Ui) {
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
                    self.workspace.explain(own.details());
                }
            });
        });
        hairline(ui);
    }

    pub(super) fn settings_panel(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let inset = egui::Margin { left: 12, right: 12, top: 8, bottom: 8 };
        egui::Frame::new().inner_margin(inset).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            if let Some(subjects) = self.workspace.subjects() {
                let labels = subjects.each_ref().map(|subject| match subject.overrides {
                    0 => subject.label.clone(),
                    count => format!("{} · {count}", subject.label),
                });
                let mut is_whole = subjects[0].is_current;
                let options = [(true, labels[0].as_str()), (false, labels[1].as_str())];
                if segmented(ui, &mut is_whole, &options, true) {
                    self.workspace.edit_whole_print(is_whole);
                }
            }
            let search = search_field(
                ui,
                region_id(),
                "Find a setting",
                &mut self.workspace.settings.query,
                "Find a setting, or describe a problem",
                ui.available_width(),
            );
            if std::mem::take(&mut self.settings.focus_search) {
                search.request_focus();
            }
            ui.horizontal(|ui| {
                let tiers = Tier::ALL.map(|tier| (tier, tier.label()));
                let mut tier = self.workspace.prefs.tier;
                if segmented(ui, &mut tier, &tiers, false) {
                    self.workspace.show_tier(tier);
                }
                let changed: usize = self.workspace.changes().iter().map(|(_, count)| count).sum();
                if changed > 0 || self.workspace.settings.changed_only {
                    chip(ui, &mut self.workspace.settings.changed_only, "Changed", Some(changed));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let more = icon_button(ui, Icon::Ellipsis, "Preset actions");
                    self.preset_menu(&more);
                    self.save_button(ui);
                });
            });
            let is_listed = self.workspace.settings.query.is_empty() && !self.workspace.settings.changed_only;
            if self.workspace.prefs.tier == Tier::All && is_listed {
                self.scopes(ui);
            }
            if self.workspace.settings.changed_only
                && !self.workspace.changes().is_empty()
                && ui.add(Button::quiet("Reset all").compact()).clicked()
            {
                self.workspace.reset_all_changes();
            }
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), egui::Stroke::new(1.0, c.line));
        self.setting_list(ui);
    }

    /// Whose settings *All* lists: the preset, the filament and the nozzle.
    fn scopes(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let mut scope = self.workspace.settings_scope();
        if !self.workspace.print_target().is_override() {
            let scopes = Scope::ALL.map(|scope| (scope, scope.label()));
            if tabs(ui, &mut scope, &scopes) {
                self.workspace.show_scope(scope, self.workspace.shown_filament());
            }
        }
        let target = self.workspace.settings_target();
        let count = self.workspace.document().filament_count();
        if let Target::Filament(slot) = target
            && count > 1
        {
            ui.horizontal(|ui| {
                for i in 0..count {
                    let name = format!("Settings of filament {}", i + 1);
                    let ink = rgb(color(self.workspace.document(), i));
                    let response = swatch(ui, ink, &(i + 1).to_string(), &name, 26.0);
                    if i == slot {
                        let bar = Rect::from_min_size(
                            response.rect.left_bottom() + vec2(3.0, 2.0),
                            vec2(20.0, 2.0),
                        );
                        ui.painter().rect_filled(bar, 1.0, c.ink);
                    }
                    if response.clicked() {
                        self.workspace.show_scope(Scope::Filament, i);
                    }
                }
            });
        }
        // Which nozzle the values are for, if any of them depend on it.
        let editor = self.workspace.editor();
        let tools = editor.tools(&target);
        if !tools.is_empty() && editor.any_varies(&target) {
            let items: Vec<_> = tools.iter().map(|name| SelectItem::new(name)).collect();
            let current = Some(self.workspace.nozzle());
            let select = Select::new("Values for", Id::unique("variant")).width(104.0).list_width(160.0);
            if let (_, Some(i)) = select.show(ui, &items, current) {
                self.workspace.choose_nozzle(i);
            }
        }
    }

    /// The preset behind the settings on show.
    fn preset_shown(&self) -> (Scope, usize) {
        let scope = self.workspace.settings_scope();
        (scope, if scope == Scope::Filament { self.workspace.shown_filament() } else { 0 })
    }

    fn save_button(&mut self, ui: &mut Ui) {
        let (scope, slot) = self.preset_shown();
        if self.workspace.change_count(scope, slot) == 0 {
            return;
        }
        let name = if self.workspace.can_save_preset(scope, slot) {
            format!("Save the changes to “{}”", self.workspace.named(scope, slot).text())
        } else {
            "Save as your own preset".to_owned()
        };
        if icon_button(ui, Icon::Save, &name).clicked() {
            self.workspace.keep_changes(scope, slot);
        }
    }

    fn preset_menu(&mut self, button: &egui::Response) {
        let (scope, slot) = self.preset_shown();
        let w = &mut self.workspace;
        let changed = w.change_count(scope, slot) > 0;
        let can_save = w.can_save_preset(scope, slot);
        let name = w.named(scope, slot).text();
        let key = w.key(scope, slot).cloned();
        let own = key.as_ref().is_some_and(|key| key.library == OwnLibrary::id());
        Popup::menu(button).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            label_color(ui, &name, Type::Small, colors(ui).ink_3);
            ui.add_space(4.0);
            if own && menu_row(ui, Some(Icon::Save), "Save changes to the preset", "", can_save) {
                w.save_preset(scope, slot, None);
            }
            if menu_row(ui, Some(Icon::Save), "Save as a new preset…", "", key.is_some()) {
                w.show(Surface::Page(InspectorPage::SavePreset(scope, slot)));
            }
            if menu_row(ui, Some(Icon::RotateCcw), "Revert all changes", "", changed) {
                let target = match scope {
                    Scope::Print => Target::Print,
                    Scope::Filament => Target::Filament(slot),
                    Scope::Printer => Target::Printer,
                };
                w.revert_all(&target);
            }
            menu_item(ui, w, Command::Library);
        });
    }

    fn setting_list(&mut self, ui: &mut Ui) {
        let mut target = self.workspace.settings_target();
        let field = ui.memory(|m| m.focused()).filter(|_| ui.ctx().text_edit_focused());
        let is_typed_in = |name: &str, target: &Target| field.is_some_and(|id| types_in(id, name, target));
        if let Some(id) = self.workspace.take_wanted_setting() {
            self.settings.reveal = Some((id, None));
        }
        let mut lines = self.workspace.settings_lines();
        // Something else may come into view while somebody types, such as a file that was opened. What was typed is for what
        // was on show then.
        if let Some(shown) = self.settings.shown.replace(target.clone())
            && shown != target
            && catalogue().settings.iter().any(|setting| is_typed_in(setting.name, &shown))
        {
            rslicer_ui::finish_typing(ui.ctx());
            self.settings.shown = Some(shown.clone());
            for line in &mut lines {
                if let Line::Setting { target: of, .. } = line
                    && *of == target
                {
                    *of = shown.clone();
                }
            }
            target = shown;
        }
        let searching = !self.workspace.settings.query.trim().is_empty();
        let catalogue = catalogue();
        let (mut actions, mut moves) = (Vec::new(), Vec::new());
        let insight = self.workspace.insight();
        let editor = self.workspace.editor();
        if lines.is_empty() {
            ui.add_space(24.0);
            let (title, body) = self.workspace.nothing_listed();
            let is_filtered = self.workspace.settings.changed_only;
            let mut everything = false;
            empty_state(ui, Icon::Search, title, body, |ui| {
                everything = is_filtered && ui.add(Button::new("Show all settings")).clicked();
            });
            self.workspace.settings.changed_only &= !everything;
            return;
        }
        // Rows are measured first and drawn only near the visible part, so 600 settings cost as much as 20.
        let rows: Vec<_> = lines
            .iter()
            .map(|line| match line {
                Line::Setting { index, target, .. } => Some(editor.row(target, &catalogue.settings[*index])),
                _ => None,
            })
            .collect();
        let invalid = |i: usize| match lines[i] {
            Line::Setting { index, .. } => self.workspace.invalid(catalogue.settings[index].id),
            _ => None,
        };
        let height = |i: usize| match (&lines[i], &rows[i]) {
            (Line::Section { section: Section { group: None, .. }, .. } | Line::Preset { .. }, _) => 40.0,
            (Line::Diagnosis(_), _) => 110.0,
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
        let wanted = self.settings.reveal.as_ref().and_then(|(id, _)| {
            lines.iter().position(
                |l| matches!(l, Line::Setting { index, .. } if catalogue.settings[*index].id == *id),
            )
        });
        let calm = reduced_motion(ui.ctx());
        let scroll = ScrollArea::vertical()
            .id_salt(("settings", &target, self.workspace.prefs.tier))
            .auto_shrink([false, false]);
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
                    |l| matches!(l, Line::Setting { index, target, .. } if is_typed_in(catalogue.settings[*index].name, target)),
                )
            });
            let typed = typed.filter(|i| !(first..end).contains(i));
            for i in (first..end).chain(typed) {
                let rect = Rect::from_min_size(origin + vec2(0.0, tops[i]), vec2(width, height(i)));
                match (&lines[i], &rows[i]) {
                    (Line::Section { section, title, changed, is_folded }, _) => {
                        let depth = usize::from(section.group.is_some());
                        if heading(ui, rect, title, depth, *changed, Some(*is_folded)) {
                            moves.push(Move::Fold(*section));
                        }
                    }
                    (Line::Preset { title, changed, .. }, _) => {
                        heading(ui, rect, title, 0, *changed, None);
                    }
                    (Line::Pinned, _) => {
                        heading(ui, rect, "Pinned", 1, 0, None);
                    }
                    (Line::Diagnosis(topic), _) => {
                        let inner = rect.shrink2(vec2(14.0, 8.0));
                        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            label(ui, topic.title, Type::Strong);
                            label_color(ui, topic.advice, Type::Small, colors(ui).ink_2);
                        });
                    }
                    (Line::Dial { dial, is_open }, _) => {
                        moves.extend(dial_row(ui, rect, insight.dial(*dial), *dial, *is_open));
                    }
                    (Line::MoreOf { dial, count }, _) => {
                        let text = format!("All {count} {} settings", dial.label().to_lowercase());
                        let inner = rect.shrink2(vec2(20.0, 3.0));
                        let button = Button::quiet(&text).compact();
                        let builder = egui::UiBuilder::new().max_rect(inner);
                        if ui.scope_builder(builder, |ui| ui.add(button)).inner.clicked() {
                            moves.push(Move::All(*dial));
                        }
                    }
                    (Line::Setting { index, target, is_alone }, Some(row)) => {
                        let setting = &catalogue.settings[*index];
                        let place = if searching { setting.place_text() } else { String::new() };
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
                        let (place, invalid, alone) = (&place, invalid(i), *is_alone);
                        let idle = insight.idle.why(setting);
                        let workspace = &self.workspace;
                        let origins = || workspace.origins(target, setting.id);
                        let file = |origin: &Origin| {
                            let file = origin.file.as_ref()?;
                            workspace.file_of(file.kind, &file.key)
                        };
                        let (origins, file) = (&origins, &file);
                        let shown =
                            SettingRow { setting, row, target, alone, place, invalid, idle, glow, origins, file };
                        if let Some(action) = shown.show(ui, rect) {
                            actions.push((target.clone(), setting.id, action));
                        }
                    }
                    _ => {}
                }
            }
        });
        if self.settings.reveal.as_ref().is_some_and(|(_, since)| since.is_some_and(|s| now - s > 1.5)) {
            self.settings.reveal = None;
        }
        for one in moves {
            match one {
                Move::Fold(section) => self.workspace.toggle_section(section),
                Move::Open(dial) => self.workspace.toggle_dial(dial),
                Move::Turn(dial, choice) => {
                    self.workspace.turn(&self.workspace.print_target(), dial, choice);
                    if let Some(next) = dial.next_step(choice) {
                        self.workspace.run(next);
                    }
                }
                Move::All(dial) => self.workspace.show_dial_settings(dial),
            }
        }
        for (target, id, action) in actions {
            match action {
                RowAction::Set(value) => self.workspace.set_option(&target, id, Some(&value), None),
                RowAction::Own => self.workspace.give_own_value(&target, id),
                RowAction::Drag(value) => {
                    let tag = Id::unique((id, &target)).value();
                    self.workspace.set_option(&target, id, Some(&value), Some(tag));
                }
                RowAction::DragEnded => self.workspace.seal(),
                RowAction::Revert => self.workspace.set_option(&target, id, None, None),
                RowAction::Edit => self.workspace.show(Surface::Page(InspectorPage::Text(target, id))),
                RowAction::File(FileAction::Show(path)) => reveal(&path),
                RowAction::File(FileAction::Open(path)) => open_text(&path),
            }
        }
    }
}

/// What a click in the list does besides changing a setting.
enum Move {
    Fold(Section),
    Open(Dial),
    Turn(Dial, usize),
    All(Dial),
}

fn dial_row(ui: &mut Ui, rect: Rect, reading: &Reading, dial: Dial, is_open: bool) -> Option<Move> {
    let c = colors(ui);
    let mut result = None;
    let builder = egui::UiBuilder::new()
        .max_rect(rect.shrink2(vec2(10.0, 3.0)))
        .layout(egui::Layout::left_to_right(egui::Align::Center))
        .id_salt(dial);
    ui.scope_builder(builder, |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let icon = if is_open { Icon::ChevronDown } else { Icon::ChevronRight };
        if icon_button(ui, icon, &format!("Settings of {}", dial.label().to_lowercase())).clicked() {
            result = Some(Move::Open(dial));
        }
        label(ui, dial.label(), Type::Body);
        if reading.choice.is_none() {
            label_color(ui, "Custom", Type::Small, c.changed);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let labels = dial.choices();
            let options = [0, 1, 2].map(|choice| (Some(choice), labels[choice]));
            let mut choice = reading.choice;
            if segmented(ui, &mut choice, &options, false)
                && let Some(choice) = choice
            {
                result = Some(Move::Turn(dial, choice));
            }
        });
    });
    result
}

/// Returns whether it was clicked, if it can be folded.
fn heading(
    ui: &mut Ui,
    rect: Rect,
    title: &str,
    depth: usize,
    changed: usize,
    is_folded: Option<bool>,
) -> bool {
    let c = colors(ui);
    let title_text = if is_folded == Some(true) { format!("{title} …") } else { title.to_owned() };
    let (style, ink) = if depth == 0 { (Type::Heading, c.ink) } else { (Type::Small, c.ink_3) };
    let at = pos2(rect.left() + 14.0, rect.bottom() - if depth == 0 { 14.0 } else { 9.0 });
    ui.painter().text(at, egui::Align2::LEFT_CENTER, title_text, style.font(), ink);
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
    let sense = if is_folded.is_some() { egui::Sense::click() } else { egui::Sense::hover() };
    let response = ui.interact(rect, Id::unique(("heading", title, rect.top() as i32)), sense);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(egui::accesskit::Role::Heading);
        node.set_label(title);
        if let Some(is_folded) = is_folded {
            node.set_expanded(!is_folded);
        }
    });
    response.clicked()
}
