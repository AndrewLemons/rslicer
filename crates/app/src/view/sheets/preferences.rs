//! Preferences.

use egui::{Id, Ui};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{NumberField, Select, SelectItem, label, label_color, segmented};

use super::toggle_line;
use crate::state::customizing::{Accent, Contrast, Density};
use crate::state::navigation::{Mouse, Scheme};
use crate::state::prefs::{Motion, RampChoice, SCALES, StepDetail, ThemeChoice};
use crate::view::Shell;

impl Shell {
    pub(super) fn preferences_sheet(&mut self, ui: &mut Ui) {
        let mut prefs = self.workspace.prefs.clone();
        let p = &mut prefs;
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
        if prefs != self.workspace.prefs {
            self.workspace.set_prefs(prefs);
        }
    }
}

fn named(ui: &mut Ui, name: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        label(ui, name, Type::Body);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
    });
}
