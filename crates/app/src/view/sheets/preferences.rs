//! Preferences: pages at the left, and what is on them at the right. Everything applies at once.

use egui::{
    Align, Color32, DragAndDrop, EventFilter, Id, Key, Layout, Modifiers, Rect, Role, ScrollArea, Sense,
    Stroke, Ui, WidgetInfo, pos2, vec2,
};
use rslicer_render::{Feature, FeaturePalette, Ramp};
use rslicer_ui::theme::{Theme, Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Button, DockButton, Icon, NumberField, Segment, Segments, Select, SelectItem, TreeRow, divider, hairline,
    icon_button, label, label_color, section_header, switch, text_field,
};

use crate::state::catalogue::Setting;
use crate::state::command::Command;
use crate::state::customizing::{Accent, Contrast, Density, Dock, DockItem, SystemTaste, money};
use crate::state::navigation::{Mouse, Scheme};
use crate::state::preferences::{PreferencesPage, license_files};
use crate::state::prefs::{Motion, Prefs, RampChoice, StepDetail, ThemeChoice};
use crate::state::workspace::{counted, open_text, reveal};
use crate::view::{Shell, rgb};

/// Width of the list of pages.
const PAGES: f32 = 184.0;
/// Where the controls of a page begin, from its right edge, for those that share a width.
const CONTROL: f32 = 240.0;
/// Between the words and what they are about.
const GAP: f32 = space::XL;
/// What the size of everything can be, in percent.
const SIZES: [u32; 9] = [80, 90, 100, 110, 125, 150, 165, 180, 200];

