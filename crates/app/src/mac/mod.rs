//! The macOS menu bar and system settings.

mod delegate;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use muda::accelerator::Accelerator;
use muda::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSColor, NSColorSpace, NSWindowButton, NSWindowStyleMask, NSWorkspace};
use objc2_foundation::{NSDateFormatter, NSLocale, NSString};
use rslicer_model::PlateId;

use crate::state::command::{Command, Group, Shortcuts};
use crate::state::customizing::SystemTaste;
use crate::state::menus::{self, Choice, Entries, Entry, List, Offer};
use crate::state::units::Clock;
use crate::state::workspace::{Moment, Selection};
use crate::view::Shell;

pub use delegate::{accept_files, take_files, wants_quit};

pub struct MenuBar {
    // Dropping the menu would empty the menu bar.
    _menu: Menu,
    items: Vec<(Command, CheckMenuItem, bool)>,
    /// Menus whose rows depend on the project, with what is in them.
    lists: Vec<(List, Submenu, Vec<Offer>)>,
    /// What they depend on, as of the last look.
    listed_at: Option<Seen>,
    chosen: Receiver<MenuId>,
    quits: Receiver<()>,
    /// The keys of the menu are off.
    is_held: bool,
}

/// The system's own item would end the application at once.
const QUIT: &str = "quit";
const QUIT_KEYS: &str = "CmdOrCtrl+Q";

/// Keys that text fields need. The menu would take them away, so it does not show them.
fn edits_text(command: Command) -> bool {
    use Command::*;
    matches!(command, Undo | Redo | Copy | Paste | SelectAll)
}

fn accelerator(shortcuts: &Shortcuts, command: Command) -> Option<Accelerator> {
    let keys = shortcuts.keys(command);
    // Single letters would fire while typing.
    if edits_text(command) || !keys.starts_with("cmd+") {
        return None;
    }
    keys.replace("cmd", "CmdOrCtrl").parse().ok()
}

/// What was chosen in the menu bar.
#[derive(Clone, PartialEq, Debug)]
pub enum Chosen {
    Command(Command),
    Offer(Choice),
}

/// What the rows of the lists depend on.
#[derive(PartialEq)]
struct Seen {
    moment: Moment,
    selection: Selection,
    plate: PlateId,
    recent: Vec<PathBuf>,
    is_asking: bool,
}

/// Before the place of a list and that of a row in it, where commands have their id.
const LIST: &str = "list:";

/// Of the menu of the application.
fn is_elsewhere(command: Command) -> bool {
    matches!(command, Command::Preferences | Command::Quit)
}

fn fill(
    menu: &Submenu,
    entries: &Entries,
    item: &impl Fn(Command) -> CheckMenuItem,
    items: &mut Vec<(Command, CheckMenuItem, bool)>,
    lists: &mut Vec<(List, Submenu, Vec<Offer>)>,
) -> muda::Result<()> {
    let is_here = |entry: &&Entry| !matches!(entry, Entry::Command(command) if is_elsewhere(*command));
    let entries: Vec<_> = entries.iter().filter(is_here).collect();
    for (at, entry) in entries.iter().enumerate() {
        match entry {
            // Rows that are added below a heading are told apart by a line here.
            Entry::Heading(_) if at == 0 => {}
            Entry::Heading(_) => menu.append(&PredefinedMenuItem::separator())?,
            Entry::Command(command) | Entry::Add(command) => {
                let item = item(*command);
                if matches!(entry, Entry::Add(_)) {
                    item.set_text(command.short_title());
                }
                menu.append(&item)?;
                items.push((*command, item, true));
            }
            // What came after it may be in the menu of the application.
            Entry::Line if at + 1 == entries.len() => {}
            Entry::Line => menu.append(&PredefinedMenuItem::separator())?,
            Entry::Menu(title, _, inner) => {
                let submenu = Submenu::new(title, true);
                fill(&submenu, inner, item, items, lists)?;
                menu.append(&submenu)?;
            }
            Entry::List(list) => {
                let submenu = Submenu::new(list.title(), false);
                menu.append(&submenu)?;
                lists.push((*list, submenu, Vec::new()));
            }
        }
    }
    Ok(())
}

