//! Giving up objects of a running print while the others go on.

use egui::{
    Align, Color32, Id, Layout, Pos2, Rect, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{Button, ButtonKind, Icon, TreeRow, dialog, label, label_color};

use super::remark;
use crate::state::skipping::SkipPage;
use crate::state::tone::Tone;
use crate::view::Shell;

const WIDTH: f32 = 420.0;
const MAP: f32 = 260.0;

impl Shell {
    pub(in crate::view) fn skipping_dialog(&mut self, ui: &Ui) {
        let Some(page) = self.workspace.skip_page(&self.printers) else { return };
        let mut done = None;
        let mut toggled = None;
        let modal = dialog(ui.ctx(), Id::unique("skip objects")).show(ui.ctx(), |ui| {
            let c = colors(ui);
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing.y = space::M;
            label(ui, "Skip objects", Type::Title);
            label_color(ui, SkipPage::ABOUT, Type::Body, c.ink_2);
            // From the frame before, as the list comes after the map.
            let memory = Id::unique("object to skip");
            let mut pointed = ui.data(|d| d.get_temp::<Option<u32>>(memory)).flatten();
            let (below, is_clicked) = plate(ui, &page, pointed);
            pointed = below;
            toggled = below.filter(|_| is_clicked);
            ScrollArea::vertical().id_salt("objects to skip").max_height(180.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (index, line) in page.objects.iter().enumerate() {
                    let number = line.object.number;
                    let icon = if line.is_gone || line.is_chosen { Icon::SquareCheck } else { Icon::Square };
                    let name = format!("{}  {}", index + 1, line.object.name);
                    let is_pointed = pointed == Some(number);
                    let row = TreeRow::new(Id::unique(("skip", number)), &name)
                        .selected(is_pointed)
                        .flat()
                        .icon(icon, if line.is_chosen { c.danger } else { c.ink_3 })
                        .muted(line.is_gone)
                        .detail(if line.is_gone { "Skipped" } else { "" })
                        .show(ui)
                        .row;
                    if row.hovered() {
                        pointed = Some(number);
                    }
                    if row.clicked() && !line.is_gone {
                        toggled = Some(number);
                    }
                }
            });
            ui.data_mut(|d| d.insert_temp(memory, pointed));
            if let Some(notice) = page.notice {
                remark(ui, Tone::Warning, notice);
            }
            ui.add_space(space::XS);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                let button = Button::new(&page.action).kind(ButtonKind::Danger).height(size::PRIMARY);
                if ui.add_enabled(page.is_ready, button).clicked() {
                    done = Some(true);
                }
                if ui.add(Button::new("Cancel").height(size::PRIMARY)).clicked() {
                    done = Some(false);
                }
            });
        });
        if let Some(number) = toggled {
            self.workspace.toggle_skipped(number);
        }
        match done {
            Some(true) => self.workspace.skip_chosen(&mut self.printers),
            Some(false) => self.workspace.stop_skipping(),
            None if modal.should_close() => self.workspace.stop_skipping(),
            None => {}
        }
    }
}

/// The plate from above. Returns the object below the pointer, and whether it was clicked.
fn plate(ui: &mut Ui, page: &SkipPage, pointed: Option<u32>) -> (Option<u32>, bool) {
    let c = colors(ui);
    let [left, front, right, back] = page.plate;
    let size = vec2((right - left).max(1.0), (back - front).max(1.0));
    let scale = (ui.available_width() / size.x).min(MAP / size.y);
    let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), size.y * scale), Sense::click());
    let rect = Rect::from_center_size(area.center(), size * scale);
    ui.painter().rect(rect, radius::CARD, c.sunken, Stroke::new(1.0, c.outline), StrokeKind::Inside);
    let place =
        |[x, y]: [f32; 2]| pos2(rect.left() + (x - left) * scale, rect.bottom() - (y - front) * scale);
    let back = |at: Pos2| [(at.x - rect.left()) / scale + left, (rect.bottom() - at.y) / scale + front];
    for (index, line) in page.objects.iter().enumerate() {
        let outline: Vec<Pos2> = line.object.outline.iter().map(|at| place(*at)).collect();
        if outline.len() < 3 {
            continue;
        }
        let (fill, ink) = match (line.is_gone, line.is_chosen) {
            (true, _) => (Color32::TRANSPARENT, c.ink_3),
            (_, true) => (c.danger_soft, c.danger),
            _ => (c.raised, c.ink_2),
        };
        let width = if pointed == Some(line.object.number) { 2.5 } else { 1.25 };
        let middle = Rect::from_points(&outline).center();
        ui.painter().add(Shape::convex_polygon(outline, fill, Stroke::new(width, ink)));
        // The same number as in the list, also beside objects too small for it.
        let number = (index + 1).to_string();
        ui.painter().text(middle, egui::Align2::CENTER_CENTER, number, Type::Strong.font(), ink);
    }
    let below = response.hover_pos().and_then(|at| page.at(back(at)));
    if below.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (below, response.clicked())
}
