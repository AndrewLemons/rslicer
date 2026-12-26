//! The sheet for printers and presets: what the user has, and what the libraries offer.

use egui::{Id, Popup, Rect, ScrollArea, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use rslicer_presets::check::{Finding, FindingKind, Severity, check_library};
use rslicer_presets::{Installed, Kind, MyPrinter, OwnLibrary, PresetKey};
use rslicer_ui::theme::{RADIUS, Type, colors, focus_ring};
use rslicer_ui::{
    Button, Icon, TreeRow, empty_state, hairline, icon_button, label, label_color, notice, search_field,
    segmented, text_field, truncated,
};

use super::gpu::Slot;
use super::images::Images;
use super::pickers::{Row, printer_detail};
use super::setup::{flow_label, nozzle_choice};
use super::{Shell, SystemRequest, menu_row};
use crate::state::catalogue::Scope;
use crate::state::models::{Model, Models, with_nozzle};
use crate::state::workspace::{Details, Offered, Request, Sheet, counted, open_text, reveal, sentence};

const ROW: f32 = 34.0;
const CARD: f32 = 132.0;
const PICTURE: f32 = 48.0;

pub struct PresetSheet {
    pub scope: Scope,
    query: String,
    /// The user is looking for a printer to add.
    is_adding: bool,
    /// The maker whose printers are listed.
    maker: Option<String>,
    adding: Option<Adding>,
    /// A preset being renamed, and the new name.
    renaming: Option<(PresetKey, String)>,
    own: Own,
    images: Images,
}

/// A printer about to be added.
struct Adding {
    model: PresetKey,
    name: String,
    nozzle: f64,
    flow: Option<String>,
}

/// The user's own presets of a kind, and what is wrong with their files.
#[derive(Default)]
struct Own {
    /// The version of the libraries they were read at.
    of: Option<(u64, Kind)>,
    presets: Vec<Mine>,
    findings: Option<(u64, Slot<Vec<Finding>>)>,
}

#[derive(Clone)]
struct Mine {
    key: PresetKey,
    name: String,
    detail: String,
}

impl Default for PresetSheet {
    fn default() -> Self {
        Self {
            scope: Scope::Printer,
            query: String::new(),
            is_adding: false,
            maker: None,
            adding: None,
            renaming: None,
            own: Own::default(),
            images: Images::default(),
        }
    }
}

impl PresetSheet {
    pub fn close(&mut self) {
        *self = Self::default();
    }

    /// Goes one step back. Returns false if there is none.
    pub fn back(&mut self) -> bool {
        self.renaming.take().is_some()
            || self.adding.take().is_some()
            || self.maker.take().is_some()
            || std::mem::take(&mut self.is_adding)
    }

    /// Lists the makers of printers.
    pub fn begin_adding(&mut self) {
        *self = Self { is_adding: true, ..Self::default() };
    }

    pub fn show_maker(&mut self, name: &str) {
        self.begin_adding();
        self.maker = Some(name.to_owned());
    }

    pub fn show_model(&mut self, model: &Model) {
        self.is_adding = true;
        self.adding = Some(Adding {
            model: model.key.clone(),
            name: model.name.clone(),
            nozzle: model.usual_nozzle(),
            flow: None,
        });
    }
}

impl Shell {
    pub(super) fn presets_sheet(&mut self, ui: &mut Ui) {
        if self.workspace.needs_printer() {
            (self.sheets.presets.scope, self.sheets.presets.is_adding) = (Scope::Printer, true);
            if self.sheets.presets.adding.is_none() && self.sheets.presets.maker.is_none() {
                let text =
                    "Sizes, speeds and materials follow from the printer. You can add more printers later.";
                label_color(ui, text, Type::Body, colors(ui).ink_2);
            }
        } else if !self.sheets.presets.is_adding {
            let scopes =
                [(Scope::Printer, "Printers"), (Scope::Filament, "Filaments"), (Scope::Print, "Qualities")];
            if segmented(ui, &mut self.sheets.presets.scope, &scopes, true) {
                let scope = self.sheets.presets.scope;
                self.sheets.presets = PresetSheet { scope, ..PresetSheet::default() };
            }
            self.problem_notice(ui);
        }
        let sheet = &self.sheets.presets;
        match sheet.scope {
            Scope::Printer if sheet.adding.is_some() => self.printer_detail(ui),
            Scope::Printer if sheet.is_adding => self.printer_library(ui),
            Scope::Printer => self.my_printers(ui),
            scope => self.preset_list(ui, scope),
        }
    }

    /// Says so if files that somebody edited have mistakes. The program goes on without them.
    fn problem_notice(&mut self, ui: &mut Ui) {
        let shelf = &self.workspace.shelf;
        let version = shelf.version();
        let own = &mut self.sheets.presets.own;
        if own.findings.as_ref().is_none_or(|(of, _)| *of != version) {
            let (folder, libraries) = (shelf.own_folder(), shelf.libraries.clone());
            // Reads every file again.
            let look = move || {
                let found = if folder.is_dir() { check_library(&folder, &libraries) } else { Ok(Vec::new()) };
                Ok(found.unwrap_or_else(|error| {
                    tracing::warn!(%error, "could not check the user's presets");
                    Vec::new()
                }))
            };
            own.findings = Some((version, Slot::start(ui.ctx(), look)));
        }
        let Some(findings) = own.findings.as_mut().and_then(|(_, slot)| slot.get()) else { return };
        let serious: Vec<&Finding> =
            findings.iter().filter(|one| one.severity() == Severity::Error).collect();
        if serious.is_empty() {
            return;
        }
        let text = format!("{} in the files of your presets", counted(serious.len(), "mistake"));
        let mut sections: Vec<(String, Vec<String>)> = Vec::new();
        for finding in serious {
            let line = if finding.line > 0 { format!("Line {}: ", finding.line) } else { String::new() };
            let text = format!("{line}{}", in_plain_words(&finding.kind));
            match sections.iter_mut().find(|(file, _)| *file == finding.file) {
                Some((_, lines)) => lines.push(text),
                None => sections.push((finding.file.clone(), vec![text])),
            }
        }
        let c = colors(ui);
        notice(ui, Icon::TriangleAlert, c.changed, c.changed_soft, &text, |ui| {
            ui.horizontal(|ui| {
                if ui.add(Button::new("Show which").compact()).clicked() {
                    let details = Details { title: "Mistakes in files of presets".into(), sections };
                    self.workspace.requests.push(Request::Explain(details));
                }
                if ui.add(Button::quiet("Open the folder").compact()).clicked() {
                    reveal(&self.workspace.shelf.own_folder());
                }
            });
        });
    }

    // ---- Printers ----

    fn my_printers(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui.add(Button::new("Add a printer").icon(Icon::Plus)).clicked() {
                self.sheets.presets.begin_adding();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.more_button(ui);
            });
        });
        let printers = self.workspace.my_printers();
        let current = self.workspace.key(Scope::Printer, 0).cloned();
        ScrollArea::vertical().id_salt("my-printers").auto_shrink([false, false]).show(ui, |ui| {
            for printer in &printers {
                self.my_printer(ui, printer, current.as_ref() == Some(&printer.key));
            }
        });
    }

    fn my_printer(&mut self, ui: &mut Ui, printer: &MyPrinter, is_on: bool) {
        if self.rename_line(ui, Kind::Printer, &printer.key) {
            return;
        }
        let c = colors(ui);
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), PICTURE + 16.0), Sense::click());
        response.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, is_on, &printer.name));
        let fill = if response.hovered() { c.hover } else { c.raised };
        let line = if is_on { c.accent } else { c.line };
        let stroke = egui::Stroke::new(1.0, line);
        ui.painter().rect(rect, RADIUS, fill, stroke, egui::StrokeKind::Inside);
        focus_ring(ui, &response, rect);
        let picture = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(PICTURE, PICTURE));
        let shelf = &self.workspace.shelf;
        let model = printer.details.as_ref().ok().and_then(|details| details.model.as_ref());
        let model = model.and_then(|(key, _)| shelf.models().get(key));
        match model.and_then(|model| self.sheets.presets.images.of(ui.ctx(), &shelf.libraries, model)) {
            Some(texture) => fit(ui, texture, picture),
            None => Icon::Printer.paint(ui.painter(), picture.center(), 24.0, c.ink_3),
        }
        let text = Rect::from_min_max(
            picture.right_top() + vec2(12.0, 4.0),
            pos2(rect.right() - 44.0, rect.bottom() - 6.0),
        );
        // Children of their own, because the next line begins below the card and not below them.
        let mut beside = ui.new_child(UiBuilder::new().max_rect(text));
        beside.spacing_mut().item_spacing.y = 3.0;
        truncated(&mut beside, &printer.name, Type::Strong, c.ink);
        truncated(&mut beside, &printer_detail(printer), Type::Small, c.ink_2);
        let place = Rect::from_center_size(pos2(rect.right() - 24.0, rect.center().y), vec2(28.0, 28.0));
        let mut end = ui.new_child(UiBuilder::new().max_rect(place));
        self.preset_actions(&mut end, Kind::Printer, &printer.key, &printer.name, None);
        if let Err(error) = &printer.details {
            response.on_hover_text(sentence(error.to_string()));
        } else if response.clicked() && !is_on {
            self.workspace.choose_printer(&printer.key);
        }
        ui.add_space(2.0);
    }

    /// All printers that the libraries know.
    fn printer_library(&mut self, ui: &mut Ui) {
        if !self.workspace.needs_printer()
            && ui.add(Button::quiet("Your printers").icon(Icon::ChevronLeft).compact()).clicked()
        {
            self.sheets.presets = PresetSheet::default();
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let hint = "Find a printer";
            let width = ui.available_width() - 34.0;
            search_field(ui, Id::unique("preset-search"), hint, &mut self.sheets.presets.query, hint, width);
            self.more_button(ui);
        });
        let models = self.workspace.shelf.models().clone();
        let query = self.sheets.presets.query.trim().to_owned();
        ui.spacing_mut().item_spacing.y = 0.0;
        if !query.is_empty() {
            let score = |model: &Model| rslicer_ui::fuzzy::score_with(&query, &model.name, &model.maker);
            let mut found: Vec<(i32, &Model)> =
                models.iter().filter_map(|model| Some((score(model)?, model))).collect();
            found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
            if found.is_empty() {
                let body = "Choose a similar one, or the maker “Custom”, and adjust its size.";
                empty_state(ui, Icon::Printer, "No printer of that name", body, |_| {});
                return;
            }
            let found: Vec<_> = found.into_iter().map(|(_, model)| model).collect();
            return self.printer_cards(ui, &found);
        }
        if let Some(maker) = self.sheets.presets.maker.clone() {
            if ui.add(Button::quiet("All makers").icon(Icon::ChevronLeft).compact()).clicked() {
                self.sheets.presets.maker = None;
            }
            ui.add_space(4.0);
            let models: Vec<_> = models.iter().filter(|model| model.maker == maker).collect();
            return self.printer_cards(ui, &models);
        }
        ScrollArea::vertical().id_salt("makers").auto_shrink([false, false]).show(ui, |ui| {
            for (maker, count) in makers(&models) {
                let id = Id::unique(("maker", maker));
                let name = if maker.is_empty() { "Others" } else { maker };
                let count = count.to_string();
                let row = TreeRow::new(id, name).flat().icon(Icon::Printer, colors(ui).ink_3).detail(&count);
                if row.show(ui).row.clicked() {
                    self.sheets.presets.maker = Some(maker.to_owned());
                }
            }
        });
    }

    fn printer_cards(&mut self, ui: &mut Ui, models: &[&Model]) {
        let gap = 8.0;
        let columns = ((ui.available_width() + gap) / (140.0 + gap)).floor().max(1.0) as usize;
        let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
        let mut chosen = None;
        let libraries = &self.workspace.shelf.libraries;
        let images = &mut self.sheets.presets.images;
        ui.add_space(6.0);
        ScrollArea::vertical().id_salt("models").auto_shrink([false, false]).show_rows(
            ui,
            CARD + gap,
            models.len().div_ceil(columns),
            |ui, rows| {
                for row in rows {
                    let (line, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), CARD + gap), Sense::hover());
                    for (i, model) in models.iter().skip(row * columns).take(columns).enumerate() {
                        let left = line.left() + i as f32 * (width + gap);
                        let card = Rect::from_min_size(pos2(left, line.top()), vec2(width, CARD));
                        let texture = images.of(ui.ctx(), libraries, model);
                        if printer_card(ui, texture, card, model) {
                            chosen = Some(*model);
                        }
                    }
                }
            },
        );
        if let Some(model) = chosen {
            self.sheets.presets.show_model(model);
        }
    }

    fn printer_detail(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let models = self.workspace.shelf.models().clone();
        let sheet = &mut self.sheets.presets;
        let Some(adding) = &mut sheet.adding else { return };
        let Some(model) = models.get(&adding.model) else {
            sheet.adding = None;
            return;
        };
        let mut back = ui.add(Button::quiet("Back").icon(Icon::ChevronLeft).compact()).clicked();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 180.0), Sense::hover());
        if let Some(cover) = sheet.images.of(ui.ctx(), &self.workspace.shelf.libraries, model) {
            fit(ui, cover, rect);
        }
        label(ui, &model.name, Type::Title);
        label_color(ui, &model.maker, Type::Body, c.ink_2);
        ui.add_space(8.0);
        label(ui, "Installed nozzle", Type::Strong);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for &size in model.nozzles() {
                if nozzle_choice(ui, size, size == adding.nozzle).clicked() {
                    adding.nozzle = size;
                }
            }
        });
        let flows = &model.section.nozzle_flows;
        if flows.len() > 1 {
            let names: Vec<String> = flows.iter().map(|flow| flow_label(flow)).collect();
            let options: Vec<_> = names.iter().enumerate().map(|(i, name)| (i, name.as_str())).collect();
            let mut at = flows.iter().position(|flow| Some(flow) == adding.flow.as_ref()).unwrap_or(0);
            if segmented(ui, &mut at, &options, true) {
                adding.flow = Some(flows[at].clone());
            }
        }
        if model.tools() > 1 {
            let text = format!("In all {} nozzles. They can differ later.", model.tools());
            label_color(ui, &text, Type::Small, c.ink_3);
        }
        ui.add_space(8.0);
        label(ui, "What you call it", Type::Strong);
        let width = ui.available_width();
        text_field(
            ui,
            Id::unique("printer-name"),
            "Name of the printer",
            &mut adding.name,
            &model.name,
            width,
        );
        let is_taken = self.workspace.has_own_preset(Kind::Printer, &adding.name);
        if is_taken {
            label_color(ui, "You have a printer of this name. Another gets a number.", Type::Small, c.ink_3);
        }
        ui.add_space(12.0);
        if ui.add(Button::primary("Use this printer").height(34.0)).clicked() {
            let is_first = self.workspace.needs_printer();
            let name = Some(adding.name.trim()).filter(|name| !name.is_empty() && !is_taken);
            let nozzle_flow = adding.flow.iter().cloned().collect();
            let installed = Installed { nozzle_flow, ..with_nozzle(adding.nozzle) };
            if self.workspace.add_printer(&model.key, name, &installed).is_some() {
                self.sheets.presets = PresetSheet::default();
                if is_first {
                    self.close_sheet();
                }
            }
            back = false;
        }
        if back {
            self.sheets.presets.adding = None;
        }
    }

    // ---- Filaments and qualities ----

    fn preset_list(&mut self, ui: &mut Ui, scope: Scope) {
        let kind = scope.kind();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let hint = if kind == Kind::Filament { "Find a filament" } else { "Find a quality" };
            let width = ui.available_width() - 34.0;
            search_field(ui, Id::unique("preset-search"), hint, &mut self.sheets.presets.query, hint, width);
            self.more_button(ui);
        });
        self.read_own(kind);
        let rows = self.rows();
        let all = if kind == Kind::Filament { &rows.filaments } else { &rows.processes };
        let query = self.sheets.presets.query.trim().to_owned();
        let score = |name: &str, more: &str| match query.as_str() {
            "" => Some(0),
            query => rslicer_ui::fuzzy::score_with(query, name, more),
        };
        // The user's own are listed first, also those that do not fit the printer in use.
        let mine = self.sheets.presets.own.presets.clone();
        let mut own: Vec<(i32, &Mine)> =
            mine.iter().filter_map(|one| Some((score(&one.name, &one.detail)?, one))).collect();
        own.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        let mut found: Vec<(i32, &Row)> = all
            .iter()
            .filter(|row| !row.is_first && !row.is_own)
            .filter_map(|row| Some((score(&row.name, &format!("{} {}", row.group, row.detail))?, row)))
            .collect();
        found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        if own.is_empty() && found.is_empty() {
            let text = "Only what fits your printer is listed.";
            empty_state(ui, Icon::Search, "Nothing by that name", text, |_| {});
            return;
        }
        // Headings are lines of their own, so that all lines have one height and only visible ones cost.
        enum Line<'a> {
            Heading(&'a str),
            Own(&'a Mine, bool),
            Offer(&'a Row),
        }
        let mut lines: Vec<Line> = Vec::with_capacity(own.len() + found.len() + 16);
        if !own.is_empty() {
            lines.push(Line::Heading("Yours"));
        }
        let fits = |mine: &Mine| all.iter().any(|row| row.key == mine.key);
        lines.extend(own.iter().map(|(_, one)| Line::Own(one, fits(one))));
        let mut group = "";
        for (_, row) in &found {
            if query.is_empty() && *row.group != *group {
                group = &row.group;
                lines.push(Line::Heading(group));
            }
            lines.push(Line::Offer(row));
        }
        let slot = self.settings.target(&self.workspace).slot();
        let current = self.workspace.key(scope, slot).cloned();
        let choose = |shell: &mut Self, key: &PresetKey| match scope {
            Scope::Filament => shell.workspace.choose_filament(slot, key),
            _ => shell.workspace.choose_quality(key),
        };
        ui.spacing_mut().item_spacing.y = 0.0;
        let list = ScrollArea::vertical().id_salt(("presets", scope)).auto_shrink([false, false]);
        list.show_rows(ui, ROW, lines.len(), |ui, range| {
            for line in &lines[range] {
                let (key, name, detail, does_fit, row) = match line {
                    Line::Heading(title) => {
                        heading(ui, title);
                        continue;
                    }
                    Line::Own(one, does_fit) => {
                        let detail = if *does_fit { one.detail.clone() } else { "For other printers".into() };
                        let row = all.iter().find(|row| row.key == one.key);
                        (&one.key, one.name.as_str(), detail, *does_fit, row)
                    }
                    Line::Offer(row) => (&row.key, row.name.as_str(), row.detail.clone(), true, Some(*row)),
                };
                if self.rename_line(ui, kind, key) {
                    continue;
                }
                let is_on = current.as_ref() == Some(key);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let width = ui.available_width() - 32.0;
                    let c = colors(ui);
                    let (icon, ink) = match (is_on, row) {
                        (true, _) => (Icon::CircleDot, c.accent),
                        (_, Some(row)) if row.is_tuned && kind == Kind::Filament => {
                            (Icon::BadgeCheck, c.ink_3)
                        }
                        _ => (Icon::Circle, c.ink_3),
                    };
                    let id = Id::unique(("preset", kind, key));
                    let shown = ui.allocate_ui(vec2(width, ROW), |ui| {
                        let line = TreeRow::new(id, name).flat().selected(is_on).icon(icon, ink);
                        line.detail(&detail).muted(!does_fit).show(ui).row
                    });
                    let is_tuned = icon == Icon::BadgeCheck;
                    let tip = row.map_or("", |row| if is_tuned { rows.tuned() } else { &row.tip });
                    let response =
                        if tip.is_empty() { shown.inner } else { shown.inner.on_hover_text(tip.to_owned()) };
                    if response.clicked() && does_fit {
                        choose(self, key);
                    }
                    self.preset_actions(ui, kind, key, name, row);
                });
            }
        });
    }

    fn read_own(&mut self, kind: Kind) {
        let shelf = &self.workspace.shelf;
        let of = Some((shelf.version(), kind));
        let own = &mut self.sheets.presets.own;
        if own.of == of {
            return;
        }
        let libraries = &shelf.libraries;
        let home = OwnLibrary::id();
        let mine = libraries.all(kind).filter(|one| *one.library.id() == home && !one.entry().is_abstract);
        let mut presets: Vec<Mine> = mine
            .map(|found| {
                let shown = libraries.summary(found).map(|summary| summary.shown).unwrap_or_default();
                let height = shown.layer_height.map(|height| format!("{height:.2} mm"));
                Mine {
                    key: found.key(),
                    name: found.entry().name.to_string(),
                    detail: shown.material.map(String::from).or(height).unwrap_or_default(),
                }
            })
            .collect();
        presets.sort_by_cached_key(|mine| mine.name.to_lowercase());
        (own.of, own.presets) = (of, presets);
    }

    /// The field for a new name in the place of the row. Returns false if this preset is not being renamed.
    fn rename_line(&mut self, ui: &mut Ui, kind: Kind, key: &PresetKey) -> bool {
        let Some((_, new)) = self.sheets.presets.renaming.as_mut().filter(|(old, _)| old == key) else {
            return false;
        };
        let mut done = None;
        ui.horizontal(|ui| {
            ui.set_min_height(ROW);
            let field = Id::unique("rename-preset");
            let response = text_field(ui, field, "New name", new, "New name", ui.available_width() - 76.0);
            if ui.memory(|m| m.focused().is_none()) {
                response.request_focus();
            }
            let is_left = response.lost_focus();
            let entered = is_left && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add(Button::new("Rename").compact()).clicked() || entered {
                done = Some(true);
            } else if is_left && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                done = Some(false);
            }
        });
        if let Some(apply) = done
            && let Some((key, new)) = self.sheets.presets.renaming.take()
            && apply
        {
            self.workspace.rename_preset(kind, &key, &new);
        }
        true
    }

    /// The button with all that can be done with a preset. `row` is what it is among the offers, if it is.
    fn preset_actions(&mut self, ui: &mut Ui, kind: Kind, key: &PresetKey, name: &str, row: Option<&Row>) {
        let button = icon_button(ui, Icon::Ellipsis, &format!("Actions for {name}"));
        let is_own = key.library == OwnLibrary::id();
        let mut copy = false;
        Popup::menu(&button).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if let Some(row) = row {
                let text = if row.is_favorite { "Take off the favorites" } else { "Add to the favorites" };
                if menu_row(ui, Some(Icon::Star), text, "", true) {
                    self.star(kind, row);
                }
            }
            if is_own && menu_row(ui, Some(Icon::Pencil), "Rename…", "", true) {
                self.sheets.presets.renaming = Some((key.clone(), name.to_owned()));
            }
            if kind != Kind::Printer || is_own {
                copy = menu_row(
                    ui,
                    Some(Icon::Copy),
                    if is_own { "Duplicate" } else { "Make a copy of my own" },
                    "",
                    true,
                );
            }
            if is_own && kind != Kind::Printer {
                let model = self.workspace.model_label();
                let model = if model.is_empty() { "This model".to_owned() } else { format!("Every {model}") };
                ui.menu_button("List it for", |ui| {
                    for (offered, text) in [
                        (Offered::Printer, "This printer"),
                        (Offered::Model, model.as_str()),
                        (Offered::Anywhere, "Any printer"),
                    ] {
                        if menu_row(ui, None, text, "", true) {
                            self.workspace.offer_preset(kind, key, offered);
                        }
                    }
                });
            }
            hairline(ui);
            for (text, is_whole) in [("Export…", false), ("Export with all it builds on…", true)] {
                if menu_row(ui, Some(Icon::Download), text, "", true) {
                    self.system.push(SystemRequest::ExportPreset(kind, key.clone(), is_whole));
                }
            }
            if !is_own {
                return;
            }
            if let Some(path) = self.workspace.file_of(kind, key) {
                if menu_row(ui, Some(Icon::ExternalLink), "Open the file", "", true) {
                    open_text(&path);
                }
                if menu_row(ui, Some(Icon::FolderOpen), "Show the file", "", true) {
                    reveal(&path);
                }
            }
            hairline(ui);
            if kind != Kind::Printer && menu_row(ui, Some(Icon::Split), "Stop following its parent", "", true)
            {
                self.workspace.detach_preset(kind, key);
            }
            if menu_row(ui, Some(Icon::Trash2), "Delete", "", true) {
                self.workspace.delete_preset(kind, key);
            }
        });
        if copy && let Some(copy) = self.workspace.copy_preset(kind, key) {
            // The next thing to do is to give it a name of its own.
            let name = self.workspace.presets().name_of(kind, &copy);
            self.sheets.presets.renaming = Some((copy, name));
        }
    }

    fn more_button(&mut self, ui: &mut Ui) {
        let more = icon_button(ui, Icon::Ellipsis, "Import, and libraries of presets");
        Popup::menu(&more).show(|ui| {
            import_menu(ui, &mut self.system);
            hairline(ui);
            if menu_row(ui, Some(Icon::FolderOpen), "Open the folder of your presets", "", true) {
                reveal(&self.workspace.shelf.own_folder());
            }
            if menu_row(ui, Some(Icon::BookOpen), "Libraries of presets", "", true) {
                self.workspace.requests.push(Request::Sheet(Sheet::Libraries));
            }
        });
    }
}

