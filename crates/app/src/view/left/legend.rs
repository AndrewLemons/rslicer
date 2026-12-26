//! What the colors of the toolpaths mean, and how long each kind takes.

use egui::{Id, Ui};
use rslicer_render::ColorMode;
use rslicer_ui::theme::{Type, colors, row_height, size, space};
use rslicer_ui::{
    Button, LegendRow, ScrollArea, Select, SelectItem, color_scale, disclosed, label, label_color,
    section_header,
};

use super::{ROW_MARGIN, wide};
use crate::state::legend::{Group, Legend, Scale, columns};
use crate::state::result::{self, Subject};
use crate::state::units::grams;
use crate::view::{Shell, rgb};

impl Shell {
    pub(super) fn legend(&mut self, ui: &mut Ui) {
        let plate = self.workspace.plate();
        let Some(legend) = self.workspace.legend(plate) else { return };
        let mode = self.workspace.color_mode();
        wide(ui, |ui| {
            section_header(ui, "Toolpaths", None, |ui| {
                if !self.workspace.shows_usual_lines() {
                    let reset = ui.add(Button::link("Reset").compact());
                    if reset.on_hover_text("Shows and hides what is shown and hidden at first").clicked() {
                        self.workspace.show_usual_lines();
                    }
                }
            });
            self.color_by(ui, mode);
            if legend.is_stale {
                label_color(ui, "From before the last change", Type::Small, colors(ui).ink_2);
                ui.add_space(space::XS);
            }
        });
        if legend.is_stale {
            ui.multiply_opacity(0.55);
        }
        let scroll = ScrollArea::vertical().id_salt("legend").auto_shrink([false, false]);
        scroll.show(ui, |ui| {
            // The bar has a place of its own beside the numbers.
            let margin = egui::Margin { left: ROW_MARGIN as i8, right: BAR as i8, top: 0, bottom: 8 };
            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if mode.is_categorical() {
                    if mode == ColorMode::Filament {
                        self.filament_rows(ui, &legend);
                        ui.add_space(space::M);
                    }
                    self.groups(ui, &legend);
                    return;
                }
                self.scale(ui, mode);
                ui.add_space(space::M);
                // Colors stand for values now, and lines can still be hidden.
                let id = Id::unique("legend-lines");
                let is_open = folds(ui, id, "Where the time goes", None);
                disclosed(ui, id, is_open, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    self.groups(ui, &legend);
                });
            });
        });
    }

    fn color_by(&mut self, ui: &mut Ui, mode: ColorMode) {
        let items: Vec<SelectItem> = ColorMode::ALL.iter().map(|m| SelectItem::new(m.label().0)).collect();
        let current = ColorMode::ALL.iter().position(|one| *one == mode);
        ui.horizontal(|ui| {
            label_color(ui, "Color by", Type::Small, colors(ui).ink_2);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let select = Select::new("Color toolpaths by", Id::unique("color-mode"));
                let select = select.quiet().width(ui.available_width()).list_width(200.0);
                if let (_, Some(picked)) = select.show(ui, &items, current) {
                    self.workspace.color_by(ColorMode::ALL[picked]);
                }
            });
        });
        ui.add_space(space::XS);
    }

    fn scale(&mut self, ui: &mut Ui, mode: ColorMode) {
        let Some(range) = self.viewport.value_range() else { return };
        let scale = Scale::new(mode, range.min, range.max);
        let ramp = self.workspace.prefs.ramp();
        let margin = egui::Margin { left: ROW_MARGIN as i8, right: 0, top: 4, bottom: 0 };
        egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            label_color(ui, &scale.title, Type::Small, colors(ui).ink_2);
            ui.add_space(space::XS);
            let color = |at| rgb(ramp.color(at));
            color_scale(ui, mode.label().0, &scale.spoken, color, &scale.ticks);
        });
    }

    fn groups(&mut self, ui: &mut Ui, legend: &Legend) {
        // The bars say the same where names need the room.
        let has_shares = ui.available_width() >= SHARES;
        for (index, group) in legend.groups.iter().enumerate() {
            if index > 0 {
                ui.add_space(space::S);
            }
            // One group alone needs no name.
            if legend.groups.len() > 1 {
                group_header(ui, group, has_shares);
            }
            for row in &group.rows.main {
                self.legend_row(ui, row, has_shares);
            }
            let Some([text, time, share]) = group.rows.rest() else { continue };
            let id = Id::unique(("legend-more", group.name));
            // What a click unfolds comes above the row, so that it reads on from the others.
            let is_open = is_unfolded(ui, id);
            disclosed(ui, id, is_open, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for row in &group.rows.small {
                    self.legend_row(ui, row, has_shares);
                }
            });
            let share = if has_shares { share.as_str() } else { "" };
            let shown = if is_open { ("Show less", None) } else { (text.as_str(), Some([&time, share])) };
            folds(ui, id, shown.0, shown.1);
        }
    }

    fn legend_row(&mut self, ui: &mut Ui, row: &result::LegendRow, has_shares: bool) {
        let [time, share] = columns(row.seconds, row.share);
        let id = Id::unique(("legend", row.subject));
        let color = match row.subject {
            Subject::Kind(kind) => Some(rgb(kind.color())),
            Subject::Waiting => Some(colors(ui).outline),
            Subject::Feature(_) => self.workspace.legend_color(row.subject).map(rgb),
        };
        let line = match (self.workspace.is_visible(row.subject), color) {
            (None, Some(color)) => LegendRow::plain(id, color, &row.label),
            (is_visible, color) => LegendRow::new(id, color, &row.label).hidden(is_visible == Some(false)),
        };
        let line = line.time(&time).share(if has_shares { &share } else { "" });
        let response = line.bar(if share.is_empty() { 0.0 } else { row.share }).show(ui);
        if response.clicked() {
            // Alt picks one line type and hides the rest.
            self.workspace.toggle_lines(row.subject, ui.input(|i| i.modifiers.alt));
        }
        let about = row.subject.about();
        response.on_hover_ui(|ui| {
            if !share.is_empty() {
                label(ui, &format!("{share} of the time"), Type::Strong);
            }
            label_color(ui, about, Type::Small, colors(ui).ink_2);
        });
    }

    fn filament_rows(&mut self, ui: &mut Ui, legend: &Legend) {
        let total: f32 = legend.summary.filaments.iter().map(|used| used.grams).sum();
        for used in &legend.summary.filaments {
            let color = rgb(crate::state::project::color(self.workspace.document(), used.slot));
            let name = self.workspace.presets().filament_name(used.slot).to_owned();
            ui.horizontal(|ui| {
                ui.set_min_height(row_height(ui));
                ui.spacing_mut().item_spacing.x = space::S;
                ui.add_space(ROW_MARGIN);
                rslicer_ui::number_swatch(ui, color, used.slot + 1);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(space::M);
                    let share = if total > 0.0 { used.grams / total * 100.0 } else { 0.0 };
                    let about = format!("{:.1} m · {share:.0}% of the filament", used.meters);
                    label(ui, &grams(used.grams), Type::Value).on_hover_text(about);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        rslicer_ui::truncated(ui, &name, Type::Body, colors(ui).ink);
                    });
                });
            });
        }
    }
}

