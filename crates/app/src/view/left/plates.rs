//! The plates of the project, as pictures.

use egui::{Id, Popup, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use rslicer_model::PlateId;
use rslicer_ui::theme::{RADIUS, colors, focus_ring};
use rslicer_ui::{Icon, Type, icon_button};

use crate::state::command::Command;
use crate::view::{Shell, menu_item, region_title};

impl Shell {
    pub(super) fn plates(&mut self, ui: &mut Ui) {
        region_title(ui, "Plates", |ui| {
            let add = icon_button(ui, Icon::Plus, "Add plate");
            if add.clicked() {
                self.workspace.run(Command::NewPlate);
            }
        });
        let document = self.workspace.document().clone();
        let gap = 8.0;
        let width = ((ui.available_width() - gap) / 2.0).floor();
        let size = vec2(width, 92.0);
        let rows = document.plates.len().div_ceil(2);
        let height = rows as f32 * (size.y + gap);
        ScrollArea::vertical().id_salt("plates").max_height(height.min(2.35 * (size.y + gap))).show(
            ui,
            |ui| {
                ui.spacing_mut().item_spacing = vec2(gap, gap);
                let plates: Vec<PlateId> = document.plates.iter().map(|p| p.id).collect();
                for pair in plates.chunks(2) {
                    ui.horizontal(|ui| {
                        for plate in pair {
                            self.plate_card(ui, *plate, size);
                        }
                    });
                }
            },
        );
    }

    fn plate_card(&mut self, ui: &mut Ui, id: PlateId, size: egui::Vec2) {
        let c = colors(ui);
        let document = self.workspace.document().clone();
        let (name, active) = (document.plate_name(id), self.workspace.plate() == id);
        let (_, rect) = ui.allocate_space(size);
        let response = ui.interact(rect, Id::unique(("plate", id)), Sense::click());
        response.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, active, &name));
        let picture = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 22.0));
        ui.painter().rect_filled(picture, RADIUS, c.scene[1]);
        if let Some(texture) = self.viewport.thumbnail(ui, &self.workspace, id) {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            egui::Image::new((texture, picture.size()))
                .uv(uv)
                .corner_radius(RADIUS)
                .alt_text(&name)
                .paint_at(ui, picture);
        }
        let stroke = match (active, response.hovered()) {
            (true, _) => Stroke::new(2.0, c.accent),
            (_, true) => Stroke::new(1.0, c.outline),
            _ => Stroke::new(1.0, c.line),
        };
        ui.painter().rect_stroke(picture, RADIUS, stroke, StrokeKind::Inside);
        focus_ring(ui, &response, rect);

        let slicing = self.workspace.is_slicing(id);
        let (icon, ink, state) = if slicing {
            (Some(Icon::Hourglass), c.ink_3, "Slicing")
        } else if self.workspace.is_stale(id) {
            (Some(Icon::History), c.changed, "Toolpaths are out of date")
        } else if self.workspace.is_sliced(id) {
            (Some(Icon::CircleCheck), c.success, "Sliced")
        } else {
            (None, c.ink_3, "Not sliced yet")
        };
        let mut right = rect.right() - 2.0;
        if let Some(icon) = icon {
            icon.paint(ui.painter(), pos2(right - 8.0, rect.bottom() - 10.0), 14.0, ink);
            right -= 20.0;
        }
        if document.plate(id).is_some_and(|p| p.locked) {
            Icon::Lock.paint(ui.painter(), pos2(right - 8.0, rect.bottom() - 10.0), 13.0, c.ink_3);
            right -= 18.0;
        }
        let text =
            Rect::from_min_max(pos2(rect.left() + 2.0, rect.bottom() - 21.0), pos2(right, rect.bottom()));
        let builder =
            egui::UiBuilder::new().max_rect(text).layout(egui::Layout::left_to_right(egui::Align::Center));
        // A separate child, because a scope would move the cursor of the row back to the end of the name.
        let (style, ink) = if active { (Type::Strong, c.ink) } else { (Type::Body, c.ink_2) };
        rslicer_ui::truncated(&mut ui.new_child(builder), &name, style, ink);
        if response.clicked() || response.secondary_clicked() {
            self.workspace.set_plate(id);
        }
        if response.double_clicked() {
            self.workspace
                .requests
                .push(crate::state::workspace::Request::Frame(self.workspace.plate_bounds(id)));
        }
        Popup::context_menu(&response).show(|ui| {
            for command in
                [Command::DuplicatePlate, Command::LockPlate, Command::Arrange, Command::DeletePlate]
            {
                menu_item(ui, &mut self.workspace, command);
            }
        });
        response.on_hover_text(state);
    }
}
