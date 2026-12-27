//! Preferences: pages at the left, and what is on them at the right. Everything applies at once.

use egui::{
    Align, DragAndDrop, Id, Key, Layout, Modifiers, Rect, Role, Sense, Stroke, Ui, WidgetInfo, pos2, vec2,
};
use rslicer_render::{Feature, FeaturePalette, Ramp};
use rslicer_ui::theme::{Theme, Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Button, DockButton, Icon, MenuItem, NumberField, ScrollArea, Segment, Segments, Select, SelectItem,
    TreeRow, divider, hairline, icon_button, label, label_color, search_field, section_header, switch,
    text_field, text_width,
};

use super::{beside_pages, is_rail, page_list, page_scroll, reaching_out};
use crate::printers::open_page;
use crate::state::catalog::Setting;
use crate::state::command::Command;
use crate::state::customizing::{Accent, Contrast, Density, DockItem, SystemTaste, money};
use crate::state::navigation::{Mouse, Scheme};
use crate::state::preferences::{PreferencesPage, Reading, readings};
use crate::state::prefs::{Motion, Prefs, RampChoice, StepDetail, ThemeChoice};
use crate::state::workspace::{counted, open_text, reveal};
use crate::view::{Shell, rgb};

/// Where the controls of a page begin, from its right edge, for those that share a width.
const CONTROL: f32 = 240.0;
/// Between the words and what they are about.
const GAP: f32 = space::XL;
/// Of the field for a sign or a few letters.
const CURRENCY: f32 = 96.0;
/// At the end of the rows of a list: a switch, and what they are held at.
const SWITCH: f32 = size::PRIMARY;
const GRIP: f32 = size::TARGET;
/// What the interface scale can be, in percent.
const SIZES: [u32; 9] = [80, 90, 100, 110, 125, 150, 165, 180, 200];

