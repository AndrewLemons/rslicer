//! What is printed with, in three lines: the printer, the filaments and the quality. Each opens what there is to choose.

use std::sync::Arc;

use egui::accesskit::Role;
use egui::{Id, Popup, PopupCloseBehavior, Rect, Response, Sense, SetOpenCommand, Ui, WidgetInfo, vec2};
use rslicer_presets::Kind;
use rslicer_ui::theme::{Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Choice, FilamentChip, Icon, MenuItem, Pick, PickList, ScrollArea, Tile, add_button, label_color,
    menu_divider, tiles, truncated,
};

use crate::state::catalogue::Scope;
use crate::state::project::color;
use crate::state::units::layer_height;
use crate::view::pickers::{Row, Rows, position};
use crate::view::{Region, Shell, rgb};

/// More filaments than this are shown as their colors only.
const NAMED: usize = 4;
/// As many lines of filaments are in view. The settings need the rest.
const LINES: f32 = 3.5;

impl Shell {
    /// The lists of what can be chosen, made anew when that changes.
    pub(in crate::view) fn rows(&mut self) -> Arc<Rows> {
        let offers = self.workspace.offers();
        let filaments = 0..self.workspace.document().filament_count();
        let in_use: Vec<_> =
            filaments.filter_map(|slot| self.workspace.key(Scope::Filament, slot).cloned()).collect();
        let is_same = |(old, was): &(_, Vec<_>)| Arc::ptr_eq(old, &offers) && *was == in_use;
        if !self.rows.0.as_ref().is_some_and(is_same) {
            let (maker, model) = self.workspace.maker_and_model();
            let rows = Rows::of(&offers, &self.workspace.presets().libraries, (&maker, &model), &in_use);
            self.rows = (Some((offers, in_use)), rows.into());
        }
        self.rows.1.clone()
    }

    pub(in crate::view) fn star(&mut self, kind: Kind, row: &Row) {
        self.workspace.mark_favorite(kind, &row.key, !row.is_favorite);
    }

    pub(super) fn setup(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = space::M;
        // The settings below are for something else then.
        if self.workspace.print_target().is_override() {
            label_color(ui, "For the whole print", Type::Heading, colors(ui).ink_2);
        }
        self.printer_line(ui);
        if self.workspace.needs_printer() {
            return;
        }
        self.filament_line(ui);
        self.quality_line(ui);
    }

