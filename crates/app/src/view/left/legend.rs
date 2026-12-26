//! What the colors of the toolpaths mean, and how long each kind takes.

use egui::{Id, ScrollArea, Ui};
use rslicer_render::ColorMode;
use rslicer_ui::theme::{Type, colors, size, space};
use rslicer_ui::{
    Icon, LegendRow, Select, SelectItem, color_scale, disclosed, icon_button, label, label_color,
    section_header,
};

use super::{ROW_MARGIN, wide};
use crate::state::legend::{Block, Legend, Scale, columns};
use crate::state::result::{self, Subject};
use crate::view::{Shell, rgb};

impl Shell {
    pub(super) fn legend(&mut self, ui: &mut Ui) {
        let plate = self.workspace.plate();
        let Some(legend) = self.workspace.legend(plate) else { return };
        let mode = self.workspace.color_mode();
        wide(ui, |ui| {
            section_header(ui, "Toolpaths", None, |ui| {
                if !self.workspace.shows_usual_lines()
                    && icon_button(ui, Icon::RotateCcw, "Show the default lines").clicked()
                {
                    self.workspace.show_usual_lines();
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
                    self.all_lines(ui, &legend);
                    return;
                }
                self.scale(ui, mode);
                ui.add_space(space::M);
                // Colors stand for values now, and lines can still be hidden.
                let id = Id::unique("legend-lines");
                let is_open = folds(ui, id, "Lines", ["", ""]);
                disclosed(ui, id, is_open, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    self.all_lines(ui, &legend);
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
            let color = |at| rgb(ramp.color(at));
            color_scale(ui, mode.label().0, &scale.spoken, color, &scale.ticks);
        });
    }

    fn all_lines(&mut self, ui: &mut Ui, legend: &Legend) {
        self.block(ui, "features", &legend.features);
        if legend.moves.main.is_empty() && legend.moves.small.is_empty() {
            return;
        }
        ui.add_space(space::XS);
        rslicer_ui::hairline(ui);
        ui.add_space(space::XS);
        self.block(ui, "moves", &legend.moves);
    }

    fn block(&mut self, ui: &mut Ui, name: &str, block: &Block) {
        for row in &block.main {
            self.legend_row(ui, row);
        }
        let Some([text, time, share]) = block.rest() else { return };
        let id = Id::unique(("legend-more", name));
        let is_open = folds(ui, id, &text, [&time, &share]);
        disclosed(ui, id, is_open, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row in &block.small {
                self.legend_row(ui, row);
            }
        });
    }

    fn legend_row(&mut self, ui: &mut Ui, row: &result::LegendRow) {
        let [time, share] = columns(row.seconds, row.share);
        let id = Id::unique(("legend", row.subject));
        let color = match row.subject {
            Subject::Kind(kind) => rgb(crate::view::stage::kind_color(kind)),
            // Its color says something else at the moment.
            subject => self.workspace.legend_color(subject).map_or(colors(ui).ink_3, rgb),
        };
        let line = match self.workspace.is_visible(row.subject) {
            Some(is_visible) => LegendRow::new(id, color, &row.label).hidden(!is_visible),
            None => LegendRow::plain(id, &row.label),
        };
        let response = line.time(&time).share(&share).show(ui);
        if response.clicked() {
            // Alt picks one line type and hides the rest.
            self.workspace.toggle_lines(row.subject, ui.input(|i| i.modifiers.alt));
        }
        response.on_hover_text(row.subject.about());
    }

    fn filament_rows(&mut self, ui: &mut Ui, legend: &Legend) {
        let total: f32 = legend.summary.filaments.iter().map(|used| used.grams).sum();
        for used in &legend.summary.filaments {
            let color = rgb(crate::state::project::color(self.workspace.document(), used.slot));
            let name = self.workspace.presets().filament_name(used.slot).to_owned();
            ui.horizontal(|ui| {
                ui.set_min_height(rslicer_ui::theme::row_height(ui));
                ui.spacing_mut().item_spacing.x = space::S;
                ui.add_space(ROW_MARGIN);
                rslicer_ui::number_swatch(ui, color, used.slot + 1);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(space::M);
                    let share = if total > 0.0 { used.grams / total * 100.0 } else { 0.0 };
                    let about = format!("{:.1} m · {share:.0}% of the filament", used.meters);
                    label(ui, &format!("{:.1} g", used.grams), Type::Value).on_hover_text(about);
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

/// A row that opens and closes what is below it. Returns whether it is open.
fn folds(ui: &mut Ui, id: Id, text: &str, [time, share]: [&str; 2]) -> bool {
    let mut is_open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if LegendRow::branch(id, text, is_open).time(time).share(share).show(ui).clicked() {
        is_open = !is_open;
        ui.data_mut(|d| d.insert_temp(id, is_open));
    }
    is_open
}