impl Shell {
    pub(super) fn preferences_sheet(&mut self, ui: &mut Ui) {
        let (mut left, mut right) = beside_pages(ui);
        self.preference_pages(&mut left);
        let ui = &mut right;
        let page = self.workspace.preferences.page;
        ui.spacing_mut().item_spacing.y = space::S;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), row_height(ui)),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_height(row_height(ui));
                label(ui, page.label(), Type::Title);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let reset = Button::new("Reset to defaults").icon(Icon::RotateCcw).compact();
                    if page.is_changed(&self.workspace.prefs) && ui.add(reset).clicked() {
                        self.workspace.reset_preferences(page);
                    }
                });
            },
        );
        ui.add_space(space::XS);
        if page == PreferencesPage::Shortcuts {
            return self.shortcuts_page(ui);
        }
        ui.data_mut(|d| d.insert_temp(sought_id(), self.workspace.preferences.sought));
        page_scroll(ui, page, |ui| {
            ui.spacing_mut().item_spacing.y = space::L;
            let mut prefs = self.workspace.prefs.clone();
            if page == PreferencesPage::General {
                slicing(ui, &mut prefs);
                hairline(ui);
                self.workspace.set_prefs(prefs.clone());
            }
            match page {
                PreferencesPage::Appearance => appearance(ui, &mut prefs, &self.taste),
                PreferencesPage::Scene => scene(ui, &mut prefs),
                PreferencesPage::Mouse => mouse(ui, &mut prefs.mouse),
                PreferencesPage::General => {
                    self.updates(ui);
                    self.known_files(ui);
                    // What the buttons there did.
                    prefs.clone_from(&self.workspace.prefs);
                    step_files(ui, &mut prefs);
                }
                PreferencesPage::Dock => return self.dock_page(ui),
                PreferencesPage::Pins => return self.pins_page(ui),
                PreferencesPage::Shortcuts => {}
                PreferencesPage::About => return self.about_page(ui),
            }
            if prefs != self.workspace.prefs {
                self.workspace.set_prefs(prefs);
            }
        });
    }

    /// The list of pages, or of what was found on them.
    fn preference_pages(&mut self, ui: &mut Ui) {
        let w = &mut self.workspace;
        if !is_rail(ui) {
            let (hint, width) = ("Search preferences", ui.available_width());
            let id = Id::unique("preference search");
            if search_field(ui, id, hint, &mut w.preferences.query, "Search", width).changed() {
                w.show_found_preference(0);
            }
            ui.add_space(space::M);
        }
        if !w.preferences.is_searching() || is_rail(ui) {
            let now = PreferencesPage::ALL.iter().position(|page| *page == w.preferences.page);
            let pages = PreferencesPage::ALL.map(|page| (page.icon(), page.label()));
            if let Some(chosen) = page_list(ui, "preferences", &pages, now.unwrap_or(0)) {
                w.show_preferences(PreferencesPage::ALL[chosen]);
            }
            return;
        }
        let found = w.preferences.found();
        if found.is_empty() {
            label_color(ui, "Nothing found. Try another word.", Type::Body, colors(ui).ink_2);
            return;
        }
        let rows: Vec<_> = found.iter().map(|one| (one.page.icon(), one.name)).collect();
        let now = found.iter().position(|one| Some(one.name) == w.preferences.sought);
        ScrollArea::vertical().show(ui, |ui| {
            if let Some(chosen) = page_list(ui, "found preferences", &rows, now.unwrap_or(0)) {
                w.show_found_preference(chosen);
            }
        });
    }

    fn dock_page(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = space::S;
        let items: Vec<DockItem> = self.workspace.prefs.dock.items().collect();
        about(ui, "The tools below the scene. Drag a row to move it.");
        dock_picture(ui, &items);
        ui.add_space(space::S);
        section_header(ui, "In the dock", None, |_| {});
        let rows: Vec<_> =
            items.iter().map(|item| (item.id(), Some(item.icon()), item.label(), "")).collect();
        let done = sorted_rows(ui, "dock", &rows, SWITCH, |ui, at| {
            let mut is_in = true;
            switch(ui, &mut is_in, &format!("{} is in the dock", items[at].label())).clicked()
        });
        match done {
            Some(Sorted::Step(at, by)) => self.workspace.step_dock_item(items[at], by),
            Some(Sorted::Put(at, to)) => self.workspace.prefs.dock.put(items[at], to),
            Some(Sorted::Remove(at)) => self.workspace.prefs.dock.toggle(items[at]),
            None => {}
        }
        ui.add_space(space::M);
        section_header(ui, "Under More", None, |_| {});
        let dock = &self.workspace.prefs.dock;
        let others: Vec<_> = DockItem::all().filter(|item| !dock.contains(*item)).collect();
        reaching_out(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for item in others {
                let row = TreeRow::new(Id::unique(("dock more", item)), item.label())
                    .flat()
                    .icon(item.icon(), colors(ui).ink_2)
                    .trailing(SWITCH + GRIP)
                    .show(ui);
                let is_added = row.buttons(ui, |ui| {
                    ui.allocate_exact_size(vec2(GRIP, size::TARGET), Sense::hover());
                    switch(ui, &mut false, &format!("{} is in the dock", item.label())).clicked()
                });
                if is_added || row.row.double_clicked() {
                    self.workspace.prefs.dock.toggle(item);
                }
            }
        });
    }

    fn pins_page(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = space::S;
        let pins: Vec<&'static Setting> = self.workspace.prefs.pins.settings().collect();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::XS, space::HAIR);
            about(ui, "Pinned settings are at the top of Essentials. To pin one, point at its row and click");
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(size::ICON_SMALL), Sense::hover());
            Icon::Pin.paint(ui.painter(), rect.center(), size::ICON_SMALL, colors(ui).ink);
        });
        if pins.is_empty() {
            ui.add_space(space::S);
            label_color(ui, "Nothing is pinned yet.", Type::Body, colors(ui).ink_2);
            if ui.add(Button::new("Find a setting").icon(Icon::Search)).clicked() {
                self.workspace.close_sheet();
                self.workspace.run(Command::FindSetting);
            }
            return;
        }
        let rows: Vec<_> =
            pins.iter().map(|one| (one.name, None, one.title.as_str(), one.scope.label())).collect();
        let done = sorted_rows(ui, "pins", &rows, size::TARGET, |ui, at| {
            icon_button(ui, Icon::PinFilled, &format!("Unpin {}", pins[at].title)).clicked()
        });
        match done {
            Some(Sorted::Step(at, by)) => self.workspace.step_pin(pins[at], by),
            Some(Sorted::Put(at, to)) => {
                let next = if to > at { to + 1 } else { to };
                self.workspace.prefs.pins.put_before(pins[at], pins.get(next).copied());
            }
            Some(Sorted::Remove(at)) => self.workspace.prefs.pins.toggle(pins[at]),
            None => {}
        }
    }

    fn updates(&mut self, ui: &mut Ui) {
        let why = "Asks GitHub once a day for a newer version, and sends nothing about you";
        row(ui, "Check for updates", why, |ui| {
            switch(ui, &mut self.workspace.prefs.checks_for_updates, "Check for updates");
        });
    }

    fn known_files(&mut self, ui: &mut Ui) {
        let count = self.workspace.prefs.recent.len();
        let text = if count == 0 { "None".into() } else { counted(count, "file") };
        row(ui, "Recent files", "Listed in the File menu and in the search", |ui| {
            if ui.add_enabled(count > 0, Button::new("Clear")).clicked() {
                self.workspace.prefs.recent.clear();
            }
            label_color(ui, &text, Type::Small, colors(ui).ink_2);
        });
        let known = self.workspace.prefs.known_files.len();
        let text = if known == 0 { "None".into() } else { counted(known, "file") };
        let why = "Files whose own G-code you have allowed. If you forget them, you are asked again";
        row(ui, "Trusted files", why, |ui| {
            if ui.add_enabled(known > 0, Button::new("Forget")).clicked() {
                self.workspace.forget_known_files();
            }
            label_color(ui, &text, Type::Small, colors(ui).ink_2);
        });
        row(ui, "Presets from an earlier version", "Asks before importing", |ui| {
            if ui.add(Button::new("Check for them")).clicked() {
                self.workspace.look_for_old_presets();
            }
        });
    }

    fn data_folder(&mut self, ui: &mut Ui) {
        let folder = self.workspace.data_folder().to_owned();
        row(ui, "Data folder", &folder.display().to_string(), |ui| {
            if ui.add(Button::new("Reveal").icon(Icon::Folder)).clicked() {
                reveal(&folder);
            }
        });
    }

    fn about_page(&mut self, ui: &mut Ui) {
        const LOGO: f32 = 56.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XL;
            let (rect, _) = ui.allocate_exact_size(vec2(LOGO, LOGO), Sense::hover());
            // The picture has air around it, for the shadow that systems draw.
            self.settings.images.logo(ui, rect.expand(LOGO / 8.0));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = space::HAIR;
                ui.add_space((LOGO - Type::Display.line_height() - Type::Body.line_height()) / 2.0);
                label(ui, "rslicer", Type::Display);
                label_color(ui, concat!("Version ", env!("CARGO_PKG_VERSION")), Type::Body, colors(ui).ink_2);
            });
        });
        about(
            ui,
            "Free software under the GNU Affero General Public License 3.0. Based on OrcaSlicer, and through it \
             on Bambu Studio, PrusaSlicer and Slic3r.",
        );
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::M, space::M);
            for (name, reading) in readings() {
                let icon = if matches!(reading, Reading::File(_)) { Icon::File } else { Icon::ExternalLink };
                if ui.add(Button::new(name).icon(icon)).clicked() {
                    match &reading {
                        Reading::File(path) => open_text(path),
                        Reading::Web(address) => open_page(address),
                    }
                }
            }
        });
        hairline(ui);
        self.data_folder(ui);
    }
}

