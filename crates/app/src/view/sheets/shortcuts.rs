//! Which keys do what, and changing that.

use egui::{Id, ScrollArea, Ui};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, ButtonKind, label_color, search_field, shortcut_text};

use crate::state::command::{Command, Group, matching};
use crate::view::{Shell, keys};

impl Shell {
    pub(super) fn shortcuts_sheet(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let hint = "Search shortcuts";
        search_field(
            ui,
            Id::unique("shortcut-search"),
            hint,
            &mut self.sheets.query,
            hint,
            ui.available_width(),
        );
        if let Some(command) = self.sheets.recording {
            let pressed = keys::pressed(ui.ctx(), false);
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.sheets.recording = None;
            } else if let Some(keys) = pressed.first() {
                self.workspace.bind(command, keys);
                self.sheets.recording = None;
            }
        }
        let query = self.sheets.query.clone();
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for group in Group::ALL {
                let commands: Vec<Command> = matching(&query).filter(|x| x.group() == group).collect();
                if commands.is_empty() {
                    continue;
                }
                ui.add_space(10.0);
                label_color(ui, group.title(), Type::Heading, c.ink);
                ui.add_space(4.0);
                for command in commands {
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        let recording = self.sheets.recording == Some(command);
                        let keys = shortcut_text(ui.ctx(), self.workspace.shortcuts.keys(command));
                        let text = match &*keys {
                            _ if recording => "Press keys",
                            "" if command == Command::Deselect => "Esc",
                            "" => "None",
                            keys => keys,
                        };
                        ui.scope(|ui| {
                            ui.set_max_width(ui.available_width() - 120.0);
                            rslicer_ui::truncated(ui, command.title(), Type::Body, c.ink);
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let kind = if recording { ButtonKind::Primary } else { ButtonKind::Quiet };
                            let button = ui.add(Button::new(text).kind(kind).compact());
                            let name = format!("Shortcut for {}: {text}", command.title());
                            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                            if button.clicked() {
                                self.sheets.recording = if recording { None } else { Some(command) };
                            }
                        });
                    });
                }
            }
            ui.add_space(14.0);
            let changed = !self.workspace.shortcuts.custom().is_empty();
            if ui.add_enabled(changed, Button::new("Restore the defaults")).clicked() {
                self.workspace.restore_shortcuts();
            }
            ui.add_space(10.0);
            let more = "Always: Tab moves between controls, F6 between regions, F1 explains a setting, Esc closes. Arrow keys move \
                        the selection by 10 mm (1 mm with Shift) or step through toolpaths.";
            label_color(ui, more, Type::Small, c.ink_3);
        });
    }
}
