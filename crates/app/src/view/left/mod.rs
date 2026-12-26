//! What is being printed: plates, objects and, once sliced, the toolpath legend.

mod legend;
mod objects;
mod plates;

use egui::{Align, Id, Layout, Rect, Stroke, Ui, UiBuilder, vec2};
use rslicer_model::PlateId;
use rslicer_ui::theme::{Type, colors, row_height, size, space};
use rslicer_ui::{Button, Icon, hairline, icon_button, label, section_header, truncated};

use crate::state::command::Command;
use crate::state::tree::Node;
use crate::view::{Shell, command_button};

/// Rows reach a little further to the sides than headings and pictures, so that what is in them lines up.
const ROW_MARGIN: f32 = space::S;
/// How little of the list of objects the legend leaves: a heading and two rows.
const LEAST: f32 = 100.0;
/// How much of the panel the list of objects may take from the legend.
const SHARE: f32 = 0.45;

#[derive(Default)]
pub struct LeftPanel {
    /// Height of all rows of the object list, from the last frame.
    list_height: f32,
    /// How far the object list is scrolled.
    list_offset: f32,
    /// How far the row of plates is scrolled.
    plates_offset: f32,
    /// Where it is to scroll to.
    plates_to: Option<f32>,
    /// The row that has the focus.
    focused: Option<Node>,
    /// The filament that rows do not tell, because most of them have it and there is little room.
    usual_filament: Option<usize>,
    /// The plate that was on show in the last frame. Another one is brought into view.
    shown_plate: Option<PlateId>,
}

/// The empty part of the object list, which takes the focus for the whole region.
fn region_id() -> Id {
    Id::unique("region-left")
}

/// Height of the row at the bottom.
const FOOTER: f32 = 40.0;
/// With the padding of a button, its icon stands where headings begin.
const FOOTER_INSET: f32 = space::HAIR;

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
        let mut ui =
            ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(FOOTER_INSET, 0.0))).layout(row));
        ui.spacing_mut().item_spacing.x = 0.0;
        // The words say it alone where there is no room for the icons as well.
        const BOTH: f32 = 232.0;
        for command in [Command::Calibrate, Command::Library] {
            let button = Button::quiet(command.title().trim_end_matches('…'));
            let button = if rect.width() < BOTH { button } else { button.icon(command.icon()) };
            if ui.add(button).clicked() {
                self.workspace.run(command);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(space::INSET - FOOTER_INSET - AROUND);
            command_button(ui, &mut self.workspace, Command::Preferences);
        });
    }

    fn project_list(&mut self, ui: &mut Ui) {
        if self.workspace.is_viewing() {
            wide(ui, |ui| self.viewed_file(ui));
            hairline(ui);
            // It may just have been closed.
            if self.workspace.is_viewing() {
                self.legend(ui);
            }
            return;
        }
        wide(ui, |ui| self.plates(ui));
        hairline(ui);
        let has_legend =
            self.workspace.shows_toolpaths() && self.workspace.result(self.workspace.plate()).is_some();
        let height = ui.available_height();
        // The list takes what its rows need, and the legend all of the rest.
        let most = (height * SHARE).max(LEAST);
        let objects = if has_legend { self.left.list_height.min(most) } else { height };
        let top = ui.cursor().top();
        ui.allocate_ui(vec2(ui.available_width(), objects), |ui| {
            ui.set_min_height(objects);
            self.objects(ui, top);
        });
        if has_legend {
            hairline(ui);
            self.legend(ui);
        }
    }

    /// What is on show is a file, and no part of a project.
    fn viewed_file(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        header(ui, "G-code file", None, |ui| {
            if icon_button(ui, Icon::X, "Close file").clicked() {
                self.workspace.run(Command::CloseFile);
            }
        });
        truncated(ui, &self.workspace.name(), Type::Strong, c.ink);
        if let Some(short) = self.workspace.viewed_in_short() {
            ui.add_space(space::HAIR);
            label(ui, &short, Type::Small);
        }
        if let Some((plates, shown)) = self.workspace.viewed_plates() {
            ui.add_space(space::M);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::XS, space::XS);
                for plate in plates.iter() {
                    let mut on = *plate == shown;
                    if rslicer_ui::chip(ui, &mut on, &format!("Plate {plate}"), None).clicked() {
                        self.workspace.view_plate(*plate);
                    }
                }
            });
        }
        ui.add_space(space::S);
    }
}

/// How far a button reaches beyond its icon.
const AROUND: f32 = (size::TARGET - size::ICON) / 2.0;

/// A heading with buttons, the last of which ends with its icon where the pictures and rows below do.
fn header(ui: &mut Ui, title: &str, count: Option<&str>, buttons: impl FnOnce(&mut Ui)) {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), row_height(ui)));
    let mut ui = ui.new_child(UiBuilder::new().max_rect(rect.with_max_x(rect.right() + AROUND)));
    section_header(&mut ui, title, count, buttons);
}

/// With the margin of headings.
fn wide<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let margin = egui::Margin::symmetric(space::INSET as i8, space::XS as i8);
    egui::Frame::new().inner_margin(margin).show(ui, add).inner
}
