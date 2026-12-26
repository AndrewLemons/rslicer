use egui::{Align, Id, Layout, Popup, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use rslicer_ui::theme::{RADIUS, colors, focus_ring};
use rslicer_ui::{Button, Icon, Type, icon_button, icon_toggle, label};

use super::sheets::Shown;
use super::{Shell, command_button, keys_text, menu_item, menus};
use crate::state::command::Command;
use crate::state::stage::Sheet;

impl Shell {
    pub(super) fn top_bar(&mut self, ui: &mut Ui) {
        let bar = ui.max_rect();
        // Dragging empty space moves the window, as a title bar would.
        let grip = ui.interact(bar, Id::unique("title-bar"), Sense::click_and_drag() - Sense::FOCUSABLE);
        if grip.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if grip.double_clicked() {
            let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }

        // The search field sits in the middle of the window and gives way last.
        let search_width = (bar.width() * 0.3).clamp(200.0, 380.0);
        let search = egui::Rect::from_center_size(bar.center(), vec2(search_width, 28.0));
        let left = egui::Rect::from_min_max(
            bar.min + vec2(10.0 + self.title_inset, 0.0),
            pos2(search.left() - 12.0, bar.bottom()),
        );
        let right =
            egui::Rect::from_min_max(pos2(search.right() + 12.0, bar.top()), bar.max - vec2(10.0, 0.0));

        ui.scope_builder(
            UiBuilder::new().max_rect(left).layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if self.menu_button {
                    let button = icon_button(ui, Icon::GripHorizontal, "Menu");
                    Popup::menu(&button).show(|ui| menus::show(ui, &mut self.workspace));
                    ui.add_space(4.0);
                }
                command_button(ui, &mut self.workspace, Command::LeftPanel);
                command_button(ui, &mut self.workspace, Command::Undo);
                command_button(ui, &mut self.workspace, Command::Redo);
                ui.add_space(8.0);
                let name = self.workspace.name();
                let modified = self.workspace.is_modified()
                    && !self.workspace.is_viewing()
                    && !self.workspace.document().objects.is_empty();
                let room = ui.available_width() - if modified { 56.0 } else { 0.0 };
                ui.scope(|ui| {
                    ui.set_max_width(room.max(40.0));
                    rslicer_ui::truncated(ui, &name, Type::Strong, colors(ui).ink);
                });
                if modified {
                    ui.add_space(6.0);
                    label(ui, "Edited", Type::Small).on_hover_text("Changes are not saved yet");
                }
            },
        );

        self.search_button(ui, search);

        ui.scope_builder(
            UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                command_button(ui, &mut self.workspace, Command::RightPanel);
                let more = icon_button(ui, Icon::Ellipsis, "More");
                Popup::menu(&more).show(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for command in
                        [Command::Library, Command::Libraries, Command::Preferences, Command::Shortcuts]
                    {
                        menu_item(ui, &mut self.workspace, command);
                    }
                });
                let words = ui.available_width() > 210.0;
                for (command, sheet, text) in [
                    (Command::Calibrate, Shown::Sheet(Sheet::Calibrate), "Calibrate"),
                    (Command::Printers, Shown::Printers, "Printers"),
                ] {
                    let clicked = if words {
                        ui.add(Button::quiet(text).icon(command.icon())).clicked()
                    } else {
                        icon_toggle(ui, command.icon(), text, self.sheet() == Some(sheet), 28.0).clicked()
                    };
                    if clicked {
                        self.workspace.run(command);
                    }
                }
            },
        );
    }

    /// Looks like a field, opens the command palette.
    fn search_button(&mut self, ui: &mut Ui, rect: egui::Rect) {
        let c = colors(ui);
        let response = ui.interact(rect, Id::unique("search-anything"), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, "Search anything"));
        let fill = if response.hovered() { c.hover } else { c.raised };
        ui.painter().rect(rect, RADIUS, fill, egui::Stroke::new(1.0, c.line), egui::StrokeKind::Inside);
        Icon::Search.paint(ui.painter(), rect.left_center() + vec2(16.0, 0.0), 15.0, c.ink_3);
        let at = rect.left_center() + vec2(30.0, 0.0);
        let text = if rect.width() > 300.0 { "Search settings, actions, objects" } else { "Search anything" };
        let room = egui::Rect::from_min_max(rect.min, rect.max - vec2(62.0, 0.0));
        let painter = ui.painter().with_clip_rect(room);
        painter.text(at, egui::Align2::LEFT_CENTER, text, Type::Body.font(), c.ink_3);
        let keys = keys_text(ui.ctx(), self.workspace.shortcuts.keys(Command::Palette));
        let at = rect.right_center() - vec2(10.0, 0.0);
        ui.painter().text(at, egui::Align2::RIGHT_CENTER, keys, Type::Small.font(), c.ink_3);
        focus_ring(ui, &response, rect);
        if response.clicked() {
            self.workspace.run(Command::Palette);
        }
    }
}