// ---- Pages that change nothing but preferences ----

fn appearance(ui: &mut Ui, p: &mut Prefs, taste: &SystemTaste) {
    let themes =
        [(ThemeChoice::System, "System"), (ThemeChoice::Light, "Light"), (ThemeChoice::Dark, "Dark")];
    row(ui, "Theme", "", |ui| choices(ui, "Theme", &mut p.theme, &themes));
    row(ui, "Accent", p.accent.label(), |ui| accents(ui, &mut p.accent, taste));
    row(ui, "Contrast", if taste.increases_contrast { "Your system asks for more" } else { "" }, |ui| {
        let items = [(Contrast::Standard, "Standard"), (Contrast::Increased, "Increased")];
        choices(ui, "Contrast", &mut p.contrast, &items);
    });
    row(ui, "Reduce transparency", "Solid panels", |ui| {
        switch(ui, &mut p.reduce_transparency, "Reduce transparency");
    });
    hairline(ui);
    row(ui, "Row height", "", |ui| {
        let items = [(Density::Comfortable, "Comfortable"), (Density::Compact, "Compact")];
        choices(ui, "Row height", &mut p.density, &items);
    });
    row(ui, "Interface scale", "", |ui| {
        let texts = SIZES.map(|percent| format!("{percent}%"));
        let items: Vec<_> = texts.iter().map(|text| SelectItem::new(text)).collect();
        let now = (p.scale * 100.0).round() as u32;
        let own = format!("{now}%");
        let current = SIZES.iter().position(|percent| *percent == now);
        let select = Select::new("Interface scale", Id::unique("scale")).width(CONTROL).placeholder(&own);
        if let (_, Some(picked)) = select.show(ui, &items, current) {
            p.scale = SIZES[picked] as f32 / 100.0;
        }
    });
    row(ui, "Animation", "", |ui| {
        let items = [(Motion::System, "System"), (Motion::Full, "On"), (Motion::Reduced, "Off")];
        choices(ui, "Animation", &mut p.motion, &items);
    });
}

