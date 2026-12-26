//! The menu tree, shared by the native menu bar and the menu button.

use egui::Ui;

use super::menu_item;
use crate::state::command::{Command, Group};
use crate::state::workspace::Workspace;

/// Commands of a menu in order; `None` is a separator.
pub fn items(group: Group) -> Vec<Option<Command>> {
    use Command::*;
    // A separator goes before each of these.
    const BREAKS: &[Command] = &[
        Save,
        Preferences,
        Copy,
        SelectAll,
        Palette,
        LeftPanel,
        Frame,
        ViewDefault,
        Overhangs,
        Arrange,
        MirrorX,
        Split,
        AddCube,
        NewPlate,
        Print,
        Calibrate,
    ];
    let mut result = Vec::new();
    for &command in Command::ALL.iter().filter(|c| c.group() == group) {
        if BREAKS.contains(&command) && !result.is_empty() {
            result.push(None);
        }
        result.push(Some(command));
    }
    result
}

/// All menus, for systems without a menu bar.
pub fn show(ui: &mut Ui, workspace: &mut Workspace) {
    for group in Group::ALL {
        ui.menu_button(group.title(), |ui| show_group(ui, workspace, group));
    }
}

fn show_group(ui: &mut Ui, workspace: &mut Workspace, group: Group) {
    ui.spacing_mut().item_spacing.y = 0.0;
    for item in items(group) {
        match item {
            Some(command) => {
                menu_item(ui, workspace, command);
            }
            None => {
                ui.separator();
            }
        }
    }
}
