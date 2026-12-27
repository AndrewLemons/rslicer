//! Every widget, by group, and a stage put together from them.
//!
//! `cargo run -p rslicer-ui --example gallery` opens a window; `-- --shots DIR [NAME]` writes one PNG per group and look
//! instead, or only those whose name contains NAME.

use rslicer_ui::ScrollArea;
use std::path::Path;

use eframe::egui::{self, Color32, Id, Painter, Rect, Role, Stroke, Ui, UiBuilder, Vec2, pos2, vec2};
use rslicer_ui::theme::{self, Accent, Contrast, Density, Mode, Theme, Type, colors, size, space};
use rslicer_ui::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    Stage,
    Preview,
    Tokens,
    Controls,
    Settings,
    Structure,
    Results,
    Actions,
    Overlays,
    Palette,
    Icons,
}

impl Page {
    const ALL: [Page; 11] = [
        Page::Stage,
        Page::Preview,
        Page::Tokens,
        Page::Controls,
        Page::Settings,
        Page::Structure,
        Page::Results,
        Page::Actions,
        Page::Overlays,
        Page::Palette,
        Page::Icons,
    ];

    fn size(self) -> Vec2 {
        match self {
            Page::Stage | Page::Preview => vec2(1440.0, 900.0),
            Page::Overlays => vec2(1000.0, 700.0),
            Page::Icons => vec2(960.0, 1040.0),
            _ => vec2(960.0, 640.0),
        }
    }
}

struct Gallery {
    page: Page,
    look: Theme,
    place: usize,
    scope: usize,
    tier: usize,
    only_changed: bool,
    layer_height: f64,
    density: f64,
    speed: f64,
    speed_percent: bool,
    seam: usize,
    pattern: usize,
    quality: usize,
    dials: [Option<usize>; 5],
    supports: bool,
    is_pinned: bool,
    volume: f64,
    search: String,
    name: String,
    secret: String,
    code: String,
    expanded: bool,
    selected: usize,
    hidden: bool,
    range: [usize; 2],
    tops: Vec<f32>,
    position: usize,
    toasts: Toasts<()>,
    palette: CommandPalette,
    search_for: Option<&'static str>,
    is_sheet_open: bool,
}

impl Gallery {
    fn new(page: Page, look: Theme) -> Self {
        let mut gallery = Self {
            page,
            look,
            place: usize::from(page == Page::Preview),
            scope: 0,
            tier: 0,
            only_changed: page == Page::Preview,
            layer_height: 0.2,
            density: 20.0,
            speed: 50.0,
            speed_percent: true,
            seam: 1,
            pattern: 1,
            quality: 1,
            dials: [Some(2), None, Some(0), Some(1), Some(1)],
            supports: true,
            is_pinned: true,
            volume: 0.4,
            search: String::new(),
            name: "Bracket".into(),
            secret: "12345678".into(),
            code: "M104 S{temperature}\nG1 X0 Y0 F6000 ; go home".into(),
            expanded: true,
            selected: 0,
            hidden: true,
            range: [0, 60],
            tops: (1..=160).map(|i| i as f32 * 0.2).collect(),
            position: 740,
            toasts: Toasts::default(),
            palette: CommandPalette::default(),
            search_for: None,
            is_sheet_open: page == Page::Overlays,
        };
        if page == Page::Actions {
            gallery.toasts.push(toast(ToastKind::Success, "Exported bracket.gcode", "Show in Finder"));
            gallery.toasts.push(toast(ToastKind::Error, "The printer did not answer", "Try again"));
        }
        if page == Page::Palette {
            gallery.search_for = Some("infill");
        }
        gallery
    }
}

const PATTERNS: [&str; 11] = [
    "Grid",
    "Gyroid",
    "Honeycomb",
    "Cubic",
    "Lines",
    "Triangles",
    "Lightning",
    "Cross hatch",
    "Concentric",
    "Hilbert curve",
    "Archimedean chords",
];
const SEAMS: [&str; 4] = ["Nearest", "Aligned", "Back", "Random"];
const FILAMENTS: [Color32; 6] = [
    Color32::from_rgb(0xE9, 0xE5, 0xD8),
    Color32::from_rgb(0xE8, 0x75, 0x2A),
    Color32::from_rgb(0x1B, 0x1B, 0x1B),
    Color32::from_rgb(0x2E, 0x86, 0xAB),
    Color32::from_rgb(0xF6, 0xC9, 0x0E),
    Color32::from_rgb(0x4C, 0x9F, 0x70),
];
const FEATURES: [(&str, Color32, &str, &str); 7] = [
    ("Filament changes", Color32::from_rgb(0xDD, 0xDF, 0xE4), "62 min", "46%"),
    ("Outer wall", Color32::from_rgb(0xF0, 0x8A, 0x38), "19 min", "14%"),
    ("Sparse infill", Color32::from_rgb(0xB8, 0x50, 0x3C), "17 min", "13%"),
    ("Inner wall", Color32::from_rgb(0xF2, 0xC0, 0x4E), "13 min", "10%"),
    ("Top surface", Color32::from_rgb(0x55, 0x8B, 0xEE), "8 min", "6%"),
    ("Travel", Color32::from_rgb(0xA0, 0x7A, 0xC8), "7 min", "5%"),
    ("Support", Color32::from_rgb(0x4F, 0xB3, 0x6B), "5 min", "4%"),
];

impl Gallery {
    fn ui(&mut self, ui: &mut Ui) {
        theme::track_focus_source(ui.ctx());
        let c = colors(ui);
        let all = ui.max_rect();
        let mut scene = egui::Mesh::default();
        for (corner, color) in [
            (all.left_top(), c.scene[0]),
            (all.right_top(), c.scene[0]),
            (all.right_bottom(), c.scene[1]),
            (all.left_bottom(), c.scene[1]),
        ] {
            scene.colored_vertex(corner, color);
        }
        scene.add_triangle(0, 1, 2);
        scene.add_triangle(0, 2, 3);
        ui.painter().add(scene);
        match self.page {
            Page::Stage | Page::Preview => self.stage(ui, all),
            page => {
                let surface = Surface::panel().margin(16);
                surface.show_in(ui, all.shrink(space::GAP), |ui| match page {
                    Page::Tokens => tokens(ui),
                    Page::Controls => self.controls(ui),
                    Page::Settings => self.settings(ui),
                    Page::Structure => self.structure(ui),
                    Page::Results => self.results(ui),
                    Page::Actions => self.actions(ui),
                    Page::Icons => icons(ui),
                    _ => self.overlays(ui),
                });
            }
        }
        self.toasts.show(ui.ctx(), all.center_bottom() - vec2(0.0, 20.0), all.width());
        if let Some(query) = self.search_for.take() {
            self.palette.open(query);
        }
        let titles = PATTERNS.map(|p| format!("Infill pattern: {p}"));
        let rows: Vec<_> = titles
            .iter()
            .enumerate()
            .map(|(i, title)| PaletteRow {
                heading: match i {
                    0 => Some("Actions"),
                    2 => Some("Settings"),
                    _ => None,
                },
                icon: Icon::Infill,
                title,
                matches: std::slice::from_ref(&(0..6)),
                detail: "15% · Whole print".into(),
                shortcut: if i == 0 { "cmd+shift+G" } else { "" },
            })
            .collect();
        self.palette.show(ui.ctx(), pos2(all.center().x, all.top() + 60.0), all, &rows, false, |ui| {
            key_hint(ui, "enter", "Run");
            key_hint(ui, "esc", "Close");
        });
    }