impl MenuBar {
    /// Must be called on the main thread, after the window exists.
    pub fn install(shortcuts: &Shortcuts, ctx: &egui::Context) -> muda::Result<Self> {
        let (sender, chosen) = channel();
        let (quit, quits) = channel();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id() == QUIT {
                _ = quit.send(());
            } else {
                _ = sender.send(event.id().clone());
            }
            // The menu is there without the window.
            delegate::show_window();
            ctx.request_repaint();
        })));
        let item = |command: Command| {
            // Without a mark, these look like all others.
            CheckMenuItem::with_id(
                command.id(),
                command.title(),
                true,
                false,
                accelerator(shortcuts, command),
            )
        };
        let mut items = Vec::new();
        let menu = Menu::new();
        let app = Submenu::new("rslicer", true);
        let preferences = item(Command::Preferences);
        app.append_items(&[
            &PredefinedMenuItem::about(None, None),
            &PredefinedMenuItem::separator(),
            &preferences,
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::services(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id(QUIT, "Quit rslicer", true, QUIT_KEYS.parse().ok()),
        ])?;
        items.push((Command::Preferences, preferences, true));
        menu.append(&app)?;
        let mut lists = Vec::new();
        for group in Group::ALL {
            let submenu = Submenu::new(group.title(), true);
            if group == Group::Window {
                submenu.append_items(&[
                    &PredefinedMenuItem::minimize(None),
                    &PredefinedMenuItem::fullscreen(None),
                ])?;
            } else {
                fill(&submenu, &menus::of(group), &item, &mut items, &mut lists)?;
            }
            menu.append(&submenu)?;
        }
        menu.init_for_nsapp();
        Ok(Self { _menu: menu, items, lists, listed_at: None, chosen, quits, is_held: false })
    }

    /// What was chosen since the last call.
    pub fn poll(&self) -> Vec<Chosen> {
        let ids: Vec<MenuId> = self.chosen.try_iter().collect();
        let meaning = |id: &MenuId| {
            if let Some(command) = Command::from_id(id.as_ref()) {
                return Some(Chosen::Command(command));
            }
            let (list, row) = id.as_ref().split_once(LIST)?.1.split_once('.')?;
            let (_, _, offers) = self.lists.get(list.parse::<usize>().ok()?)?;
            Some(Chosen::Offer(offers.get(row.parse::<usize>().ok()?)?.choice.clone()))
        };
        ids.iter().filter_map(meaning).collect()
    }

    /// Whether quitting was chosen since the last call.
    pub fn wants_quit(&self) -> bool {
        self.quits.try_iter().count() > 0
    }

    /// Grays out what cannot be done, and marks what is on.
    pub fn update(&mut self, shell: &Shell) {
        let is_asking = shell.workspace.is_asking();
        for (command, item, enabled) in &mut self.items {
            let can = !is_asking && shell.workspace.can(*command);
            if can != *enabled {
                item.set_enabled(can);
                *enabled = can;
            }
            // The system changes the mark itself when an item is chosen.
            let is_on = command.is_switch() && shell.workspace.is_on(*command);
            if is_on != item.is_checked() {
                item.set_checked(is_on);
            }
        }
        let w = &shell.workspace;
        let seen = Seen {
            moment: w.moment(),
            selection: w.selection.clone(),
            plate: w.plate(),
            recent: w.prefs.recent.clone(),
            is_asking,
        };
        if self.listed_at.as_ref() == Some(&seen) {
            return;
        }
        for (index, (list, submenu, known)) in self.lists.iter_mut().enumerate() {
            let offers = if is_asking { Vec::new() } else { w.offers_of(*list) };
            if offers == *known {
                continue;
            }
            while submenu.remove_at(0).is_some() {}
            submenu.set_enabled(!offers.is_empty());
            for (row, offer) in offers.iter().enumerate() {
                let id = format!("{LIST}{index}.{row}");
                let is_on = offer.is_on == Some(true);
                // Without a mark for what is chosen, the system leaves no room for one either.
                let added = submenu.append(&CheckMenuItem::with_id(id, &offer.text, true, is_on, None));
                if let Err(error) = added {
                    tracing::warn!(%error, "could not fill a menu");
                }
            }
            *known = offers;
        }
        self.listed_at = Some(seen);
    }

    /// Lets go of all keys for as long as `hold` is true, or a new shortcut could not be told from the command that has it.
    pub fn hold_shortcuts(&mut self, hold: bool, shortcuts: &Shortcuts) {
        if hold == self.is_held {
            return;
        }
        self.is_held = hold;
        if hold {
            for (_, item, _) in &self.items {
                _ = item.set_accelerator(None::<Accelerator>);
            }
        } else {
            self.rebind(shortcuts);
        }
    }

    pub fn rebind(&self, shortcuts: &Shortcuts) {
        for (command, item, _) in &self.items {
            if let Err(error) = item.set_accelerator(accelerator(shortcuts, *command)) {
                tracing::warn!(%error, command = command.id(), "could not change the menu shortcut");
            }
        }
    }
}

