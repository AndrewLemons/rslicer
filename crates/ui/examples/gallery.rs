//! Every widget in both themes.
//!
//! `cargo run -p rslicer-ui --example gallery` opens a window; `-- --shots DIR` writes PNGs instead.

use eframe::egui::{self, Id, ScrollArea, Ui, vec2};
use rslicer_ui::theme::{self, Type, colors};
use rslicer_ui::*;

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Essentials,
    Advanced,
    Expert,
}

struct Gallery {
    level: Level,
    tab: usize,
    layer_height: f64,
    speed: f64,
    speed_percent: bool,
    supports: bool,
    changed: bool,
    pattern: usize,
    search: String,
    name: String,
    expanded: bool,
    selected: usize,
    range: [usize; 2],
    tops: Vec<f32>,
    position: usize,
    split: f32,
    toasts: Toasts<()>,
    palette: CommandPalette,
    confirm: bool,
    dark: bool,
}

impl Default for Gallery {
    fn default() -> Self {
        Self {
            level: Level::Essentials,
            tab: 0,
            layer_height: 0.2,
            speed: 50.0,
            speed_percent: true,
            supports: true,
            changed: true,
            pattern: 4,
            search: String::new(),
            name: "Bracket".into(),
            expanded: true,
            selected: 1,
            range: [0, 180],
            tops: (1..=240).map(|i| i as f32 * 0.2).collect(),
            position: 340,
            split: 120.0,
            toasts: Toasts::default(),
            palette: CommandPalette::default(),
            confirm: false,
            dark: false,
        }
    }
}

const PATTERNS: [&str; 11] = [
    "Rectilinear",
    "Grid",
    "Triangles",
    "Cubic",
    "Gyroid",
    "Honeycomb",
    "Lightning",
    "Cross hatch",
    "Concentric",
    "Hilbert curve",
    "Archimedean chords",
];