/// The makers by name, with how many printers they have.
fn makers(models: &Models) -> Vec<(&str, usize)> {
    let mut makers: Vec<(&str, usize)> = Vec::new();
    for model in models.iter() {
        match makers.last_mut() {
            Some((maker, count)) if *maker == model.maker => *count += 1,
            _ => makers.push((&model.maker, 1)),
        }
    }
    // Those that nobody signed go last.
    makers.sort_by_key(|(maker, _)| maker.is_empty());
    makers
}

/// What is wrong with a file, for those who do not know how it is made.
fn in_plain_words(kind: &FindingKind) -> String {
    let text = match kind {
        FindingKind::Dangling { to, .. } => format!("It builds on “{to}”, which does not exist"),
        FindingKind::DuplicateId { id, other } => {
            format!("It has the same id as {other}, “{id}”. Only that one is used")
        }
        FindingKind::EmptyName => "It has no name".into(),
        FindingKind::Cycle(_) => "It builds on itself by way of others".into(),
        FindingKind::Undeclared { library, .. } => {
            format!("It uses the library “{library}”, which your presets do not list")
        }
        other => other.to_string(),
    };
    let mut quotes = 0;
    let quoted: String = text
        .chars()
        .map(|c| match c {
            '`' => {
                quotes += 1;
                if quotes % 2 == 1 { '“' } else { '”' }
            }
            c => c,
        })
        .collect();
    sentence(quoted)
}

