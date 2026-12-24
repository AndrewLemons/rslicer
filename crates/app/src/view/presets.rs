//! The sheet for printers and presets: what the user has, and the library to choose from.

use std::sync::Arc;

use egui::{Id, Popup, Rect, ScrollArea, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use rslicer_presets::{Library, Model};
use rslicer_ui::theme::{RADIUS, Type, colors, focus_ring};
use rslicer_ui::{
    Button, Icon, chip, empty_state, hairline, icon_button, label, label_color, search_field, segmented,
    text_field, truncated,
};

use super::images::Images;
use super::sheets::choice;
use super::{Shell, SystemRequest, menu_row};
use crate::state::catalogue::Scope;
use crate::state::workspace::Offer;

const ROW: f32 = 34.0;
const CARD: f32 = 132.0;

pub struct PresetSheet {
    pub scope: Scope,
    query: String,
    /// A printer being looked at, and the chosen nozzle.
    model: Option<(Model<'static>, String)>,
    /// The vendor whose printers are listed.
    vendor: Option<&'static str>,
    /// All filaments that fit, while the user picks which ones to offer.
    picking: Option<Arc<Vec<Offer>>>,
    /// A preset being renamed: its name, and the new one.
    renaming: Option<(String, String)>,
    images: Images,
}

impl Default for PresetSheet {
    fn default() -> Self {
        Self {
            scope: Scope::Printer,
            query: String::new(),
            model: None,
            vendor: None,
            picking: None,
            renaming: None,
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
            || self.model.take().is_some()
            || self.picking.take().is_some()
            || self.vendor.take().is_some()
    }

    pub fn show_vendor(&mut self, name: &'static str) {
        self.vendor = Some(name);
    }

    pub fn show_model(&mut self, name: &str) {
        let mut models = Library::embedded().vendors().flat_map(|v| v.models());
        self.model = models.find(|m| m.name() == name).map(|m| (m, usual_nozzle(m)));
    }
}

/// The name of a vendor as it writes it.
fn maker(name: &'static str) -> &'static str {
    if name == "Bambulab" { "Bambu Lab" } else { name }
}

/// The nozzle to suggest: 0.4 mm if there is one.
fn usual_nozzle(model: Model) -> String {
    let mut variants = model.variants();
    let first = variants.next().unwrap_or("0.4");
    std::iter::once(first).chain(variants).find(|v| *v == "0.4").unwrap_or(first).to_owned()
}

impl Shell {
    pub(super) fn presets_sheet(&mut self, ui: &mut Ui) {
        if self.workspace.needs_printer() {
            self.sheets.presets.scope = Scope::Printer;
            if self.sheets.presets.model.is_none() && self.sheets.presets.vendor.is_none() {
                let text =
                    "Sizes, speeds and materials follow from the printer. You can add more printers later.";
                label_color(ui, text, Type::Body, colors(ui).ink_2);
            }
        } else {
            let scopes =
                [(Scope::Printer, "Printers"), (Scope::Filament, "Filaments"), (Scope::Print, "Qualities")];
            if segmented(ui, &mut self.sheets.presets.scope, &scopes, true) {
                let scope = self.sheets.presets.scope;
                self.sheets.presets = PresetSheet { scope, ..PresetSheet::default() };
            }
        }
        match self.sheets.presets.scope {
            Scope::Printer if self.sheets.presets.model.is_some() => self.printer_detail(ui),
            Scope::Printer => self.printer_library(ui),
            scope => self.preset_list(ui, scope),
        }
    }

    // ---- Printers ----

    fn printer_library(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let hint = "Find a printer";
            let width = ui.available_width() - 34.0;
            search_field(ui, Id::unique("preset-search"), hint, &mut self.sheets.presets.query, hint, width);
            let more = icon_button(ui, Icon::Ellipsis, "Import printers and presets");
            Popup::menu(&more).show(|ui| import_menu(ui, &mut self.system));
        });
        let sheet = &mut self.sheets.presets;
        let query = sheet.query.trim().to_owned();
        let library = Library::embedded();
        ui.spacing_mut().item_spacing.y = 0.0;
        if !query.is_empty() {
            let mut found: Vec<(i32, Model<'static>)> = library
                .vendors()
                .flat_map(|v| v.models().map(move |m| (v.name(), m)))
                .filter_map(|(vendor, m)| Some((rslicer_ui::fuzzy::score_with(&query, m.name(), vendor)?, m)))
                .collect();
            found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
            if found.is_empty() {
                let body = "Choose a similar one, or the maker “Custom”, and adjust its size.";
                empty_state(ui, Icon::Printer, "No printer of that name", body, |_| {});
                return;
            }
            let models: Vec<_> = found.into_iter().map(|(_, m)| m).collect();
            return self.printer_cards(ui, &models);
        }
        if let Some(name) = self.sheets.presets.vendor {
            if ui.add(Button::quiet("All makers").icon(Icon::ChevronLeft).compact()).clicked() {
                self.sheets.presets.vendor = None;
            }
            ui.add_space(4.0);
            let vendors = library.vendors().filter(|v| v.name() == name);
            let models: Vec<_> = vendors.flat_map(|v| v.models()).collect();
            return self.printer_cards(ui, &models);
        }
        ScrollArea::vertical().id_salt("makers").auto_shrink([false, false]).show(ui, |ui| {
            let mine = self.workspace.offers().printers.clone();
            if !self.workspace.needs_printer() && !mine.is_empty() {
                label(ui, "Your printers", Type::Heading);
                ui.add_space(4.0);
                let current = self.workspace.preset_name(Scope::Printer, 0);
                for printer in &mine {
                    let on = printer.name == current;
                    self.own_row(ui, Scope::Printer, printer, on, |shell| {
                        shell.workspace.choose_printer(&printer.name);
                    });
                }
                ui.add_space(14.0);
                label(ui, "Add a printer", Type::Heading);
                ui.add_space(4.0);
            }
            let mut vendors: Vec<_> = library.vendors().filter(|v| v.models().len() > 0).collect();
            vendors.sort_by_key(|v| v.name().to_lowercase());
            for vendor in vendors {
                let count = vendor.models().len().to_string();
                let id = Id::unique(("vendor", vendor.name()));
                let row = rslicer_ui::TreeRow::new(id, maker(vendor.name()))
                    .flat()
                    .icon(Icon::Printer, colors(ui).ink_3)
                    .detail(&count);
                if row.show(ui).row.clicked() {
                    self.sheets.presets.vendor = Some(vendor.name());
                }
            }
        });
    }

    fn printer_cards(&mut self, ui: &mut Ui, models: &[Model<'static>]) {
        let gap = 8.0;
        let columns = ((ui.available_width() + gap) / (140.0 + gap)).floor().max(1.0) as usize;
        let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
        let mut chosen = None;
        let sheet = &mut self.sheets.presets;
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
                        if printer_card(ui, &mut sheet.images, card, *model) {
                            chosen = Some(*model);
                        }
                    }
                }
            },
        );
        if let Some(model) = chosen {
            sheet.model = Some((model, usual_nozzle(model)));
        }
    }

    fn printer_detail(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let sheet = &mut self.sheets.presets;
        let Some((model, nozzle)) = &mut sheet.model else { return };
        let model = *model;
        let mut back = ui.add(Button::quiet("Back").icon(Icon::ChevronLeft).compact()).clicked();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 190.0), Sense::hover());
        if let Some(cover) = model.cover().and_then(|id| sheet.images.get(ui.ctx(), id)) {
            fit(ui, cover, rect);
        }
        let printers = || model.printers();
        let vendor = printers().next().map_or("", |p| maker(p.vendor().name()));
        label(ui, model.name(), Type::Title);
        label_color(ui, vendor, Type::Body, c.ink_2);
        ui.add_space(8.0);
        let sizes: Vec<&str> = model.variants().collect();
        let mut at = sizes.iter().position(|s| s == nozzle).unwrap_or(0);
        label(ui, "Nozzle", Type::Strong);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (i, size) in sizes.iter().enumerate() {
                let mut on = i == at;
                if chip(ui, &mut on, &format!("{size} mm"), None).clicked() {
                    at = i;
                }
            }
        });
        *nozzle = sizes.get(at).copied().unwrap_or("0.4").to_owned();
        ui.add_space(12.0);
        let nozzle = nozzle.clone();
        let exists = printers().any(|p| p.variant() == nozzle);
        if ui.add_enabled(exists, Button::primary("Use this printer").height(34.0)).clicked() {
            let first = self.workspace.needs_printer();
            self.workspace.add_printer(model, &nozzle);
            back = true;
            if first {
                self.sheet = None;
                self.sheets.presets.close();
            }
        }
        if back {
            self.sheets.presets.model = None;
        }
    }

    // ---- Filaments and qualities ----

    fn preset_list(&mut self, ui: &mut Ui, scope: Scope) {
        let filaments = scope == Scope::Filament;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let hint = if filaments { "Find a filament" } else { "Find a quality" };
            let width = ui.available_width() - 34.0;
            search_field(ui, Id::unique("preset-search"), hint, &mut self.sheets.presets.query, hint, width);
            let more = icon_button(ui, Icon::Ellipsis, "Import and choose what to list");
            Popup::menu(&more).show(|ui| {
                if filaments && menu_row(ui, Some(Icon::Check), "Choose which to list…", "", true) {
                    self.sheets.presets.picking = Some(Arc::new(self.workspace.all_filaments()));
                }
                import_menu(ui, &mut self.system);
            });
        });
        let slot = self.settings.target(&self.workspace).slot();
        let picking = self.sheets.presets.picking.clone().filter(|_| filaments);
        if picking.is_some() {
            ui.horizontal(|ui| {
                label_color(ui, "Tick what you use. Lists show only those.", Type::Small, colors(ui).ink_2);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(Button::new("Done").compact()).clicked() {
                        self.sheets.presets.picking = None;
                    }
                });
            });
        }
        let offers = self.workspace.offers();
        let all = match &picking {
            Some(all) => all.as_slice(),
            None if filaments => &offers.filaments,
            None => &offers.processes,
        };
        let query = self.sheets.presets.query.trim().to_owned();
        let score = |o: &Offer| rslicer_ui::fuzzy::score_with(&query, &o.label, &o.group);
        let mut found: Vec<&Offer> = all.iter().filter(|o| query.is_empty() || score(o).is_some()).collect();
        if !query.is_empty() {
            found.sort_by_key(|o| std::cmp::Reverse(score(o)));
        }
        if found.is_empty() {
            empty_state(
                ui,
                Icon::Search,
                "Nothing by that name",
                "Only what fits your printer is listed.",
                |_| {},
            );
            return;
        }
        // Headings are lines of their own, so that all lines have one height and only visible ones cost.
        let mut lines: Vec<Result<&Offer, &str>> = Vec::with_capacity(found.len() + 16);
        let mut group = "";
        for offer in found {
            if query.is_empty() && offer.group != group {
                group = &offer.group;
                lines.push(Err(group));
            }
            lines.push(Ok(offer));
        }
        let current = self.workspace.preset_name(scope, slot);
        ui.spacing_mut().item_spacing.y = 0.0;
        let list = ScrollArea::vertical().id_salt(("presets", scope)).auto_shrink([false, false]);
        list.show_rows(ui, ROW, lines.len(), |ui, range| {
            for line in &lines[range] {
                match line {
                    Err(title) => heading(ui, title),
                    Ok(offer) if picking.is_some() => {
                        let listed = &self.workspace.prefs.filaments;
                        let on = listed.is_empty() || listed.contains(&offer.name);
                        let icon = if on { Icon::SquareCheck } else { Icon::Square };
                        let ink = if on { colors(ui).accent } else { colors(ui).ink_3 };
                        let id = Id::unique(("list", &offer.name));
                        let row = rslicer_ui::TreeRow::new(id, &offer.label).flat().icon(icon, ink);
                        let row = row.detail(&offer.detail).show(ui).row;
                        row.widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, true, on, &offer.name));
                        if row.clicked() {
                            self.workspace.offer_filament(&offer.name, !on);
                        }
                    }
                    Ok(offer) => {
                        let on = offer.name == current;
                        self.own_row(ui, scope, offer, on, |shell| match scope {
                            Scope::Filament => shell.workspace.choose_filament(slot, &offer.name),
                            _ => shell.workspace.choose_quality(&offer.name),
                        });
                    }
                }
            }
        });
    }

    /// A preset to choose, with what can be done to it if it is the user's.
    fn own_row(
        &mut self,
        ui: &mut Ui,
        scope: Scope,
        offer: &Offer,
        on: bool,
        choose: impl FnOnce(&mut Self),
    ) {
        if let Some((_, new)) = self.sheets.presets.renaming.as_mut().filter(|(old, _)| *old == offer.name) {
            let mut done = None;
            ui.horizontal(|ui| {
                ui.set_min_height(ROW);
                let field = Id::unique("rename-preset");
                let response =
                    text_field(ui, field, "New name", new, "New name", ui.available_width() - 76.0);
                if ui.memory(|m| m.focused().is_none()) {
                    response.request_focus();
                }
                let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.add(Button::new("Rename").compact()).clicked() || entered {
                    done = Some(true);
                } else if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    done = Some(false);
                }
            });
            if let Some(apply) = done
                && let Some((old, new)) = self.sheets.presets.renaming.take()
                && apply
            {
                self.workspace.rename_preset(scope, &old, &new);
            }
            return;
        }
        // The printer in use cannot be taken off the list; library presets have nothing else to do.
        let removable = scope == Scope::Printer && !on;
        let menu = offer.own || removable;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let width = ui.available_width() - if menu { 32.0 } else { 0.0 };
            let id = Id::unique(("preset", scope, &offer.name));
            let picked = ui
                .allocate_ui(vec2(width, ROW), |ui| choice(ui, id, on, &offer.label, &offer.detail, true))
                .inner;
            if menu {
                let button = icon_button(ui, Icon::Ellipsis, &format!("Actions for {}", offer.name));
                Popup::menu(&button).show(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if !offer.own {
                        if menu_row(ui, Some(Icon::Trash2), "Take off the list", "", true) {
                            self.workspace.remove_printer(&offer.name);
                        }
                        return;
                    }
                    if menu_row(ui, Some(Icon::Pencil), "Rename…", "", true) {
                        self.sheets.presets.renaming = Some((offer.name.clone(), offer.name.clone()));
                    }
                    if menu_row(ui, Some(Icon::Split), "Stop following its parent", "", true) {
                        self.workspace.detach_preset(scope, &offer.name);
                    }
                    if menu_row(ui, Some(Icon::Trash2), "Delete", "", true) {
                        self.workspace.delete_preset(scope, &offer.name);
                    }
                });
            }
            if picked {
                choose(self);
            }
        });
    }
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
fn fit(ui: &Ui, texture: &egui::TextureHandle, rect: Rect) {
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

fn printer_card(ui: &mut Ui, images: &mut Images, rect: Rect, model: Model<'static>) -> bool {
    let c = colors(ui);
    let response = ui.interact(rect, Id::unique(("printer-card", model.name())), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, model.name()));
    let fill = if response.hovered() { c.sunken } else { c.raised };
    ui.painter().rect(rect, RADIUS, fill, egui::Stroke::new(1.0, c.line), egui::StrokeKind::Inside);
    let picture = Rect::from_min_max(rect.min + vec2(8.0, 8.0), rect.max - vec2(8.0, 32.0));
    match model.cover().map(|id| images.get(ui.ctx(), id)) {
        Some(Some(texture)) => fit(ui, texture, picture),
        // Either on its way or missing.
        _ => Icon::Printer.paint(ui.painter(), picture.center(), 28.0, c.ink_3),
    }
    let text = Rect::from_min_max(pos2(rect.left() + 8.0, rect.bottom() - 30.0), rect.max - vec2(8.0, 4.0));
    let center = egui::Layout::centered_and_justified(egui::Direction::LeftToRight);
    ui.scope_builder(UiBuilder::new().max_rect(text).layout(center), |ui| {
        truncated(ui, model.name(), Type::Small, c.ink);
    });
    focus_ring(ui, &response, rect);
    response.clicked()
}
