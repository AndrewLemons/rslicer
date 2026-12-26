//! What is printed with: printer, build plate, filaments and quality, each in one line.

use std::sync::Arc;

use egui::{Id, Popup, Rect, ScrollArea, Sense, StrokeKind, Ui, WidgetInfo, vec2};
use rslicer_config::keys;
use rslicer_presets::Kind;
use rslicer_ui::theme::{RADIUS, Type, colors, focus_ring};
use rslicer_ui::{
    Button, Icon, Pick, Select, SelectItem, icon_button, label, label_color, segmented, swatch, truncated,
};

use super::pickers::{Rows, position, printer_detail};
use super::{Shell, bytes, rgb};
use crate::state::catalogue::Scope;
use crate::state::models::nozzles_in_words;
use crate::state::project::{FILAMENT_COLORS, color};
use crate::state::workspace::{NozzleChange, Request, Sheet, plate_label};

/// Room for the names of the lines, with the gap after them.
const NAMES: f32 = 70.0;
const LINE: f32 = 34.0;
/// Names and makers side by side need more room than the panel has.
const LONG_LIST: f32 = 400.0;

impl Shell {
    /// The lists of what can be chosen, made anew when that changes.
    pub(super) fn rows(&mut self) -> Arc<Rows> {
        let offers = self.workspace.offers();
        let filaments = 0..self.workspace.document().filament_count();
        let in_use: Vec<_> =
            filaments.filter_map(|slot| self.workspace.key(Scope::Filament, slot).cloned()).collect();
        let is_same = |(old, was): &(_, Vec<_>)| Arc::ptr_eq(old, &offers) && *was == in_use;
        if !self.rows.0.as_ref().is_some_and(is_same) {
            let model = self.workspace.model_label();
            let rows = Rows::of(&offers, &self.workspace.presets().libraries, &model, &in_use);
            self.rows = (Some((offers, in_use)), rows.into());
        }
        self.rows.1.clone()
    }

    pub(super) fn setup(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 6.0;
        let width = ui.available_width() - NAMES;
        self.printer_line(ui, width);
        if self.workspace.needs_printer() {
            return;
        }
        self.plate_line(ui, width);
        let rows = self.rows();
        self.filament_lines(ui, &rows, width);
        self.quality_line(ui, &rows, width);
    }

    fn printer_line(&mut self, ui: &mut Ui, width: f32) {
        let printers = self.workspace.my_printers();
        let details: Vec<String> = printers.iter().map(printer_detail).collect();
        let item = |(printer, detail)| {
            let printer: &rslicer_presets::MyPrinter = printer;
            let detail: &String = detail;
            SelectItem { label: &printer.name, detail, group: "Your printers", ..SelectItem::default() }
        };
        let mut items: Vec<_> = printers.iter().zip(&details).map(item).collect();
        items.push(SelectItem { group: "More", ..SelectItem::new("Add a printer…") });
        let key = self.workspace.key(Scope::Printer, 0).cloned();
        let current = printers.iter().position(|printer| Some(&printer.key) == key.as_ref());
        let name = self.workspace.preset_name(Scope::Printer, 0);
        let nozzles = nozzles_in_words(&self.workspace.installed());
        ui.horizontal(|ui| {
            named(ui, "Printer");
            ui.spacing_mut().item_spacing.x = 6.0;
            let button = if nozzles.is_empty() { 0.0 } else { nozzle_width(ui, &nozzles) + 6.0 };
            let placeholder = if key.is_none() { "Choose your printer" } else { &name };
            // The model is in the list. Here it would only take the room of the name.
            let select = Select::new("Printer", Id::unique("printer"))
                .width(width - button)
                .list_width(width)
                .strong();
            if let (_, Some(i)) = select.placeholder(placeholder).show(ui, &items, current) {
                match printers.get(i) {
                    Some(printer) => self.workspace.choose_printer(&printer.key),
                    None => self.add_a_printer(),
                }
            }
            if !nozzles.is_empty() {
                self.nozzle_button(ui, &nozzles);
            }
        });
        if let Some(origin) = self.workspace.printer_origin() {
            ui.horizontal(|ui| {
                ui.add_space(NAMES);
                truncated(ui, &origin, Type::Small, colors(ui).ink_3).on_hover_text(&origin);
            });
        }
    }

    /// Shows the printers that can be added.
    pub(super) fn add_a_printer(&mut self) {
        if self.sheet != Some(Sheet::Presets) {
            self.workspace.requests.push(Request::Sheet(Sheet::Presets));
        }
        self.sheets.presets.begin_adding();
    }

