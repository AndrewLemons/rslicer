//! What is being printed: plates, objects and, once sliced, the toolpath legend.

mod legend;
mod objects;
mod plates;

use egui::{Align, Id, Layout, Rect, Stroke, Ui, UiBuilder, vec2};
use rslicer_model::{Object, ObjectId, PlateId};
use rslicer_ui::theme::{colors, space};
use rslicer_ui::{Button, Icon, Type, hairline};

use self::objects::{FEW, rows_below};
use crate::state::command::Command;
use crate::view::{Shell, command_button, region_title};

const MARGIN: f32 = space::INSET;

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

/// The empty part of the object list, which takes the focus for the whole region.
fn region_id() -> Id {
    Id::unique("region-left")
}

/// Height of the row at the bottom.
const FOOTER: f32 = 40.0;

impl Shell {
    pub(super) fn left_panel(&mut self, ui: &mut Ui) {
        let all = ui.max_rect();
        let foot = all.with_min_y(all.bottom() - FOOTER);
        let mut body = ui.new_child(UiBuilder::new().max_rect(all.with_max_y(foot.top())));
        body.set_clip_rect(ui.clip_rect().intersect(body.max_rect()));
        body.spacing_mut().item_spacing.y = 0.0;
        if self.workspace.stage().place().is_of_project() {
            self.project_list(&mut body);
        } else {
            self.printer_list(&mut body);
        }
        self.footer(ui, foot);
    }

    /// What is not a part of the way from a model to a print.
    fn footer(&mut self, ui: &mut Ui, rect: Rect) {
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, colors(ui).line));
        let row = Layout::left_to_right(Align::Center);
        let mut ui = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(space::S, 0.0))).layout(row));
        ui.spacing_mut().item_spacing.x = 0.0;
        for (command, icon) in [(Command::Calibrate, Icon::FlaskConical), (Command::Library, Icon::Library)] {
            let button = ui.add(Button::quiet(command.title().trim_end_matches('…')).icon(icon));
            if button.clicked() {
                self.workspace.run(command);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            command_button(ui, &mut self.workspace, Command::Preferences);
        });
    }

    fn project_list(&mut self, ui: &mut Ui) {
        let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(MARGIN as i8, 4));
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