impl Shell {
    pub(super) fn preferences_sheet(&mut self, ui: &mut Ui) {
        let all = ui.available_rect_before_wrap();
        let left = all.with_max_x(all.left() + PAGES);
        let right = all.with_min_x(left.right() + space::XXL);
        ui.painter().vline(left.right() + space::L, all.y_range(), Stroke::new(1.0, colors(ui).line));
        ui.allocate_rect(all, Sense::hover());
        self.preference_pages(&mut ui.new_child(egui::UiBuilder::new().max_rect(left)));

        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(right));
        let page = self.workspace.preferences.page;
        ui.spacing_mut().item_spacing.y = space::S;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), row_height(ui)),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_height(row_height(ui));
                label(ui, page.label(), Type::Title);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if page.is_changed(&self.workspace.prefs)
                        && ui.add(Button::quiet("Reset to defaults").icon(Icon::RotateCcw)).clicked()
                    {
                        let mut prefs = self.workspace.prefs.clone();
                        page.reset(&mut prefs);
                        self.workspace.set_prefs(prefs);
                    }
                });
            },
        );
        ui.add_space(space::XS);
        ScrollArea::vertical().id_salt(page).auto_shrink([false, false]).show(ui, |ui| {
            // Clear of the bar.
            ui.set_max_width(ui.available_width() - size::ICON_SMALL);
            ui.spacing_mut().item_spacing.y = space::S;
            let mut prefs = self.workspace.prefs.clone();
            match page {
                PreferencesPage::Appearance => appearance(ui, &mut prefs, &self.taste),
                PreferencesPage::Scene => scene(ui, &mut prefs),
                PreferencesPage::Mouse => mouse(ui, &mut prefs.mouse),
                PreferencesPage::Slicing => slicing(ui, &mut prefs),
                PreferencesPage::Dock => return self.dock_page(ui),
                PreferencesPage::Pins => return self.pins_page(ui),
                PreferencesPage::Costs => costs(ui, &mut prefs),
                PreferencesPage::Files => return self.files_page(ui),
                PreferencesPage::About => return self.about_page(ui),
            }
            if prefs != self.workspace.prefs {
                self.workspace.set_prefs(prefs);
            }
        });
    }

    /// The list of pages. Tab stops at the one on show, and the arrows lead to the others.
    fn preference_pages(&mut self, ui: &mut Ui) {
        let id = |page: PreferencesPage| Id::unique(("preferences", page));
        ui.spacing_mut().item_spacing.y = space::HAIR;
        let now = self.workspace.preferences.page;
        if ui.memory(|m| m.has_focus(id(now))) {
            let filter = EventFilter { vertical_arrows: true, ..EventFilter::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(id(now), filter));
            let count = |key| ui.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key)) as isize;
            let by = count(Key::ArrowDown) - count(Key::ArrowUp);
            let at = PreferencesPage::ALL.iter().position(|page| *page == now).unwrap_or(0);
            let to = at.saturating_add_signed(by).min(PreferencesPage::ALL.len() - 1);
            if to != at {
                self.workspace.preferences.page = PreferencesPage::ALL[to];
                ui.memory_mut(|m| m.request_focus(id(PreferencesPage::ALL[to])));
            }
        }
        for page in PreferencesPage::ALL {
            let is_on = self.workspace.preferences.page == page;
            let row = TreeRow::new(id(page), page.label()).flat().selected(is_on).tab_stop(is_on);
            if row.icon(page.icon(), colors(ui).ink_2).show(ui).row.clicked() {
                self.workspace.preferences.page = page;
            }
        }
    }

    fn dock_page(&mut self, ui: &mut Ui) {
        let items: Vec<DockItem> = self.workspace.prefs.dock.items().collect();
        about(ui, "The tools below the scene. Drag them to put them in order.");
        dock_picture(ui, &items);
        ui.add_space(space::S);
        section_header(ui, "In the dock", None, |_| {});
        let rows: Vec<_> = items.iter().map(|item| (item.id(), item.icon(), item.label(), "")).collect();
        match sorted_rows(ui, "dock", &rows, "Take out of the dock") {
            Some(Sorted::Step(at, by)) => self.workspace.step_dock_item(items[at], by),
            Some(Sorted::Put(at, to)) => self.workspace.prefs.dock.put(items[at], to),
            Some(Sorted::Remove(at)) => self.workspace.prefs.dock.toggle(items[at]),
            None => {}
        }
        ui.add_space(space::M);
        section_header(ui, "Under More", None, |_| {});
        let is_in = |dock: &Dock, item| dock.contains(item);
        for item in
            DockItem::all().filter(|item| !is_in(&self.workspace.prefs.dock, *item)).collect::<Vec<_>>()
        {
            let row = TreeRow::new(Id::unique(("dock more", item)), item.label())
                .flat()
                .icon(item.icon(), colors(ui).ink_2)
                .trailing(size::TARGET + space::XS)
                .show(ui);
            let name = format!("Put {} in the dock", item.label());
            let is_added = row.buttons(ui, |ui| icon_button(ui, Icon::Plus, &name).clicked());
            if is_added || row.row.double_clicked() {
                self.workspace.prefs.dock.toggle(item);
            }
        }
    }

    fn pins_page(&mut self, ui: &mut Ui) {
        let pins: Vec<&'static Setting> = self.workspace.prefs.pins.settings().collect();
        about(
            ui,
            "Pinned settings stand at the top of the inspector. Pin one with the pin at the end of its row.",
        );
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
            pins.iter().map(|one| (one.name, Icon::Pin, one.title.as_str(), one.scope.label())).collect();
        match sorted_rows(ui, "pins", &rows, "Unpin") {
            Some(Sorted::Step(at, by)) => self.workspace.step_pin(pins[at], by),
            Some(Sorted::Put(at, to)) => {
                let next = if to > at { to + 1 } else { to };
                self.workspace.prefs.pins.put_before(pins[at], pins.get(next).copied());
            }
            Some(Sorted::Remove(at)) => self.workspace.prefs.pins.toggle(pins[at]),
            None => {}
        }
    }

    fn files_page(&mut self, ui: &mut Ui) {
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
        let why = "Files with G-code of their own that you looked at and allowed. Without this, rslicer asks again.";
        row(ui, "Trusted files", why, |ui| {
            if ui.add_enabled(known > 0, Button::new("Forget")).clicked() {
                self.workspace.forget_known_files();
            }
            label_color(ui, &text, Type::Small, colors(ui).ink_2);
        });
        row(ui, "Presets of an earlier version", "Taken over only if you say so", |ui| {
            if ui.add(Button::new("Look for them")).clicked() {
                self.workspace.look_for_old_presets();
            }
        });
    }

    fn data_folder(&mut self, ui: &mut Ui) {
        let folder = self.workspace.data_folder().to_owned();
        row(ui, "Data folder", &folder.display().to_string(), |ui| {
            if ui.add(Button::new("Reveal").icon(Icon::FolderOpen)).clicked() {
                reveal(&folder);
            }
        });
    }

    fn about_page(&mut self, ui: &mut Ui) {
        ui.add_space(space::S);
        label(ui, "rslicer", Type::Display);
        label_color(ui, concat!("Version ", env!("CARGO_PKG_VERSION")), Type::Body, colors(ui).ink_2);
        ui.add_space(space::M);
        about(
            ui,
            "Free software under the GNU Affero General Public License 3.0. It continues the work of OrcaSlicer, \
             Bambu Studio, PrusaSlicer and Slic3r.",
        );
        ui.add_space(space::S);
        let files = license_files();
        if !files.is_empty() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                for (name, path) in &files {
                    if ui.add(Button::new(name).icon(Icon::File)).clicked() {
                        open_text(path);
                    }
                }
            });
            ui.add_space(space::S);
        }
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
    row(ui, "Reduce transparency", "Panels let nothing of the scene through", |ui| {
        switch(ui, &mut p.reduce_transparency, "Reduce transparency");
    });
    hairline(ui);
    row(ui, "Rows", "", |ui| {
        let items = [(Density::Comfortable, "Comfortable"), (Density::Compact, "Compact")];
        choices(ui, "Rows", &mut p.density, &items);
    });
    row(ui, "Size of everything", "", |ui| {
        let texts = SIZES.map(|percent| format!("{percent}%"));
        let items: Vec<_> = texts.iter().map(|text| SelectItem::new(text)).collect();
        let now = (p.scale * 100.0).round() as u32;
        let own = format!("{now}%");
        let current = SIZES.iter().position(|percent| *percent == now);
        let select = Select::new("Size of everything", Id::unique("scale")).width(CONTROL).placeholder(&own);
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
    row(ui, "Projection", "Parallel shows equal lengths equally long, near and far", |ui| {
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
    row(ui, "Colors of features", "Distinct stays readable with a color vision deficiency", |_| {});
    pictures(
        ui,
        "Colors of features",
        &mut p.classic_features,
        [
            (false, "Distinct", Box::new(features(FeaturePalette::ColorBlindSafe)) as Picture),
            (true, "Like OrcaSlicer", Box::new(features(FeaturePalette::Classic))),
        ],
    );
    row(ui, "Colors of scales", "For speed, flow, temperature and the like", |_| {});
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
        "Colors of scales",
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
    row(ui, "Turn the wheel the other way", "", |ui| {
        switch(ui, &mut mouse.is_wheel_reversed, "Turn the wheel the other way");
    });
    row(ui, "Zoom with two fingers", "On a trackpad, whatever they do otherwise", |ui| {
        switch(ui, &mut mouse.swipe_zooms, "Zoom with two fingers");
    });
}

/// What the hand does and what follows.
fn gestures(ui: &mut Ui, mouse: &Mouse) {
    let c = colors(ui);
    let frame = egui::Frame::new().fill(c.sunken).corner_radius(radius::CARD);
    frame.inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (index, gesture) in mouse.gestures().iter().enumerate() {
            if index > 0 {
                hairline(ui);
            }
            ui.horizontal(|ui| {
                ui.set_min_height(row_height(ui));
                ui.spacing_mut().item_spacing.x = space::S;
                if !gesture.held.keys().is_empty() {
                    rslicer_ui::keys(ui, gesture.held.keys());
                }
                label(ui, gesture.hand, Type::Body);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    label_color(ui, gesture.does, Type::Body, colors(ui).ink_2);
                });
            });
        }
    });
}