    /// The regions of the window, as the app will place them.
    fn stage(&mut self, ui: &mut Ui, all: Rect) {
        let all = all.shrink(space::GAP);
        let top = all.with_max_y(all.top() + size::CAPSULE);
        let below = all.with_min_y(top.bottom() + space::GAP);
        let (left, right) = (all.left() + 248.0, all.right() - 320.0);

        Surface::capsule().show_in(ui, top.with_max_x(left), |ui| {
            for color in [0xFF5F57, 0xFEBC2E, 0x28C840] {
                let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 6.0, rgb(color));
            }
            ui.add_space(4.0);
            icon_button(ui, Icon::PanelLeft, "Fold the left panel");
            label(ui, "Bracket set", Type::Strong);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_enabled_ui(false, |ui| icon_button(ui, Icon::Redo2, "Redo"));
                icon_button(ui, Icon::Undo2, "Undo");
            });
        });
        let places = Rect::from_center_size(top.center(), vec2(492.0, top.height()));
        Surface::capsule().margin(egui::Margin::symmetric(6, 0)).show_in(ui, places, |ui| {
            let items = [Segment::new("Prepare"), Segment::new("Preview")];
            let segments = Segments::new(Id::unique("places"), "Place", &items).width(172.0).height(32.0);
            self.place = segments.show(ui, Some(self.place)).unwrap_or(self.place);
            divider(ui, 20.0);
            _ = ui.add(Button::quiet("Printers").height(32.0));
            search_button(ui, Id::unique("search all"), "Search anything", "cmd+K", 190.0);
        });
        Surface::capsule().show_in(ui, top.with_min_x(right), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let is_sliced = self.page == Page::Preview;
                let (text, icon) =
                    if is_sliced { ("Print", Icon::Play) } else { ("Slice plate", Icon::Slice) };
                PrimaryButton::new(Id::unique("next"), text).icon(icon).show(ui, Some(slice_menu));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    StatusChip::new(Id::unique("printer"), "P1S", "Ready", Status::Good)
                        .show(ui, Some(printer_menu));
                });
            });
        });
        Surface::panel().show_in(ui, below.with_max_x(left), |ui| self.left(ui));
        Surface::panel().show_in(ui, below.with_min_x(right), |ui| self.inspector(ui));

        let free = below.with_min_x(left + space::GAP).with_max_x(right - space::GAP);
        let foot = |width: f32, height: f32| {
            let corner = pos2(free.center().x - width / 2.0, free.bottom() - height);
            Rect::from_min_size(corner, vec2(width, height))
        };
        if self.page == Page::Stage {
            let bar = pos2(free.center().x - 150.0, free.top() + 100.0);
            let place = Rect::from_min_size(bar, vec2(400.0, 40.0));
            let mut child = ui.new_child(UiBuilder::new().max_rect(place));
            context_bar(&mut child, |ui| {
                _ = ui.add(Button::quiet("Lay flat").icon(Icon::LayFlat));
                _ = ui.add(Button::quiet("Duplicate").icon(Icon::Copy));
                divider(ui, 20.0);
                swatch(ui, FILAMENTS[1], "2", "Filament 2", 24.0);
                divider(ui, 20.0);
                icon_button(ui, Icon::Ellipsis, "More");
            });
            let mut child = ui.new_child(UiBuilder::new().max_rect(foot(660.0, 56.0)));
            Surface::capsule().margin(4).show(&mut child, |ui| dock(ui, false));
        } else {
            let rule = Rect::from_min_max(pos2(free.right() - 56.0, free.top()), free.max);
            let marks = [Mark { layer: 100, icon: Icon::Pause, name: "Pause" }];
            Surface::panel().paint(ui, rule);
            layer_rule(ui, Id::unique("rule"), rule, &self.tops, &mut self.range, &marks);
            let margin = egui::Margin::symmetric(12, 0);
            Surface::capsule().margin(margin).show_in(ui, foot(520.0, 52.0), |ui| {
                icon_button(ui, Icon::SkipBack, "Step back");
                icon_button(ui, Icon::Play, "Play");
                icon_button(ui, Icon::SkipForward, "Step on");
                move_scrubber(ui, Id::unique("moves"), 300.0, &mut self.position, 1200, &[], f32::INFINITY);
                stat(ui, "Outer wall", "200 mm/s");
            });
        }
    }

    fn left(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let wide = egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 4));
        let narrow = egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 0));
        wide.show(ui, |ui| {
            section_header(ui, "Plates", None, |ui| icon_button(ui, Icon::Plus, "Add a plate"));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                for (i, name) in ["Plate 1", "Plate 2"].into_iter().enumerate() {
                    let card = PlateCard::new(Id::unique(("plate", i)), name).chosen(i == 0);
                    let mark =
                        if i == 0 && self.page == Page::Preview { PlateMark::Done } else { PlateMark::None };
                    card.mark(mark).show(ui, 106.0);
                }
            });
        });
        hairline(ui);
        wide.show(ui, |ui| {
            section_header(ui, "Objects", Some("3"), |ui| {
                icon_button(ui, Icon::Plus, "Add");
                icon_button(ui, Icon::LayoutGrid, "Arrange");
            });
        });
        narrow.show(ui, |ui| self.tree(ui));
        if self.page == Page::Preview {
            ui.add_space(space::M);
            hairline(ui);
            wide.show(ui, |ui| section_header(ui, "Toolpaths", None, |_| {}));
            narrow.show(ui, |ui| self.legend(ui));
        }
        let foot = ui.max_rect().with_min_y(ui.max_rect().bottom() - 40.0);
        ui.painter().hline(foot.x_range(), foot.top(), Stroke::new(1.0, colors(ui).line));
        let row = egui::Layout::left_to_right(egui::Align::Center);
        let mut child = ui.new_child(UiBuilder::new().max_rect(foot.shrink2(vec2(6.0, 0.0))).layout(row));
        child.spacing_mut().item_spacing.x = 0.0;
        _ = child.add(Button::quiet("Calibrate").icon(Icon::FlaskConical));
        _ = child.add(Button::quiet("Library").icon(Icon::Library));
        child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            icon_button(ui, Icon::Settings, "Preferences");
        });
    }

    fn tree(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let c = colors(ui);
        let branch = Some(self.expanded);
        let rows = [
            ("Bracket", 0, branch, "", Icon::Box),
            ("Body", 1, None, "", Icon::Shapes),
            ("Stronger corner", 1, None, "60% infill", Icon::SlidersHorizontal),
            ("Spur gear with a long name that does not fit", 0, None, "", Icon::Box),
            ("Vase", 0, None, "", Icon::Box),
        ];
        for (i, (text, depth, expanded, detail, icon)) in rows.into_iter().enumerate() {
            if depth > 0 && !self.expanded {
                continue;
            }
            let row = TreeRow::new(Id::unique(("row", i)), text)
                .depth(depth)
                .expanded(expanded)
                .selected(self.selected == i)
                .icon(icon, c.ink_2)
                .detail(detail)
                .trailing(if depth == 0 { 46.0 } else { 0.0 })
                .show(ui);
            if depth == 0 {
                row.buttons(ui, |ui| {
                    let filament = usize::from(i == 0);
                    number_swatch(ui, FILAMENTS[filament], filament + 1);
                    icon_button(ui, Icon::Eye, "Hide");
                });
            }
            if row.row.clicked() {
                self.selected = i;
            }
            if row.toggled {
                self.expanded = !self.expanded;
            }
        }
    }

    fn legend(&mut self, ui: &mut Ui) {
        for (i, (name, color, time, share)) in FEATURES.into_iter().enumerate() {
            let is_hidden = name == "Travel" && self.hidden;
            let row = LegendRow::new(Id::unique(("legend", i)), Some(color), name).time(time).share(share);
            let row = row.bar(share.trim_end_matches('%').parse::<f32>().unwrap_or(0.0) / 100.0);
            if row.hidden(is_hidden).show(ui).clicked() && name == "Travel" {
                self.hidden = !self.hidden;
            }
        }
    }

    fn inspector(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = space::M;
        let padded = egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 10));
        padded.show(ui, |ui| if self.page == Page::Preview { self.result(ui) } else { self.setup(ui) });
        hairline(ui);
        padded.show(ui, |ui| self.filters(ui));
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(4, 0)).show(ui, |ui| self.rows(ui));
        });
    }

    fn setup(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        ui.horizontal(|ui| {
            _ = ui.add(Button::quiet("P1S").icon(Icon::Printer));
            label_color(ui, "0.4 mm · Textured PEI", Type::Body, c.ink_2);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                icon_button(ui, Icon::ChevronDown, "Change the printer");
            });
        });
        ui.horizontal(|ui| {
            let id = |i: usize| Id::unique(("filament", i));
            FilamentChip::new(id(0), FILAMENTS[0], 1, "PLA Basic").loaded(Some("A1")).show(ui);
            FilamentChip::new(id(1), FILAMENTS[1], 2, "PLA Matte").show(ui);
            add_button(ui, "Add a filament");
        });
        self.quality(ui);
    }

    fn quality(&mut self, ui: &mut Ui) {
        let items = [("Fine", "0.12 mm"), ("Standard", "0.20 mm"), ("Draft", "0.28 mm")];
        let items = items.map(|(name, caption)| Tile { name, caption, dot: name == "Standard", tip: "" });
        let picked = tiles(ui, Id::unique("quality"), "Quality", &items, Some(self.quality), true);
        if let Some(Choice::Item(index)) = picked {
            self.quality = index;
        }
    }

    fn filters(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        let scopes =
            [Segment::new("Whole print"), Segment::new("Bracket").icon(Icon::Box).detail("1 override")];
        let scope = Segments::new(Id::unique("scope"), "Editing", &scopes).width(width);
        self.scope = scope.show(ui, Some(self.scope)).unwrap_or(self.scope);
        let hint = "Find a setting, or describe a problem";
        search_field(ui, Id::unique("find"), "Find a setting", &mut self.search, hint, width);
        ui.horizontal(|ui| {
            let tiers = [Segment::new("Essentials"), Segment::new("All")];
            let tier = Segments::new(Id::unique("tier"), "Settings shown", &tiers).width(170.0);
            self.tier = tier.show(ui, Some(self.tier)).unwrap_or(self.tier);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                dot_chip(ui, &mut self.only_changed, "Changed", Some(3));
            });
        });
    }

    fn rows(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let dials: [(&str, [&str; 3], usize); 5] = [
            ("Strength", ["Light", "Normal", "Strong"], 2),
            ("Supports", ["Off", "Auto", "Painted"], 1),
            ("Surface", ["Plain", "No seam", "Ironed"], 0),
            ("Speed", ["Quiet", "Normal", "Fast"], 0),
            ("Adhesion", ["None", "Auto", "Brim"], 0),
        ];
        let tracks = DialTracks::of(ui, dials.iter().map(|(name, choices, _)| (*name, &choices[..])));
        for (i, (name, choices, changed)) in dials.iter().enumerate() {
            let dial = DialRow::new(Id::unique(("dial", i)), name, choices).changed(*changed).tracks(tracks);
            let dial = dial.force((i == 0 && ui.input(|i| i.time) < 0.5).then_some(true));
            let shown = dial.show(ui, self.dials[i], |ui| {
                if i == 0 {
                    self.strength(ui);
                }
            });
            if shown.picked.is_some() {
                self.dials[i] = shown.picked;
            }
        }
    }

    fn strength(&mut self, ui: &mut Ui) {
        let row = |key: &'static str, name: &'static str| SettingRow::new(Id::unique(("setting", key)), name);
        let mut loops = 4.0;
        row("loops", "Wall loops").changed(true).note("was 2").pinned(false).show(ui, |ui, ink| {
            NumberField::new("Wall loops", &mut loops).quiet().ink(ink).show(ui, Id::unique("loops"))
        });
        let id = Id::unique("density");
        let shown = row("density", "Infill density").changed(true).note("was 15%").pinned(true);
        shown.show(ui, |ui, ink| {
            NumberField::new("Infill density", &mut self.density).unit("%").quiet().ink(ink).show(ui, id)
        });
        row("pattern", "Infill pattern").show(ui, |ui, ink| {
            let items = PATTERNS.map(SelectItem::new);
            let select = Select::new("Infill pattern", Id::unique("pattern")).quiet().ink(ink);
            if let (_, Some(picked)) = select.show(ui, &items, Some(self.pattern)) {
                self.pattern = picked;
            }
        });
        let mut tops = 5.0;
        row("tops", "Top layers").inherited(true).show(ui, |ui, ink| {
            NumberField::new("Top layers", &mut tops).quiet().ink(ink).show(ui, Id::unique("tops"))
        });
        ui.horizontal(|ui| {
            ui.add_space(2.0);
            _ = ui.add(Button::link("All 14 strength settings").trailing(Icon::ChevronRight).compact());
        });
    }

    fn settings(&mut self, ui: &mut Ui) {
        ui.columns(2, |columns| {
            let ui = &mut columns[0];
            ui.set_max_width(320.0);
            page_header(ui, "Strength", |ui| _ = icon_button(ui, Icon::Ellipsis, "More"));
            self.rows(ui);
            let ui = &mut columns[1];
            ui.set_max_width(320.0);
            self.quality(ui);
            ui.add_space(space::M);
            ui.spacing_mut().item_spacing.y = 0.0;
            let row =
                |key: &'static str, name: &'static str| SettingRow::new(Id::unique(("more", key)), name);
            row("height", "Layer height").show(ui, |ui, ink| {
                let id = Id::unique("layer height");
                let field = NumberField::new("Layer height", &mut self.layer_height).unit("mm").step(0.02);
                field.range(0.04, 0.6).quiet().ink(ink).show(ui, id)
            });
            row("supports", "Supports")
                .changed(true)
                .note("was off")
                .padded()
                .show(ui, |ui, _| switch(ui, &mut self.supports, "Supports"));
            let shown = row("seam", "Seam").pinned(self.is_pinned).show(ui, |ui, ink| {
                let items = SEAMS.map(SelectItem::new);
                let select = Select::new("Seam", Id::unique("seam")).quiet().ink(ink);
                select.show(ui, &items, Some(self.seam)).1
            });
            self.seam = shown.inner.unwrap_or(self.seam);
            self.is_pinned ^= shown.is_pin_toggled;
            let mut angle = 30.0;
            row("angle", "Overhang angle").idle(Some("Supports are off")).show(ui, |ui, ink| {
                let field = NumberField::new("Overhang angle", &mut angle).unit("°");
                field.quiet().ink(ink).show(ui, Id::unique("angle"))
            });
            let mut own = 2.0;
            row("object", "Wall loops").changed(true).note("print: 4").show(ui, |ui, ink| {
                let field = NumberField::new("Loops of the object", &mut own);
                field.quiet().ink(ink).show(ui, Id::unique("own loops"))
            });
            row("picture", "Infill pattern").changed(true).note("was Grid").show(ui, |_, _| {});
            let margin = egui::Margin::symmetric(space::M as i8, 0);
            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                let draw: [&dyn Fn(&Painter, Rect, Color32); 4] = [&grid, &waves, &hexagons, &diagonals];
                let items: Vec<_> = PATTERNS
                    .iter()
                    .zip(draw)
                    .map(|(name, draw)| Thumbnail { name, picture: Picture::Drawing(draw) })
                    .collect();
                let id = Id::unique("patterns");
                let columns = items.len();
                let picked = thumbnails(ui, id, "Infill pattern", &items, Some(self.pattern), columns);
                self.pattern = picked.unwrap_or(self.pattern);
            });
        });
    }

    fn controls(&mut self, ui: &mut Ui) {
        ui.columns(3, |columns| {
            let ui = &mut columns[0];
            heading(ui, "Buttons");
            ui.horizontal(|ui| {
                _ = ui.add(Button::primary("Start print").icon(Icon::Play));
                _ = ui.add(Button::raised("Apply"));
                _ = ui.add(Button::new("Reset all").icon(Icon::Undo2));
                _ = ui.add(Button::quiet("Quiet"));
            });
            ui.horizontal(|ui| {
                _ = ui.add(Button::new("Delete").kind(ButtonKind::Danger).icon(Icon::Trash2));
                _ = ui.add(Button::new("Menu").trailing(Icon::ChevronDown).compact());
                _ = ui.add(Button::link("Link"));
            });
            ui.add_enabled_ui(false, |ui| {
                ui.horizontal(|ui| {
                    _ = ui.add(Button::primary("Primary"));
                    _ = ui.add(Button::raised("Raised"));
                    _ = ui.add(Button::new("Disabled").icon(Icon::Undo2));
                    _ = ui.add(Button::quiet("Quiet"));
                });
            });
            ui.horizontal(|ui| {
                let tools = [(Icon::Move, true), (Icon::Rotate3d, false), (Icon::Scaling, false)];
                for (icon, on) in tools {
                    icon_toggle(ui, icon, icon.name(), on, 32.0);
                }
                icon_button(ui, Icon::Ellipsis, "More");
            });
            heading(ui, "Focus by keyboard");
            ui.horizontal(|ui| {
                // The Tab key that takes the picture moves from the first to the second.
                let before = ui.add(Button::new("Before"));
                if ui.input(|i| i.time) < 0.2 {
                    before.request_focus();
                }
                ui.add(Button::new("Focused"));
            });
            heading(ui, "Choices");
            let items =
                [Segment::new("Process").dot(true), Segment::new("Filament"), Segment::new("Printer")];
            let segments = Segments::new(Id::unique("scopes"), "Settings of", &items);
            self.scope = segments.show(ui, Some(self.scope)).unwrap_or(self.scope);
            ui.horizontal(|ui| {
                switch(ui, &mut self.supports, "Supports");
                let mut off = !self.supports;
                switch(ui, &mut off, "The other way round");
                dot_chip(ui, &mut self.supports, "Changed", Some(5));
                let mut off = false;
                chip(ui, &mut off, "Favorites", None);
            });
            let width = ui.available_width();
            slider(ui, "Strength of the brush", &mut self.volume, 0.0..=1.0, width);

            let ui = &mut columns[1];
            heading(ui, "Fields");
            ui.horizontal(|ui| {
                let field = NumberField::new("Layer height", &mut self.layer_height).unit("mm").step(0.02);
                field.range(0.04, 0.6).show(ui, Id::unique("boxed height"));
                let field = NumberField::new("Small perimeters", &mut self.speed).unit("mm/s");
                field.percent(&mut self.speed_percent).show(ui, Id::unique("speed"));
            });
            let width = ui.available_width();
            text_field(ui, Id::unique("name"), "Name", &mut self.name, "Name", width);
            search_field(ui, Id::unique("search"), "Find", &mut self.search, "Find a setting", width);
            secret_field(ui, Id::unique("secret"), "Access code", &mut self.secret, "Access code", width);
            let items = PATTERNS.map(SelectItem::new);
            let select = Select::new("Infill pattern", Id::unique("boxed pattern")).width(width);
            if let (_, Some(picked)) = select.show(ui, &items, Some(self.pattern)) {
                self.pattern = picked;
            }
            value_field(ui, Id::unique("quiet name"), "Name", &mut self.name, 140.0);
            text_area(ui, Id::unique("notes"), "Notes", &mut self.name, "Notes", width, 3);

            let ui = &mut columns[2];
            heading(ui, "Color");
            ui.horizontal(|ui| {
                for (i, color) in FILAMENTS.into_iter().enumerate() {
                    swatch(ui, color, &(i + 1).to_string(), &format!("Filament {}", i + 1), 28.0);
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (i, name) in ["PLA Basic", "PETG HF", "TPU 95A"].into_iter().enumerate() {
                    let chip = FilamentChip::new(Id::unique(("chip", i)), FILAMENTS[i + 2], i + 1, name);
                    chip.loaded((i != 1).then_some("A2")).brief(i == 2).chosen(i == 2).show(ui);
                }
                for (i, color) in FILAMENTS.into_iter().take(3).enumerate() {
                    let chip = FilamentChip::new(Id::unique(("only", i)), color, i + 1, "PLA");
                    chip.swatch_only(true).loaded((i == 1).then_some("A3")).show(ui);
                }
            });
            heading(ui, "List with a search");
            let items = PATTERNS.map(SelectItem::new);
            let list = PickList::new(Id::unique("pattern list"), "Find a pattern").height(84.0);
            if let Some(Pick::Item(picked)) = list.show(ui, &items, Some(self.pattern)) {
                self.pattern = picked;
            }
            heading(ui, "Code");
            let width = ui.available_width();
            code_area(ui, Id::unique("code"), "Start G-code", &mut self.code, width, 3);
            heading(ui, "Keys");
            ui.horizontal_wrapped(|ui| {
                for shortcut in ["cmd+K", "cmd+shift+S", "shift+up", "delete"] {
                    keys(ui, shortcut);
                    ui.add_space(space::M);
                }
            });
            ui.horizontal(|ui| {
                key_hint(ui, "Esc", "Cancel");
                ui.add_space(space::M);
                key_hint(ui, "shift", "Erase");
            });
        });
    }

    fn structure(&mut self, ui: &mut Ui) {
        ui.columns(3, |columns| {
            let ui = &mut columns[0];
            section_header(ui, "Objects", Some("3"), |ui| icon_button(ui, Icon::Plus, "Add"));
            self.tree(ui);
            hairline(ui);
            tabs(ui, &mut self.tier, &[(0, "Process"), (1, "Filament"), (2, "Printer")]);
            ui.add_space(space::M);
            Section::new("Walls", Id::unique("walls")).detail("2 changed").show(ui, |ui| {
                label(ui, "What the section holds", Type::Body);
            });
            Section::new("Infill", Id::unique("infill")).default_open(false).show(ui, |_| {});

            let ui = &mut columns[1];
            let size = vec2(ui.available_width(), 220.0);
            for is_over in [false, true] {
                drop_target(ui, size, is_over, |ui| {
                    empty_state(ui, Icon::FilePlus, "Drop a model here", "STL, 3MF, STEP or OBJ", |ui| {
                        ui.add(Button::new("Open…").icon(Icon::FolderOpen))
                    });
                });
                ui.add_space(space::M);
            }

            let ui = &mut columns[2];
            section_header(ui, "Plates", None, |ui| icon_button(ui, Icon::Plus, "Add a plate"));
            ui.horizontal(|ui| {
                let marks = [PlateMark::Done, PlateMark::Busy(0.4), PlateMark::Blocked];
                for (i, mark) in marks.into_iter().enumerate() {
                    let name = format!("Plate {}", i + 1);
                    let card = PlateCard::new(Id::unique(("card", i)), &name).chosen(i == 0).mark(mark);
                    card.show(ui, 90.0);
                }
            });
            ui.add_space(space::M);
            let ticks =
                [(0.0, "20"), (0.35, "100"), (0.78, "200"), (1.0, "250")].map(|(at, t)| (at, t.into()));
            let (low, high) = (colors(ui).accent, colors(ui).warning);
            color_scale(ui, "Speed", "From 20 to 250 mm/s", |t| low.lerp_to_gamma(high, t), &ticks);
            let (_, rect) = ui.allocate_space(vec2(56.0, 340.0));
            let rect = rect.with_max_x(rect.left() + 56.0);
            let marks = [Mark { layer: 90, icon: Icon::Pause, name: "Pause" }];
            Surface::panel().paint(ui, rect);
            layer_rule(ui, Id::unique("rule"), rect, &self.tops, &mut self.range, &marks);
            let width = ui.available_width();
            let ribbon: Vec<_> = (0..40).map(|i| [low, colors(ui).success, high][i / 5 % 3]).collect();
            move_scrubber(ui, Id::unique("moves"), width, &mut self.position, 1200, &ribbon, f32::INFINITY);
        });
    }

    fn result(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        section_header(ui, "Plate 1 result", None, |ui| {
            state_line(ui, Icon::Check, c.success, "Up to date");
        });
        ui.horizontal(|ui| {
            figures(ui, &[("2", "h"), ("14", "min")], Type::Display);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                stat(ui, "$1.38", "filament");
                divider(ui, 28.0);
                stat(ui, "86 g", "21 g purged");
            });
        });
        let idea = Card::new(Tone::Suggestion, "Printing objects one at a time saves about 58 min");
        idea.actions(&["Apply"]).show(ui);
        let problem = Card::new(Tone::Warning, "Spur gear may come loose").detail("Small footprint, no brim");
        problem.actions(&["Add brim"]).show(ui);
    }

    fn results(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        ui.columns(2, |columns| {
            let ui = &mut columns[0];
            ui.set_max_width(300.0);
            ui.spacing_mut().item_spacing.y = space::M;
            self.result(ui);
            let danger = Card::new(Tone::Danger, "Part of “Bracket” is outside the plate");
            danger.detail("It cannot be printed there.").actions(&["Show me", "Arrange"]).show(ui);
            Card::new(Tone::Success, "Everything fits").show(ui);
            Card::new(Tone::Suggestion, "Not connected to the printer").icon(Icon::WifiOff).show(ui);
            let ui = &mut columns[1];
            ui.set_max_width(260.0);
            self.legend(ui);
            heading(ui, "Messages");
            ui.horizontal(|ui| {
                badge(ui, "Out of date", c.warning, c.warning_soft);
                badge(ui, "Error", c.danger, c.danger_soft);
                badge(ui, "Object", c.accent, c.accent_soft);
                badge(ui, "Saved", c.success, c.success_soft);
            });
            progress_bar(ui, Some(0.64), 220.0, "Slicing");
            job_pill(ui, "Arranging 12 objects", Some(0.3));
        });
    }

    fn actions(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = space::M;
        heading(ui, "The primary button");
        ui.horizontal(|ui| {
            let states = [
                ("Slice plate", PrimaryState::Ready),
                ("Slice plate", PrimaryState::Unavailable("There is nothing on the plate")),
                ("Slicing 42%", PrimaryState::Busy(Some(0.42))),
                ("Fix 1 problem", PrimaryState::Problem),
            ];
            for (i, (text, state)) in states.into_iter().enumerate() {
                let button = PrimaryButton::new(Id::unique(("primary", i)), text).icon(Icon::Slice);
                button.state(state).width(168.0).show(ui, Some(slice_menu));
            }
        });
        heading(ui, "The printer");
        ui.horizontal(|ui| {
            let states = [
                ("Ready", Status::Good),
                ("42% · 1 h 03 left", Status::Busy(0.42)),
                ("Paused: filament ran out", Status::Attention),
                ("Failed", Status::Failed),
                ("Not connected", Status::Unknown),
            ];
            for (i, (state, status)) in states.into_iter().enumerate() {
                StatusChip::new(Id::unique(("status", i)), "P1S", state, status).show(ui, Some(printer_menu));
            }
        });
        // In less and less room.
        ui.horizontal(|ui| {
            let brief = ["42% · 1 h 03 min".to_owned(), "42%".to_owned()];
            for (i, width) in [260.0, 210.0, 130.0, 110.0].into_iter().enumerate() {
                ui.scope(|ui| {
                    ui.set_max_width(width);
                    StatusChip::new(
                        Id::unique(("brief", i)),
                        "Workshop",
                        "42% · 1 h 03 min left",
                        Status::Busy(0.42),
                    )
                    .brief(&brief)
                    .show(ui, Some(printer_menu));
                });
            }
        });
        heading(ui, "Dock and bars");
        Surface::capsule().margin(4).show(ui, |ui| dock(ui, false));
        Surface::bar().show(ui, |ui| dock(ui, true));
        ui.horizontal_top(|ui| {
            ui.scope(|ui| {
                ui.set_max_width(250.0);
                Surface::popover().margin(4).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    file_menu(ui);
                });
            });
            ui.add_space(space::XL);
            ui.scope(|ui| {
                ui.set_max_width(280.0);
                let facts = [("Higher", "stronger, slower".to_owned()), ("Range", "0 to 100%".to_owned())];
                let explanation = Explanation {
                    title: "Infill density",
                    body: "How much of the inside is filled with plastic.",
                    facts: &facts,
                    shortcut: "F1",
                };
                Surface::popover().show(ui, |ui| explanation_ui(ui, &explanation));
            });
        });
    }

    fn overlays(&mut self, ui: &mut Ui) {
        if ui.add(Button::new("Open the sheet")).clicked() {
            self.is_sheet_open = true;
        }
        if ui.add(Button::new("Open the palette")).clicked() {
            self.palette.open("");
        }
        if !self.is_sheet_open || self.page != Page::Overlays {
            return;
        }
        let place = Rect::from_center_size(ui.ctx().content_rect().center(), vec2(720.0, 480.0));
        let shown = sheet(ui.ctx(), Id::unique("sheet"), "Preferences", place, |ui| {
            label(ui, "Appearance", Type::Heading);
            let modes = [(Mode::Light, "Light"), (Mode::Dark, "Dark")];
            pick(ui, "Theme", &mut self.look.mode, &modes);
            let densities = [(Density::Comfortable, "Comfortable"), (Density::Compact, "Compact")];
            pick(ui, "Density", &mut self.look.density, &densities);
            let contrasts = [(Contrast::Standard, "Standard"), (Contrast::Increased, "Increased")];
            pick(ui, "Contrast", &mut self.look.contrast, &contrasts);
            ui.horizontal(|ui| {
                for (accent, name) in Accent::NAMED {
                    let mark = if accent == self.look.accent { "✓" } else { "" };
                    if swatch(ui, accent.sample(self.look.mode), mark, name, 28.0).clicked() {
                        self.look.accent = accent;
                    }
                }
            });
        });
        self.is_sheet_open = !shown.is_closed;
        let body = "The file on disk is newer than this project. Undo cannot bring it back.";
        dialog(ui.ctx(), Id::unique("question")).show(ui.ctx(), |ui| {
            ui.set_width(420.0);
            ui.spacing_mut().item_spacing.y = space::S;
            label(ui, "Overwrite bracket.3mf?", Type::Title);
            label_color(ui, body, Type::Body, colors(ui).ink_2);
            ui.add_space(space::XL);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                ui.add(Button::new("Overwrite").kind(ButtonKind::Danger).height(size::PRIMARY));
                ui.add(Button::new("Cancel").height(size::PRIMARY));
            });
        });
    }
}

