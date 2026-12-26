//! Tasks that take over the right panel and leave the viewport usable.

use egui::{Id, ScrollArea, Ui};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{
    Button, ButtonKind, Icon, NumberField, Select, SelectItem, hairline, label, label_color, search_field,
    segmented, switch,
};

use super::calibrating::Calibrating;
use super::libraries::LibrarySheet;
use super::presets::PresetSheet;
use super::print::PrintSheet;
use super::printers::PrinterSheet;
use super::{Shell, keys, keys_text};
use crate::state::command::{Command, Group, matching};
use crate::state::customizing::{Accent, Contrast, Density};
use crate::state::navigation::{Mouse, Scheme};
use crate::state::prefs::{Motion, RampChoice, SCALES, StepDetail, ThemeChoice};
use crate::state::stage::{InspectorPage, Place, PrinterPage, Sheet, Surface};
use crate::state::workspace::NoteKind;

#[derive(Default)]
pub struct Sheets {
    query: String,
    recording: Option<Command>,
    /// The title of the one that was drawn last, and the button that closes it.
    shown: Option<(&'static str, Id)>,
    /// What had the focus before a sheet took it.
    before: Option<Id>,
    pub presets: PresetSheet,
    pub print: PrintSheet,
    pub printers: PrinterSheet,
    pub calibrating: Calibrating,
    pub libraries: LibrarySheet,
}

/// What takes the place of the settings at the right.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Shown {
    Send,
    Printers,
    Sheet(Sheet),
}

/// See [`Shell::follow_stage`].
pub(super) type Followed = (Option<Shown>, PrinterPage);

impl Sheets {
    /// The next key press is a new shortcut, not a command.
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }
}

impl Shell {
    pub(super) fn sheet(&self) -> Option<Shown> {
        let stage = self.workspace.stage();
        match (stage.sheet(), stage.page(), stage.place()) {
            (Some(sheet), ..) => Some(Shown::Sheet(sheet)),
            (_, _, Place::Printers) => Some(Shown::Printers),
            (_, InspectorPage::Send, _) => Some(Shown::Send),
            _ => None,
        }
    }

    /// Ends what belongs to a page once another one is on show, however that came about.
    pub(super) fn follow_stage(&mut self) {
        let now = (self.sheet(), self.workspace.stage().printer().clone());
        if now == self.followed {
            return;
        }
        let (before, page_before) = std::mem::replace(&mut self.followed, now.clone());
        let (now, page) = now;
        let is_library = |shown| matches!(shown, Some(Shown::Sheet(Sheet::Library(_) | Sheet::FirstRun)));
        if before != now {
            self.sheets.recording = None;
            if before == Some(Shown::Send) {
                self.sheets.print.close();
            }
            if before == Some(Shown::Printers) {
                self.sheets.printers.close();
            }
            if is_library(before) && !is_library(now) {
                self.sheets.presets.close();
                self.sheets.libraries = LibrarySheet::default();
            }
        }
        let is_on = |shown, page: &PrinterPage, wanted| shown == Some(Shown::Printers) && *page == wanted;
        if is_on(now, &page, PrinterPage::Adding) {
            self.printers.start_search();
        } else if is_on(before, &page_before, PrinterPage::Adding) {
            self.printers.stop_search();
        }
        if is_on(before, &page_before, PrinterPage::Connection) {
            self.printers.stop_attempt();
        }
    }