fn slicing(ui: &mut Ui, p: &mut Prefs) {
    row(ui, "Slice automatically", "Updates the toolpaths shortly after every change", |ui| {
        switch(ui, &mut p.auto_slice, "Slice automatically");
    });
    hairline(ui);
    section_header(ui, "STEP files", None, |_| {});
    about(ui, "For files that are opened from now on.");
    for (name, why, value, unit, step, decimals, (min, max)) in [
        (
            "Largest deviation",
            "How far a flat triangle may be from the curve",
            &mut p.step.deviation,
            "mm",
            0.001,
            3,
            StepDetail::DEVIATIONS,
        ),
        (
            "Largest angle",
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
    row(ui, "Make a part of every solid", "Otherwise solids of one product stay together", |ui| {
        switch(ui, &mut p.step.split, "Make a part of every solid");
    });
}

fn costs(ui: &mut Ui, p: &mut Prefs) {
    let example = format!("An amount looks like {}", money(1.2, &p.currency));
    row(ui, "Currency", &example, |ui| {
        text_field(ui, Id::unique("currency"), "Currency", &mut p.currency, "$", 96.0);
    });
    about(ui, "What a spool costs is a setting of its filament. Lengths are in millimeters everywhere.");
}

// ---- What pages are made of ----

/// A preference: what it is, what that means, and its control at the end.
fn row(ui: &mut Ui, name: &str, about: &str, control: impl FnOnce(&mut Ui)) {
    let c = colors(ui);
    ui.horizontal(|ui| {
        ui.set_min_height(row_height(ui) + space::XS);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            control(ui);
            ui.add_space(GAP - space::M);
            if about.is_empty() {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| label(ui, name, Type::Body));
                return;
            }
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                label(ui, name, Type::Body);
                label_color(ui, about, Type::Small, c.ink_2);
            });
        });
    });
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

