//! What to do with an empty project, and with an empty plate.

use egui::{Align2, Id, Ui, pos2, vec2};
use rslicer_ui::theme::{Type, colors, row_height, space};
use rslicer_ui::{Button, Icon, Surface, drop_target, label, label_color};

use crate::state::command::Command;
use crate::state::customizing::ADDS;
use crate::state::workspace::Tool;
use crate::view::shell::{Slot, cover};
use crate::view::{Layout, Shell, tip};

impl Shell {
    pub(in crate::view) fn has_drop_target(&self) -> bool {
        let w = &self.workspace;
        w.stage().place().is_of_project() && !w.is_viewing() && w.document().objects.is_empty()
    }

    pub(super) fn empty_project(&mut self, ui: &mut Ui, layout: &Layout) {
        let recent = self.workspace.recent_files(3);
        let rows = recent.len() as f32 * row_height(ui) + if recent.is_empty() { 0.0 } else { space::L };
        let rect = layout.center(vec2(380.0, 252.0 + rows));
        cover(ui, Id::unique("drop target"), rect);
        let is_over = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        drop_target(&mut child, rect.size(), is_over, |ui| {
            let c = colors(ui);
            ui.spacing_mut().item_spacing = vec2(space::XS, space::S);
            label(ui, if is_over { "Let go to open" } else { "Drop a model here" }, Type::Title);
            label_color(ui, "Models, projects, drawings and G-code", Type::Small, c.ink_2);
            ui.add_space(space::S);
            let open = Button::primary("Open…").icon(Icon::FolderOpen).min_width(148.0);
            if ui.add(open).on_hover_text(tip(ui, &self.workspace, Command::Open)).clicked() {
                self.workspace.run(Command::Open);
            }
            ui.add_space(space::M);
            label_color(ui, "or start with a shape", Type::Small, c.ink_2);
            for row in ADDS.chunks(4) {
                centered_row(ui, row, |ui, command| {
                    let name = command.title().trim_start_matches("Add ");
                    let name = name[..1].to_uppercase() + &name[1..];
                    if ui.add(Button::quiet(&name).icon(command.icon())).clicked() {
                        self.workspace.run(*command);
                    }
                });
            }
            if recent.is_empty() {
                return;
            }
            ui.add_space(space::S);
            for path in &recent {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let button = ui.add(Button::quiet(&name).icon(Icon::File));
                if button.on_hover_text(path.display().to_string()).clicked() {
                    self.workspace.open(path, None);
                }
            }
        });
    }

    /// On a plate without objects, while there are some on others.
    pub(super) fn empty_plate(&mut self, ui: &mut Ui, layout: &Layout) {
        let w = &self.workspace;
        let plate = w.plate();
        let is_empty = !w.document().objects.is_empty() && w.document().on_plate(plate).next().is_none();
        if !is_empty || w.tool != Tool::Select || self.viewport.is_turning {
            return;
        }
        let Some(at) = self.project(w.plate_bounds(plate).center()) else { return };
        let most = vec2(layout.stage.width(), 36.0);
        // Around its middle, for which the size is not needed.
        let slot = Slot { pivot: Align2::CENTER_CENTER, at, most, backdrop: layout.backdrop };
        if !layout.stage.contains(pos2(at.x, at.y)) {
            return;
        }
        let margin = egui::Margin { left: 12, right: 4, top: 4, bottom: 4 };
        slot.show(ui, Id::unique("empty plate"), Surface::bar().margin(margin), |ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            label_color(ui, "This plate is empty", Type::Body, colors(ui).ink_2);
            if ui.add(Button::new("Add a model…").icon(Icon::Import)).clicked() {
                self.workspace.run(Command::Import);
            }
        });
    }
}

/// Buttons in the middle of a column. Their width is known from the frame before.
fn centered_row<T>(ui: &mut Ui, items: &[T], mut add: impl FnMut(&mut Ui, &T)) {
    let id = ui.auto_id_with("centered row");
    let known: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    let used = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(((ui.available_width() - known) / 2.0).max(0.0));
        let start = ui.cursor().left();
        items.iter().for_each(|item| add(ui, item));
        ui.min_rect().right() - start
    });
    if (used.inner - known).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, used.inner));
        ui.ctx().request_discard("measuring a row");
    }
}