pub fn taste() -> SystemTaste {
    let workspace = NSWorkspace::sharedWorkspace();
    let accent = NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace());
    let byte = |part: f64| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
    SystemTaste {
        accent: accent.map(|c| [c.redComponent(), c.greenComponent(), c.blueComponent()].map(byte)),
        increases_contrast: workspace.accessibilityDisplayShouldIncreaseContrast(),
        reduces_motion: workspace.accessibilityDisplayShouldReduceMotion(),
        reduces_transparency: workspace.accessibilityDisplayShouldReduceTransparency(),
        clock: clock(),
    }
}

/// The language decides it, unless the user chose otherwise in the settings of the system. Only the format of a time tells
/// what came out.
fn clock() -> Clock {
    let hours = NSString::from_str("j");
    let format =
        NSDateFormatter::dateFormatFromTemplate_options_locale(&hours, 0, Some(&NSLocale::currentLocale()));
    let is_halved = format.is_some_and(|format| format.to_string().contains('a'));
    if is_halved { Clock::Hours12 } else { Clock::Hours24 }
}

/// Moves the window buttons into the capsule at the left of the top row: `right` points from where the system puts them,
/// their middle `center` points below the edge of the window. Cheap enough for every frame, which it takes: the system puts them back whenever the window is resized.
pub fn place_window_buttons(right: f64, center: f64) {
    let Some(main) = MainThreadMarker::new() else { return };
    for window in NSApplication::sharedApplication(main).windows() {
        let Some(close) = window.standardWindowButton(NSWindowButton::CloseButton) else { continue };
        // SAFETY: the views belong to `window`, which is alive, and views may be used on the main thread.
        let bar = unsafe { close.superview().and_then(|view| view.superview()) };
        let Some(bar) = bar else { continue };
        let button = close.frame();
        // The buttons keep their distance to the bottom of the title bar, so its height decides where they are.
        let height = center + button.size.height / 2.0 + button.origin.y;
        let mut frame = bar.frame();
        if window.styleMask().contains(NSWindowStyleMask::FullScreen)
            || ((frame.size.height - height).abs() < 0.5 && (frame.origin.x - right).abs() < 0.5)
        {
            continue;
        }
        frame.size.height = height;
        frame.origin.x = right;
        frame.origin.y = window.frame().size.height - height;
        bar.setFrame(frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_shortcuts_are_understood() {
        let shortcuts = Shortcuts::new(Default::default());
        for &command in Command::ALL {
            let wanted = shortcuts.keys(command).starts_with("cmd+") && !edits_text(command);
            assert_eq!(accelerator(&shortcuts, command).is_some(), wanted, "{}", command.id());
        }
        assert!(QUIT_KEYS.parse::<Accelerator>().is_ok());
        assert_eq!(Command::from_id(QUIT), Some(Command::Quit));
    }
}