/// The accents, each in its own color.
fn accents(ui: &mut Ui, value: &mut Accent, taste: &SystemTaste) {
    let theme = rslicer_ui::theme::current(ui.ctx());
    ui.spacing_mut().item_spacing.x = space::XS;
    // From the right.
    for accent in Accent::ALL.into_iter().rev() {
        let c = colors(ui);
        let color = Theme { accent: crate::app::accent(accent, taste), ..theme }.colors().accent;
        let (_, rect) = ui.allocate_space(vec2(size::TARGET, size::TARGET));
        let response = ui.interact(rect, Id::unique(("accent", accent)), Sense::click());
        let is_on = *value == accent;
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, is_on, accent.label()));
        ui.painter().circle_filled(rect.center(), 8.0, color);
        if accent == Accent::System {
            Icon::Monitor.paint(ui.painter(), rect.center(), 10.0, rslicer_ui::theme::readable_on(color));
        }
        if is_on {
            ui.painter().circle_stroke(rect.center(), 11.0, Stroke::new(2.0, color));
        } else if response.hovered() {
            ui.painter().circle_stroke(rect.center(), 11.0, Stroke::new(1.0, c.outline));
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
    const BAR: f32 = 14.0;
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
            let fill = if response.hovered() { c.hover } else { Color32::TRANSPARENT };
            let stroke = if is_on { Stroke::new(2.0, c.accent) } else { Stroke::new(1.0, c.outline) };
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
    ui.add_space(space::S);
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

/// Rows of an id, an icon, a name and a word beside it, to be dragged into order.
fn sorted_rows(
    ui: &mut Ui,
    list: &'static str,
    rows: &[(&str, Icon, &str, &str)],
    remove: &str,
) -> Option<Sorted> {
    let mut done = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    for (at, (id, icon, name, detail)) in rows.iter().enumerate() {
        let row = TreeRow::new(Id::unique((list, id, detail)), name)
            .flat()
            .icon(*icon, colors(ui).ink_2)
            .detail(detail)
            .trailing(3.0 * (size::TARGET + space::HAIR))
            .show(ui);
        row.buttons(ui, |ui| {
            if icon_button(ui, Icon::X, &format!("{remove}: {name}")).clicked() {
                done = Some(Sorted::Remove(at));
            }
            for (icon, way, by, can) in
                [(Icon::ChevronDown, "down", 1, at + 1 < rows.len()), (Icon::ChevronUp, "up", -1, at > 0)]
            {
                let button =
                    ui.add_enabled_ui(can, |ui| icon_button(ui, icon, &format!("Move {name} {way}")));
                if button.inner.clicked() {
                    done = Some(Sorted::Step(at, by));
                }
            }
        });
        let row = row.row;
        if row.drag_started() {
            row.dnd_set_drag_payload(Dragged(list, at));
        }
        if row.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        let from = DragAndDrop::payload::<Dragged>(ui.ctx()).filter(|held| held.0 == list).map(|held| held.1);
        let Some(from) = from.filter(|from| *from != at) else { continue };
        if row.contains_pointer() {
            let y = if from < at { row.rect.bottom() } else { row.rect.top() };
            ui.painter().hline(row.rect.x_range(), y, Stroke::new(2.0, colors(ui).accent));
        }
        if row.dnd_release_payload::<Dragged>().is_some() {
            done = Some(Sorted::Put(from, at));
        }
    }
    done
}
