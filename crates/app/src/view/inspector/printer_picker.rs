//! The popover behind the printer: which one, with which nozzle and which build surface.

use egui::accesskit::Role;
use egui::{Id, Popup, Rect, Response, Sense, StrokeKind, Ui, WidgetInfo, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Button, Icon, MenuItem, ScrollArea, Segment, Segments, Select, SelectItem, label, label_color,
    menu_divider, paint_status, section_header, truncated,
};

use super::setup::{PICKER, popover};
use crate::state::catalogue::Scope;
use crate::state::nozzles::NozzleCard;
use crate::state::workspace::{NozzleChange, PrinterEntry, plate_label};
use crate::view::Shell;
use crate::view::images::fit;
use crate::view::top::status_of;

const ROW: f32 = size::TALL_ROW;
/// More of them scroll.
const ROWS: f32 = 4.5;

impl Shell {
    pub(super) fn printer_picker(&mut self, line: &Response) {
        let toggles = line.clicked().then_some(egui::SetOpenCommand::Toggle);
        let is_new = !Popup::is_id_open(&line.ctx, Popup::default_response_id(line));
        popover(line, toggles, "Printer").show(|ui| {
            ui.set_width(PICKER.max(line.rect.width()) - space::M);
            ui.spacing_mut().item_spacing.y = 0.0;
            let entries = self.workspace.printer_entries(&self.printers);
            let entries: Vec<_> = entries.into_iter().filter(|entry| entry.preset.is_some()).collect();
            if !entries.is_empty() {
                inset(ui, |ui| section_header(ui, "Your printers", None, |_| {}));
            }
            let mut chosen = None;
            let list = ScrollArea::vertical().id_salt("printers").max_height(ROWS * ROW);
            list.show(ui, |ui| {
                for entry in &entries {
                    let response = self.printer_choice(ui, entry);
                    if is_new && entry.is_in_use {
                        response.request_focus();
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                    if response.clicked() {
                        chosen = entry.preset.clone();
                    }
                }
            });
            if let Some(key) = chosen {
                self.workspace.choose_printer(&key);
            }
            if !self.workspace.needs_printer() {
                inset(ui, |ui| self.nozzles(ui));
                inset(ui, |ui| self.build_surface(ui));
            }
            menu_divider(ui);
            let has_printer = self.workspace.key(Scope::Printer, 0).is_some();
            if has_printer
                && MenuItem::new("Printer settings").icon(Icon::SlidersHorizontal).show(ui).clicked()
            {
                self.workspace.show_scope(Scope::Printer, 0);
                ui.close();
            }
            if MenuItem::new("Add a printer…").icon(Icon::Plus).show(ui).clicked() {
                self.workspace.begin_adding();
                ui.close();
            }
        });
    }

    /// Picture, name, what is known about it, and how it is doing.
    fn printer_choice(&mut self, ui: &mut Ui, entry: &PrinterEntry) -> Response {
        const PICTURE: f32 = 36.0;
        let c = colors(ui);
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW));
        let response = ui.interact(rect, Id::unique(("choose-printer", &entry.id)), Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, entry.is_in_use, &entry.name));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(&*entry.text));
        if response.hovered() {
            ui.painter().rect_filled(rect, radius::CONTROL, c.hover);
        }
        let inside = rect.shrink2(vec2(space::M, 0.0));
        let picture =
            Rect::from_center_size(inside.left_center() + vec2(PICTURE / 2.0, 0.0), vec2(PICTURE, PICTURE));
        let shelf = &self.workspace.shelf;
        let model = entry.picture.as_ref().and_then(|key| shelf.models().get(key));
        let texture = model.and_then(|model| self.settings.images.of(ui.ctx(), &shelf.libraries, model));
        if ui.visuals().dark_mode {
            // Most printers are black.
            ui.painter().rect_filled(picture, radius::CONTROL, c.ink_2);
        }
        match texture {
            Some(texture) => {
                fit(ui, texture, picture.shrink(if ui.visuals().dark_mode { space::XS } else { 0.0 }))
            }
            None => Icon::Printer.paint(ui.painter(), picture.center(), size::TARGET, c.ink_3),
        }
        let mut end = inside.right();
        if entry.is_in_use {
            Icon::Check.paint(
                ui.painter(),
                inside.right_center() - vec2(size::ICON / 2.0, 0.0),
                size::ICON,
                c.accent,
            );
            end -= size::ICON + space::M;
        }
        let text = Rect::from_min_max(
            egui::pos2(picture.right() + space::L, rect.center().y - 18.0),
            egui::pos2(end, rect.center().y + 18.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(text));
        child.spacing_mut().item_spacing.y = 0.0;
        truncated(&mut child, &entry.name, Type::Strong, c.ink);
        child.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            let (sign, _) = ui.allocate_exact_size(vec2(size::ICON_SMALL, size::ICON), Sense::hover());
            paint_status(ui, sign.center(), status_of(entry));
            truncated(ui, &entry.text, Type::Small, c.ink_2);
        });
        focus_ring(ui, &response, rect);
        response
    }

    fn nozzles(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let mut change = None;
        for card in self.workspace.nozzle_cards() {
            section_header(ui, &card.title, None, |_| {});
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::S, space::S);
                for &(size, is_on) in &card.sizes {
                    if nozzle_choice(ui, size, is_on).clicked() && !is_on {
                        change = Some((card.tool, NozzleChange::Size(size)));
                    }
                }
            });
            ui.add_space(space::S);
            change = nozzle_kind(ui, &card).or(change);
        }
        if !self.workspace.is_own_printer() {
            ui.add_space(space::XS);
            label_color(ui, "Only for this project: the printer came with it.", Type::Small, c.ink_3);
        }
        if let Some((tool, change)) = change {
            self.workspace.change_nozzle(tool, &change);
        }
    }

    fn build_surface(&mut self, ui: &mut Ui) {
        let (surfaces, surface) = self.workspace.build_plates();
        if surfaces.is_empty() {
            return;
        }
        ui.add_space(space::S);
        let items: Vec<_> = surfaces.iter().map(|one| SelectItem::new(plate_label(*one))).collect();
        let current = surfaces.iter().position(|one| *one == surface);
        labeled(ui, "Build surface", |ui, width| {
            let select = Select::new("Build surface", Id::unique("build-surface")).width(width);
            if let (_, Some(i)) = select.placeholder(plate_label(surface)).show(ui, &items, current) {
                self.workspace.choose_build_plate(surfaces[i]);
            }
        });
    }
}

