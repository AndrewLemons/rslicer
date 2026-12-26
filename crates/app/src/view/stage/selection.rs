//! What stands at the objects themselves: the bar with what is likely next, and marks where something is wrong.

use egui::{Align2, Id, Pos2, Rect, Response, Sense, Ui, Vec2, pos2, vec2};
use glam::Vec3;
use rslicer_render::Aabb;
use rslicer_ui::theme::{Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Button, FilamentChip, Icon, MenuItem, context_bar, divider, icon_button, label, paint_swatch,
};

use crate::state::at_hand::{ALIGNMENTS, AtHand};
use crate::state::command::Command;
use crate::state::menus::{Choice, List};
use crate::state::workspace::Tool;
use crate::view::shell::Slot;
use crate::view::{Layout, Shell, menus, rgb, severity_look, tip};

/// Of a problem mark.
const MARK: f32 = 22.0;

impl Shell {
    /// Whether the scene is being moved, so that what stands at the objects would only be in the way.
    fn is_moving(&self) -> bool {
        self.viewport.drag.is_some()
            || self.viewport.box_from.is_some()
            || self.viewport.is_turning
            || self.viewport.view.motion.is_flying()
    }

    /// The bar above the selected objects.
    pub(super) fn selection_bar(&mut self, ui: &mut Ui, layout: &Layout) {
        if self.is_moving() {
            return;
        }
        let Some(at_hand) = self.workspace.at_hand() else { return };
        // Those of whole objects, also for a part: the bar would hide what is around it.
        let w = &self.workspace;
        let copies = w.selected().filter_map(|id| w.document().instance(id));
        let bounds = copies.fold(Aabb::EMPTY, |all, (_, copy)| all.union(w.world_bounds(copy)));
        let Some(seen) = self.seen(&bounds) else { return };
        let id = Id::unique("selection bar");
        let size: Vec2 = ui.data(|d| d.get_temp(id)).unwrap_or(vec2(260.0, 36.0));
        let foot = self.strip.map_or(layout.strip().at.y, |strip| strip.top() - space::GAP);
        let room = layout.stage.with_max_y(foot);
        // A mark of a problem stands where the bar would.
        let marks = self.workspace.problem_marks();
        let is_marked = marks.iter().any(|mark| self.workspace.selection.copies.contains(&mark.copy));
        let lift = if is_marked { MARK + space::M } else { 0.0 };
        let slot = Slot {
            pivot: Align2::LEFT_TOP,
            at: beside(seen, size, room, lift),
            most: vec2(room.width(), size.y),
            backdrop: layout.backdrop,
        };
        slot.float(ui, id, |ui| context_bar(ui, |ui| self.selection_actions(ui, &at_hand)));
    }

    fn selection_actions(&mut self, ui: &mut Ui, at_hand: &AtHand) {
        if !at_hand.title.is_empty() {
            ui.add_space(space::M);
            label(ui, &at_hand.title, Type::Strong);
            divider(ui, 20.0);
        }
        if at_hand.can_change_kind {
            let button = ui.add(Button::quiet("Use as").trailing(Icon::ChevronDown));
            self.offers(&button, List::PartKinds);
        }
        for command in &at_hand.commands {
            let text = match command {
                Command::PlaceOnFace => "Lay flat",
                Command::EditLettering => "Edit",
                Command::OwnSettings => "Settings",
                Command::Arrange => "Arrange",
                command => command.title(),
            };
            let button = ui.add(Button::quiet(text).icon(command.icon()));
            if button.on_hover_text(tip(ui, &self.workspace, *command)).clicked() {
                self.workspace.run(*command);
            }
        }
        if at_hand.can_align {
            let button = ui.add(Button::quiet("Align").trailing(Icon::ChevronDown));
            rslicer_ui::menu(&button).gap(space::M).show(|ui| {
                for (axis, edge, text) in ALIGNMENTS {
                    if MenuItem::new(text).show(ui).clicked() {
                        self.workspace.align(axis, edge);
                        ui.close();
                    }
                }
            });
        }
        if let Some(slot) = at_hand.filament {
            self.filament_button(ui, slot);
        }
        divider(ui, 20.0);
        let more = icon_button(ui, Icon::Ellipsis, "More for the selection");
        rslicer_ui::menu(&more).gap(space::M).show(|ui| {
            let entries = self.workspace.object_menu();
            menus::entries(ui, &mut self.workspace, &entries);
        });
    }

    fn offers(&mut self, button: &Response, list: List) {
        rslicer_ui::menu(button).gap(space::M).show(|ui| {
            for offer in self.workspace.offers_of(list) {
                let item = MenuItem::new(&offer.text);
                let item = if let Some(is_on) = offer.is_on { item.checked(is_on) } else { item };
                if item.show(ui).clicked() {
                    self.workspace.choose(offer.choice);
                    ui.close();
                }
            }
        });
    }

