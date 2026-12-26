//! The tools at the bottom of the plate, in the user's order.

use egui::{CursorIcon, Id, Rect, RectAlign, Response, Sense, Stroke, StrokeKind, Ui};
use rslicer_ui::theme::{colors, radius, size, space};
use rslicer_ui::{DIVIDER, DockButton, Icon, MenuItem, Surface, divider, menu_divider};

use super::{Layout, Region, Shell, menu_item, menus};
use crate::state::command::Command;
use crate::state::customizing::{Dock, DockItem, DockState};
use crate::state::preferences::PreferencesPage;
use crate::state::stage::{Sheet, Surface as Place};

const SPACING: f32 = space::HAIR;
/// See [`divider`].
const MORE: &str = "More";

/// The dock with as many of its tools as there is room for, and what has to go under *More* besides.
fn fitting(ui: &Ui, items: &[DockItem], is_compact: bool, room: f32) -> usize {
    (0..=items.len()).rev().find(|count| width(ui, &items[..*count], is_compact) <= room).unwrap_or(0)
}

fn width(ui: &Ui, items: &[DockItem], is_compact: bool) -> f32 {
    let button = |item: &DockItem| {
        let has_menu = !item.menu().is_empty();
        DockButton::new(item.icon(), item.label()).menu(has_menu).compact(is_compact).size(ui).x + SPACING
    };
    let lines = items.windows(2).filter(|pair| pair[0].is_apart(pair[1])).count();
    let more = DockButton::new(Icon::Ellipsis, MORE).menu(true).compact(is_compact).size(ui).x;
    items.iter().map(button).sum::<f32>() + lines as f32 * (DIVIDER + SPACING) + more + 2.0 * space::XS
}

impl Shell {
    /// How wide the dock would be with everything in it.
    pub(super) fn dock_width(&self, ui: &Ui, is_compact: bool) -> f32 {
        let items: Vec<_> = self.workspace.prefs.dock.items().collect();
        width(ui, &items, is_compact).ceil()
    }

    pub(super) fn dock(&mut self, ui: &mut Ui, layout: &Layout) {
        let slot = layout.dock();
        if slot.at.y - slot.most.y > layout.window.bottom() {
            return;
        }
        let is_compact = layout.is_dock_compact;
        let items: Vec<_> = self.workspace.prefs.dock.items().collect();
        let shown = fitting(ui, &items, is_compact, slot.most.x);
        let rest: Vec<_> = items[shown..].iter().copied().chain(self.workspace.prefs.dock.more()).collect();
        // Icons alone need less than what a capsule has room for.
        let surface = if is_compact { Surface::bar() } else { Surface::capsule() }.named("Tools");
        let surface = surface.margin(egui::Margin::symmetric(space::XS as i8, space::HAIR as i8));
        slot.show(ui, Id::unique("dock"), surface, |ui| {
            ui.spacing_mut().item_spacing.x = SPACING;
            let mut places = Vec::with_capacity(shown);
            for (index, item) in items[..shown].iter().enumerate() {
                if index > 0 && items[index - 1].is_apart(*item) {
                    divider(ui, size::TARGET);
                }
                places.push(self.dock_item(ui, *item, is_compact));
            }
            self.sort_dock(ui, &items[..shown], &places);
            if !rest.is_empty() {
                self.more_tools(ui, &rest, is_compact);
            }
        });
    }

    fn dock_item(&mut self, ui: &mut Ui, item: DockItem, is_compact: bool) -> Rect {
        let DockState { is_on, can } = self.workspace.dock_state(item);
        let keys = match item {
            DockItem::Tool(command) => self.workspace.shortcuts.keys(command).to_owned(),
            _ => String::new(),
        };
        let has_menu = !item.menu().is_empty();
        let button = DockButton::new(item.icon(), item.label()).chosen(is_on).menu(has_menu);
        let button = button.compact(is_compact).shortcut(&keys);
        let response = ui.add_enabled_ui(can, |ui| button.show(ui)).inner;
        let rect = response.rect;
        self.dock_item_menu(ui, item, rect);
        if self.viewport.moved_tool.is_some() {
            // The click that ends it is not one on the tool.
            return rect;
        }
        if can && self.regions[Region::Dock as usize].is_none() {
            self.begins(Region::Dock, response.id);
        }
        match item {
            DockItem::Tool(command) => {
                if response.clicked() {
                    self.workspace.run(command);
                }
            }
            menu => above(&response, RectAlign::TOP, |ui| self.dock_menu(ui, menu)),
        }
        rect
    }