fn inset<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let margin = egui::Margin::symmetric(space::M as i8, 0);
    egui::Frame::new().inner_margin(margin).show(ui, add).inner
}

/// A line with a name and a control of the width that it is given.
fn labeled(ui: &mut Ui, name: &str, control: impl FnOnce(&mut Ui, f32)) {
    const NAME: f32 = 92.0;
    let size = egui::vec2(ui.available_width(), row_height(ui));
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let place = ui.cursor().left();
        label(ui, name, Type::Body);
        ui.add_space(NAME - (ui.cursor().left() - place));
        control(ui, ui.available_width());
    });
}

/// What kind of nozzle it is, apart from its size.
fn nozzle_kind(ui: &mut Ui, card: &NozzleCard) -> Option<(usize, NozzleChange)> {
    let mut change = None;
    if !card.flows.is_empty() {
        let now = card.flows.iter().position(|flow| flow.is_on);
        let items: Vec<_> = card.flows.iter().map(|flow| Segment::new(&flow.label)).collect();
        labeled(ui, "Flow", |ui, width| {
            let segments =
                Segments::new(Id::unique(("nozzle-flow", card.tool)), "Flow of the nozzle", &items);
            if let Some(flow) = segments.width(width).show(ui, now) {
                change = Some((card.tool, NozzleChange::Flow(card.flows[flow].value.clone())));
            }
        });
        ui.add_space(space::S);
    }
    let current = card.materials.iter().position(|material| material.is_on);
    // What nobody has said is a question, not a value.
    let asked = Id::unique(("nozzle-material-asked", card.tool));
    if current.is_none() && !ui.data(|d| d.get_temp(asked)).unwrap_or(false) {
        // Its text begins where the other texts do.
        let (_, line) = ui.allocate_space(vec2(ui.available_width(), size::TARGET));
        let row = egui::Layout::left_to_right(egui::Align::Center);
        let place = line.with_min_x(line.left() - space::M);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(row));
        if child.add(Button::link("Say what the nozzle is made of").compact()).clicked() {
            ui.data_mut(|d| d.insert_temp(asked, true));
        }
        return change;
    }
    let items: Vec<_> = card.materials.iter().map(|material| SelectItem::new(&material.label)).collect();
    labeled(ui, "Made of", |ui, width| {
        let id = Id::unique(("nozzle-material", card.tool));
        let select = Select::new("What the nozzle is made of", id).width(width);
        if let (_, Some(i)) = select.placeholder("Choose…").show(ui, &items, current) {
            change = Some((card.tool, NozzleChange::Material(card.materials[i].value.clone())));
        }
    });
    change
}

/// A size to choose. The dots have the proportions of the openings.
pub(in crate::view) fn nozzle_choice(ui: &mut Ui, nozzle: f64, is_on: bool) -> Response {
    let c = colors(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(size::CAPSULE + space::M, size::CAPSULE), Sense::click());
    let name = format!("{nozzle} mm");
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, is_on, &name));
    let fill = match (is_on, response.hovered()) {
        (true, _) => c.accent_soft,
        (_, true) => c.press,
        _ => c.sunken,
    };
    let line = if is_on { egui::Stroke::new(1.5, c.accent) } else { egui::Stroke::new(1.0, c.edge) };
    ui.painter().rect(rect, radius::CONTROL, fill, line, StrokeKind::Inside);
    let ink = if is_on { c.accent } else { c.ink_2 };
    let dot = (nozzle as f32 * 9.0).clamp(1.0, 10.0);
    ui.painter().circle_filled(rect.center() - vec2(0.0, space::M), dot, ink);
    let style = if is_on { Type::Heading } else { Type::Small };
    let at = rect.center_bottom() - vec2(0.0, 10.0);
    ui.painter().text(at, egui::Align2::CENTER_CENTER, &name, style.font(), c.ink);
    focus_ring(ui, &response, rect);
    response
}
