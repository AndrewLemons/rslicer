//! Setting up test prints, and reading them once they are printed.

use egui::{
    Color32, Frame, Id, Painter, Rect, Role, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};
use rslicer_model::Trial;
use rslicer_ui::theme::{Type, colors, focus_ring_with, radius, size, space};
use rslicer_ui::{
    Button, Card, NumberField, Segment, Segments, Select, SelectItem, Tone, hairline, label, label_color,
    truncated,
};

use super::pages::caption;
use crate::engine::{Calibration, about, value_text};
use crate::state::calibrating::{self, CARDS, Reading, best, is_measured};
use crate::state::workspace::{piece_text, short};
use crate::view::Shell;

/// Width of the list of tests.
const LIST: f32 = 340.0;
const CARD: f32 = 84.0;
const PICTURE: egui::Vec2 = vec2(88.0, 64.0);
/// Height of the picture of the chosen one.
const LARGE: f32 = 172.0;

impl Shell {
    pub(super) fn calibration_sheet(&mut self, ui: &mut Ui) {
        let all = ui.available_rect_before_wrap();
        ui.allocate_rect(all, Sense::hover());
        let width = LIST.min(all.width() / 2.0);
        let left = all.with_max_x(all.left() + width);
        let right = all.with_min_x(left.right() + space::XXL);
        ui.painter().vline(left.right() + space::L, all.y_range(), Stroke::new(1.0, colors(ui).line));

        let list = &mut ui.new_child(UiBuilder::new().max_rect(left));
        ScrollArea::vertical().id_salt("calibrations").auto_shrink([false, false]).show(list, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            for card in &CARDS {
                let is_on = self.workspace.calibrating.kind == card.kind;
                if test_card(ui, card, is_on) {
                    self.workspace.calibrating.choose(card.kind);
                }
            }
        });
        self.chosen_test(&mut ui.new_child(UiBuilder::new().max_rect(right)));
    }

    /// What the chosen test is for, and what there is to choose about it.
    fn chosen_test(&mut self, ui: &mut Ui) {
        const FOOTER: f32 = size::PRIMARY + 2.0 * space::M + 18.0;
        let c = colors(ui);
        let card = self.workspace.calibrating.card();
        let scroll = ScrollArea::vertical().id_salt(card.kind).auto_shrink([false, false]);
        scroll.max_height((ui.available_height() - FOOTER).max(80.0)).show(ui, |ui| {
            ui.set_max_width(ui.available_width() - size::ICON_SMALL);
            ui.spacing_mut().item_spacing.y = space::S;
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), LARGE), Sense::hover());
            ui.painter().rect_filled(rect, radius::CARD, c.sunken);
            draw(card.kind, ui.painter(), rect.shrink(space::XL), c.ink_2);
            ui.add_space(space::S);
            label(ui, card.kind.label(), Type::Title);
            label_color(ui, card.when, Type::Body, c.ink_2);
            label_color(ui, card.prints, Type::Body, c.ink_2);
            ui.add_space(space::M);
            self.test_choices(ui, card.kind);
        });
        ui.add_space(space::M);
        if ui.add(Button::primary("Add to project").height(size::PRIMARY)).clicked() {
            self.workspace.add_test();
        }
        label_color(ui, "On a plate of its own. Your plates stay as they are.", Type::Small, c.ink_2);
    }

    fn test_choices(&mut self, ui: &mut Ui, kind: Calibration) {
        let width = ui.available_width();
        let wish = self.workspace.planned_test();
        let filaments = self.workspace.filament_names().into_iter().enumerate();
        let names: Vec<String> = filaments.map(|(i, name)| format!("{}  {name}", i + 1)).collect();
        let items: Vec<_> = names.iter().map(|name| SelectItem::new(name)).collect();
        caption(ui, "Filament");
        let select = Select::new("Filament to test", Id::unique("calibrated-filament"));
        if let (_, Some(slot)) = select.width(width).show(ui, &items, Some(wish.filament)) {
            self.workspace.calibrating.choose_filament(slot);
        }
        let mut choose = |name: &str, items: [&str; 2], now: bool| {
            ui.add_space(space::S);
            caption(ui, name);
            let items = items.map(Segment::new);
            Segments::new(Id::unique(name), name, &items).width(width).show(ui, Some(usize::from(now)))
        };
        match kind {
            Calibration::FlowRate => {
                let items = ["First: up to 20% off", "Then: up to 4% off"];
                if let Some(chosen) = choose("How exactly", items, wish.is_fine) {
                    self.workspace.calibrating.is_fine = chosen == 1;
                }
            }
            Calibration::PressureAdvance => {
                let items = ["At the nozzle", "Through a tube"];
                if let Some(chosen) = choose("Where the filament is pushed", items, wish.is_bowden) {
                    self.workspace.calibrating.bowden = Some(chosen == 1);
                }
            }
            _ => {}
        }
    }

    /// How to read the print on this plate, and a place for the result. Nothing on ordinary plates.
    pub(in crate::view) fn calibration_card(&mut self, ui: &mut Ui) {
        let Some(trial) = self.workspace.trial().cloned() else { return };
        Frame::new().inner_margin(space::INSET).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            let c = colors(ui);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = space::L;
                let (rect, _) = ui.allocate_exact_size(vec2(56.0, 44.0), Sense::hover());
                ui.painter().rect_filled(rect, radius::CONTROL, c.sunken);
                draw(trial.kind, ui.painter(), rect.shrink(space::S), c.ink_2);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = space::HAIR;
                    label(ui, &format!("{} calibration", trial.kind.label()), Type::Strong);
                    let slot = trial.filament + 1;
                    let filament = format!("Filament {slot}: {}", short(&trial.material));
                    truncated(ui, &filament, Type::Small, c.ink_2);
                });
            });
            label_color(ui, &about(&trial), Type::Body, c.ink_2);
            if let Some(text) = self.workspace.other_filament(&trial) {
                _ = Card::new(Tone::Warning, &text).show(ui);
            }
            if trial.kind != Calibration::Tolerance {
                ui.add_space(space::XS);
                self.result_row(ui, &trial);
            }
        });
        hairline(ui);
    }

    fn result_row(&mut self, ui: &mut Ui, trial: &Trial) {
        let plate = self.workspace.plate();
        let reading = self.workspace.calibrating.reading(plate);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            if is_measured(trial.kind) {
                label(ui, "Best at a height of", Type::Body);
                let mut height = match reading {
                    Some(Reading::Height(height)) => height,
                    _ => 0.0,
                };
                let field = NumberField::new("Height of the best part", &mut height);
                let field = field.unit("mm").range(0.0, trial.height()).step(trial.step).decimals(1);
                if field.show(ui, Id::unique(("calibration-height", plate))).changed() {
                    self.workspace.calibrating.read(plate, Reading::Height(height));
                }
            } else {
                label(ui, "Best one", Type::Body);
                let names: Vec<_> = (0..trial.values.len()).map(|i| piece_text(trial, i)).collect();
                let items: Vec<_> = names.iter().map(|name| SelectItem::new(name)).collect();
                let now = reading.and_then(|reading| best(trial, reading));
                let select = Select::new("Best one", Id::unique(("calibration-piece", plate)));
                let (_, picked) = select.width(130.0).placeholder("Choose").show(ui, &items, now);
                if let Some(index) = picked {
                    self.workspace.calibrating.read(plate, Reading::Piece(index));
                }
            }
        });
        let value = reading.and_then(|reading| best(trial, reading)).and_then(|best| trial.values.get(best));
        if let Some(value) = value.copied() {
            let text = format!("Use {}", value_text(trial.kind, value));
            let button = ui.add(Button::primary(&text).height(size::PRIMARY).min_width(ui.available_width()));
            let filament = self.workspace.tested(trial).unwrap_or_default();
            if button.on_hover_text(format!("Writes it into {}", short(&filament))).clicked() {
                self.workspace.use_result(trial, value);
            }
        }
    }
}

