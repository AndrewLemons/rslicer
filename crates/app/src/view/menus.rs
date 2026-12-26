//! Draws the menus that `state::menus` lists.

use egui::{ScrollArea, Ui};
use rslicer_ui::theme::space;
use rslicer_ui::{Icon, MenuItem, menu_divider, menu_heading};

use crate::state::command::{Command, Group};
use crate::state::loaded::Supply;
use crate::state::menus::{self, Choice, Entries, Entry, List};
use crate::state::workspace::Workspace;
use crate::view::rgb;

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
    let has_icons = menus::has_icons(entries);
    let icon = |icon| has_icons.then_some(icon);
    for entry in entries {
        match entry {
            Entry::Command(command) => row(ui, workspace, *command, &workspace.title_of(*command), has_icons),
            Entry::Add(command) => row(ui, workspace, *command, &command.short_title(), has_icons),
            Entry::Line => menu_divider(ui),
            Entry::Heading(text) => menu_heading(ui, text),
            Entry::Menu(title, sign, inner) => {
                let item = MenuItem::new(title).maybe_icon(icon(*sign));
                item.menu(ui, |ui| self::entries(ui, workspace, inner));
            }
            Entry::List(list) => self::list(ui, workspace, *list, icon(list.icon())),
        }
    }
}

fn row(ui: &mut Ui, workspace: &mut Workspace, command: Command, title: &str, has_icons: bool) {
    let keys = workspace.shortcuts.keys(command).to_owned();
    let mut item = MenuItem::new(title).shortcut(&keys).maybe_icon(has_icons.then_some(command.icon()));
    if command.is_switch() {
        item = item.checked(workspace.is_on(command));
    }
    if ui.add_enabled_ui(workspace.can(command), |ui| item.show(ui)).inner.clicked() {
        workspace.run(command);
        ui.close();
    }
}

/// The filaments of the project, to choose one from: the same wherever it is asked for. `current` has the check mark, and
/// `supplies` say where the printer has each.
pub fn filaments(
    ui: &mut Ui,
    workspace: &Workspace,
    supplies: &[Supply],
    current: Option<usize>,
) -> Option<usize> {
    let mut chosen = None;
    let colors = workspace.filament_colors();
    for (slot, (name, color)) in workspace.filament_names().iter().zip(colors).enumerate() {
        let place = supplies.iter().find(|one| one.slot == slot).map(Supply::text).unwrap_or_default();
        let item = MenuItem::new(name).swatch(rgb(color), slot + 1).detail(&place);
        if item.checked(current == Some(slot)).show(ui).clicked() {
            chosen = Some(slot);
            ui.close();
        }
    }
    chosen
}

fn list(ui: &mut Ui, workspace: &mut Workspace, list: List, icon: Option<Icon>) {
    let offers = workspace.offers_of(list);
    ui.add_enabled_ui(!offers.is_empty(), |ui| {
        MenuItem::new(list.title()).maybe_icon(icon).menu(ui, |ui| {
            if list == List::Filaments {
                let current = offers.iter().position(|one| one.is_on == Some(true));
                if let Some(slot) = filaments(ui, workspace, &[], current) {
                    workspace.choose(Choice::Filament(slot));
                }
                return;
            }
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
