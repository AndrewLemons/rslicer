//! Draws the menus that `state::menus` lists.

use egui::{ScrollArea, Ui};
use rslicer_ui::theme::space;
use rslicer_ui::{MenuItem, menu_divider};

use super::menu_item;
use crate::state::command::{Command, Group};
use crate::state::menus::{self, Entries, Entry, List};
use crate::state::workspace::Workspace;

/// Everything in the menu bar, for systems that have none.
pub fn show(ui: &mut Ui, workspace: &mut Workspace) {
    for group in Group::ALL {
        MenuItem::new(group.title()).menu(ui, |ui| entries(ui, workspace, &menus::of(group)));
    }
}

/// The rows of a menu. Where the window is too low for them, they scroll.
pub fn entries(ui: &mut Ui, workspace: &mut Workspace, entries: &Entries) {
    let room = ui.ctx().content_rect().height() - 2.0 * space::XXL;
    let scroll = ScrollArea::vertical().max_height(room).min_scrolled_height(room);
    scroll.show(ui, |ui| rows(ui, workspace, entries));
}

fn rows(ui: &mut Ui, workspace: &mut Workspace, entries: &Entries) {
    for entry in entries {
        match entry {
            Entry::Command(command) if command.is_switch() => switch(ui, workspace, *command),
            Entry::Command(command) => _ = menu_item(ui, workspace, *command),
            Entry::Line => menu_divider(ui),
            Entry::Menu(title, inner) => {
                MenuItem::new(title).indented().menu(ui, |ui| self::entries(ui, workspace, inner));
            }
            Entry::List(list) => self::list(ui, workspace, *list),
        }
    }
}

fn switch(ui: &mut Ui, workspace: &mut Workspace, command: Command) {
    let keys = workspace.shortcuts.keys(command).to_owned();
    let item = MenuItem::new(command.title()).checked(workspace.is_on(command)).shortcut(&keys);
    if ui.add_enabled_ui(workspace.can(command), |ui| item.show(ui)).inner.clicked() {
        workspace.run(command);
        ui.close();
    }
}

fn list(ui: &mut Ui, workspace: &mut Workspace, list: List) {
    let offers = workspace.offers_of(list);
    ui.add_enabled_ui(!offers.is_empty(), |ui| {
        MenuItem::new(list.title()).icon(list.icon()).menu(ui, |ui| {
            for offer in offers {
                let mut item = MenuItem::new(&offer.text);
                if let Some(is_on) = offer.is_on {
                    item = item.checked(is_on);
                }
                if item.show(ui).clicked() {
                    workspace.choose(offer.choice);
                    ui.close();
                }
            }
        })
    });
}