impl Gallery {
    fn ui(&mut self, ui: &mut Ui) {
        theme::track_focus_source(ui.ctx());
        egui::CentralPanel::default().show(ui, |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                ui.horizontal(|ui| {
                    label(ui, "rslicer widgets", Type::Title);
                    ui.add_space(12.0);
                    if switch(ui, &mut self.dark, "Dark theme").changed() {
                        ui.ctx().set_theme(if self.dark { egui::Theme::Dark } else { egui::Theme::Light });
                    }
                    label(ui, "Dark", Type::Body);
                });
                ui.add_space(8.0);
                ui.columns(3, |columns| {
                    self.controls(&mut columns[0]);
                    self.structure(&mut columns[1]);
                    self.feedback(&mut columns[2]);
                });
            });
        });
        let bottom = ui.ctx().content_rect().center_bottom() - vec2(0.0, 16.0);
        self.toasts.show(ui.ctx(), bottom);
        let items: Vec<_> = PATTERNS
            .iter()
            .map(|p| PaletteItem {
                icon: Icon::Infill,
                title: format!("Infill pattern: {p}"),
                detail: "Strength".into(),
                keywords: "sparse".into(),
                shortcut: if *p == "Grid" { "cmd+shift+G".into() } else { String::new() },
            })
            .collect();
        self.palette.show(ui.ctx(), &items);
        if self.confirm {
            let body = "The file on disk is newer than this project. Undo cannot bring it back.";
            if confirm(ui.ctx(), "Overwrite bracket.3mf?", body, "Overwrite", true).is_some() {
                self.confirm = false;
            }
        }
    }

    fn controls(&mut self, ui: &mut Ui) {
        heading(ui, "Buttons");
        ui.horizontal(|ui| {
            _ = ui.add(Button::primary("Slice").icon(Icon::Layers));
            if ui.add(Button::new("Toast").icon(Icon::Bell)).clicked() {
                self.toasts.push(toast(ToastKind::Info, "Deleted 3 objects", "Undo"));
            }
            _ = ui.add(Button::quiet("Quiet"));
        });
        ui.horizontal(|ui| {
            if ui.add(Button::new("Delete").kind(ButtonKind::Danger).icon(Icon::Trash2)).clicked() {
                self.confirm = true;
            }
            ui.add_enabled_ui(false, |ui| ui.add(Button::new("Disabled")));
            _ = ui.add(Button::new("Menu").trailing(Icon::ChevronDown).compact());
        });
        ui.horizontal(|ui| {
            for (icon, name, on) in [
                (Icon::Move, "Move", true),
                (Icon::Rotate3d, "Rotate", false),
                (Icon::Scaling, "Scale", false),
                (Icon::Scissors, "Cut", false),
                (Icon::Supports, "Paint supports", false),
            ] {
                icon_toggle(ui, icon, name, on, 34.0);
            }
            icon_button(ui, Icon::Ellipsis, "More");
        });

        heading(ui, "Choices");
        let levels =
            [(Level::Essentials, "Essentials"), (Level::Advanced, "Advanced"), (Level::Expert, "Expert")];
        segmented(ui, &mut self.level, &levels, false);
        ui.horizontal(|ui| {
            switch(ui, &mut self.supports, "Supports");
            label(ui, "Supports", Type::Body);
            ui.add_space(12.0);
            chip(ui, &mut self.changed, "Changed", Some(5));
            let mut off = false;
            chip(ui, &mut off, "Overridden", None);
        });
        let items: Vec<_> = PATTERNS.iter().map(|p| SelectItem::new(p)).collect();
        let select = Select::new("Infill pattern", Id::unique("pattern")).width(220.0);
        if let (_, Some(picked)) = select.show(ui, &items, Some(self.pattern)) {
            self.pattern = picked;
        }

        heading(ui, "Fields");
        ui.horizontal(|ui| {
            let id = Id::unique("layer-height");
            NumberField::new("Layer height", &mut self.layer_height)
                .unit("mm")
                .step(0.02)
                .range(0.04, 0.6)
                .show(ui, id);
            let id = Id::unique("speed");
            NumberField::new("Small perimeters", &mut self.speed)
                .unit("mm/s")
                .percent(&mut self.speed_percent)
                .show(ui, id);
        });
        text_field(ui, Id::unique("name"), "Name", &mut self.name, "Name", 220.0);
        search_field(ui, Id::unique("search"), "Find setting", &mut self.search, "Find a setting", 220.0);

        heading(ui, "Colour");
        ui.horizontal(|ui| {
            for (i, rgb) in
                [0xF2F2EE, 0x1B1B1B, 0xE4572E, 0x2E86AB, 0xF6C90E, 0x4C9F70].into_iter().enumerate()
            {
                let color = egui::Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
                swatch(ui, color, &(i + 1).to_string(), &format!("Filament {}", i + 1), 30.0);
            }
        });
        let c = colors(ui);
        ui.horizontal_wrapped(|ui| {
            for color in [
                c.panel, c.raised, c.sunken, c.hover, c.line, c.outline, c.ink_3, c.ink_2, c.ink, c.accent,
                c.changed, c.danger, c.success,
            ] {
                let (rect, _) = ui.allocate_exact_size(vec2(22.0, 22.0), egui::Sense::hover());
                ui.painter().rect(rect, 3, color, egui::Stroke::new(1.0, c.line), egui::StrokeKind::Inside);
            }
        });
    }

    fn structure(&mut self, ui: &mut Ui) {
        heading(ui, "Tabs, tree, sections");
        tabs(ui, &mut self.tab, &[(0, "Print"), (1, "Filament"), (2, "Printer")]);
        let ink = colors(ui).ink_2;
        let branch = Some(self.expanded);
        let rows = [
            ("Bracket", 0, branch, "0.2 mm"),
            ("Body", 1, None, ""),
            ("Reinforcement with a long name that does not fit", 1, None, "Modifier"),
        ];
        for (i, (text, depth, expanded, detail)) in rows.into_iter().enumerate() {
            if depth > 0 && !self.expanded {
                continue;
            }
            let row = TreeRow::new(Id::unique(("row", i)), text)
                .depth(depth)
                .expanded(expanded)
                .selected(self.selected == i)
                .icon(Icon::Box, ink)
                .detail(detail)
                .trailing(24.0)
                .show(ui);
            row.buttons(ui, |ui| icon_button(ui, Icon::Eye, "Hide"));
            if row.row.clicked() {
                self.selected = i;
            }
            if row.toggled {
                self.expanded = !self.expanded;
            }
        }
        splitter(ui, Id::unique("split"), "Resize", &mut self.split, 40.0, 240.0);
        Section::new("Walls", Id::unique("walls")).detail("2 changed").show(ui, |ui| {
            label(ui, "Section content", Type::Body);
        });
        Section::new("Infill", Id::unique("infill")).default_open(false).show(ui, |_| {});

        heading(ui, "Shortcuts");
        ui.horizontal(|ui| {
            for shortcut in ["cmd+K", "cmd+shift+S", "shift+up", "delete", "?"] {
                keys(ui, shortcut);
                ui.add_space(8.0);
            }
        });
        if ui.add(Button::new("Open command palette").icon(Icon::Command)).clicked() {
            self.palette.open("");
        }

        heading(ui, "Icons");
        ui.horizontal_wrapped(|ui| {
            for &icon in Icon::ALL {
                let (rect, response) = ui.allocate_exact_size(vec2(22.0, 22.0), egui::Sense::hover());
                icon.paint(ui.painter(), rect.center(), 16.0, colors(ui).ink_2);
                response.on_hover_text(icon.name());
            }
        });
    }

    fn feedback(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        heading(ui, "Progress and messages");
        progress_bar(ui, Some(0.64), 220.0, "Slicing");
        ui.horizontal(|ui| {
            badge(ui, "Out of date", c.changed, c.changed_soft);
            badge(ui, "Error", c.danger, c.danger_soft);
            badge(ui, "Object", c.accent, c.accent_soft);
        });
        notice(
            ui,
            Icon::TriangleAlert,
            c.changed,
            c.changed_soft,
            "Part of “Bracket” is outside the plate.",
            |ui| {
                ui.horizontal(|ui| {
                    _ = ui.add(Button::new("Show me").compact());
                    _ = ui.add(Button::new("Arrange").compact());
                });
            },
        );
        heading(ui, "Rules");
        ui.horizontal(|ui| {
            let (_, rect) = ui.allocate_space(vec2(56.0, 260.0));
            let marks = [Mark { layer: 90, icon: Icon::Pause, name: "Pause" }];
            layer_rule(ui, Id::unique("rule"), rect, &self.tops, &mut self.range, &marks);
            ui.vertical(|ui| {
                empty_state(
                    ui,
                    Icon::Box,
                    "Nothing on this plate",
                    "Drop a model here, or open one.",
                    |ui| ui.add(Button::new("Open…").icon(Icon::FolderOpen)),
                );
            });
        });
        let width = ui.available_width();
        move_scrubber(ui, Id::unique("moves"), width, &mut self.position, 1200, f32::INFINITY);
        heading(ui, "Type");
        for (style, text) in [
            (Type::Title, "Title 20"),
            (Type::Heading, "Heading 15"),
            (Type::Strong, "Strong 13.5"),
            (Type::Body, "Body 13.5: 0O 1lI 8B rn m"),
            (Type::Small, "Small 12: supporting text"),
            (Type::Value, "0123456789 G1 X12.5 Y80"),
        ] {
            label(ui, text, style);
        }
    }
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(10.0);
    label(ui, text, Type::Heading);
}