    pub(super) fn show_sheet(&mut self, ui: &mut Ui, sheet: Shown) {
        let title = match sheet {
            Shown::Send => InspectorPage::Send.title(),
            Shown::Printers => Place::Printers.label(),
            Shown::Sheet(sheet) => sheet.title(),
        };
        let focused = ui.memory(|m| m.focused());
        let header = egui::Margin { left: 16, right: 10, top: 12, bottom: 10 };
        let close =
            egui::Frame::new().inner_margin(header).show(ui, |ui| rslicer_ui::sheet_header(ui, title)).inner;
        hairline(ui);
        let body = egui::Margin { left: 16, right: 16, top: 14, bottom: 16 };
        let is_presets = match sheet {
            Shown::Sheet(Sheet::FirstRun) => true,
            Shown::Sheet(Sheet::Library(tab)) => tab.scope().is_some(),
            _ => false,
        };
        if sheet == Shown::Sheet(Sheet::Shortcuts) || is_presets {
            // These bring their own scrolling list.
            egui::Frame::new().inner_margin(body).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                if is_presets { self.presets_sheet(ui) } else { self.shortcuts_sheet(ui) }
            });
        } else {
            ScrollArea::vertical().id_salt(title).auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::new().inner_margin(body).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    match sheet {
                        Shown::Send => self.print_sheet(ui),
                        Shown::Printers => self.printers_sheet(ui),
                        Shown::Sheet(Sheet::Calibrate) => self.calibration_sheet(ui),
                        Shown::Sheet(Sheet::Library(_)) => self.libraries_sheet(ui),
                        _ => self.preferences_sheet(ui),
                    }
                });
            });
        }
        if self.sheets.shown.is_none_or(|(shown, _)| shown != title) {
            // Who works with the keyboard is in the sheet now, unless a field in it has asked for the focus already.
            let now = ui.memory(|m| m.focused());
            if self.sheets.shown.is_none() {
                self.sheets.before = focused;
            }
            if now == focused {
                close.request_focus();
            }
            self.sheets.shown = Some((title, close.id));
        }
        if close.clicked() {
            match sheet {
                Shown::Sheet(_) => _ = self.workspace.close_sheet(),
                Shown::Send => _ = self.workspace.back(),
                Shown::Printers => {
                    let view = self.workspace.stage().view();
                    self.workspace.show(Surface::Place(view));
                }
            }
        }
    }

    /// Gives the focus back after a sheet was closed.
    pub(super) fn leave_sheet(&mut self, ui: &Ui) {
        let Some((_, close)) = self.sheets.shown.take() else { return };
        let before = self.sheets.before.take().filter(|id| ui.ctx().read_response(*id).is_some());
        ui.memory_mut(|m| match (m.focused(), before) {
            (Some(now), Some(before)) if now == close => m.request_focus(before),
            (None, Some(before)) => m.request_focus(before),
            (Some(now), None) if now == close => m.surrender_focus(close),
            _ => {}
        });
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
        named(ui, "Accent", |ui| {
            let items = Accent::ALL.map(|a| SelectItem { label: a.label(), ..SelectItem::default() });
            let current = Accent::ALL.iter().position(|a| *a == p.accent);
            let select = Select::new("Accent", Id::unique("accent")).width(150.0);
            if let (_, Some(i)) = select.show(ui, &items, current) {
                p.accent = Accent::ALL[i];
            }
        });
        named(ui, "Contrast", |ui| {
            let choices = [(Contrast::Standard, "Standard"), (Contrast::Increased, "Increased")];
            segmented(ui, &mut p.contrast, &choices, false);
        });
        named(ui, "Rows", |ui| {
            let choices = [(Density::Comfortable, "Comfortable"), (Density::Compact, "Compact")];
            segmented(ui, &mut p.density, &choices, false);
        });
        toggle_line(ui, &mut p.reduce_transparency, "Opaque panels", "");
        named(ui, "Animation", |ui| {
            let motions = [(Motion::System, "System"), (Motion::Full, "On"), (Motion::Reduced, "Off")];
            segmented(ui, &mut p.motion, &motions, false);
        });
        ui.add_space(10.0);
        label(ui, "Viewport", Type::Heading);
        named(ui, "Mouse", |ui| {
            let items = Scheme::ALL.map(|s| SelectItem { label: s.label(), ..SelectItem::default() });
            let current = Scheme::ALL.iter().position(|s| *s == p.mouse.scheme);
            let select = Select::new("Mouse", Id::unique("mouse")).width(190.0);
            if let (_, Some(i)) = select.show(ui, &items, current) {
                p.mouse = Mouse::like(Scheme::ALL[i]);
            }
        });
        toggle_line(ui, &mut p.mouse.swipe_zooms, "Zoom with two fingers", "On a trackpad");
        toggle_line(ui, &mut p.mouse.is_wheel_reversed, "Turn the wheel the other way", "");
        toggle_line(
            ui,
            &mut p.mouse.zooms_to_pointer,
            "Zoom to the pointer",
            "Otherwise to the middle of the view",
        );
        named(ui, "Projection", |ui| {
            segmented(ui, &mut p.orthographic, &[(false, "Perspective"), (true, "Parallel")], false);
        });
        ui.add_space(10.0);
        label(ui, "Toolpath colors", Type::Heading);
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
            "“Distinct”, Viridis and Cividis stay readable with color vision deficiencies.",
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
