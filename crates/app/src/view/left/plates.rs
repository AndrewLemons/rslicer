//! The plates of the project, as pictures in a row.

use egui::{DragAndDrop, EventFilter, Id, Key, Modifiers, Order, Rect, Sense, Stroke, Ui, vec2};
use rslicer_model::PlateId;
use rslicer_ui::theme::{Type, colors, size, space};
use rslicer_ui::{Icon, NAME_INSET, PlateCard, PlateMark, ScrollArea, icon_button, name_field};

use super::header;
use crate::state::command::Command;
use crate::state::menus::plate_menu;
use crate::state::tree::{Held, PlateNews, Renamed};
use crate::state::workspace::Request;
use crate::view::{Shell, menus, tip};

const GAP: f32 = space::M;
/// The least width of a card. As many as fit stand side by side, but never fewer than two.
const LEAST: f32 = 100.0;
/// How much of the next card shows that there is one.
const PEEK: f32 = 0.35;

/// How wide a card is, so that `count` of them fill `room` or run out of it visibly.
fn card_width(room: f32, count: usize) -> f32 {
    let columns = ((room + GAP) / (LEAST + GAP)).floor().max(2.0);
    if count as f32 <= columns {
        return ((room - (columns - 1.0) * GAP) / columns).floor();
    }
    let whole = if columns > 2.0 { columns - 1.0 } else { columns };
    ((room - whole * GAP) / (whole + PEEK)).floor()
}

fn card_id(plate: PlateId) -> Id {
    Id::unique(("plate", plate))
}

