//! The menus of the menu bar, for systems that have none.

use egui::Ui;

use super::menu_item;
use crate::state::command::Group;
use crate::state::menus::{self, Entries};
use crate::state::workspace::Workspace;

pub fn show(ui: &mut Ui, workspace: &mut Workspace) {
    for group in Group::ALL {
        ui.menu_button(group.title(), |ui| entries(ui, workspace, &menus::of(group)));
    }
}

/// The rows of a menu.
pub fn entries(ui: &mut Ui, workspace: &mut Workspace, entries: &Entries) {
    for entry in entries {
        match entry {
            Some(command) => _ = menu_item(ui, workspace, *command),
            None => rslicer_ui::menu_divider(ui),
        }
    }
}
