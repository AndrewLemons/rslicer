//! What the colors of the toolpaths mean, and how long each kind takes.

use egui::{Id, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use rslicer_render::ColorMode;
use rslicer_ui::theme::{RADIUS, colors, focus_ring};
use rslicer_ui::{Icon, Select, SelectItem, Type, icon_button, label, label_color};

use crate::engine::FilamentUse;
use crate::state::result::{LegendRow, Subject};
use crate::view::{Shell, duration, region_title, rgb};

impl Shell {
    pub(super) fn legend(&mut self, ui: &mut Ui) {
        let plate = self.workspace.plate();
        let Some(sliced) = self.workspace.result(plate).map(|r| r.sliced.clone()) else { return };
        region_title(ui, "Toolpaths", |ui| {
            if !self.workspace.shows_usual_lines()
                && icon_button(ui, Icon::RotateCcw, "Show the default lines").clicked()
            {
                self.workspace.show_usual_lines();
            }
        });
        let items: Vec<SelectItem> = ColorMode::ALL.iter().map(|m| SelectItem::new(m.label().0)).collect();
        let current = ColorMode::ALL.iter().position(|m| *m == self.workspace.color_mode());
        ui.horizontal(|ui| {
            label(ui, "Color by", Type::Body);
            ui.add_space(6.0);
            let select =
                Select::new("Color toolpaths by", Id::unique("color-mode")).width(ui.available_width());
            if let (_, Some(picked)) = select.show(ui, &items, current) {
                self.workspace.color_by(ColorMode::ALL[picked]);
            }
        });
        ui.add_space(6.0);
        if !self.workspace.color_mode().is_categorical() {
            self.ramp_legend(ui);
            ui.add_space(6.0);
        }
        let palette = self.workspace.prefs.feature_palette();
        let colored = self.workspace.color_mode() == ColorMode::Feature;
        let Some(summary) = self.workspace.summary(plate) else { return };
        ScrollArea::vertical().id_salt("legend").auto_shrink([false, false]).show(ui, |ui| {
            if self.workspace.color_mode() == ColorMode::Filament {
                self.filament_legend(ui, &sliced.filaments);
                ui.add_space(6.0);
            }
            let is_open = Id::unique("legend-all");
            let mut shows_all = ui.data(|d| d.get_temp::<bool>(is_open).unwrap_or(false));
            let (main, small) = summary.rows.split_at(summary.main_rows);
            for row in main {
                self.legend_line(ui, row, colored.then_some(palette));
            }
            if !small.is_empty() {
                let text = if shows_all { "Show fewer".to_owned() } else { format!("{} more", small.len()) };
                if ui.add(rslicer_ui::Button::quiet(&text).compact()).clicked() {
                    shows_all = !shows_all;
                    ui.data_mut(|d| d.insert_temp(is_open, shows_all));
                }
            }
            for row in small.iter().filter(|_| shows_all) {
                self.legend_line(ui, row, colored.then_some(palette));
            }
        });
    }

    fn legend_line(&mut self, ui: &mut Ui, row: &LegendRow, palette: Option<rslicer_render::FeaturePalette>) {
        let detail = if row.seconds >= 0.5 { duration(row.seconds) } else { String::new() };
        let share = if row.seconds >= 0.5 { format!("{:.0}%", row.share * 100.0) } else { String::new() };
        let on = self.workspace.is_visible(row.subject);
        let response = match (row.subject, on) {
            (Subject::Feature(feature), Some(on)) => {
                let color = palette.map(|palette| rgb(palette.color(feature)));
                legend_row(ui, color, &row.label, [&detail, &share], on, on)
            }
            (Subject::Kind(kind), Some(on)) => {
                let color = Some(rgb(crate::view::stage::kind_color(kind)));
                legend_row(ui, color, &row.label, [&detail, &share], on, true)
            }
            _ => legend_time(ui, &row.label, row.seconds, &share),
        };
        if on.is_some() && response.clicked() {
            // Alt picks one line type and hides the rest.
            self.workspace.toggle_lines(row.subject, ui.input(|i| i.modifiers.alt));
        }
        response.on_hover_text(row.subject.about());
    }

    fn filament_legend(&mut self, ui: &mut Ui, used: &[FilamentUse]) {
        for used in used {
            ui.horizontal(|ui| {
                self.filament_dot(ui, used.slot);
                let name = self.workspace.presets().filament_name(used.slot);
                ui.add_space(4.0);
                label(ui, &name, Type::Body);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    label(ui, &format!("{:.1} g", used.grams), Type::ValueSmall);
                });
            });
        }
    }

    fn ramp_legend(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let Some(range) = self.viewport.value_range() else { return };
        let (_, unit) = self.workspace.color_mode().label();
        let ramp = self.workspace.prefs.ramp();
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
        let steps = 48;
        for i in 0..steps {
            let x = |i: usize| rect.left() + rect.width() * i as f32 / steps as f32;
            let cell = Rect::from_min_max(pos2(x(i), rect.top()), pos2(x(i + 1) + 0.5, rect.bottom()));
            ui.painter().rect_filled(cell, 0.0, rgb(ramp.color(i as f32 / (steps - 1) as f32)));
        }
        ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0, c.outline), StrokeKind::Inside);
        response.widget_info(|| {
            WidgetInfo::labeled(
                egui::Role::Image,
                true,
                format!("From {:.2} to {:.2} {unit}", range.min, range.max),
            )
        });
        let decimals = if range.max - range.min < 5.0 { 2 } else { 0 };
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            label(ui, &format!("{:.*}", decimals, range.min), Type::ValueSmall);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                label(ui, &format!("{:.*} {unit}", decimals, range.max), Type::ValueSmall);
            });
        });
    }
}

