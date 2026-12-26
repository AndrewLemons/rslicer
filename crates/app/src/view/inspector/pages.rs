//! Pages on top of the settings that ask for something: a name for a preset, a long text, the corners of an outline.

use egui::{Id, ScrollArea, Sense, Shape, Ui, pos2, vec2};
use rslicer_config::OptionId;
use rslicer_ui::theme::{Type, colors, radius, row_height, size, space};
use rslicer_ui::{
    Button, Icon, NumberField, Segment, Segments, code_area, hairline, icon_button, label, label_color,
    text_area, text_field,
};

use super::padded;
use crate::state::catalogue::{Scope, Setting, ValueKind};
use crate::state::points::{next_point, points, points_text};
use crate::state::settings_list::Target;
use crate::state::settings_view::LONGEST_TEXT;
use crate::view::Shell;

impl Shell {
    /// Asks what a new preset is called and where to list it. All else about it follows from what is open.
    pub(super) fn name_preset(&mut self, ui: &mut Ui, scope: Scope, slot: usize) {
        let c = colors(ui);
        let parent = self.workspace.named(scope, slot).text();
        let count = self.workspace.change_count(scope, slot);
        let offers = self.workspace.offers_for_new(scope);
        let naming = &mut self.settings.naming;
        let hint = "Name of the new preset";
        label(ui, "Name", Type::Heading);
        let field = Id::unique("preset-name");
        let width = ui.available_width();
        let response = text_field(ui, field, hint, &mut naming.name, "Such as “Strong brackets”", width);
        if ui.memory(|m| m.focused().is_none()) {
            response.request_focus();
        }
        let is_left_by = |key| response.lost_focus() && ui.input(|i| i.key_pressed(key));
        let (mut save, mut close) = (is_left_by(egui::Key::Enter), is_left_by(egui::Key::Escape));
        let problem = self.workspace.name_problem(scope, &naming.name);
        if let Some(problem) = problem.filter(|problem| !problem.is_empty()) {
            label_color(ui, problem, Type::Small, c.danger);
        }
        if !offers.is_empty() {
            ui.add_space(space::S);
            label(ui, "List it for", Type::Heading);
            let items: Vec<_> = offers.iter().map(|(_, name)| Segment::new(name)).collect();
            let chosen = offers.iter().position(|(offered, _)| *offered == naming.offered);
            let segments = Segments::new(Id::unique("list-it-for"), "List it for", &items);
            if let Some(picked) = segments.width(width).show(ui, chosen) {
                naming.offered = offers[picked].0;
            }
        }
        ui.add_space(space::S);
        let changes = crate::state::workspace::counted(count, "change");
        let text = format!("Keeps your {changes}, and follows “{parent}” in everything else.");
        label_color(ui, &text, Type::Small, c.ink_2);
        ui.add_space(space::S);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            save |= ui.add_enabled(problem.is_none(), Button::primary("Save")).clicked();
            close |= ui.add(Button::quiet("Cancel")).clicked();
        });
        if save {
            self.workspace.save_new_preset(scope, slot, &naming.name, naming.offered);
        } else if close {
            self.workspace.back();
        }
    }

    /// Long text takes the whole panel instead of a dialog.
    pub(super) fn text_page(&mut self, ui: &mut Ui, target: &Target, id: OptionId) {
        /// For the buttons and the line above them.
        const FOOT: f32 = size::PRIMARY + 2.0 * space::INSET + 1.0;
        let Some(setting) = self.workspace.catalogue.find(id) else { return };
        if self.settings.text.as_ref().is_none_or(|(of, known, _)| (of, *known) != (target, id)) {
            self.settings.text = Some((target.clone(), id, self.workspace.setting_text(target, id)));
        }
        let Some((_, _, text)) = &mut self.settings.text else { return };
        let is_too_long = text.len() > LONGEST_TEXT;
        let height = (ui.available_height() - FOOT).max(80.0);
        let scroll =
            ScrollArea::vertical().id_salt(("text", id)).max_height(height).auto_shrink([false, false]);
        scroll.show(ui, |ui| {
            padded(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::M;
                if !setting.tip.is_empty() {
                    label_color(ui, setting.tip, Type::Small, colors(ui).ink_2);
                }
                if is_too_long {
                    // An editor lays out all of it, which can take more memory than there is.
                    let warning = "This text is too long to edit here. It begins with:";
                    label_color(ui, warning, Type::Body, colors(ui).warning);
                    label(ui, text, Type::Code);
                } else if setting.is_outline() {
                    outline_editor(ui, setting, text);
                } else {
                    let field = Id::unique("block-text");
                    let width = ui.available_width();
                    let used = ui.cursor().top() - ui.min_rect().top();
                    if setting.kind == ValueKind::Block && setting.name != "notes.text" {
                        let line = Type::Code.line_height();
                        let rows = ((height - used - 3.0 * space::INSET) / line).max(4.0) as usize;
                        code_area(ui, field, &setting.title, text, width, rows);
                    } else {
                        text_area(ui, field, &setting.title, text, "", width, 8);
                    }
                }
            });
        });
        hairline(ui);
        let mut done = None;
        padded(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                if !is_too_long && ui.add(Button::primary("Apply")).clicked() {
                    done = Some(true);
                }
                if ui.add(Button::quiet(if is_too_long { "Close" } else { "Cancel" })).clicked() {
                    done = Some(false);
                }
            });
        });
        if let Some(apply) = done {
            if apply {
                self.workspace.set_option(target, id, Some(text), None);
            }
            self.workspace.back();
        }
    }
}