/// A picture of the print, what it is, and what it finds out. Returns whether it was chosen.
fn test_card(ui: &mut Ui, card: &calibrating::Card, is_on: bool) -> bool {
    let c = colors(ui);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), CARD));
    let response = ui.interact(rect, Id::unique(("calibration", card.kind)), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, is_on, card.kind.label()));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(card.finds));
    let (fill, line) = match (is_on, response.hovered()) {
        (true, _) => (c.accent_soft, Stroke::new(1.5, c.accent)),
        (_, true) => (c.hover, Stroke::new(1.0, c.outline)),
        _ => (c.raised, Stroke::new(1.0, c.line)),
    };
    ui.painter().rect(rect, radius::CARD, fill, line, StrokeKind::Inside);
    focus_ring_with(ui, &response, rect, radius::CARD);
    let place = rect.left_center() + vec2(10.0 + PICTURE.x / 2.0, 0.0);
    let picture = Rect::from_center_size(place, PICTURE);
    ui.painter().rect_filled(picture, radius::CONTROL, if is_on { c.raised } else { c.sunken });
    draw(card.kind, ui.painter(), picture.shrink(space::S), if is_on { c.accent } else { c.ink_2 });
    let lines = Rect::from_min_max(
        pos2(picture.right() + space::L, rect.center().y - 19.0),
        pos2(rect.right() - space::M, rect.bottom() - space::S),
    );
    let ui = &mut ui.new_child(UiBuilder::new().max_rect(lines));
    ui.spacing_mut().item_spacing.y = space::HAIR;
    truncated(ui, card.kind.label(), Type::Strong, c.ink);
    truncated(ui, card.finds, Type::Small, c.ink_2);
    response.clicked()
}