    fn nozzle_button(&mut self, ui: &mut Ui, text: &str) {
        let c = colors(ui);
        let width = nozzle_width(ui, text);
        let response = ui.add(Button::new(text).min_width(width));
        let about = self.nozzle_text();
        response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, format!("Nozzle: {about}")));
        Popup::menu(&response).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(236.0);
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            let Some(section) = self.workspace.printer_section().cloned() else { return };
            let installed = self.workspace.installed();
            let mut change = None;
            for (tool, facts) in installed.iter().enumerate() {
                if tool > 0 {
                    ui.add_space(6.0);
                }
                let name = if installed.len() > 1 { format!("Nozzle {}", tool + 1) } else { "Nozzle".into() };
                label(ui, &name, Type::Strong);
                ui.horizontal_wrapped(|ui| {
                    for &size in &section.nozzles {
                        let is_on = facts.nozzle.is_some_and(|now| (now - size).abs() < 1e-6);
                        if nozzle_choice(ui, size, is_on).clicked() && !is_on {
                            change = Some((tool, NozzleChange::Size(size)));
                        }
                    }
                });
                if section.nozzle_flows.len() > 1 {
                    let mut flow =
                        section.nozzle_flows.iter().position(|f| Some(f) == facts.nozzle_flow.as_ref());
                    let names: Vec<String> =
                        section.nozzle_flows.iter().map(|flow| flow_label(flow)).collect();
                    let options: Vec<_> =
                        names.iter().enumerate().map(|(i, name)| (Some(i), name.as_str())).collect();
                    label_color(ui, "Flow", Type::Small, c.ink_2);
                    if segmented(ui, &mut flow, &options, true)
                        && let Some(flow) = flow
                    {
                        change = Some((tool, NozzleChange::Flow(section.nozzle_flows[flow].clone())));
                    }
                }
                let materials =
                    keys::NOZZLE_MATERIAL.id.def().choices.iter().filter(|m| m.value != "undefined");
                let materials: Vec<_> = materials.collect();
                let items: Vec<_> =
                    materials.iter().map(|material| SelectItem::new(material.label)).collect();
                let current =
                    materials.iter().position(|m| Some(m.value) == facts.nozzle_material.as_deref());
                label_color(ui, "Made of", Type::Small, c.ink_2);
                let select = Select::new("What the nozzle is made of", Id::unique(("nozzle-material", tool)));
                if let (_, Some(i)) = select.width(236.0).placeholder("Not known").show(ui, &items, current) {
                    change = Some((tool, NozzleChange::Material(materials[i].value.to_owned())));
                }
            }
            if !self.workspace.is_own_printer() {
                label_color(ui, "Only for this project: the printer came with it.", Type::Small, c.ink_3);
            }
            if let Some((tool, change)) = change {
                match self.workspace.with_nozzle(tool, &change) {
                    Some(installed) => self.workspace.install(installed),
                    None => self.workspace.fail("The printer cannot have such a nozzle."),
                }
            }
        });
        response.on_hover_text(about);
    }

    /// All that is known about the nozzles that are installed.
    fn nozzle_text(&self) -> String {
        let of = |facts: &rslicer_presets::Facts| {
            let size = facts.nozzle.map(|size| format!("{size} mm"));
            let flow = facts.nozzle_flow.as_deref().filter(|flow| *flow != "standard").map(flow_label);
            let choices = keys::NOZZLE_MATERIAL.id.def().choices.iter().filter(|m| m.value != "undefined");
            let material = facts.nozzle_material.as_deref();
            let material = material
                .and_then(|word| choices.clone().find(|m| m.value == word))
                .map(|m| m.label.to_lowercase());
            [size, flow, material].into_iter().flatten().collect::<Vec<_>>().join(", ")
        };
        self.workspace.installed().iter().map(of).collect::<Vec<_>>().join(" and ")
    }

    fn plate_line(&mut self, ui: &mut Ui, width: f32) {
        let (plates, plate) = self.workspace.build_plates();
        if plates.is_empty() {
            return;
        }
        ui.horizontal(|ui| {
            named(ui, "Plate");
            let items: Vec<_> = plates.iter().map(|p| SelectItem::new(plate_label(*p))).collect();
            let current = plates.iter().position(|p| *p == plate);
            let select = Select::new("Build plate", Id::unique("build-plate")).width(width);
            if let (_, Some(i)) = select.placeholder(plate_label(plate)).show(ui, &items, current) {
                self.workspace.choose_build_plate(plates[i]);
            }
        });
    }

    fn filament_lines(&mut self, ui: &mut Ui, rows: &Rows, width: f32) {
        let items = rows.filament_items();
        // Many of them must not push the settings out of the window.
        let list = ScrollArea::vertical().id_salt("filaments").max_height(8.5 * LINE);
        list.show(ui, |ui| {
            for slot in 0..self.workspace.document().filament_count() {
                ui.horizontal(|ui| {
                    named(ui, if slot == 0 { "Filament" } else { "" });
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let shown = rgb(color(self.workspace.document(), slot));
                    let name = format!("Color of filament {}", slot + 1);
                    let picker = swatch(ui, shown, &(slot + 1).to_string(), &name, 28.0);
                    self.color_menu(&picker, slot);
                    let named = self.workspace.named(Scope::Filament, slot);
                    let current = position(&rows.filaments, self.workspace.key(Scope::Filament, slot));
                    let name = if slot == 0 { "Filament".into() } else { format!("Filament {}", slot + 1) };
                    let select = Select::new(&name, Id::unique(("filament", slot)))
                        .width(width - 28.0 - 6.0 - 30.0)
                        .list_width(LONG_LIST)
                        .placeholder(&named.name)
                        .detail(&named.brand);
                    match select.show_starred(ui, &items, current).1 {
                        Some(Pick::Item(i)) => self.workspace.choose_filament(slot, &rows.filaments[i].key),
                        Some(Pick::Star(i)) => self.star(Kind::Filament, &rows.filaments[i]),
                        None => {}
                    }
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if slot == 0 {
                        if icon_button(ui, Icon::Plus, "Add another filament").clicked() {
                            self.workspace.add_filament();
                        }
                    } else if icon_button(ui, Icon::X, "Remove this filament").clicked() {
                        self.workspace.remove_filament(slot);
                    }
                });
                if let Some(origin) = self.workspace.filament_origin(slot) {
                    ui.horizontal(|ui| {
                        ui.add_space(NAMES + 28.0 + 6.0);
                        let ink = colors(ui).ink_3;
                        truncated(ui, &origin, Type::Small, ink).on_hover_text(&origin);
                    });
                }
            }
        });
    }

    fn quality_line(&mut self, ui: &mut Ui, rows: &Rows, width: f32) {
        ui.horizontal(|ui| {
            named(ui, "Quality");
            let items = rows.process_items();
            let named = self.workspace.named(Scope::Print, 0);
            // Of the preset. A change of it is on show below, with what it was.
            let current = position(&rows.processes, self.workspace.key(Scope::Print, 0));
            let height = current.map(|i| rows.processes[i].detail.clone());
            let height =
                height.or(named.layer_height.map(|height| format!("{height:.2} mm"))).unwrap_or_default();
            let select = Select::new("Quality", Id::unique("quality"))
                .width(width)
                .list_width(320.0)
                .placeholder(&named.name)
                .detail(&height);
            match select.show_starred(ui, &items, current).1 {
                Some(Pick::Item(i)) => self.workspace.choose_quality(&rows.processes[i].key),
                Some(Pick::Star(i)) => self.star(Kind::Process, &rows.processes[i]),
                None => {}
            }
        });
    }

    pub(super) fn star(&mut self, kind: Kind, row: &super::pickers::Row) {
        self.workspace.mark_favorite(kind, &row.key, !row.is_favorite);
    }

    fn color_menu(&mut self, picker: &egui::Response, slot: usize) {
        Popup::menu(picker).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(196.0);
            label(ui, "Color", Type::Small);
            ui.add_space(4.0);
            let mut chosen = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (i, color) in FILAMENT_COLORS.into_iter().enumerate() {
                    if swatch(ui, rgb(color), "", &format!("Color {}", i + 1), 28.0).clicked() {
                        chosen = Some((color, true));
                    }
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let mut shown = rgb(color(self.workspace.document(), slot));
                if ui.color_edit_button_srgba(&mut shown).changed() {
                    chosen = Some((bytes(shown), false));
                }
                label(ui, "Any color", Type::Body);
            });
            if let Some((color, close)) = chosen {
                let tag = (!close).then_some(0xC0_10_2E + slot as u64);
                self.workspace.set_color(slot, color, tag);
                if close {
                    ui.close();
                }
            }
        });
    }
}