/// The corners of an outline, with a picture of what they come to.
fn outline_editor(ui: &mut Ui, setting: &Setting, text: &mut String) {
    const PICTURE: f32 = 140.0;
    let c = colors(ui);
    let mut corners = points(text);
    let (frame, _) = ui.allocate_exact_size(vec2(ui.available_width(), PICTURE), Sense::hover());
    ui.painter().rect_filled(frame, radius::CARD, c.sunken);
    let ends = |axis: usize| {
        let of_axis = corners.iter().map(|corner| corner[axis] as f32);
        of_axis.fold((f32::MAX, f32::MIN), |(low, high), at| (low.min(at), high.max(at)))
    };
    let ((left, right), (front, back)) = (ends(0), ends(1));
    if corners.len() > 1 {
        let inside = frame.shrink(space::XL);
        let scale = (inside.width() / (right - left).max(1.0)).min(inside.height() / (back - front).max(1.0));
        let middle = pos2((left + right) / 2.0, (front + back) / 2.0);
        // Seen from above, with the front of the printer below.
        let place = |corner: &[f64; 2]| {
            let from = vec2(corner[0] as f32 - middle.x, middle.y - corner[1] as f32);
            frame.center() + from * scale
        };
        let line = egui::Stroke::new(1.5, c.accent);
        ui.painter().add(Shape::closed_line(corners.iter().map(place).collect(), line));
        for (i, corner) in corners.iter().enumerate().take(24) {
            ui.painter().circle_filled(place(corner), 3.0, c.accent);
            if corners.len() <= 8 {
                let at = place(corner) + (frame.center() - place(corner)).normalized() * 11.0;
                let font = Type::Caption.font();
                ui.painter().text(at, egui::Align2::CENTER_CENTER, (i + 1).to_string(), font, c.ink_2);
            }
        }
    }
    let mut is_changed = false;
    let mut gone = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = space::HAIR;
        for (i, corner) in corners.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                let (number, _) = ui.allocate_exact_size(vec2(size::TARGET, row_height(ui)), Sense::hover());
                let font = Type::Small.font();
                ui.painter().text(
                    number.center(),
                    egui::Align2::CENTER_CENTER,
                    (i + 1).to_string(),
                    font,
                    c.ink_2,
                );
                let width = (ui.available_width() - size::TARGET - 2.0 * space::S) / 2.0;
                for (axis, unit) in ["x", "y"].into_iter().enumerate() {
                    let name = format!("Point {}, {unit}", i + 1);
                    let field = NumberField::new(&name, &mut corner[axis]).unit(unit).width(width);
                    is_changed |= field.show(ui, Id::unique((setting.name, i, axis))).changed();
                }
                if icon_button(ui, Icon::X, &format!("Remove point {}", i + 1)).clicked() {
                    gone = Some(i);
                }
            });
        }
    });
    if let Some(gone) = gone {
        corners.remove(gone);
        is_changed = true;
    }
    if ui.add(Button::quiet("Add a point").icon(Icon::Plus).compact()).clicked() {
        corners.push(next_point(&corners));
        is_changed = true;
    }
    if is_changed {
        *text = points_text(&corners);
    }
}
