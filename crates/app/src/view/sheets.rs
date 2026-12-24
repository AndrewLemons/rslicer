//! Tasks that take over the right panel and leave the viewport usable.

use egui::{Id, ScrollArea, Ui, vec2};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{
    Button, ButtonKind, Icon, NumberField, hairline, label, label_color, search_field, segmented, switch,
};

use super::presets::PresetSheet;
use super::print::PrintSheet;
use super::printers::PrinterSheet;
use super::{Shell, keys, keys_text};
use crate::engine::Calibration;
use crate::state::command::{Command, Group, matching};
use crate::state::prefs::{Motion, RampChoice, SCALES, StepDetail, ThemeChoice};
use crate::state::workspace::{NoteKind, Sheet};

#[derive(Default)]
pub struct Sheets {
    query: String,
    recording: Option<Command>,
    pub presets: PresetSheet,
    pub print: PrintSheet,
    pub printers: PrinterSheet,
}

impl Sheets {
    /// The next key press is a new shortcut, not a command.
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }
}

impl Shell {
    pub(super) fn show_sheet(&mut self, ui: &mut Ui, sheet: Sheet) {
        let title = match sheet {
            Sheet::Print => "Print",
            Sheet::Printers => "Printers",
            Sheet::Calibration => "Calibrate",
            Sheet::Presets if self.workspace.needs_printer() => "Choose your printer",
            Sheet::Presets => "Printers and presets",
            Sheet::Preferences => "Preferences",
            Sheet::Shortcuts => "Keyboard shortcuts",
        };
        let header = egui::Margin { left: 16, right: 10, top: 12, bottom: 10 };
        let close =
            egui::Frame::new().inner_margin(header).show(ui, |ui| rslicer_ui::sheet_header(ui, title)).inner;
        hairline(ui);
        let body = egui::Margin { left: 16, right: 16, top: 14, bottom: 16 };
        if sheet == Sheet::Shortcuts || sheet == Sheet::Presets {
            // These bring their own scrolling list.
            egui::Frame::new().inner_margin(body).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                if sheet == Sheet::Shortcuts { self.shortcuts_sheet(ui) } else { self.presets_sheet(ui) }
            });
        } else {
            ScrollArea::vertical().id_salt(sheet).auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::new().inner_margin(body).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    match sheet {
                        Sheet::Print => self.print_sheet(ui),
                        Sheet::Printers => self.printers_sheet(ui),
                        Sheet::Calibration => self.calibration_sheet(ui),
                        _ => self.preferences_sheet(ui),
                    }
                });
            });
        }
        if close {
            self.sheet = None;
            self.sheets.recording = None;
            self.sheets.presets.close();
            self.sheets.print.close();
            self.sheets.printers.close();
            self.printers.stop_search();
            self.printers.stop_attempt();
        }
    }

    fn calibration_sheet(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let text = "Each calibration adds a plate to this project. Your own plates stay as they are.";
        label_color(ui, text, Type::Body, c.ink_2);
        ui.add_space(4.0);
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
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.set_width(ui.available_width() - 52.0);
                    label(ui, kind.label(), Type::Strong);
                    label_color(ui, when, Type::Small, c.ink_2);
                });
                let add = ui.add(Button::new("Add").compact());
                let name = format!("Add {} calibration", kind.label());
                add.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                if add.clicked() {
                    self.workspace.calibrate(kind);
                }
            });
            hairline(ui);
        }
    }

    fn preferences_sheet(&mut self, ui: &mut Ui) {
        let p = &mut self.workspace.prefs;
        label(ui, "Appearance", Type::Heading);
        named(ui, "Theme", |ui| {
            let themes =
                [(ThemeChoice::System, "System"), (ThemeChoice::Light, "Light"), (ThemeChoice::Dark, "Dark")];
            segmented(ui, &mut p.theme, &themes, false);
        });
        named(ui, "Size of everything", |ui| {
            let mut percent = (p.scale * 100.0) as f64;
            let range = (*SCALES.start() as f64 * 100.0, *SCALES.end() as f64 * 100.0);
            let field = NumberField::new("Size of everything", &mut percent)
                .unit("%")
                .step(10.0)
                .range(range.0, range.1);
            let response = field.decimals(0).show(ui, Id::unique("scale"));
            // Applied after the drag: a field that grows under the pointer cannot be aimed.
            if response.changed() && !response.dragged() || response.drag_stopped() {
                p.scale = percent as f32 / 100.0;
            }
        });
        named(ui, "Animation", |ui| {
            let motions = [(Motion::System, "System"), (Motion::Full, "On"), (Motion::Reduced, "Off")];
            segmented(ui, &mut p.motion, &motions, false);
        });
        ui.add_space(10.0);
        label(ui, "Viewport", Type::Heading);
        named(ui, "Two-finger scroll", |ui| {
            segmented(ui, &mut p.scroll_zooms, &[(false, "Moves"), (true, "Zooms")], false);
        });
        named(ui, "Projection", |ui| {
            segmented(ui, &mut p.orthographic, &[(false, "Perspective"), (true, "Parallel")], false);
        });
        ui.add_space(10.0);
        label(ui, "Toolpath colours", Type::Heading);
        named(ui, "Features", |ui| {
            segmented(ui, &mut p.classic_features, &[(false, "Distinct"), (true, "Orca")], false);
        });
        named(ui, "Scales", |ui| {
            let ramps = [
                (RampChoice::Viridis, "Viridis"),
                (RampChoice::Cividis, "Cividis"),
                (RampChoice::Classic, "Orca"),
            ];
            segmented(ui, &mut p.ramp, &ramps, false);
        });
        label_color(
            ui,
            "“Distinct”, Viridis and Cividis stay readable with colour vision deficiencies.",
            Type::Small,
            colors(ui).ink_3,
        );
        ui.add_space(10.0);
        label(ui, "Slicing", Type::Heading);
        toggle_line(
            ui,
            &mut p.auto_slice,
            "Slice automatically",
            "Updates the toolpaths shortly after every change",
        );
        ui.add_space(10.0);
        label(ui, "STEP files", Type::Heading);
        for (name, value, unit, step, decimals, (min, max)) in [
            ("Largest deviation", &mut p.step.deviation, "mm", 0.001, 3, StepDetail::DEVIATIONS),
            ("Largest angle between triangles", &mut p.step.angle, "°", 1.0, 1, StepDetail::ANGLES),
        ] {
            named(ui, name, |ui| {
                let field = NumberField::new(name, value).unit(unit).step(step).range(min, max);
                field.decimals(decimals).show(ui, Id::unique(name));
            });
        }
        toggle_line(
            ui,
            &mut p.step.split,
            "Make a part of every solid",
            "Otherwise, solids that belong to one product stay together",
        );
        label_color(ui, "For files opened from now on.", Type::Small, colors(ui).ink_3);
    }

    fn shortcuts_sheet(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let hint = "Search shortcuts";
        search_field(
            ui,
            Id::unique("shortcut-search"),
            hint,
            &mut self.sheets.query,
            hint,
            ui.available_width(),
        );
        if let Some(command) = self.sheets.recording {
            let pressed = keys::pressed(ui.ctx(), false);
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.sheets.recording = None;
            } else if let Some(keys) = pressed.first() {
                let lost = self.workspace.shortcuts.bind(command, keys);
                self.workspace.prefs.shortcuts = self.workspace.shortcuts.custom().clone();
                self.sheets.recording = None;
                if let Some(lost) = lost {
                    let text = format!("“{}” no longer has a shortcut", lost.title().trim_end_matches('…'));
                    self.workspace.note(NoteKind::Info, text, None);
                }
            }
        }
        let query = self.sheets.query.clone();
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for group in Group::ALL {
                let commands: Vec<Command> = matching(&query).filter(|x| x.group() == group).collect();
                if commands.is_empty() {
                    continue;
                }
                ui.add_space(10.0);
                label_color(ui, group.title(), Type::Heading, c.ink);
                ui.add_space(4.0);
                for command in commands {
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        let recording = self.sheets.recording == Some(command);
                        let keys = keys_text(ui.ctx(), self.workspace.shortcuts.keys(command));
                        let text = if recording { "Press keys" } else if command == Command::Deselect && keys.is_empty() { "Esc" } else if keys.is_empty() { "None" } else { &keys };
                        ui.scope(|ui| {
                            ui.set_max_width(ui.available_width() - 120.0);
                            rslicer_ui::truncated(ui, command.title(), Type::Body, c.ink);
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let kind = if recording { ButtonKind::Primary } else { ButtonKind::Quiet };
                            let button = ui.add(Button::new(text).kind(kind).compact());
                            let name = format!("Shortcut for {}: {text}", command.title());
                            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                            if button.clicked() {
                                self.sheets.recording = if recording { None } else { Some(command) };
                            }
                        });
                    });
                }
            }
            ui.add_space(14.0);
            let changed = !self.workspace.shortcuts.custom().is_empty();
            if ui.add_enabled(changed, Button::new("Restore the defaults")).clicked() {
                self.workspace.shortcuts.reset();
                self.workspace.prefs.shortcuts.clear();
            }
            ui.add_space(10.0);
            let more = "Always: Tab moves between controls, F6 between regions, F1 explains a setting, Esc closes. Arrow keys move \
                        the selection by 10 mm (1 mm with Shift) or step through toolpaths.";
            label_color(ui, more, Type::Small, c.ink_3);
        });
    }
}

/// A selectable line with a detail on the right.
pub(super) fn choice(ui: &mut Ui, id: Id, on: bool, text: &str, detail: &str, enabled: bool) -> bool {
    ui.add_enabled_ui(enabled, |ui| {
        let icon = if on { Icon::CircleDot } else { Icon::Circle };
        let ink = if on { colors(ui).accent } else { colors(ui).ink_3 };
        rslicer_ui::TreeRow::new(id, text)
            .flat()
            .selected(on)
            .icon(icon, ink)
            .detail(detail)
            .muted(!enabled)
            .show(ui)
            .row
            .clicked()
    })
    .inner
}

fn named(ui: &mut Ui, name: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        label(ui, name, Type::Body);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
    });
}

pub(super) fn toggle_line(ui: &mut Ui, on: &mut bool, name: &str, about: &str) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(ui.available_width() - 50.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            label(ui, name, Type::Body);
            if !about.is_empty() {
                label_color(ui, about, Type::Small, colors(ui).ink_3);
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| switch(ui, on, name));
    });
}
