//! What is being printed: plates, objects and, once sliced, the toolpath legend.

mod legend;
mod objects;
mod plates;

use egui::{Id, Ui, vec2};
use rslicer_model::{Object, ObjectId, PlateId};
use rslicer_ui::theme::colors;
use rslicer_ui::{Button, Icon, Type, hairline};

use self::objects::{FEW, rows_below};
use crate::view::{Shell, region_title};

const MARGIN: f32 = 10.0;

#[derive(Default)]
pub struct LeftPanel {
    /// Whether the rows of an object are shown. Decided when it gets some, and after that by the user.
    open: std::collections::HashMap<ObjectId, bool>,
    renaming: Option<(ObjectId, String, bool)>,
    /// Height of all rows of the object list, from the last frame.
    list_height: f32,
}

impl LeftPanel {
    /// Objects start closed where their rows would hide everything else.
    fn begin(&mut self, objects: &rslicer_model::List<Object>, plate: Option<PlateId>) {
        let rows = |object: &Object| rows_below(object, plate);
        if objects.iter().all(|object| rows(object) == 0 || self.open.contains_key(&object.id)) {
            return;
        }
        let is_calm = objects.iter().map(|object| rows(object)).sum::<usize>() <= FEW[1];
        for object in objects.iter().filter(|object| rows(object) > 0) {
            self.open.entry(object.id).or_insert(is_calm && rows(object) <= FEW[0]);
        }
    }

    pub fn close_editor(&mut self) {
        self.renaming = None;
        self.open.clear();
    }
}

pub fn region_id() -> Id {
    Id::unique("region-left")
}

impl Shell {
    pub(super) fn left_panel(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(MARGIN as i8, 6));
        if self.workspace.is_viewing() {
            frame.show(ui, |ui| {
                let name = self.workspace.name();
                region_title(ui, "G-code file", |_| {});
                rslicer_ui::truncated(ui, &name, Type::Strong, colors(ui).ink);
                ui.add_space(8.0);
                if let Some((plates, shown)) = self.workspace.viewed_plates() {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                        for plate in plates.iter() {
                            let mut on = *plate == shown;
                            if rslicer_ui::chip(ui, &mut on, &format!("Plate {plate}"), None).clicked() {
                                self.workspace.view_plate(*plate);
                            }
                        }
                    });
                    ui.add_space(8.0);
                }
                if ui.add(Button::new("Close file").icon(Icon::X)).clicked() {
                    self.workspace.close_view();
                }
                ui.add_space(8.0);
            });
            hairline(ui);
            // It may just have been closed.
            if self.workspace.is_viewing() {
                frame.show(ui, |ui| self.legend(ui));
            }
            return;
        }
        frame.show(ui, |ui| self.plates(ui));
        hairline(ui);
        let legend =
            self.workspace.shows_toolpaths() && self.workspace.result(self.workspace.plate()).is_some();
        let height = ui.available_height();
        // The list takes what it needs before the legend, up to half.
        let objects = if legend {
            (self.left.list_height + 46.0).clamp(110.0, (height * 0.5).max(110.0))
        } else {
            height
        };
        ui.allocate_ui(vec2(ui.available_width(), objects), |ui| {
            ui.set_min_height(objects);
            frame.show(ui, |ui| self.objects(ui));
        });
        if legend {
            hairline(ui);
            frame.show(ui, |ui| self.legend(ui));
        }
    }
}
