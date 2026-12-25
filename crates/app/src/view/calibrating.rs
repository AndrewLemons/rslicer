//! Setting up test prints, and reading them once they are printed.

use egui::{Id, Ui, vec2};
use rslicer_model::{PlateId, Trial};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, Icon, NumberField, Select, SelectItem, hairline, label, label_color, segmented};

use super::Shell;
use crate::engine::{Calibration, about, value_text};
use crate::state::workspace::short;

/// What was chosen and typed so far.
#[derive(Default)]
pub struct Calibrating {
    filament: usize,
    /// `None` for what the printer says.
    bowden: Option<bool>,
    is_fine: bool,
    /// The height that was measured in mm, or the piece that looked best, on a plate.
    reading: Option<(PlateId, Reading)>,
}

#[derive(Clone, Copy)]
enum Reading {
    Height(f64),
    Piece(usize),
}

impl Shell {
    pub(super) fn calibration_sheet(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let text = "Each calibration adds a plate to this project. Your own plates stay as they are.";
        label_color(ui, text, Type::Body, c.ink_2);
        ui.add_space(4.0);

        let filaments = &self.workspace.presets().filaments;
        let names: Vec<String> =
            filaments.iter().enumerate().map(|(i, f)| format!("{}  {}", i + 1, f.preset.name)).collect();
        let on = &mut self.sheets.calibrating;
        on.filament = on.filament.min(names.len().saturating_sub(1));
        label(ui, "Filament to test", Type::Strong);
        let items: Vec<_> = names.iter().map(|name| SelectItem::new(name)).collect();
        let select = Select::new("Filament to test", Id::unique("calibrated-filament"));
        let (_, picked) = select.width(ui.available_width()).show(ui, &items, Some(on.filament));
        if let Some(slot) = picked {
            (on.filament, on.bowden) = (slot, None);
        }
        ui.add_space(4.0);
        hairline(ui);

        let mut wish = self.workspace.wish(self.sheets.calibrating.filament);
        wish.is_bowden = self.sheets.calibrating.bowden.unwrap_or(wish.is_bowden);
        wish.is_fine = self.sheets.calibrating.is_fine;
        for (kind, icon, when) in [
            (Calibration::Temperature, Icon::Thermometer, "New filament. Finds the best nozzle temperature."),
            (
                Calibration::FlowRate,
                Icon::Droplet,
                "Surfaces bulge or show gaps. Finds the right amount of plastic.",
            ),
            (Calibration::PressureAdvance, Icon::Gauge, "Corners bulge or thin out at speed."),
            (Calibration::MaxFlow, Icon::Zap, "Print faster. Finds what your hotend can melt."),
            (Calibration::Tolerance, Icon::Ruler, "Parts that must fit together."),
        ] {
            ui.horizontal(|ui| {
                ui.set_min_height(48.0);
                let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
                icon.paint(ui.painter(), rect.center(), 18.0, c.ink_2);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.set_width(ui.available_width() - 52.0);
                    label(ui, kind.label(), Type::Strong);
                    label_color(ui, when, Type::Small, c.ink_2);
                    match kind {
                        Calibration::FlowRate => {
                            let options = [(false, "±20%, first"), (true, "±4%, then")];
                            segmented(ui, &mut wish.is_fine, &options, false);
                        }
                        Calibration::PressureAdvance => {
                            let options = [(false, "Direct drive"), (true, "Bowden tube")];
                            if segmented(ui, &mut wish.is_bowden, &options, false) {
                                self.sheets.calibrating.bowden = Some(wish.is_bowden);
                            }
                        }
                        _ => {}
                    }
                });
                let add = ui.add(Button::new("Add").compact());
                let name = format!("Add {} calibration", kind.label());
                add.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                if add.clicked() {
                    self.workspace.calibrate(kind, wish);
                }
            });
            hairline(ui);
        }
        self.sheets.calibrating.is_fine = wish.is_fine;
    }

    /// How to read the print on this plate, and a place for the result. Nothing on ordinary plates.
    pub(super) fn calibration_card(&mut self, ui: &mut Ui) {
        let Some(trial) = self.workspace.trial().cloned() else { return };
        let frame =
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 10, bottom: 12 });
        frame.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let c = colors(ui);
            label(ui, &format!("{} calibration", trial.kind.label()), Type::Strong);
            label_color(ui, &about(&trial), Type::Small, c.ink_2);
            let now = self.workspace.tested(&trial).unwrap_or_default().to_owned();
            if now != trial.material {
                let text = format!(
                    "Made for {}. Filament {} is now {}.",
                    short(&trial.material),
                    trial.filament + 1,
                    short(&now)
                );
                label_color(ui, &text, Type::Small, c.changed);
            }
            if trial.kind != Calibration::Tolerance {
                self.result_row(ui, &trial, &now);
            }
        });
        hairline(ui);
    }

    fn result_row(&mut self, ui: &mut Ui, trial: &Trial, filament: &str) {
        let plate = self.workspace.plate();
        let on = &mut self.sheets.calibrating;
        let mut reading = on.reading.filter(|(of, _)| *of == plate).map(|(_, reading)| reading);
        // Pieces and steps with a number on them are picked by it; others are measured.
        let is_measured = matches!(trial.kind, Calibration::PressureAdvance | Calibration::MaxFlow);
        let mut best = None;
        ui.horizontal(|ui| {
            if is_measured {
                label(ui, "Height", Type::Body);
                let mut height = match reading {
                    Some(Reading::Height(height)) => height,
                    _ => 0.0,
                };
                let field = NumberField::new("Height of the best part", &mut height);
                let field = field.unit("mm").range(0.0, trial.height()).step(trial.step).decimals(1);
                if field.show(ui, Id::unique(("calibration-height", plate))).changed() {
                    reading = Some(Reading::Height(height));
                }
                if let Some(Reading::Height(height)) = reading.filter(|_| height > 0.0) {
                    best = trial.index_at(height);
                }
            } else {
                let names: Vec<_> = (0..trial.values.len()).map(|i| piece(trial, i)).collect();
                let items: Vec<_> = names.iter().map(|name| SelectItem::new(name)).collect();
                if let Some(Reading::Piece(index)) = reading {
                    best = Some(index).filter(|index| *index < items.len());
                }
                let select = Select::new("Best one", Id::unique(("calibration-piece", plate)));
                let (_, picked) = select.width(130.0).placeholder("Best one").show(ui, &items, best);
                if let Some(index) = picked {
                    (reading, best) = (Some(Reading::Piece(index)), Some(index));
                }
            }
            let Some(value) = best.and_then(|best| trial.values.get(best)).copied() else { return };
            let text = format!("Use {}", value_text(trial.kind, value));
            let button = ui.add(Button::primary(&text).compact());
            if button.on_hover_text(format!("Writes it into {}", short(filament))).clicked() {
                self.workspace.use_result(trial, value);
            }
        });
        self.sheets.calibrating.reading = reading.map(|reading| (plate, reading));
    }
}

/// What it says on a piece.
fn piece(trial: &Trial, index: usize) -> String {
    let value = trial.values[index];
    match trial.kind {
        Calibration::FlowRate => {
            let usual = trial.values[trial.values.len() / 2];
            let percent = ((value / usual - 1.0) * 100.0).round();
            if percent == 0.0 { "0".into() } else { format!("{percent:+}") }
        }
        kind => value_text(kind, value),
    }
}
