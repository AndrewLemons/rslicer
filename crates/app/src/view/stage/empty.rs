//! What to do with an empty project, and with an empty plate.

use std::path::PathBuf;

use egui::{Align, Align2, Id, Layout as Lay, Pos2, Rect, Shape, Stroke, Ui, vec2};
use glam::Vec2;
use rslicer_model::Outline;
use rslicer_render::{Aabb, Bed};
use rslicer_ui::theme::{Type, colors, row_height, size, space};
use rslicer_ui::{Button, Icon, Surface, drop_target, label, label_color};

use crate::state::command::Command;
use crate::state::customizing::ADDS;
use crate::state::workspace::Tool;
use crate::view::shell::{Slot, cover};
use crate::view::{Layout, Shell, menu_item, tip};

/// What most start with who have no model.
const FIRST: [(Command, &str); 3] =
    [(Command::AddCube, "Cube"), (Command::AddCylinder, "Cylinder"), (Command::AddText, "Text")];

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
        let mut free = layout.free;
        if let Some(cluster) =
            layout.cluster.filter(|cluster| free.center().x - WIDTH / 2.0 < cluster.right())
        {
            free.min.x = cluster.right();
        }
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
            // The dock has all of them too.
            label_color(ui, "or start with", Type::Small, c.ink_2);
            let width = |ui: &Ui| {
                let more = Button::quiet("More").trailing(Icon::ChevronDown).natural_width(ui);
                let words = FIRST.map(|(_, name)| Button::quiet(name).natural_width(ui));
                words.iter().sum::<f32>() + more + 3.0 * space::XS
            };
            let size = vec2(width(ui), size::PRIMARY);
            ui.allocate_ui_with_layout(size, Lay::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                for (command, name) in FIRST {
                    if ui.add(Button::quiet(name)).clicked() {
                        self.workspace.run(command);
                    }
                }
                let more = ui.add(Button::quiet("More").trailing(Icon::ChevronDown));
                rslicer_ui::menu(&more).gap(space::M).show(|ui| {
                    for command in ADDS.into_iter().filter(|add| FIRST.iter().all(|(first, _)| first != add))
                    {
                        menu_item(ui, &mut self.workspace, command);
                    }
                });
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
        let area = self.plate_outline(bounds);
        ui.painter().add(Shape::convex_polygon(
            area,
            c.accent.gamma_multiply(0.14),
            Stroke::new(2.0, c.accent),
        ));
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

    /// The edge of a plate as it is drawn, on the screen: with its rim and its corners.
    fn plate_outline(&self, bounds: Aabb) -> Vec<Pos2> {
        let front = self.viewport.bed_print.front();
        let (min, max) = (bounds.min.truncate() - Bed::MARGIN, bounds.max.truncate() + Bed::MARGIN);
        let min = min - Vec2::Y * front;
        let is_round = matches!(self.workspace.volume().outline, Outline::Circle { .. });
        let radius = if is_round { (max.x - min.x) / 2.0 } else { Bed::CORNER };
        const STEPS: u32 = 12;
        let quarters = [(max.x, max.y, 0.0), (min.x, max.y, 1.0), (min.x, min.y, 2.0), (max.x, min.y, 3.0)];
        let corners = quarters.into_iter().flat_map(|(x, y, quarter)| {
            let out = Vec2::new(if x == max.x { 1.0 } else { -1.0 }, if y == max.y { 1.0 } else { -1.0 });
            let middle = Vec2::new(x, y) - out * radius;
            (0..=STEPS).map(move |step| {
                let turn = (quarter + step as f32 / STEPS as f32) * std::f32::consts::FRAC_PI_2;
                middle + Vec2::from_angle(turn) * radius
            })
        });
        corners.filter_map(|at| self.project(at.extend(bounds.min.z))).collect()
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
        let (most, within) = (vec2(layout.free.width(), 36.0), layout.free.x_range());
        let slot = Slot { pivot: Align2::CENTER_CENTER, at, most, within, backdrop: layout.backdrop };
        if !layout.free.contains(at) {
            return;
        }
        let margin = egui::Margin { left: 12, right: 4, top: 4, bottom: 4 };
        slot.show(ui, Id::unique("empty plate"), Surface::bar().margin(margin), |ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            label_color(ui, "This plate is empty", Type::Body, colors(ui).ink_2);
            if ui.add(Button::new("Open…").icon(Icon::FolderOpen)).clicked() {
                self.workspace.run(Command::Import);
            }
        });
    }
}
