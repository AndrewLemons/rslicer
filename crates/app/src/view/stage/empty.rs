//! What to do with an empty project, and with an empty plate.

use std::path::PathBuf;

use egui::{Align, Align2, Id, Layout as Lay, Pos2, Rect, Shape, Stroke, Ui, pos2, vec2};
use glam::Vec3;
use rslicer_render::Bed;
use rslicer_ui::theme::{Type, colors, row_height, size, space};
use rslicer_ui::{Button, Icon, Surface, drop_target, icon_button, label, label_color};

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
        const WIDTH: f32 = 320.0;
        const HEIGHT: f32 = 184.0;
        let recent = self.workspace.recent_files(3);
        let rows = recent.len() as f32 * row_height(ui) + if recent.is_empty() { 0.0 } else { space::L };
        // On the smallest screens the view controls are in the way.
        let controls = layout.view_controls().rect();
        let free = if layout.free.min.x < controls.right() && layout.free.width() < WIDTH {
            layout.free.with_min_x(controls.right() + space::GAP)
        } else {
            layout.free
        };
        let size = vec2(WIDTH, HEIGHT + rows).min(free.size() - vec2(space::GAP, space::GAP));
        // On the middle of the plate, as far as it fits in there.
        let middle = self.plate_middle().unwrap_or(free.center());
        let room = free.shrink2(size / 2.0);
        let rect = Rect::from_center_size(middle.clamp(room.min, room.max), size);
        cover(ui, Id::unique("drop target"), rect);
        Surface::panel().backdrop(layout.backdrop).paint(ui, rect);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        drop_target(&mut child, rect.size(), false, |ui| {
            let c = colors(ui);
            ui.spacing_mut().item_spacing = vec2(space::XS, space::S);
            label(ui, "Drop a model here", Type::Title);
            label_color(ui, "STL, 3MF, STEP, OBJ", Type::Small, c.ink_2);
            ui.add_space(space::S);
            let open = Button::raised("Open…").icon(Icon::FolderOpen).min_width(148.0);
            if ui.add(open).on_hover_text(tip(ui, &self.workspace, Command::Open)).clicked() {
                self.workspace.run(Command::Open);
            }
            ui.add_space(space::S);
            for path in &recent {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let button = ui.add(Button::quiet(&name).icon(Icon::File));
                if button.on_hover_text(path.display().to_string()).clicked() {
                    self.workspace.open(path, None);
                }
            }
            if !recent.is_empty() {
                ui.add_space(space::S);
            }
            let room = ui.available_width() - 2.0 * space::M;
            // The dock has all of them too.
            let adds = &ADDS[..ADDS.len().min((room / size::TARGET) as usize)];
            let count = adds.len() as f32;
            let gap = ((room - count * size::TARGET) / (count - 1.0).max(1.0)).clamp(0.0, space::M);
            let width = count * (size::TARGET + gap) - gap;
            ui.allocate_ui_with_layout(vec2(width, size::PRIMARY), Lay::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for &command in adds {
                    let name = command.title().trim_start_matches("Add ");
                    let name = name[..1].to_uppercase() + &name[1..];
                    if icon_button(ui, command.icon(), &name).clicked() {
                        self.workspace.run(command);
                    }
                }
            });
        });
    }

    /// Where the middle of the plate in use is on the screen.
    fn plate_middle(&self) -> Option<Pos2> {
        self.project(self.workspace.plate_bounds(self.workspace.plate()).center())
    }

    /// The plate, while files are held over the window: they go on it.
    pub(super) fn drop_here(&self, ui: &Ui, layout: &Layout, files: &[PathBuf]) {
        let c = colors(ui);
        let bounds = self.workspace.plate_bounds(self.workspace.plate());
        let front = Vec3::Y * self.viewport.bed_print.front();
        let (min, max) = (bounds.min - Bed::MARGIN - front, bounds.max + Bed::MARGIN);
        let corners = [(min.x, min.y), (max.x, min.y), (max.x, max.y), (min.x, max.y)];
        let corners = corners.map(|(x, y)| self.project(Vec3::new(x, y, bounds.min.z)));
        if let [Some(a), Some(b), Some(c_), Some(d)] = corners {
            let area = vec![a, b, c_, d];
            let line = Stroke::new(2.0, c.accent);
            ui.painter().add(Shape::convex_polygon(area, c.accent.gamma_multiply(0.14), line));
        }
        let text = self.workspace.drop_hint(files);
        let width = layout.stage.width() - 2.0 * space::XXL;
        let mut job = egui::text::LayoutJob::simple_singleline(text, Type::Title.font(), c.ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let text = ui.painter().layout_job(job);
        let size = text.size() + 2.0 * vec2(space::XL, space::L);
        let middle = self.plate_middle().unwrap_or(layout.free.center());
        let room = layout.stage.shrink2(size / 2.0);
        let around = Rect::from_center_size(middle.clamp(room.min, room.max), size);
        Surface::panel().paint(ui, around);
        ui.painter().galley(around.min + vec2(space::XL, space::L), text, c.ink);
    }

    /// On a plate without objects, while there are some on others.
    pub(super) fn empty_plate(&mut self, ui: &mut Ui, layout: &Layout) {
        let w = &self.workspace;
        let plate = w.plate();
        let is_empty = !w.document().objects.is_empty() && w.document().on_plate(plate).next().is_none();
        if !is_empty || w.tool != Tool::Select || self.viewport.is_turning {
            return;
        }
        let Some(at) = self.plate_middle() else { return };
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