fn scene(ui: &mut Ui, p: &mut Prefs) {
    row(ui, "Projection", "Parallel shows equal lengths the same near and far", |ui| {
        choices(ui, "Projection", &mut p.orthographic, &[(false, "Perspective"), (true, "Parallel")]);
    });
    hairline(ui);
    const SHOWN: [Feature; 8] = [
        Feature::OuterWall,
        Feature::InnerWall,
        Feature::SparseInfill,
        Feature::SolidInfill,
        Feature::TopSurface,
        Feature::BottomSurface,
        Feature::Bridge,
        Feature::Support,
    ];
    let features = |palette: FeaturePalette| {
        move |ui: &Ui, rect: Rect| {
            let step = rect.width() / SHOWN.len() as f32;
            for (index, feature) in SHOWN.into_iter().enumerate() {
                let left = rect.left() + index as f32 * step;
                let part = Rect::from_min_size(pos2(left, rect.top()), vec2(step + 0.5, rect.height()));
                ui.painter().rect_filled(part, 0.0, rgb(palette.color(feature)));
            }
        }
    };
    row(ui, "Toolpath colors", "Distinct stays readable with a color vision deficiency", |_| {});
    pictures(
        ui,
        "Toolpath colors",
        &mut p.classic_features,
        [
            (false, "Distinct", Box::new(features(FeaturePalette::ColorBlindSafe)) as Picture),
            (true, "Like OrcaSlicer", Box::new(features(FeaturePalette::Classic))),
        ],
    );
    row(ui, "Scale colors", "For speed, flow, temperature and the like", |_| {});
    let scale = |ramp: Ramp| {
        move |ui: &Ui, rect: Rect| {
            const STEPS: usize = 48;
            let step = rect.width() / STEPS as f32;
            for index in 0..STEPS {
                let left = rect.left() + index as f32 * step;
                let part = Rect::from_min_size(pos2(left, rect.top()), vec2(step + 0.5, rect.height()));
                let color = rgb(ramp.color(index as f32 / (STEPS - 1) as f32));
                ui.painter().rect_filled(part, 0.0, color);
            }
        }
    };
    pictures(
        ui,
        "Scale colors",
        &mut p.ramp,
        [
            (RampChoice::Viridis, "Viridis", Box::new(scale(Ramp::Viridis)) as Picture),
            (RampChoice::Cividis, "Cividis", Box::new(scale(Ramp::Cividis))),
            (RampChoice::Classic, "Like OrcaSlicer", Box::new(scale(Ramp::Classic))),
        ],
    );
}

