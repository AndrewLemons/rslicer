//! Tasks that take over the right panel and leave the viewport usable.

use std::time::Duration;

use egui::{Id, ScrollArea, Ui, vec2};
use rslicer_ui::theme::{RADIUS, Type, colors};
use rslicer_ui::{
    Button, ButtonKind, Icon, NumberField, badge, empty_state, hairline, icon_button, label, label_color,
    progress_bar, search_field, segmented, switch,
};

use super::{Shell, duration, keys, keys_text};
use crate::engine::{Calibration, Scope};
use crate::printers::{Activity, PrintJob, PrinterCommand, PrinterState};
use crate::state::command::{Command, Group, matching};
use crate::state::prefs::{Motion, RampChoice, SCALES, ThemeChoice};
use crate::state::workspace::{NoteKind, Sheet};

pub struct Sheets {
    query: String,
    recording: Option<Command>,
    printer: Option<u32>,
    level_bed: bool,
    timelapse: bool,
    presets: Scope,
    /// Scroll the list of printers to the one in use, once.
    pub reveal: bool,
}

impl Default for Sheets {
    fn default() -> Self {
        Self {
            query: String::new(),
            recording: None,
            printer: None,
            level_bed: true,
            timelapse: false,
            presets: Scope::Printer,
            reveal: true,
        }
    }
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
        }
    }

    fn print_sheet(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let plate = self.workspace.plate();
        let Some(sliced) = self
            .workspace
            .result(plate)
            .map(|r| r.sliced.clone())
            .filter(|_| self.workspace.is_sliced(plate))
        else {
            empty_state(ui, Icon::Layers, "Slice first", "The plate changed or was never sliced.", |ui| {
                if ui.add(Button::primary("Slice plate").icon(Icon::Layers)).clicked() {
                    self.workspace.run(Command::Slice);
                }
            });
            return;
        };
        label(ui, &self.workspace.document().plate_name(plate), Type::Heading);
        let grams: f32 = sliced.filaments.iter().map(|f| f.grams).sum();
        let text = format!(
            "{} · {grams:.0} g · {} layers",
            duration(sliced.seconds),
            sliced.toolpath.layers().len()
        );
        label_color(ui, &text, Type::Body, c.ink_2);
        ui.add_space(8.0);
        label(ui, "Send to", Type::Strong);
        let printers = self.printers.list();
        let model = self.workspace.document().printer.model.clone();
        // The first idle printer of the right kind is the likely one.
        let fits = |p: &PrinterState| p.model == model && p.activity == Activity::Idle;
        if self.sheets.printer.is_none() {
            self.sheets.printer = printers.iter().find(|p| fits(p)).map(|p| p.id);
        }
        for printer in &printers {
            let on = self.sheets.printer == Some(printer.id);
            let state = match &printer.activity {
                Activity::Offline => "Offline".to_owned(),
                Activity::Idle if printer.model != model => format!("Sliced for {model}"),
                Activity::Idle => "Ready".to_owned(),
                Activity::Printing { remaining, .. } => {
                    format!("Busy, {} left", duration(remaining.as_secs_f32()))
                }
            };
            if choice(
                ui,
                Id::unique(("send-to", printer.id)),
                on,
                &printer.name,
                &state,
                printer.activity != Activity::Offline,
            ) {
                self.sheets.printer = Some(printer.id);
            }
        }
        ui.add_space(8.0);
        toggle_line(
            ui,
            &mut self.sheets.level_bed,
            "Level the plate first",
            "Takes a few minutes and avoids first layer trouble",
        );
        toggle_line(ui, &mut self.sheets.timelapse, "Record a timelapse", "");
        ui.add_space(8.0);
        let chosen = printers.iter().find(|p| Some(p.id) == self.sheets.printer).cloned();
        let ready = chosen.as_ref().is_some_and(fits);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let start =
                ui.add_enabled(ready, Button::primary("Start print").icon(Icon::Play).height(34.0)).clicked();
            let send = ui.add_enabled(ready, Button::new("Only send the file").height(34.0)).clicked();
            if let (Some(printer), true) = (chosen, start || send) {
                let slot = sliced.filaments.first().map_or(0, |f| f.slot);
                let job = PrintJob {
                    printer: printer.id,
                    file: format!("{}.gcode", self.workspace.name()),
                    duration: Duration::from_secs_f32(sliced.seconds),
                    nozzle: self.workspace.number(Scope::Filament, slot, "nozzle_temperature") as f32,
                    bed: self.workspace.number(Scope::Filament, slot, "hot_plate_temp") as f32,
                    level_bed: self.sheets.level_bed,
                    timelapse: self.sheets.timelapse,
                    start,
                };
                self.workspace.send(self.printers.clone(), printer.name, job);
                self.sheet = if start { Some(Sheet::Printers) } else { None };
            }
        });
        ui.add_space(8.0);
        hairline(ui);
        ui.add_space(8.0);
        label(ui, "Or save the file", Type::Strong);
        if ui.add(Button::new("Export G-code…").icon(Icon::Download)).clicked() {
            self.workspace.run(Command::ExportGcode);
        }
    }

    fn printers_sheet(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        label_color(ui, "These printers are simulated. Nothing leaves this computer.", Type::Small, c.ink_3);
        let printers = self.printers.list();
        for printer in &printers {
            egui::Frame::new()
                .fill(c.raised)
                .stroke(egui::Stroke::new(1.0, c.line))
                .corner_radius(RADIUS)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.horizontal(|ui| {
                        label(ui, &printer.name, Type::Heading);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match &printer
                            .activity
                        {
                            Activity::Offline => badge(ui, "Offline", c.ink_2, c.sunken),
                            Activity::Idle => badge(ui, "Ready", c.success, c.sunken),
                            Activity::Printing { paused: true, .. } => {
                                badge(ui, "Paused", c.changed, c.changed_soft)
                            }
                            Activity::Printing { .. } => badge(ui, "Printing", c.accent, c.accent_soft),
                        });
                    });
                    label_color(
                        ui,
                        &format!("{} · {}", printer.model, printer.address),
                        Type::Small,
                        c.ink_3,
                    );
                    if let Activity::Printing { file, fraction, remaining, paused } = &printer.activity {
                        ui.add_space(4.0);
                        rslicer_ui::truncated(ui, file, Type::Body, c.ink);
                        progress_bar(ui, Some(*fraction), ui.available_width(), file);
                        ui.horizontal(|ui| {
                            let left = format!(
                                "{:.0}%, {} left",
                                fraction * 100.0,
                                duration(remaining.as_secs_f32())
                            );
                            label(ui, &left, Type::Small);
                        });
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let (icon, text, command) = if *paused {
                                (Icon::Play, "Resume", PrinterCommand::Resume)
                            } else {
                                (Icon::Pause, "Pause", PrinterCommand::Pause)
                            };
                            if ui.add(Button::new(text).icon(icon).compact()).clicked() {
                                self.printers.command(printer.id, command);
                            }
                            if ui
                                .add(Button::new("Stop").icon(Icon::X).compact().kind(ButtonKind::Danger))
                                .clicked()
                            {
                                self.printers.command(printer.id, PrinterCommand::Stop);
                                self.workspace.note(
                                    NoteKind::Info,
                                    format!("Stopped {}", printer.name),
                                    None,
                                );
                            }
                        });
                    }
                    if printer.activity != Activity::Offline {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for (icon, name, [now, goal]) in [
                                (Icon::Nozzle, "Nozzle", printer.nozzle),
                                (Icon::Plate, "Plate", printer.bed),
                            ] {
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(16.0, 18.0), egui::Sense::hover());
                                icon.paint(ui.painter(), rect.center(), 15.0, c.ink_3);
                                let goal = if goal > 0.0 { format!(" / {goal:.0}") } else { String::new() };
                                label(ui, &format!("{now:.0}{goal} °C"), Type::ValueSmall)
                                    .on_hover_text(name);
                                ui.add_space(8.0);
                            }
                        });
                    }
                });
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
            (Calibration::Retraction, Icon::Undo2, "Strings between parts."),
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

    fn presets_sheet(&mut self, ui: &mut Ui) {
        let scopes =
            [(Scope::Printer, "Printers"), (Scope::Filament, "Filaments"), (Scope::Print, "Qualities")];
        if segmented(ui, &mut self.sheets.presets, &scopes, true) {
            self.sheets.query.clear();
        }
        let hint = "Search";
        search_field(
            ui,
            Id::unique("preset-search"),
            hint,
            &mut self.sheets.query,
            hint,
            ui.available_width(),
        );
        ui.add_space(2.0);
        let library = self.workspace.library.clone();
        let document = self.workspace.document().clone();
        let query = self.sheets.query.trim().to_owned();
        let found = |name: &str| query.is_empty() || rslicer_ui::fuzzy::score(&query, name).is_some();
        let row = 34.0;
        ui.spacing_mut().item_spacing.y = 0.0;
        if self.sheets.presets == Scope::Printer {
            let models: Vec<_> =
                library.vendors.iter().flat_map(|v| &v.models).filter(|m| found(&m.name)).collect();
            let mut chosen = None;
            if let Some(model) = self.workspace.printer().cloned() {
                ui.horizontal(|ui| {
                    ui.set_min_height(36.0);
                    label(ui, "Nozzle", Type::Body);
                    ui.add_space(8.0);
                    let mut nozzle = document.printer.nozzle.clone();
                    let sizes: Vec<(usize, &str)> =
                        model.nozzles.iter().enumerate().map(|(i, n)| (i, n.as_str())).take(6).collect();
                    let mut at = model.nozzles.iter().position(|n| *n == nozzle).unwrap_or(0);
                    if segmented(ui, &mut at, &sizes, false) {
                        nozzle.clone_from(&model.nozzles[at]);
                        chosen = Some((model.name.clone(), nozzle));
                    }
                    label(ui, "mm", Type::Small);
                });
            }
            let mut list = ScrollArea::vertical().auto_shrink([false, false]);
            if std::mem::take(&mut self.sheets.reveal)
                && let Some(at) = models.iter().position(|m| m.name == document.printer.model)
            {
                list = list.vertical_scroll_offset(at.saturating_sub(4) as f32 * row);
            }
            list.show_rows(ui, row, models.len(), |ui, range| {
                for model in &models[range] {
                    let on = document.printer.model == model.name;
                    let size = format!("{:.0} × {:.0} × {:.0} mm", model.bed[0], model.bed[1], model.bed[2]);
                    if choice(ui, Id::unique(("model", &model.name)), on, &model.name, &size, true) {
                        let keep =
                            model.nozzles.iter().find(|n| **n == document.printer.nozzle || **n == "0.4");
                        let nozzle = keep.or(model.nozzles.first()).cloned().unwrap_or_else(|| "0.4".into());
                        chosen = Some((model.name.clone(), nozzle));
                    }
                }
            });
            if let Some((model, nozzle)) = chosen {
                self.workspace.choose_printer(&model, &nozzle);
            }
            return;
        }
        let scope = self.sheets.presets;
        let presets = if scope == Scope::Filament { &library.filaments } else { &library.qualities };
        let current =
            if scope == Scope::Filament { &document.filaments[0].preset } else { &document.quality };
        let (mut chosen, mut doomed) = (None, None);
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for preset in presets.iter().filter(|p| found(&p.name)) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let width = ui.available_width() - if preset.own { 32.0 } else { 0.0 };
                    ui.allocate_ui(vec2(width, row), |ui| {
                        let on = preset.name == *current;
                        if choice(
                            ui,
                            Id::unique(("preset", scope, &preset.name)),
                            on,
                            &preset.name,
                            &preset.about,
                            true,
                        ) {
                            chosen = Some(preset.name.clone());
                        }
                    });
                    if preset.own
                        && icon_button(ui, Icon::Trash2, &format!("Delete preset {}", preset.name)).clicked()
                    {
                        doomed = Some(preset.name.clone());
                    }
                });
            }
        });
        if let Some(name) = chosen {
            match scope {
                Scope::Filament => self.workspace.choose_filament(0, &name),
                _ => self.workspace.choose_quality(&name),
            }
        }
        if let Some(name) = doomed {
            self.workspace.delete_preset(scope, &name);
            self.workspace.note(NoteKind::Info, format!("Deleted preset “{name}”"), None);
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
fn choice(ui: &mut Ui, id: Id, on: bool, text: &str, detail: &str, enabled: bool) -> bool {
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

fn toggle_line(ui: &mut Ui, on: &mut bool, name: &str, about: &str) {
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