fn heading(ui: &mut Ui, title: &str) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let at = rect.left_bottom() + vec2(2.0, -10.0);
    ui.painter().text(at, egui::Align2::LEFT_CENTER, title, Type::Small.font(), colors(ui).ink_3);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(egui::accesskit::Role::Heading);
        node.set_label(title);
    });
}

fn import_menu(ui: &mut Ui, system: &mut Vec<SystemRequest>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    if menu_row(ui, Some(Icon::Import), "Import presets from a file…", "", true) {
        system.push(SystemRequest::ImportPresets);
    }
    hairline(ui);
    for (name, folder) in [("OrcaSlicer", "OrcaSlicer"), ("Bambu Studio", "BambuStudio")] {
        if menu_row(ui, None, &format!("Take over from {name}"), "", true) {
            system.push(SystemRequest::ImportInstallation(Some(folder)));
        }
    }
    if menu_row(ui, None, "Take over from another folder…", "", true) {
        system.push(SystemRequest::ImportInstallation(None));
    }
}

/// Draws a picture as large as fits, in the middle.
pub(super) fn fit(ui: &Ui, texture: &egui::TextureHandle, rect: Rect) {
    let size = texture.resolution_vec2();
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().image(
        texture.id(),
        Rect::from_center_size(rect.center(), size * scale),
        whole,
        egui::Color32::WHITE,
    );
}