fn dock(ui: &mut Ui, is_compact: bool) {
    ui.spacing_mut().item_spacing.x = space::HAIR;
    let height = if is_compact { 24.0 } else { 36.0 };
    let tools = [
        Some((Icon::MousePointer, "Select", false)),
        Some((Icon::Move, "Move", false)),
        Some((Icon::Rotate3d, "Rotate", false)),
        Some((Icon::Scaling, "Scale", false)),
        None,
        Some((Icon::Orient, "Orient", false)),
        Some((Icon::LayoutGrid, "Arrange", false)),
        None,
        Some((Icon::Scissors, "Cut", false)),
        Some((Icon::Paintbrush, "Paint", true)),
        Some((Icon::Ruler, "Measure", false)),
        None,
        Some((Icon::Plus, "Add", true)),
        Some((Icon::Ellipsis, "More", true)),
    ];
    for tool in tools {
        let Some((icon, name, has_menu)) = tool else {
            divider(ui, height);
            continue;
        };
        let button = DockButton::new(icon, name).menu(has_menu).compact(is_compact).chosen(name == "Move");
        let response = button.show(ui);
        if has_menu {
            menu(&response).gap(8.0).show(file_menu);
        }
    }
}

fn slice_menu(ui: &mut Ui) {
    MenuItem::new("Slice all plates").shortcut("cmd+shift+R").show(ui);
    MenuItem::new("Slice automatically").checked(true).show(ui);
}