fn mouse(ui: &mut Ui, mouse: &mut Mouse) {
    row(ui, "Works like", "", |ui| {
        let items = Scheme::ALL.map(|scheme| SelectItem::new(scheme.label()));
        let current = Scheme::ALL.iter().position(|scheme| *scheme == mouse.scheme);
        let select = Select::new("Mouse works like", Id::unique("mouse")).width(CONTROL);
        if let (_, Some(picked)) = select.show(ui, &items, current) {
            *mouse = Mouse::like(Scheme::ALL[picked]);
        }
    });
    gestures(ui, mouse);
    ui.add_space(space::XS);
    row(ui, "Zoom to the pointer", "Otherwise to the middle of the view", |ui| {
        switch(ui, &mut mouse.zooms_to_pointer, "Zoom to the pointer");
    });
    row(ui, "Reverse zoom", "", |ui| {
        switch(ui, &mut mouse.is_wheel_reversed, "Reverse zoom");
    });
    row(ui, "Zoom with two fingers", "On a trackpad, instead of moving or rotating the view", |ui| {
        switch(ui, &mut mouse.swipe_zooms, "Zoom with two fingers");
    });
}

/// What the hand does and what follows.
fn gestures(ui: &mut Ui, mouse: &Mouse) {
    let c = colors(ui);
    let frame = egui::Frame::new().fill(c.sunken).corner_radius(radius::CARD);
    frame.inner_margin(egui::Margin::symmetric(space::L as i8, space::S as i8)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (index, gesture) in mouse.gestures().iter().enumerate() {
            if index > 0 {
                hairline(ui);
            }
            ui.horizontal(|ui| {
                ui.set_min_height(row_height(ui));
                ui.spacing_mut().item_spacing.x = space::S;
                super::gesture(ui, gesture);
            });
        }
    });
}

fn slicing(ui: &mut Ui, p: &mut Prefs) {
    row(ui, "Slice automatically", "Updates the toolpaths shortly after every change", |ui| {
        switch(ui, &mut p.auto_slice, "Slice automatically");
    });
    let example =
        format!("Example: {}. What a spool costs is a setting of its filament", money(1.2, &p.currency));
    row(ui, "Currency", &example, |ui| {
        text_field(ui, Id::unique("currency"), "Currency", &mut p.currency, "$", CURRENCY);
    });
}

fn step_files(ui: &mut Ui, p: &mut Prefs) {
    hairline(ui);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        section_header(ui, "STEP files", None, |_| {});
        about(ui, "For files that are opened from now on.");
    });
    for (name, why, value, unit, step, decimals, (min, max)) in [
        (
            "Maximum deviation",
            "How far a flat triangle may be from the curve",
            &mut p.step.deviation,
            "mm",
            0.001,
            3,
            StepDetail::DEVIATIONS,
        ),
        (
            "Maximum angle",
            "Between two triangles beside each other",
            &mut p.step.angle,
            "°",
            1.0,
            1,
            StepDetail::ANGLES,
        ),
    ] {
        row(ui, name, why, |ui| {
            let field = NumberField::new(name, value).unit(unit).step(step).range(min, max);
            field.decimals(decimals).show(ui, Id::unique(name));
        });
    }
    row(ui, "Split solids into parts", "Otherwise the solids of one product stay together", |ui| {
        switch(ui, &mut p.step.split, "Split solids into parts");
    });
}

// ---- What pages are made of ----

/// Where a page finds the name of the preference that was searched for.
fn sought_id() -> Id {
    Id::unique("sought preference")
}

/// A preference: what it is, what that means, and its control at the end.
fn row(ui: &mut Ui, name: &str, about: &str, control: impl FnOnce(&mut Ui)) {
    let c = colors(ui);
    let ground = ui.painter().add(egui::Shape::Noop);
    let shown = ui.horizontal(|ui| {
        ui.set_min_height(row_height(ui));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            control(ui);
            ui.add_space(GAP - space::M);
            if about.is_empty() {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| label(ui, name, Type::Body));
                return;
            }
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = space::HAIR;
                label(ui, name, Type::Body);
                label_color(ui, about, Type::Small, c.ink_2);
            });
        });
    });
    if ui.data(|d| d.get_temp::<Option<&'static str>>(sought_id())).flatten() == Some(name) {
        let rect = shown.response.rect.expand2(vec2(space::M, space::XS));
        ui.painter().set(ground, egui::Shape::rect_filled(rect, radius::CONTROL, c.accent_soft));
    }
}

fn about(ui: &mut Ui, text: &str) {
    label_color(ui, text, Type::Small, colors(ui).ink_2);
}