/// A line of the legend about time in which nothing is drawn.
fn legend_time(ui: &mut Ui, text: &str, seconds: f32, share: &str) -> egui::Response {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 24.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add_space(26.0);
            label(ui, text, Type::Body);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                // Lined up with the rows above.
                ui.scope(|ui| {
                    ui.set_width(32.0);
                    label_color(ui, share, Type::ValueSmall, colors(ui).ink_3);
                });
                label(ui, &duration(seconds), Type::ValueSmall);
            });
        },
    )
    .response
}

/// A line of the legend that shows or hides something. Hidden ones lose their colour, not their place. Those that
/// are usually hidden are `is_strong` all the same: how long they take matters either way.
fn legend_row(
    ui: &mut Ui,
    color: Option<egui::Color32>,
    text: &str,
    [detail, share]: [&str; 2],
    on: bool,
    is_strong: bool,
) -> egui::Response {
    let c = colors(ui);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 24.0));
    let response = ui.interact(rect, Id::unique(("legend", text)), Sense::click());
    response.widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, true, on, text));
    if response.hovered() {
        ui.painter().rect_filled(rect, RADIUS, c.hover);
    }
    let y = rect.center().y;
    let mark = Rect::from_center_size(pos2(rect.left() + 11.0, y), vec2(12.0, 12.0));
    match color {
        Some(color) if on => {
            ui.painter().rect(mark, 2.0, color, Stroke::new(1.0, c.outline), StrokeKind::Inside);
        }
        _ => {
            ui.painter().rect_stroke(mark, 2.0, Stroke::new(1.0, c.outline), StrokeKind::Inside);
            if on {
                Icon::Check.paint(ui.painter(), mark.center(), 11.0, c.ink);
            }
        }
    }
    let ink = if is_strong { c.ink } else { c.ink_3 };
    let painter = ui.painter();
    let share = painter.text(
        pos2(rect.right() - 4.0, y),
        egui::Align2::RIGHT_CENTER,
        share,
        Type::ValueSmall.font(),
        c.ink_3,
    );
    let detail_right = if share.width() > 0.0 { rect.right() - 40.0 } else { rect.right() - 4.0 };
    let detail = painter.text(
        pos2(detail_right, y),
        egui::Align2::RIGHT_CENTER,
        detail,
        Type::ValueSmall.font(),
        if is_strong { c.ink_2 } else { c.ink_3 },
    );
    let room = Rect::from_min_max(rect.min, pos2(detail.left() - 4.0, rect.bottom()));
    painter.with_clip_rect(room).text(
        pos2(rect.left() + 26.0, y),
        egui::Align2::LEFT_CENTER,
        text,
        Type::Body.font(),
        ink,
    );
    focus_ring(ui, &response, rect);
    response
}