    /// What can be done with the place of a tool, after a click with the other button. Also for one that cannot be used now.
    fn dock_item_menu(&mut self, ui: &Ui, item: DockItem, rect: Rect) {
        let place = ui.interact(rect, Id::unique(("place in the dock", item)), Sense::HOVER);
        // A tool that cannot be used senses no clicks, and one that can keeps the others for itself.
        let is_asked = place.contains_pointer() && ui.input(|i| i.pointer.secondary_clicked());
        let open = is_asked.then_some(egui::SetOpenCommand::Bool(true));
        rslicer_ui::context_menu(&place).open_memory(open).show(|ui| {
            if MenuItem::new("Remove from dock").icon(Icon::X).show(ui).clicked() {
                self.workspace.prefs.dock.toggle(item);
                ui.close();
            }
            menu_divider(ui);
            if MenuItem::new("Customize…").icon(Icon::SlidersHorizontal).show(ui).clicked() {
                self.workspace.preferences.page = PreferencesPage::Dock;
                self.workspace.show(Place::Sheet(Sheet::Preferences));
                ui.close();
            }
        });
    }

    /// Tools are put into another order by dragging them, with the command key or after a long press: clicks stay clicks.
    fn sort_dock(&mut self, ui: &Ui, items: &[DockItem], places: &[Rect]) {
        const LONG: f64 = 0.45;
        const STILL: f32 = 5.0;
        let (is_down, from, now, since, is_command) = ui.input(|i| {
            let p = &i.pointer;
            (p.primary_down(), p.press_origin(), p.latest_pos(), p.press_start_time(), i.modifiers.command)
        });
        let (Some(from), Some(now), true) = (from, now, is_down) else {
            self.viewport.moved_tool = None;
            return;
        };
        let Some(item) = self.viewport.moved_tool else {
            let taken = places.iter().position(|place| place.contains(from));
            let Some(taken) = taken.filter(|_| !egui::Popup::is_any_open(ui.ctx())) else { return };
            let held = since.map_or(0.0, |since| ui.input(|i| i.time) - since);
            let has_moved = from.distance(now) > STILL;
            if is_command && has_moved || held >= LONG && !has_moved {
                self.viewport.moved_tool = Some(items[taken]);
                ui.ctx().request_repaint();
            } else if !has_moved {
                ui.ctx().request_repaint_after_secs((LONG - held).max(0.0) as f32);
            }
            return;
        };
        let Some(at) = items.iter().position(|one| *one == item) else { return };
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        let line = Stroke::new(1.5, colors(ui).accent);
        ui.painter().rect_stroke(places[at], radius::CONTROL, line, StrokeKind::Inside);
        let middles: Vec<f32> = places.iter().map(|place| place.center().x).collect();
        let to = Dock::place_at(&middles, at, now.x);
        if to != at {
            self.workspace.prefs.dock.put(item, to);
            ui.ctx().request_repaint();
        }
    }

    fn dock_menu(&mut self, ui: &mut Ui, item: DockItem) {
        if item != DockItem::Add {
            for command in item.menu() {
                self.tool_row(ui, *command);
            }
            return;
        }
        let entries = self.workspace.adding();
        menus::entries(ui, &mut self.workspace, &entries);
    }

    fn more_tools(&mut self, ui: &mut Ui, rest: &[DockItem], is_compact: bool) {
        let is_on = rest.iter().any(|item| self.workspace.dock_state(*item).is_on);
        let button = DockButton::new(Icon::Ellipsis, MORE).chosen(is_on).menu(true).compact(is_compact);
        let response = button.show(ui);
        above(&response, RectAlign::TOP_END, |ui| {
            for (index, item) in rest.iter().enumerate() {
                if index > 0 && rest[index - 1].is_apart(*item) {
                    menu_divider(ui);
                }
                match item {
                    DockItem::Tool(command) => self.tool_row(ui, *command),
                    menu => {
                        let row = MenuItem::new(menu.label()).icon(menu.icon());
                        row.menu(ui, |ui| self.dock_menu(ui, *menu));
                    }
                }
            }
        });
    }

    /// A tool in a menu. A check mark tells which one is in use.
    fn tool_row(&mut self, ui: &mut Ui, command: Command) {
        if !self.workspace.is_on(command) {
            menu_item(ui, &mut self.workspace, command);
            return;
        }
        let keys = self.workspace.shortcuts.keys(command).to_owned();
        if MenuItem::new(command.title()).checked(true).shortcut(&keys).show(ui).clicked() {
            self.workspace.run(command);
            ui.close();
        }
    }
}

/// A menu that opens upwards.
fn above(button: &Response, align: RectAlign, content: impl FnOnce(&mut Ui)) {
    rslicer_ui::menu(button).align(align).gap(space::M).show(content);
}