fn choices<T: PartialEq + Copy>(ui: &mut Ui, name: &str, value: &mut T, items: &[(T, &str)]) {
    let segments: Vec<_> = items.iter().map(|(_, text)| Segment::new(text)).collect();
    let chosen = items.iter().position(|(one, _)| one == value);
    let segments = Segments::new(Id::unique(("preference", name)), name, &segments).width(CONTROL);
    if let Some(picked) = segments.show(ui, chosen) {
        *value = items[picked].0;
    }
}

/// The accents, each in its own color. That of the system is half in ink, and says what it is.
fn accents(ui: &mut Ui, value: &mut Accent, taste: &SystemTaste) {
    let theme = rslicer_ui::theme::current(ui.ctx());
    ui.spacing_mut().item_spacing.x = space::XS;
    // From the right.
    for accent in Accent::ALL.into_iter().rev() {
        let c = colors(ui);
        let color = Theme { accent: crate::app::accent(accent, taste), ..theme }.colors().accent;
        let is_system = accent == Accent::System;
        let word = if is_system { text_width(ui, accent.label(), Type::Body) + space::XS } else { 0.0 };
        let (_, rect) = ui.allocate_space(vec2(size::TARGET + word, size::TARGET));
        let response = ui.interact(rect, Id::unique(("accent", accent)), Sense::click());
        let is_on = *value == accent;
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, is_on, accent.label()));
        let center = rect.left_center() + vec2(size::TARGET / 2.0, 0.0);
        let radius = size::ICON / 2.0;
        ui.painter().circle_filled(center, radius, color);
        if is_system {
            let half = Rect::from_min_max(center - egui::Vec2::splat(radius), center + vec2(0.0, radius));
            ui.painter().with_clip_rect(half.intersect(ui.clip_rect())).circle_filled(center, radius, c.ink);
            let at = egui::Align2::RIGHT_CENTER;
            ui.painter().text(rect.right_center(), at, accent.label(), Type::Body.font(), c.ink);
        }
        if is_on {
            ui.painter().circle_stroke(center, radius + 3.0, Stroke::new(2.0, color));
        } else if response.hovered() {
            ui.painter().circle_stroke(center, radius + 3.0, Stroke::new(1.0, c.outline));
        }
        focus_ring(ui, &response, rect.expand(1.0));
        if response.on_hover_text(accent.label()).clicked() {
            *value = accent;
        }
    }
}

type Picture = Box<dyn Fn(&Ui, Rect)>;

/// Choices that show what they look like, side by side.
fn pictures<T: PartialEq + Copy, const N: usize>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    items: [(T, &str, Picture); N],
) {
    const BAR: f32 = size::ICON_SMALL;
    let c = colors(ui);
    let width = (ui.available_width() - (N - 1) as f32 * space::M) / N as f32;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::M;
        for (one, text, paint) in items {
            let (_, rect) = ui.allocate_space(vec2(width, 52.0));
            let response = ui.interact(rect, Id::unique((name, text)), Sense::click());
            let is_on = *value == one;
            let spoken = format!("{name}: {text}");
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, is_on, &spoken));
            let fill = if response.hovered() { c.hover } else { c.sunken };
            let stroke = if is_on { Stroke::new(2.0, c.accent) } else { Stroke::NONE };
            ui.painter().rect(rect, radius::CARD, fill, stroke, egui::StrokeKind::Inside);
            let inner = rect.shrink(space::M);
            paint(ui, inner.with_max_y(inner.top() + BAR));
            ui.painter().text(
                pos2(inner.left(), inner.bottom()),
                egui::Align2::LEFT_BOTTOM,
                text,
                if is_on { Type::Heading } else { Type::Small }.font(),
                if is_on { c.ink } else { c.ink_2 },
            );
            focus_ring(ui, &response, rect);
            if response.clicked() {
                *value = one;
            }
        }
    });
}

