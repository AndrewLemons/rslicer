//! The tools at the bottom of the plate, in the user's order.

use egui::{Id, Popup, RectAlign, Response, Ui};
use rslicer_ui::theme::{size, space};
use rslicer_ui::{DockButton, Icon, MenuItem, Surface, divider, menu_divider};

use super::{Layout, Region, Shell, menu_item, menus};
use crate::engine::Shape;
use crate::state::command::Command;
use crate::state::customizing::{DockItem, DockState};
use crate::state::menus::adding;
use crate::state::workspace::{HELPERS, kind_label};

const SPACING: f32 = space::HAIR;
/// See [`divider`].
const DIVIDER: f32 = 9.0;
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
        let surface = if is_compact { Surface::bar() } else { Surface::capsule() };
        let surface = surface.margin(space::XS as i8);
        slot.show(ui, Id::unique("dock"), surface, |ui| {
            ui.spacing_mut().item_spacing.x = SPACING;
            for (index, item) in items[..shown].iter().enumerate() {
                if index > 0 && items[index - 1].is_apart(*item) {
                    divider(ui, size::TARGET);
                }
                self.dock_item(ui, *item, is_compact);
            }
            if !rest.is_empty() {
                self.more_tools(ui, &rest, is_compact);
            }
        });
    }

    fn dock_item(&mut self, ui: &mut Ui, item: DockItem, is_compact: bool) {
        let DockState { is_on, can } = self.workspace.dock_state(item);
        let keys = match item {
            DockItem::Tool(command) => self.workspace.shortcuts.keys(command).to_owned(),
            _ => String::new(),
        };
        let has_menu = !item.menu().is_empty();
        let button = DockButton::new(item.icon(), item.label()).chosen(is_on).menu(has_menu);
        let button = button.compact(is_compact).shortcut(&keys);
        let response = ui.add_enabled_ui(can, |ui| button.show(ui)).inner;
        if can && self.regions[Region::Dock as usize].is_none() {
            self.begins(Region::Dock, response.id);
        }
        match item {
            DockItem::Tool(command) => {
                if response.clicked() {
                    self.workspace.run(command);
                }
            }
            menu => above(&response, |ui| self.dock_menu(ui, menu)),
        }
    }

    fn dock_menu(&mut self, ui: &mut Ui, item: DockItem) {
        if item != DockItem::Add {
            for command in item.menu() {
                self.tool_row(ui, *command);
            }
            return;
        }
        menus::entries(ui, &mut self.workspace, &adding());
        let Some(object) = self.workspace.selected_objects().first().copied() else { return };
        menu_divider(ui);
        for kind in HELPERS {
            let name = format!("Add {}", kind_label(kind).to_lowercase());
            if MenuItem::new(&name).icon(Icon::SquareDashed).show(ui).clicked() {
                self.workspace.add_part(object, kind, Shape::Cube);
                ui.close();
            }
        }
    }

    fn more_tools(&mut self, ui: &mut Ui, rest: &[DockItem], is_compact: bool) {
        // The section view is not a tool, and shows that it is on beside the dock.
        let is_tool = |item: &&DockItem| **item != DockItem::Tool(Command::Section);
        let is_on = rest.iter().filter(is_tool).any(|item| self.workspace.dock_state(*item).is_on);
        let button = DockButton::new(Icon::Ellipsis, MORE).chosen(is_on).menu(true).compact(is_compact);
        let response = button.show(ui);
        above(&response, |ui| {
            for (index, item) in rest.iter().enumerate() {
                if index > 0 && rest[index - 1].is_apart(*item) {
                    menu_divider(ui);
                }
                match item {
                    DockItem::Tool(command) => self.tool_row(ui, *command),
                    menu => _ = ui.menu_button(menu.label(), |ui| self.dock_menu(ui, *menu)),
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
fn above(button: &Response, content: impl FnOnce(&mut Ui)) {
    Popup::menu(button).align(RectAlign::TOP).gap(space::M).show(content);
}