/// Where the scroll bar of the legend is.
const BAR: f32 = size::ICON_SMALL;

/// Shares have a column of their own from this width on.
const SHARES: f32 = 264.0;

/// What a group of rows takes together.
fn group_header(ui: &mut Ui, group: &Group, has_shares: bool) {
    let [time, share] = columns(group.seconds, group.share);
    let c = colors(ui);
    ui.horizontal(|ui| {
        ui.set_min_height(row_height(ui));
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(ROW_MARGIN);
        let name = label(ui, group.name, Type::Heading);
        ui.ctx().accesskit_node_builder(name.id, |node| node.set_role(egui::accesskit::Role::Heading));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(ROW_MARGIN);
            let text = if has_shares { format!("{time} · {share}") } else { time };
            label_color(ui, &text, Type::ValueStrong, c.ink)
        });
    });
}

fn is_unfolded(ui: &Ui, id: Id) -> bool {
    ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false)
}

/// A row that opens and closes something. Returns whether it is open.
fn folds(ui: &mut Ui, id: Id, text: &str, columns: Option<[&str; 2]>) -> bool {
    let is_open = is_unfolded(ui, id);
    let [time, share] = columns.unwrap_or_default();
    if LegendRow::branch(id, text, is_open).time(time).share(share).show(ui).clicked() {
        ui.data_mut(|d| d.insert_temp(id, !is_open));
        return !is_open;
    }
    is_open
}