    fn printer_line(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let w = &self.workspace;
        let name = w.name_of_printer().unwrap_or_else(|| "Choose your printer".into());
        let facts = w.printer_facts();
        let origin = w.printer_origin();
        let measure = |text: &str, style: Type| {
            ui.painter().layout_no_wrap(rslicer_ui::line(text).into(), style.font(), c.ink).size().x
        };
        // Both are always there, one below the other if the line is too short for them.
        let room = ui.available_width() - size::ICON - space::M - size::ICON_SMALL / 2.0 - space::L;
        let is_tall = !facts.is_empty()
            && measure(&name, Type::Strong) + space::M + measure(&facts, Type::Small) > room;
        let height = row_height(ui) + if is_tall { Type::Small.line_height() } else { 0.0 };
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
        let rect = rect.expand2(vec2(space::S, 0.0));
        let response = ui.interact(rect, Id::unique("printer"), Sense::click());
        let spoken =
            if facts.is_empty() { format!("Printer: {name}") } else { format!("Printer: {name}, {facts}") };
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
        self.begins(Region::Inspector, response.id);
        let is_open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&response));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_expanded(is_open));
        if response.hovered() || is_open {
            ui.painter().rect_filled(rect, radius::CONTROL, c.hover);
        }
        let inside = rect.shrink2(vec2(space::S, 0.0));
        let icon = inside.left_center() + vec2(size::ICON / 2.0, 0.0);
        Icon::Printer.paint(ui.painter(), icon, size::ICON, c.ink_2);
        let end = inside.right_center() - vec2(size::ICON_SMALL / 2.0, 0.0);
        Icon::ChevronDown.paint(ui.painter(), end, size::ICON_SMALL, c.ink_2);
        let text = inside.with_min_x(inside.left() + size::ICON + space::M).with_max_x(end.x - space::L);
        if is_tall {
            let both = Type::Strong.line_height() + Type::Small.line_height();
            let text = text.shrink2(vec2(0.0, (text.height() - both) / 2.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(text));
            child.spacing_mut().item_spacing.y = 0.0;
            truncated(&mut child, &name, Type::Strong, c.ink);
            truncated(&mut child, &facts, Type::Small, c.ink_2);
        } else {
            let row = egui::Layout::right_to_left(egui::Align::Center);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(text).layout(row));
            child.spacing_mut().item_spacing.x = space::M;
            label_color(&mut child, &facts, Type::Small, c.ink_2);
            let row = egui::Layout::left_to_right(egui::Align::Center);
            child.with_layout(row, |ui| truncated(ui, &name, Type::Strong, c.ink));
        }
        focus_ring(ui, &response, rect);
        give_back(ui, response.id, Popup::default_response_id(&response));
        self.printer_picker(&response);
        if let Some(origin) = origin {
            origin_line(ui, &origin);
        }
    }

    fn filament_line(&mut self, ui: &mut Ui) {
        let w = &self.workspace;
        let count = w.document().filament_count();
        let supplies = w.supplies(&self.printers);
        let names: Vec<String> = (0..count).map(|slot| w.named(Scope::Filament, slot).name).collect();
        let places: Vec<Option<&str>> = (0..count)
            .map(|slot| supplies.get(slot).filter(|supply| supply.is_ready())?.place.as_deref())
            .collect();
        let is_connected = !supplies.is_empty();
        let is_short = count > NAMED;
        let line = row_height(ui) + space::S;
        let gap = if is_short { space::HAIR } else { space::S };
        // Where each goes, and the button after them. One that does not fit begins a new line.
        let room = ui.available_width();
        let measure = |text: &str, style: Type| {
            let font = style.font();
            ui.painter().layout_no_wrap(rslicer_ui::line(text).into(), font, colors(ui).ink).size().x
        };
        let arrange = |is_brief: bool| {
            let mut spots = Vec::new();
            let (mut x, mut y) = (0.0, 0.0);
            for slot in 0..=count {
                let width = if slot == count || is_short {
                    size::TARGET + space::XS
                } else {
                    let place = match (places[slot], is_brief) {
                        (Some(_), true) => 16.0,
                        (Some(place), false) => measure(place, Type::Caption) + 20.0,
                        (None, _) if is_connected => {
                            measure(FilamentChip::NOT_LOADED, Type::Caption) + space::S
                        }
                        (None, _) => 0.0,
                    };
                    (measure(&names[slot], Type::Body) + place + 40.0).min(room)
                };
                if x > 0.0 && x + width > room {
                    (x, y) = (0.0, y + line);
                }
                spots.push((x, y, width));
                x += width + gap;
            }
            spots
        };
        // Rather without the names of the slots than with one more line.
        let height = |spots: &[(f32, f32, f32)]| spots.last().map_or(0.0, |spot| spot.1);
        let (full, brief) = (arrange(false), arrange(true));
        let is_brief = height(&brief) < height(&full);
        let spots = if is_brief { brief } else { full };
        let y = height(&spots);
        let listed = self.workspace.listed_filament();
        let mut wants_more = false;
        let list = ScrollArea::vertical().id_salt("filaments").max_height(LINES * line);
        list.show(ui, |ui| {
            let origin = ui.cursor().min;
            ui.allocate_space(vec2(room, y + line - space::S));
            for (slot, (x, y, width)) in spots.into_iter().enumerate() {
                let place = Rect::from_min_size(origin + vec2(x, y), vec2(width, row_height(ui)));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place).id_salt(slot));
                if slot == count {
                    wants_more = add_button(&mut child, "Add a filament").clicked();
                    continue;
                }
                let id = Id::unique(("filament", slot));
                let shown = rgb(color(self.workspace.document(), slot));
                let popup = id.with("popup");
                let chip = FilamentChip::new(id, shown, slot + 1, &names[slot])
                    .loaded(places[slot])
                    .missing(is_connected && places[slot].is_none())
                    .brief(is_brief)
                    .changed(self.workspace.change_count(Scope::Filament, slot) > 0)
                    .chosen(Popup::is_id_open(ui.ctx(), popup) || listed == Some(slot))
                    .swatch_only(is_short)
                    .show(&mut child);
                give_back(ui, chip.id, popup);
                // Where the settings of one filament are listed, the first click is for those of this one.
                let is_other = listed.is_some_and(|listed| listed != slot);
                if listed.is_some() {
                    ui.ctx().accesskit_node_builder(chip.id, |node| node.set_selected(!is_other));
                }
                if is_other && chip.clicked() {
                    self.workspace.show_scope(Scope::Filament, slot);
                }
                let opens = chip.clicked() && !is_other;
                self.filament_picker(&chip, opens, popup, slot, ui.max_rect().x_range());
            }
        });
        if wants_more {
            self.workspace.add_filament();
        }
        let origins = (0..self.workspace.document().filament_count())
            .filter_map(|slot| Some((slot, self.workspace.filament_origin(slot)?)));
        let origins: Vec<(usize, String)> = origins.collect();
        if let [(slot, origin), rest @ ..] = &origins[..] {
            let text = match rest.len() {
                0 => format!("Filament {}: {origin}", slot + 1),
                more => format!("Filament {}: {origin}, and {more} more", slot + 1),
            };
            origin_line(ui, &text);
        }
    }

    fn quality_line(&mut self, ui: &mut Ui) {
        let shown = self.workspace.quality_tiles();
        let heights: Vec<String> =
            shown.iter().map(|tile| tile.layer_height.map(layer_height).unwrap_or_default()).collect();
        let tips: Vec<String> = shown
            .iter()
            .map(|tile| match (tile.was, tile.is_changed) {
                (Some(was), _) => format!("Changed in this project: was {was:.2} mm"),
                (None, true) => "Settings are changed in this project".to_owned(),
                _ => String::new(),
            })
            .collect();
        let items: Vec<Tile> = shown
            .iter()
            .zip(&heights)
            .zip(&tips)
            .map(|((tile, height), tip)| Tile {
                name: &tile.name,
                caption: height,
                dot: tile.is_changed,
                tip,
            })
            .collect();
        let chosen = shown.iter().position(|tile| tile.is_in_use);
        let top = ui.cursor().min;
        let picked = tiles(ui, Id::unique("quality"), "Quality", &items, chosen, true);
        let place = Rect::from_min_max(top, ui.min_rect().max);
        if let Some(Choice::Item(i)) = picked {
            self.workspace.choose_quality(&shown[i].key);
        }
        let anchor = ui.interact(place, Id::unique("quality-list"), Sense::hover());
        let open = (picked == Some(Choice::More)).then_some(SetOpenCommand::Bool(true));
        let more = Id::unique("quality").with("more");
        give_back(ui, more, Popup::default_response_id(&anchor));
        popover(&anchor, open, "Quality").show(|ui| {
            ui.set_width(place.width().max(PICKER) - space::M);
            let rows = self.rows();
            let current = position(&rows.processes, self.workspace.key(Scope::Print, 0));
            let list = PickList::new(Id::unique("quality-search"), "Find a quality").none("quality", "");
            match list.show(ui, &rows.process_items(), current) {
                Some(Pick::Item(i)) => {
                    self.workspace.choose_quality(&rows.processes[i].key);
                    ui.close();
                }
                Some(Pick::Star(i)) => self.star(Kind::Process, &rows.processes[i]),
                Some(Pick::Make) | None => {}
            }
            menu_divider(ui);
            if MenuItem::new("Quality settings").icon(Icon::SlidersHorizontal).show(ui).clicked() {
                self.workspace.show_scope(Scope::Print, 0);
                ui.close();
            }
        });
    }
}

/// How wide pickers are: enough for names and makers side by side.
pub(super) const PICKER: f32 = 340.0;

/// What opens from a line of the card.
pub(super) fn popover<'a>(anchor: &Response, open: Option<SetOpenCommand>, name: &str) -> Popup<'a> {
    rslicer_ui::menu(anchor)
        .open_memory(open)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .gap(space::XS)
        .accessible_name(name)
}

/// Gives the focus back to what opened a popover, once that is closed and nothing else took it.
pub(super) fn give_back(ui: &Ui, anchor: Id, popup: Id) {
    let was_open = popup.with("was-open");
    let is_open = Popup::is_id_open(ui.ctx(), popup);
    let before = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(was_open), is_open));
    if before && !is_open && ui.memory(|m| m.focused().is_none()) {
        ui.memory_mut(|m| m.request_focus(anchor));
    }
}

/// Says what a preset that came with a file is, in one line.
fn origin_line(ui: &mut Ui, text: &str) {
    ui.scope(|ui| truncated(ui, text, Type::Small, colors(ui).ink_3).on_hover_text(text));
}
