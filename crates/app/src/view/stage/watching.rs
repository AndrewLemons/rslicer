//! The plate of a printer, with its print as far as that has come. It is the scene of the project, only that nothing in it can
//! be changed.

use std::sync::Arc;

use egui::{Id, Role, Sense, Ui, WidgetInfo};
use glam::Vec3;
use rslicer_model::BuildVolume;
use rslicer_render::{Aabb, Bed, ColorMode, Room, Scene, ToolpathView, Visibility};
use rslicer_ui::growing_rule;

use super::{bed_of, look, pictures};
use crate::state::watching::{Growing, OnStage};
use crate::view::shell::cover;
use crate::view::{Layout, Region, Shell};

impl Shell {
    pub(super) fn printer_scene(&mut self, ui: &mut Ui, layout: &Layout, animate: bool) {
        let rect = layout.window;
        let shown = self.watched();
        let (volume, growing) = match &shown {
            Some((_, OnStage::Print(growing))) => (growing.volume.clone(), Some(growing)),
            Some((_, OnStage::Plate(volume))) => (volume.clone(), None),
            _ => return self.viewport.view.paint(ui, rect, &self.viewport.render, Scene::new(look(ui))),
        };
        let response = ui.interact(rect, Id::unique("watched plate"), Sense::click_and_drag());
        self.begins(Region::Stage, response.id);
        let text = if growing.is_some() { "The print on its plate" } else { "The plate of the printer" };
        response.widget_info(|| WidgetInfo::labeled(Role::Image, true, text));

        let room = Room::all(layout.free);
        self.viewport.view.make_room(rect, room, animate);
        let id = shown.as_ref().map(|(id, _)| id.clone()).unwrap_or_default();
        let bounds = framed(&volume, growing);
        match &mut self.viewport.away {
            Some((_, of)) if *of == id => {}
            Some((_, of)) => {
                *of = id;
                self.viewport.view.frame(&bounds, pictures::FILLED, animate);
            }
            away => {
                *away = Some((self.viewport.view.pose(), id));
                self.viewport.view.look(rslicer_render::View::Default, false);
                self.viewport.view.frame(&bounds, pictures::FILLED, false);
            }
        }
        if response.double_clicked() {
            self.viewport.view.frame(&bounds, pictures::FILLED, animate);
        }
        self.navigate(ui, &response, true, false);

        let mut scene = Scene::new(look(ui));
        let origin = -volume.bounds().min.as_vec3().with_z(0.0);
        scene.beds.push(bed_of(&volume, origin, true));
        if let Some(growing) = growing.filter(|growing| growing.layers > 0) {
            let device = self.viewport.render.device.clone();
            // Of its filaments, as it looks on the printer.
            let path = self.viewport.paths.get(&device, ui.ctx(), &growing.lines, ColorMode::Filament);
            scene.toolpaths.extend(path.map(|path| ToolpathView {
                path,
                offset: origin,
                layers: [0, growing.layers - 1],
                moves: growing.lines.layer_moves(growing.layers - 1).len(),
                visibility: Visibility::default(),
                palette: growing.colors.clone(),
                focus_top: false,
                fade: 0.0,
            }));
        }
        self.viewport.view.paint(ui, rect, &self.viewport.render, scene);
        let shortages = self.viewport.take_shortages();
        self.workspace.tell_shortages(shortages);
        rslicer_ui::theme::focus_ring(ui, &response, layout.stage);
    }

    /// Back at the project, the camera stands as it did.
    pub(super) fn come_back(&mut self) {
        if let Some((pose, _)) = self.viewport.away.take() {
            self.viewport.view.resume(pose);
        }
    }

    /// How high the print is, at the right edge.
    pub(in crate::view) fn print_rule(&self, ui: &mut Ui, layout: &Layout, growing: &Growing) {
        let area = layout.layer_rule;
        cover(ui, Id::unique("print rule"), area);
        rslicer_ui::Surface::panel().backdrop(layout.backdrop).paint(ui, area);
        let tops: Vec<f32> = growing.lines.layers().iter().map(|layer| layer.z).collect();
        growing_rule(ui, Id::unique("print height"), area, &tops, growing.layers);
    }
}

/// All of the plate, and as high as the print will be: the camera does not move while it grows.
fn framed(volume: &Arc<BuildVolume>, growing: Option<&Growing>) -> Aabb {
    let bed = volume.bounds();
    let mut size = (bed.max - bed.min).as_vec3();
    size.z = growing.map_or(0.0, |growing| growing.lines.bounds().max.z.max(0.0));
    let rim = Vec3::new(Bed::MARGIN, Bed::MARGIN, 0.0);
    Aabb { min: -rim, max: size + rim }
}
