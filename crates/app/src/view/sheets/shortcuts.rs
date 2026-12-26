//! Which keys do what, and changing that.

use egui::{Align, Id, Layout, Role, ScrollArea, Sense, Ui, WidgetInfo, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Button, Icon, icon_button, key_hint, keys, label, label_color, search_field, section_header,
    shortcut_text, truncated,
};

use crate::state::command::{Command, Group, matching};
use crate::state::preferences::PreferencesPage;
use crate::view::Shell;

/// Keys that are never anything else.
const FIXED: [(&str, &str); 6] = [
    ("tab", "Next control"),
    ("F6", "Next part of the window"),
    ("F1", "Explain a setting"),
    ("esc", "Close, or stop"),
    ("space", "Press what has the focus"),
    ("up", "Move by 10 mm, with Shift by 1 mm"),
];

impl Shell {
    pub(super) fn shortcuts_sheet(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            let reset = "Reset all";
            let is_changed = !self.workspace.shortcuts.custom().is_empty();
            let room = if is_changed { 104.0 } else { 0.0 };
            let hint = "Search shortcuts";
            let width = ui.available_width() - room;
            search_field(ui, Id::unique("shortcut-search"), hint, &mut self.sheets.shortcut, hint, width);
            if is_changed && ui.add(Button::quiet(reset).icon(Icon::RotateCcw)).clicked() {
                self.workspace.stop_recording();
                self.workspace.restore_shortcuts();
            }
        });
        ui.add_space(space::S);
        let query = self.sheets.shortcut.clone();
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(ui.available_width() - size::ICON_SMALL);
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut is_empty = true;
            for group in Group::ALL {
                let commands: Vec<Command> = matching(&query).filter(|x| x.group() == group).collect();
                if commands.is_empty() {
                    continue;
                }
                is_empty = false;
                section_header(ui, group.title(), None, |_| {});
                for command in commands {
                    self.shortcut_row(ui, command);
                }
                ui.add_space(space::L);
            }
            if is_empty {
                ui.add_space(space::XL);
                label_color(ui, "No command is called like that.", Type::Body, colors(ui).ink_2);
            }
            if query.trim().is_empty() {
                self.other_keys(ui);
            }
        });
    }

    fn shortcut_row(&mut self, ui: &mut Ui, command: Command) {
        let c = colors(ui);
        let recording = self.workspace.recording().filter(|one| one.command == command).cloned();
        let shortcut = self.workspace.shortcuts.keys(command).to_owned();
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), row_height(ui)));
        let response = ui.interact(rect, Id::unique(("shortcut", command)), Sense::click());
        let spoken = match (&recording, shortcut.as_str()) {
            (Some(_), _) => "Press keys".to_owned(),
            (None, "") => "None".into(),
            (None, shortcut) => shortcut_text(ui.ctx(), shortcut),
        };
        let name = format!("Shortcut for {}: {spoken}", command.title());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
        if !ui.is_rect_visible(rect) {
            return;
        }
        if recording.is_some() && response.has_focus() {
            // Esc ends the recording. The row keeps the focus.
            let filter = egui::EventFilter { escape: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
        }
        let fill = match (&recording, response.hovered()) {
            (Some(_), _) => c.accent_soft,
            (None, true) => c.hover,
            (None, false) => egui::Color32::TRANSPARENT,
        };
        ui.painter().rect_filled(rect, radius::CONTROL, fill);
        focus_ring(ui, &response, rect);
        let inner = rect.shrink2(vec2(space::M, 0.0));
        let layout = Layout::right_to_left(Align::Center);
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(layout));
        ui.spacing_mut().item_spacing.x = space::M;
        match &recording {
            Some(recording) => {
                if ui.add(Button::quiet("Cancel").compact()).clicked() {
                    self.workspace.stop_recording();
                }
                match &recording.conflict {
                    Some((taken, owner)) => {
                        if ui.add(Button::new("Reassign").compact()).clicked() {
                            self.workspace.reassign();
                        }
                        let text =
                            format!("{} belongs to “{}”", shortcut_text(ui.ctx(), taken), owner.title());
                        label_color(ui, &text, Type::Small, c.warning);
                    }
                    None => {
                        if !shortcut.is_empty() && ui.add(Button::quiet("Remove").compact()).clicked() {
                            self.workspace.stop_recording();
                            self.workspace.clear_shortcut(command);
                        }
                        _ = label_color(ui, "Press the new keys", Type::Small, c.accent);
                    }
                }
            }
            None => {
                if !shortcut.is_empty() {
                    keys(ui, &shortcut);
                } else if command == Command::Deselect {
                    keys(ui, "esc");
                } else {
                    label_color(ui, if response.hovered() { "Set keys" } else { "–" }, Type::Small, c.ink_3);
                }
                if self.workspace.shortcuts.is_custom(command) {
                    let name = format!("Reset the shortcut for {}", command.title());
                    if icon_button(ui, Icon::RotateCcw, &name).clicked() {
                        self.workspace.reset_shortcut(command);
                    }
                }
            }
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let ink = if recording.is_some() { c.accent } else { c.ink_2 };
            let (icon, _) = ui.allocate_exact_size(vec2(size::ICON, size::ICON), Sense::hover());
            command.icon().paint(ui.painter(), icon.center(), size::ICON, ink);
            truncated(ui, command.title(), Type::Body, c.ink);
        });
        if response.clicked() {
            match recording {
                Some(_) => self.workspace.stop_recording(),
                None => self.workspace.begin_recording(command),
            }
        }
    }

    /// What is not up for change here: the keys of every control, and the mouse.
    fn other_keys(&mut self, ui: &mut Ui) {
        section_header(ui, "Always", None, |_| {});
        for (keys, meaning) in FIXED {
            ui.horizontal(|ui| {
                ui.set_min_height(row_height(ui));
                ui.add_space(space::M);
                key_hint(ui, keys, meaning);
            });
        }
        ui.add_space(space::L);
        let mouse = self.workspace.prefs.mouse;
        section_header(ui, "Mouse", None, |ui| {
            if ui.add(Button::quiet("Change…").compact()).clicked() {
                self.workspace.preferences.page = PreferencesPage::Mouse;
                self.workspace.run(Command::Preferences);
            }
        });
        for gesture in mouse.gestures() {
            ui.horizontal(|ui| {
                ui.set_min_height(row_height(ui));
                ui.spacing_mut().item_spacing.x = space::S;
                ui.add_space(space::S);
                if !gesture.held.keys().is_empty() {
                    keys(ui, gesture.held.keys());
                }
                label(ui, gesture.hand, Type::Body);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(space::M);
                    label_color(ui, gesture.does, Type::Body, colors(ui).ink_2);
                });
            });
        }
        ui.add_space(space::M);
    }
}