    /// The filament of the selection, by its color. `None` if there are several.
    fn filament_button(&mut self, ui: &mut Ui, slot: Option<usize>) {
        let c = colors(ui);
        let (rect, button) = ui.allocate_exact_size(vec2(44.0, row_height(ui)), Sense::click());
        let name = "Filament of the selection";
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        if button.hovered() {
            ui.painter().rect_filled(rect, radius::CONTROL, c.hover);
        }
        let spot =
            Rect::from_center_size(rect.left_center() + vec2(space::XL, 0.0), Vec2::splat(size::SWATCH));
        let filaments = self.workspace.filament_colors();
        match slot.and_then(|slot| Some((slot, *filaments.get(slot)?))) {
            Some((slot, color)) => paint_swatch(ui, spot, rgb(color), &(slot + 1).to_string()),
            None => Icon::Spool.paint(ui.painter(), spot.center(), size::ICON, c.ink_2),
        }
        let arrow = rect.right_center() - vec2(10.0, 0.0);
        Icon::ChevronDown.paint(ui.painter(), arrow, size::ICON_SMALL, c.ink_2);
        focus_ring(ui, &button, rect);
        let button = button.on_hover_text(name);
        rslicer_ui::menu(&button).gap(space::M).show(|ui| {
            ui.set_width(220.0);
            for (index, (name, color)) in self.workspace.filament_names().iter().zip(&filaments).enumerate() {
                let id = Id::unique(("filament of the selection", index));
                let chip = FilamentChip::new(id, rgb(*color), index + 1, name).chosen(slot == Some(index));
                if chip.show(ui).clicked() {
                    self.workspace.choose(Choice::Filament(index));
                    ui.close();
                }
            }
        });
    }

    /// What a box in the world covers on the screen. `None` if some of it is behind the camera.
    fn seen(&self, bounds: &Aabb) -> Option<Rect> {
        if bounds.is_empty() {
            return None;
        }
        let corner = |i: usize| {
            let pick = |axis: usize| if i >> axis & 1 == 0 { bounds.min[axis] } else { bounds.max[axis] };
            Vec3::new(pick(0), pick(1), pick(2))
        };
        let points: Option<Vec<Pos2>> = (0..8).map(|i| self.project(corner(i))).collect();
        Some(Rect::from_points(&points?))
    }

    /// Marks at objects that something is wrong with. A click selects the object and tells what.
    pub(super) fn problem_marks(&mut self, ui: &mut Ui, layout: &Layout) {
        // Most tools have something of their own there.
        let is_free = matches!(self.workspace.tool, Tool::Select | Tool::Arrange | Tool::Orient);
        if self.is_moving() || !is_free {
            return;
        }
        let c = colors(ui);
        let mut opened = None;
        for mark in self.workspace.problem_marks() {
            let Some(at) = self.project(mark.at) else { continue };
            let rect = Rect::from_center_size(at - vec2(0.0, MARK / 2.0 + space::M), Vec2::splat(MARK));
            if !layout.stage.contains_rect(rect) {
                continue;
            }
            let target = rect.expand((size::TARGET - MARK).max(0.0) / 2.0);
            let response = ui.interact(target, Id::unique(("problem mark", mark.copy)), Sense::click());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &mark.text));
            let (icon, ink, _) = severity_look(c, mark.severity);
            ui.painter().add(c.resting.as_shape(rect, radius::CONTROL));
            let rim = egui::Stroke::new(if response.hovered() { 1.5 } else { 1.0 }, ink);
            ui.painter().rect(rect, radius::CONTROL, c.raised, rim, egui::StrokeKind::Inside);
            icon.paint(ui.painter(), rect.center(), size::ICON_SMALL, ink);
            focus_ring(ui, &response, rect);
            if response.on_hover_text(&mark.text).clicked() {
                opened = Some(mark.copy);
            }
        }
        if let Some(copy) = opened {
            self.workspace.open_mark(copy);
        }
    }
}

/// Where a bar of this size goes: above what it is about, or below if there is no room, and always inside `room`.
fn beside(about: Rect, size: Vec2, room: Rect, lift: f32) -> Pos2 {
    let above = about.top() - space::L - lift - size.y;
    let below = about.bottom() + space::L;
    let y = if above >= room.top() || below + size.y > room.bottom() { above } else { below };
    let last = (room.max - size).max(room.min);
    pos2(about.center().x - size.x / 2.0, y).clamp(room.min, last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_is_above_and_flips_below() {
        let room = Rect::from_min_max(pos2(100.0, 60.0), pos2(900.0, 700.0));
        let size = vec2(200.0, 36.0);
        let at = |top: f32, bottom: f32| {
            beside(Rect::from_min_max(pos2(450.0, top), pos2(550.0, bottom)), size, room, 0.0)
        };
        assert_eq!(at(300.0, 400.0), pos2(400.0, 252.0));
        assert_eq!(at(70.0, 400.0), pos2(400.0, 412.0));
        assert_eq!(at(-50.0, 2000.0).y, 60.0, "as high as it goes over something that fills the view");
        let edge = Rect::from_min_max(pos2(80.0, 300.0), pos2(120.0, 400.0));
        assert_eq!(beside(edge, size, room, 0.0).x, 100.0);
    }
}