impl Shell {
    pub(super) fn plates(&mut self, ui: &mut Ui) {
        let document = self.workspace.document().clone();
        let count = document.plates.len();
        let counted = (count > 2).then(|| count.to_string());
        let (scroll, room) = (Id::unique("plates"), ui.available_width());
        let width = card_width(room, count);
        // As it was in the last frame.
        let offset = self.left.plates_offset;
        let most = count as f32 * (width + GAP) - GAP - room;
        header(ui, "Plates", counted.as_deref(), |ui| {
            let name = tip(ui, &self.workspace, Command::NewPlate);
            let add = icon_button(ui, Icon::Plus, &name);
            if add.clicked() {
                self.workspace.run(Command::NewPlate);
            }
            if add.dnd_hover_payload::<Held>().is_some_and(|held| matches!(&*held, Held::Copies(_))) {
                ui.painter().rect_stroke(
                    add.rect,
                    rslicer_ui::theme::radius::CONTROL,
                    Stroke::new(2.0, colors(ui).accent),
                    egui::StrokeKind::Inside,
                );
            }
            if let Some(held) = add.dnd_release_payload::<Held>()
                && matches!(&*held, Held::Copies(_))
            {
                self.workspace.move_to_new_plate();
            }
            if most <= 1.0 {
                return;
            }
            for (icon, name, is_there, by) in [
                (Icon::ChevronRight, "More plates", offset < most - 1.0, 1.0),
                (Icon::ChevronLeft, "Earlier plates", offset > 1.0, -1.0),
            ] {
                if ui.add_enabled_ui(is_there, |ui| icon_button(ui, icon, name)).inner.clicked() {
                    self.left.plates_to = Some((offset + by * (room - width / 2.0)).clamp(0.0, most));
                }
            }
        });
        ui.add_space(space::HAIR);
        self.plate_keys(ui);
        let row = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), PlateCard::height(width)));
        let shown = self.workspace.plate();
        let is_other = self.left.shown_plate.replace(shown) != Some(shown);
        let mut focused = false;
        let bar = egui::scroll_area::ScrollBarVisibility::AlwaysHidden;
        let mut area = ScrollArea::horizontal().id_salt(scroll).scroll_bar_visibility(bar);
        if let Some(to) = self.left.plates_to.take() {
            area = area.horizontal_scroll_offset(to);
        }
        let output = area.auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            ui.horizontal(|ui| {
                for (index, plate) in document.plates.iter().enumerate() {
                    focused |= self.plate_card(ui, plate.id, index, width);
                    if is_other && plate.id == shown {
                        let card = Rect::from_min_size(
                            row.min + vec2(index as f32 * (width + GAP), 0.0),
                            vec2(width, row.height()),
                        );
                        let offset = ui.min_rect().left() - row.left();
                        ui.scroll_to_rect(card.translate(vec2(offset, 0.0)).expand(space::XL), None);
                    }
                }
            });
            // What is dragged to an edge moves the row along.
            let held = DragAndDrop::has_payload_of_type::<Held>(ui.ctx());
            if let Some(at) = ui.input(|i| i.pointer.hover_pos()).filter(|at| held && row.contains(*at)) {
                const EDGE: f32 = 28.0;
                let into = (EDGE - (at.x - row.left())).max(0.0) - (EDGE - (row.right() - at.x)).max(0.0);
                if into != 0.0 {
                    ui.scroll_with_delta(vec2(into * 0.4, 0.0));
                    ui.ctx().request_repaint();
                }
            }
        });
        self.workspace.tree.is_on_plates = focused;
        self.left.plates_offset = output.state.clamped_offset().x;
        ui.add_space(space::HAIR);
    }

    /// The arrows go to the plates beside the one that has the focus.
    fn plate_keys(&mut self, ui: &Ui) {
        let shown = self.workspace.plate();
        let id = card_id(shown);
        if !ui.memory(|m| m.has_focus(id)) {
            return;
        }
        let filter = EventFilter { horizontal_arrows: true, ..EventFilter::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        let count = |key| ui.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key)) as isize;
        let by = count(Key::ArrowRight) - count(Key::ArrowLeft);
        if let Some(plate) = self.workspace.plate_beside(shown, by).filter(|_| by != 0) {
            self.workspace.set_plate(plate);
            ui.memory_mut(|m| m.request_focus(card_id(plate)));
        }
    }

    /// Returns whether it has the focus.
    fn plate_card(&mut self, ui: &mut Ui, id: PlateId, index: usize, width: f32) -> bool {
        let name = self.workspace.document().plate_name(id);
        let mark = match self.workspace.plate_news(id) {
            PlateNews::Idle | PlateNews::Stale => PlateMark::None,
            // The primary button says how far the one on show is.
            PlateNews::Slicing(_) if self.workspace.plate() == id => PlateMark::None,
            PlateNews::Slicing(part) => PlateMark::Busy(part.unwrap_or(0.0)),
            PlateNews::Sliced => PlateMark::Done,
            PlateNews::Warning => PlateMark::Warning,
            PlateNews::Blocked => PlateMark::Blocked,
        };
        let is_renamed =
            self.workspace.tree.renaming.as_ref().is_some_and(|renaming| renaming.what == Renamed::Plate(id));
        let place = Rect::from_min_size(ui.cursor().min, vec2(width, PlateCard::height(width)));
        let held = DragAndDrop::payload::<Held>(ui.ctx());
        let is_target = ui.rect_contains_pointer(place)
            && held.is_some_and(|held| match &*held {
                Held::Copies(copies) => !copies.is_empty() && self.workspace.plate() != id,
                Held::Plate(plate) => *plate != id,
            });
        let response = PlateCard::new(card_id(id), if is_renamed { "" } else { &name })
            .image(self.viewport.thumbnail(ui, &self.workspace, id))
            .chosen(self.workspace.plate() == id)
            .target(is_target)
            .mark(mark)
            .show(ui, width);
        if is_renamed {
            let field = place.with_min_y(place.bottom() - size::TARGET).expand2(vec2(NAME_INSET, 0.0));
            self.name_field(ui, "Name of the plate", field, Type::Heading);
            return false;
        }
        if response.clicked() || response.secondary_clicked() {
            // Its keys are about the plate now, not about what is on it.
            self.workspace.set_plate(id);
            self.workspace.run(Command::Deselect);
            response.request_focus();
        }
        if response.double_clicked() {
            let is_name =
                response.interact_pointer_pos().is_some_and(|at| at.y > place.bottom() - PlateCard::NAME);
            if is_name {
                self.workspace.begin_renaming(Renamed::Plate(id));
            } else {
                self.workspace.requests.push(Request::Frame(self.workspace.plate_bounds(id)));
            }
        }
        if response.drag_started() {
            response.dnd_set_drag_payload(Held::Plate(id));
        }
        if response.dragged() {
            ghost(ui, Icon::Plate, &name);
        }
        if let Some(held) = response.dnd_release_payload::<Held>() {
            match &*held {
                Held::Copies(_) => self.workspace.move_to_plate(id),
                Held::Plate(plate) => self.workspace.put_plate(*plate, index),
            }
        }
        rslicer_ui::context_menu(&response).show(|ui| menus::entries(ui, &mut self.workspace, &plate_menu()));
        let has_focus = response.has_focus();
        let is_locked = self.workspace.document().plate(id).is_some_and(|plate| plate.locked);
        let lock = if is_locked { " · Locked" } else { "" };
        response.on_hover_text(format!("{name} · {}{lock}", self.workspace.plate_news_text(id)));
        has_focus
    }

    /// The field for a new name, in place of the old one.
    pub(super) fn name_field(&mut self, ui: &mut Ui, about: &str, place: Rect, style: Type) {
        let Some(renaming) = &mut self.workspace.tree.renaming else { return };
        let field = Id::unique("renaming");
        let response = name_field(ui, field, about, &mut renaming.text, place, style);
        if std::mem::take(&mut renaming.is_new) {
            response.request_focus();
            let end = egui::text::CCursor::new(renaming.text.chars().count());
            let all = egui::text::CCursorRange::two(egui::text::CCursor::default(), end);
            let mut state = egui::TextEdit::load_state(ui.ctx(), field).unwrap_or_default();
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), field);
        } else if response.lost_focus() {
            let is_kept = !ui.input(|i| i.key_pressed(Key::Escape));
            self.workspace.end_renaming(is_kept);
        }
    }
}

/// What is dragged, beside the pointer.
pub(super) fn ghost(ui: &Ui, icon: Icon, text: &str) {
    let Some(at) = ui.input(|i| i.pointer.latest_pos()) else { return };
    let ctx = ui.ctx();
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    egui::Area::new(Id::unique("dragged"))
        .order(Order::Tooltip)
        .interactable(false)
        .fixed_pos(at + vec2(space::L, space::XS))
        .show(ctx, |ui| {
            rslicer_ui::Surface::popover().margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_max_width(220.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::S;
                    let (rect, _) = ui.allocate_exact_size(vec2(size::ICON, size::ICON), Sense::hover());
                    icon.paint(ui.painter(), rect.center(), size::ICON, colors(ui).ink_2);
                    rslicer_ui::truncated(ui, text, Type::Body, colors(ui).ink);
                });
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plates_fill_the_row_or_show_that_there_are_more() {
        for room in [176.0, 224.0, 336.0] {
            let fits = |count: usize| {
                let width = card_width(room, count);
                assert!(width >= 64.0, "{width}");
                count as f32 * (width + GAP) - GAP - room
            };
            assert!((-3.0..=0.0).contains(&fits(2)) || room > 300.0);
            // The last one in view is cut in two.
            let over = fits(6);
            assert!(over > 0.0);
            let width = card_width(room, 6);
            let part = (room % (width + GAP)) / width;
            assert!((0.2..0.8).contains(&part), "{room}: {part}");
        }
    }
}