fn printer_menu(ui: &mut Ui) {
    MenuItem::new("P1S").checked(true).show(ui);
    MenuItem::new("A1 mini").checked(false).detail("42%").show(ui);
}

fn file_menu(ui: &mut Ui) {
    MenuItem::new("Lay flat").icon(Icon::LayFlat).shortcut("F").show(ui);
    MenuItem::new("Save as…").icon(Icon::Save).shortcut("cmd+shift+S").show(ui);
    MenuItem::new("Show overhangs").checked(true).show(ui);
    MenuItem::new("PLA Basic").checked(true).swatch(FILAMENTS[0], 1).show(ui);
    ui.add_enabled_ui(false, |ui| MenuItem::new("Join").icon(Icon::Combine).show(ui));
    menu_divider(ui);
    MenuItem::new("Delete").icon(Icon::Trash2).shortcut("delete").danger().show(ui);
}

fn tokens(ui: &mut Ui) {
    let c = colors(ui);
    ui.columns(2, |columns| {
        let ui = &mut columns[0];
        for style in Type::ALL {
            ui.horizontal(|ui| {
                label(ui, if style == Type::Display { "61" } else { "Layer 61 · 0.20 mm" }, style);
                label_color(ui, &format!("{style:?} 0O 1lI 8B rn"), style, c.ink_2);
            });
        }
        ui.set_max_width(400.0);
        let text = "Text of several lines has the line height of its style, so that it stays easy to read.";
        label(ui, text, Type::Body);
        let ui = &mut columns[1];
        let named = [
            ("panel", c.panel),
            ("raised", c.raised),
            ("sunken", c.sunken),
            ("thumb", c.thumb),
            ("hover", c.hover),
            ("press", c.press),
            ("button", c.button),
            ("line", c.line),
            ("outline", c.outline),
            ("ink", c.ink),
            ("ink_2", c.ink_2),
            ("ink_3", c.ink_3),
            ("accent", c.accent),
            ("accent_soft", c.accent_soft),
            ("warning", c.warning),
            ("warning_soft", c.warning_soft),
            ("danger", c.danger),
            ("danger_soft", c.danger_soft),
            ("success", c.success),
            ("success_soft", c.success_soft),
        ];
        egui::Grid::new("tokens").num_columns(4).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
            for pair in named.chunks(2) {
                for (name, color) in pair {
                    let (rect, _) = ui.allocate_exact_size(vec2(64.0, 24.0), egui::Sense::hover());
                    let line = Stroke::new(1.0, c.line);
                    ui.painter().rect(rect, 6, *color, line, egui::StrokeKind::Inside);
                    label(ui, name, Type::Small);
                }
                ui.end_row();
            }
        });
        heading(ui, "Accents");
        for mode in [Mode::Light, Mode::Dark] {
            ui.horizontal(|ui| {
                for (accent, name) in Accent::NAMED {
                    swatch(ui, accent.sample(mode), "", name, 28.0);
                }
            });
        }
    });
}