fn printer_card(ui: &mut Ui, texture: Option<&egui::TextureHandle>, rect: Rect, model: &Model) -> bool {
    let c = colors(ui);
    let response = ui.interact(rect, Id::unique(("printer-card", &model.key)), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, model.full_name()));
    let fill = if response.hovered() { c.sunken } else { c.raised };
    ui.painter().rect(rect, RADIUS, fill, egui::Stroke::new(1.0, c.line), egui::StrokeKind::Inside);
    let picture = Rect::from_min_max(rect.min + vec2(8.0, 8.0), rect.max - vec2(8.0, 32.0));
    match texture {
        Some(texture) => fit(ui, texture, picture),
        // Either on its way or missing.
        _ => Icon::Printer.paint(ui.painter(), picture.center(), 28.0, c.ink_3),
    }
    let text = Rect::from_min_max(pos2(rect.left() + 8.0, rect.bottom() - 30.0), rect.max - vec2(8.0, 4.0));
    let center = egui::Layout::centered_and_justified(egui::Direction::LeftToRight);
    // A child of its own, because the place for the next card has nothing to do with where this text ends.
    let mut below = ui.new_child(UiBuilder::new().max_rect(text).layout(center));
    truncated(&mut below, &model.name, Type::Small, c.ink);
    focus_ring(ui, &response, rect);
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn findings_are_told_without_the_words_of_the_format() {
        let kind = FindingKind::Dangling {
            field: "extends",
            kind: Kind::Filament,
            to: PresetKey { library: "rslicer".parse().unwrap(), id: "nobody/pla".parse().unwrap() },
        };
        assert_eq!(in_plain_words(&kind), "It builds on “rslicer:nobody/pla”, which does not exist");
        let kind = FindingKind::Misplaced { expected: "filaments/pla.toml".into() };
        assert_eq!(in_plain_words(&kind), "This file belongs at “filaments/pla.toml”");
    }
}