/// The dock as it will be, in small.
fn dock_picture(ui: &mut Ui, items: &[DockItem]) {
    let c = colors(ui);
    let button = |item: &DockItem| {
        DockButton::new(item.icon(), item.label()).menu(!item.menu().is_empty()).compact(true)
    };
    let more = DockButton::new(Icon::Ellipsis, "More").menu(true).compact(true);
    let stage = egui::Frame::new().fill(c.scene[1]).corner_radius(radius::CARD).inner_margin(space::L as i8);
    // Only a picture: whoever wants the tools finds them in the dock itself.
    let shown = ui.scope(|ui| {
        stage.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::HAIR, space::HAIR);
                for (index, item) in items.iter().enumerate() {
                    if index > 0 && items[index - 1].is_apart(*item) {
                        divider(ui, size::TARGET);
                    }
                    picture_of(ui, item.icon(), button(item).size(ui));
                }
                picture_of(ui, Icon::Ellipsis, more.size(ui));
            });
        });
    });
    ui.ctx().accesskit_node_builder(shown.response.id, |node| {
        node.set_role(egui::accesskit::Role::Image);
        node.set_label("The dock as it will be");
    });
}

fn picture_of(ui: &mut Ui, icon: Icon, size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    icon.paint(ui.painter(), rect.center(), rslicer_ui::theme::size::ICON_DOCK, colors(ui).ink);
}

/// What was done to a list in which order matters.
enum Sorted {
    /// By so many places.
    Step(usize, isize),
    /// From one place to another one.
    Put(usize, usize),
    Remove(usize),
}

/// The row of a list that is dragged.
struct Dragged(&'static str, usize);

/// Rows of an id, an icon if they differ in it, a name and a word beside it, to be dragged into order, or moved with ⌥ and the arrows or from
/// a menu. The control at their end, `width` wide, takes one off the list when it returns `true`.
fn sorted_rows(
    ui: &mut Ui,
    list: &'static str,
    rows: &[(&str, Option<Icon>, &str, &str)],
    width: f32,
    mut control: impl FnMut(&mut Ui, usize) -> bool,
) -> Option<Sorted> {
    let mut done = None;
    let mut show = |ui: &mut Ui, at: usize| {
        let (id, icon, name, detail) = rows[at];
        let id = Id::unique((list, id, detail));
        let mut row = TreeRow::new(id, name).flat().detail(detail).trailing(width + GRIP);
        if let Some(icon) = icon {
            row = row.icon(icon, colors(ui).ink_2);
        }
        let row = row.show(ui);
        row.buttons(ui, |ui| {
            let (grip, _) = ui.allocate_exact_size(vec2(GRIP, size::TARGET), Sense::hover());
            let ink = if row.row.contains_pointer() { colors(ui).ink_2 } else { colors(ui).ink_3 };
            Icon::GripVertical.paint(ui.painter(), grip.center(), size::ICON_SMALL, ink);
            if control(ui, at) {
                done = Some(Sorted::Remove(at));
            }
        });
        let row = row.row;
        let can = [at > 0, at + 1 < rows.len()];
        let mut step = 0;
        if row.has_focus() {
            for (key, by) in [(Key::ArrowUp, -1), (Key::ArrowDown, 1)] {
                step += by * ui.input_mut(|i| i.count_and_consume_key(Modifiers::ALT, key)) as isize;
            }
        }
        rslicer_ui::context_menu(&row).show(|ui| {
            for (text, keys, by, can) in
                [("Move up", "alt+up", -1, can[0]), ("Move down", "alt+down", 1, can[1])]
            {
                if ui.add_enabled_ui(can, |ui| MenuItem::new(text).shortcut(keys).show(ui)).inner.clicked() {
                    step = by;
                    ui.close();
                }
            }
        });
        if step != 0 {
            done = Some(Sorted::Step(at, step));
            ui.memory_mut(|m| m.request_focus(id));
        }
        if row.drag_started() {
            row.dnd_set_drag_payload(Dragged(list, at));
        }
        if row.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        let from = DragAndDrop::payload::<Dragged>(ui.ctx()).filter(|held| held.0 == list).map(|held| held.1);
        let Some(from) = from.filter(|from| *from != at) else { return };
        if row.contains_pointer() {
            let y = if from < at { row.rect.bottom() } else { row.rect.top() };
            ui.painter().hline(row.rect.x_range(), y, Stroke::new(2.0, colors(ui).accent));
        }
        if row.dnd_release_payload::<Dragged>().is_some() {
            done = Some(Sorted::Put(from, at));
        }
    };
    reaching_out(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        (0..rows.len()).for_each(|at| show(ui, at));
    });
    done
}