fn toast(kind: ToastKind, text: &str, action: &str) -> Toast<()> {
    Toast { kind, text: text.into(), action: Some((action.into(), ())) }
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    if let Some(at) = args.iter().position(|a| a == "--shots") {
        shots(std::path::Path::new(args.get(at + 1).map_or(".", |s| s)));
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1180.0, 820.0]),
        ..Default::default()
    };
    eframe::run_ui_native("rslicer widgets", options, {
        let mut gallery = Gallery::default();
        let mut ready = false;
        move |ui, _| {
            if !std::mem::replace(&mut ready, true) {
                theme::install(ui.ctx());
                ui.ctx().set_theme(egui::Theme::Light);
                ui.ctx().request_discard("fonts");
                return;
            }
            gallery.ui(ui);
        }
    })
}

fn shots(dir: &std::path::Path) {
    for dark in [false, true] {
        let mut gallery = Gallery { dark, ..Default::default() };
        gallery.toasts.push(toast(ToastKind::Success, "Exported bracket.gcode", "Show in Finder"));
        let mut harness = egui_kittest::Harness::builder()
            .with_size(vec2(1180.0, 900.0))
            .with_pixels_per_point(2.0)
            .with_os(egui::os::OperatingSystem::Mac)
            .with_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light })
            .with_context_setup(theme::install)
            .build_ui_state(|ui, gallery: &mut Gallery| gallery.ui(ui), gallery);
        harness.run_steps(4);
        let path = dir.join(if dark { "gallery-dark.png" } else { "gallery-light.png" });
        harness.render().expect("render").save(path).expect("write");
    }
}