/// What an icon means wherever it stands, for those that are easily taken for something else.
const MEANINGS: [(Icon, &str, &str); 46] = [
    (Icon::Blocks, "Preparing the plate", "Places"),
    (Icon::Route, "Toolpaths", "Places"),
    (Icon::Printer, "A printer. Never for printing", "Places, library, search"),
    (Icon::Play, "Start, or go on", "Print, resume, the moves of a layer"),
    (Icon::Slice, "Slice", "Primary button, menus"),
    (Icon::Zap, "By itself", "Slice automatically"),
    (Icon::Ban, "Not printed", "Objects, copies, skipping"),
    (Icon::Box, "An object", "List, menus, search"),
    (Icon::Shapes, "A part of an object", "List, menus"),
    (Icon::Plate, "A plate", "Plates, search"),
    (Icon::Spool, "Filament", "Library, menus, spools"),
    (Icon::Gauge, "Quality", "Library, search"),
    (Icon::Layers, "Layers of the print", "Layer rule"),
    (Icon::LayerHeights, "Layers of varying height", "Tool"),
    (Icon::HeightRange, "What is between two heights", "List, brush"),
    (Icon::Axes, "Where to look from", "Views"),
    (Icon::Orbit, "The scene", "Preferences"),
    (Icon::Maximize, "Fill the view with it", "Frame"),
    (Icon::Expand, "Larger", "Full screen, pages"),
    (Icon::Overhang, "Overhangs", "View"),
    (Icon::Triangle, "Triangles of a model", "Simplify"),
    (Icon::Palette, "Colors", "Paint, preferences"),
    (Icon::Wrench, "Put right what is wrong", "Repair, problems"),
    (Icon::Hammer, "Tools", "Dock, menus"),
    (Icon::Plug, "The connection to a printer", "Printers"),
    (Icon::Eye, "It is on show", "Legend, secrets. Never for on and off"),
    (Icon::Power, "On and off", "Libraries, heaters, Quit"),
    (Icon::Star, "One of the favorites", "Filaments and qualities"),
    (Icon::Pin, "Among the essentials", "Settings"),
    (Icon::Pencil, "Change the name or what it says", "Presets, spools"),
    (Icon::Settings, "Preferences of the app", "Left panel"),
    (Icon::SlidersHorizontal, "Settings of a print", "Objects, presets, printers"),
    (Icon::Trash2, "Delete for good, or with Undo", "Objects, presets, paint"),
    (Icon::X, "Close or clear", "Sheets, messages, searches"),
    (Icon::Undo2, "Back to the value before", "Changed settings, Undo"),
    (Icon::RotateCcw, "Begin again from the usual", "Shortcuts, view, transforms"),
    (Icon::RefreshCw, "Ask again", "Printers, libraries"),
    (Icon::Copy, "A copy in the clipboard, or one on the plate", "Edit menu, tree"),
    (Icon::CopyPlus, "Make another one", "Objects, plates, presets"),
    (Icon::FolderOpen, "Open something", "Files, folders to choose"),
    (Icon::Folder, "Show where it is", "Projects, presets"),
    (Icon::Import, "Take it in", "Models, presets"),
    (Icon::Download, "Write it to a file", "G-code, presets"),
    (Icon::Upload, "Send it away", "Files for printers"),
    (Icon::Scissors, "Cut", "Models"),
    (Icon::Type, "Text on models", "Lettering"),
];