fn named(ui: &mut Ui, name: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(62.0, 28.0), Sense::hover());
    let ink = colors(ui).ink_2;
    ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, name, Type::Body.font(), ink);
}

fn nozzle_width(ui: &Ui, text: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), Type::Body.font(), colors(ui).ink);
    (galley.size().x + 20.0).ceil()
}

/// What people call the flow type of a nozzle.
pub(super) fn flow_label(flow: &str) -> String {
    match flow {
        "standard" => "Standard".into(),
        "high" => "High flow".into(),
        "extra_high" => "Extra high".into(),
        "e3d_high" => "E3D high flow".into(),
        other => {
            let text = other.replace('_', " ");
            let mut chars = text.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
    }
}

/// A size to choose. The dots have the proportions of the openings.
pub(super) fn nozzle_choice(ui: &mut Ui, size: f64, is_on: bool) -> egui::Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
    let name = format!("{size} mm");
    response.widget_info(|| WidgetInfo::selected(egui::Role::RadioButton, true, is_on, &name));
    let fill = if is_on {
        c.accent_soft
    } else if response.hovered() {
        c.hover
    } else {
        c.raised
    };
    let line = if is_on { c.accent } else { c.outline };
    ui.painter().rect(rect, RADIUS, fill, egui::Stroke::new(1.0, line), StrokeKind::Inside);
    let radius = (size as f32 * 10.0).clamp(1.0, 11.0);
    let ink = if is_on { c.accent } else { c.ink_2 };
    ui.painter().circle_filled(rect.center() - vec2(0.0, 7.0), radius, ink);
    let text = Rect::from_min_max(rect.left_bottom() - vec2(0.0, 18.0), rect.max);
    ui.painter().text(
        text.center(),
        egui::Align2::CENTER_CENTER,
        size.to_string(),
        Type::Small.font(),
        c.ink,
    );
    focus_ring(ui, &response, rect);
    response
}