/// Draws what gets printed, from the front or from above.
fn draw(kind: Calibration, painter: &Painter, rect: Rect, ink: Color32) {
    let faint = ink.gamma_multiply(0.38);
    // Twice as wide as high, in parts of the height from the middle of the lower edge.
    let unit = rect.height().min(rect.width() / 2.0);
    let bottom = rect.center().y + unit / 2.0;
    let at = |x: f32, y: f32| pos2(rect.center().x + x * unit, bottom - y * unit);
    let pen = Stroke::new((unit / 48.0).clamp(1.25, 2.5), ink);
    let thin = Stroke::new(pen.width * 0.8, faint);
    let line = |points: Vec<egui::Pos2>, stroke: Stroke| _ = painter.add(Shape::line(points, stroke));
    let block = |x: (f32, f32), y: (f32, f32), fill: Color32, stroke: Stroke| {
        let place = Rect::from_two_pos(at(x.0, y.0), at(x.1, y.1));
        painter.rect(place, 1.0, fill, stroke, StrokeKind::Middle);
    };
    let plate = |half: f32| line(vec![at(-half, 0.0), at(half, 0.0)], thin);
    match kind {
        Calibration::Temperature => {
            plate(0.8);
            for floor in 0..5 {
                let (low, high) = (floor as f32 * 0.2, floor as f32 * 0.2 + 0.2);
                // Hot at the bottom.
                let share = 0.5 - 0.1 * floor as f32;
                block((-0.42, -0.24), (low, high), ink.gamma_multiply(share), pen);
                // A bridge to the other side, on each floor.
                line(vec![at(-0.24, high - 0.04), at(0.3, high - 0.04)], pen);
                line(vec![at(0.3, low), at(0.3, high)], pen);
                line(vec![at(0.3, low), at(0.44, high - 0.04), at(0.3, high - 0.04)], thin);
            }
        }
        Calibration::FlowRate => {
            for index in 0..9 {
                let (column, row) = ((index % 3) as f32 - 1.0, (index / 3) as f32);
                let (x, y) = (column * 0.36, row * 0.34 + 0.02);
                block((x - 0.15, x + 0.15), (y, y + 0.28), Color32::TRANSPARENT, pen);
                // Lines that touch more and more.
                let lines = 2 + index / 2;
                for one in 1..=lines {
                    let up = y + 0.28 * one as f32 / (lines + 1) as f32;
                    line(vec![at(x - 0.12, up), at(x + 0.12, up)], thin);
                }
            }
        }
        Calibration::PressureAdvance => {
            plate(0.8);
            // The corner toward the viewer, blunt at the bottom and sharp in the middle.
            let front = |up: f32| 0.08 * (0.55 - up).abs();
            let steps = 24;
            let edge: Vec<_> = (0..=steps).map(|i| i as f32 / steps as f32).collect();
            line(edge.iter().map(|up| at(front(*up), *up)).collect(), pen);
            line(vec![at(front(0.0), 0.0), at(-0.5, 0.1), at(-0.5, 0.96), at(front(1.0), 1.0)], pen);
            line(vec![at(front(0.0), 0.0), at(0.5, 0.1), at(0.5, 0.96), at(front(1.0), 1.0)], pen);
            for step in 1..8 {
                let up = step as f32 / 8.0;
                let side = 0.1 + up * 0.86;
                line(vec![at(-0.5, side), at(front(up), up), at(0.5, side)], thin);
            }
        }
        Calibration::MaxFlow => {
            plate(0.9);
            block((-0.7, 0.7), (0.0, 1.0), Color32::TRANSPARENT, pen);
            for step in 1..12 {
                let up = step as f32 / 12.0;
                // Above some height, the lines come out ragged.
                let rough = (up - 0.6).max(0.0) * 0.12;
                let wave = |i: i32| {
                    let x = -0.7 + 1.4 * i as f32 / 28.0;
                    at(x, up + rough * ((i * i * 7 + step * 5) % 5 - 2) as f32 / 2.0)
                };
                line((0..=28).map(wave).collect(), thin);
            }
        }
        Calibration::Tolerance => {
            block((-0.95, 0.5), (0.18, 0.82), Color32::TRANSPARENT, pen);
            for (index, gap) in [0.02, 0.05, 0.08].into_iter().enumerate() {
                let center = at(-0.7 + 0.46 * index as f32, 0.5);
                painter.circle_stroke(center, (0.12 + gap) * unit, pen);
                painter.circle_stroke(center, 0.12 * unit, thin);
            }
            painter.circle(at(0.78, 0.5), 0.12 * unit, faint, pen);
        }
    }
}