fn icons(ui: &mut Ui) {
    egui::Grid::new("meanings").num_columns(3).spacing(vec2(space::XL, space::XS)).show(ui, |ui| {
        for (icon, meaning, places) in MEANINGS {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(size::ICON, size::TARGET), egui::Sense::hover());
                icon.paint(ui.painter(), rect.center(), size::ICON, colors(ui).ink);
                label(ui, icon.name(), Type::Small);
            });
            label(ui, meaning, Type::Body);
            label_color(ui, places, Type::Small, colors(ui).ink_2);
            ui.end_row();
        }
    });
    ui.add_space(space::XL);
    ui.horizontal_wrapped(|ui| {
        for &icon in Icon::ALL {
            let (rect, response) = ui.allocate_exact_size(vec2(44.0, 28.0), egui::Sense::hover());
            let ink = colors(ui).ink;
            icon.paint(ui.painter(), rect.left_center() + vec2(12.0, 0.0), size::ICON, ink);
            icon.paint(ui.painter(), rect.right_center() - vec2(10.0, 0.0), size::ICON_DOCK, ink);
            response.on_hover_text(icon.name());
        }
    });
}

fn grid(painter: &Painter, rect: Rect, ink: Color32) {
    for i in 0..6 {
        let x = rect.left() + 5.0 + i as f32 * 12.0;
        painter.vline(x, rect.y_range(), Stroke::new(1.5, ink));
        painter.hline(rect.x_range(), rect.top() + 3.0 + i as f32 * 11.0, Stroke::new(1.5, ink));
    }
}

fn diagonals(painter: &Painter, rect: Rect, ink: Color32) {
    for i in -4..10 {
        let x = rect.left() + i as f32 * 9.0;
        let (from, to) = (pos2(x, rect.bottom()), pos2(x + rect.height(), rect.top()));
        painter.line_segment([from, to], Stroke::new(1.5, ink));
        if i % 2 == 0 {
            let (from, to) = (pos2(x, rect.top()), pos2(x + rect.height(), rect.bottom()));
            painter.line_segment([from, to], Stroke::new(1.5, ink));
        }
    }
}

fn waves(painter: &Painter, rect: Rect, ink: Color32) {
    for i in 0..9 {
        let x = rect.left() + 2.0 + i as f32 * 8.0;
        let points = (0..=24).map(|t| {
            let y = rect.top() + rect.height() * t as f32 / 24.0;
            pos2(x + (t as f32 * 0.42).sin() * 3.0, y)
        });
        painter.line(points.collect(), Stroke::new(1.5, ink));
    }
}

fn hexagons(painter: &Painter, rect: Rect, ink: Color32) {
    for row in 0..4 {
        for column in 0..7 {
            let shift = if row % 2 == 0 { 0.0 } else { 6.5 };
            let center = rect.min + vec2(column as f32 * 13.0 + shift, row as f32 * 11.25);
            let corner = |i: usize| {
                let angle = std::f32::consts::FRAC_PI_3 * i as f32 + std::f32::consts::FRAC_PI_6;
                center + vec2(angle.cos(), angle.sin()) * 7.5
            };
            painter.add(egui::Shape::closed_line((0..6).map(corner).collect(), Stroke::new(1.2, ink)));
        }
    }
}

fn pick<T: PartialEq + Copy>(ui: &mut Ui, name: &str, value: &mut T, options: &[(T, &str)]) {
    let items: Vec<Segment> = options.iter().map(|(_, text)| Segment::new(text)).collect();
    let chosen = options.iter().position(|(option, _)| option == value);
    if let Some(index) = Segments::new(Id::unique(name), name, &items).show(ui, chosen) {
        *value = options[index].0;
    }
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(space::M);
    let response = label(ui, text, Type::Heading);
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_role(Role::Heading));
}

fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

fn toast(kind: ToastKind, text: &str, action: &str) -> Toast<()> {
    Toast { kind, text: text.into(), action: Some((action.into(), ())) }
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    if let Some(at) = args.iter().position(|a| a == "--shots") {
        let only = args.get(at + 2).map_or("", |s| s);
        shots(Path::new(args.get(at + 1).map_or(".", |s| s)), only);
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1440.0, 940.0]),
        ..Default::default()
    };
    eframe::run_ui_native("rslicer widgets", options, {
        let mut gallery = Gallery::new(Page::Stage, Theme::default());
        let mut ready = false;
        move |ui, _| {
            if !std::mem::replace(&mut ready, true) {
                theme::install(ui.ctx());
                ui.ctx().request_discard("fonts");
                return;
            }
            gallery.look.apply(ui.ctx());
            let names: Vec<_> = Page::ALL.iter().map(|page| format!("{page:?}")).collect();
            let items: Vec<_> = names.iter().map(|name| Segment::new(name)).collect();
            let at = Page::ALL.iter().position(|page| *page == gallery.page);
            if let Some(picked) = Segments::new(Id::unique("pages"), "Page", &items).show(ui, at) {
                gallery = Gallery::new(Page::ALL[picked], gallery.look);
            }
            let rest = ui.available_rect_before_wrap();
            gallery.ui(&mut ui.new_child(UiBuilder::new().max_rect(rest)));
        }
    })
}

fn shots(dir: &Path, only: &str) {
    std::fs::create_dir_all(dir).expect("directory");
    let light = Theme::default();
    let dark = Theme { mode: Mode::Dark, ..light };
    let mut looks: Vec<(String, Page, Theme, f32)> = Vec::new();
    for page in Page::ALL {
        let name = format!("{page:?}").to_lowercase();
        looks.push((format!("{name}-light"), page, light, 2.0));
        looks.push((format!("{name}-dark"), page, dark, 2.0));
    }
    let compact = Theme { density: Density::Compact, ..light };
    looks.push(("stage-compact".into(), Page::Stage, compact, 2.0));
    let teal = Theme { accent: Accent::Teal, ..light };
    looks.push(("stage-teal".into(), Page::Stage, teal, 2.0));
    let strong = Theme { contrast: Contrast::Increased, ..dark };
    looks.push(("stage-contrast".into(), Page::Stage, strong, 2.0));
    looks.push(("stage-light-1x".into(), Page::Stage, light, 1.0));
    looks.push(("tokens-dark-1x".into(), Page::Tokens, dark, 1.0));
    for (name, page, look, scale) in looks.into_iter().filter(|(name, ..)| name.contains(only)) {
        let mut harness = egui_kittest::Harness::builder()
            .with_size(page.size())
            .with_pixels_per_point(scale)
            .with_os(egui::os::OperatingSystem::Mac)
            .with_theme(if look.mode == Mode::Dark { egui::Theme::Dark } else { egui::Theme::Light })
            .with_context_setup(move |ctx| {
                theme::install(ctx);
                look.apply(ctx);
            })
            .build_ui_state(|ui, gallery: &mut Gallery| gallery.ui(ui), Gallery::new(page, look));
        harness.run_steps(8);
        if page == Page::Controls {
            harness.key_press(egui::Key::Tab);
            harness.run_steps(4);
        }
        harness.render().expect("render").save(dir.join(format!("{name}.png"))).expect("write");
    }
}
