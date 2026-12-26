//! The macOS menu bar and system settings.

mod delegate;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use muda::accelerator::Accelerator;
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSColor, NSColorSpace, NSWindowButton, NSWindowStyleMask, NSWorkspace};

use crate::state::command::{Command, Group, Shortcuts};
use crate::state::customizing::SystemTaste;
use crate::state::menus;
use crate::view::Shell;

pub use delegate::{accept_files, take_files, wants_quit};

pub struct MenuBar {
    // Dropping the menu would empty the menu bar.
    _menu: Menu,
    items: Vec<(Command, MenuItem, bool)>,
    chosen: Receiver<Command>,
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

impl MenuBar {
    /// Must be called on the main thread, after the window exists.
    pub fn install(shortcuts: &Shortcuts, ctx: &egui::Context) -> muda::Result<Self> {
        let (sender, chosen) = channel();
        let (quit, quits) = channel();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some(command) = Command::from_id(event.id().as_ref()) {
                _ = sender.send(command);
            } else if event.id() == QUIT {
                _ = quit.send(());
            } else {
                return;
            }
            // The menu is there without the window.
            delegate::show_window();
            ctx.request_repaint();
        })));
        let item = |command: Command| {
            MenuItem::with_id(command.id(), command.title(), true, accelerator(shortcuts, command))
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
        for group in Group::ALL {
            if group == Group::Help {
                let window = Submenu::new("Window", true);
                window.append_items(&[
                    &PredefinedMenuItem::minimize(None),
                    &PredefinedMenuItem::fullscreen(None),
                ])?;
                menu.append(&window)?;
            }
            let submenu = Submenu::new(group.title(), true);
            for entry in menus::of(group) {
                match entry {
                    Some(Command::Preferences) => {}
                    Some(command) => {
                        let item = item(command);
                        submenu.append(&item)?;
                        items.push((command, item, true));
                    }
                    None => submenu.append(&PredefinedMenuItem::separator())?,
                }
            }
            menu.append(&submenu)?;
        }
        menu.init_for_nsapp();
        Ok(Self { _menu: menu, items, chosen, quits, is_held: false })
    }

    /// Commands chosen since the last call.
    pub fn poll(&self) -> Vec<Command> {
        self.chosen.try_iter().collect()
    }

    /// Whether quitting was chosen since the last call.
    pub fn wants_quit(&self) -> bool {
        self.quits.try_iter().count() > 0
    }

    /// Greys out what cannot be done.
    pub fn update(&mut self, shell: &Shell) {
        let is_asking = shell.workspace.is_asking();
        for (command, item, enabled) in &mut self.items {
            let can = !is_asking && shell.workspace.can(*command);
            if can != *enabled {
                item.set_enabled(can);
                *enabled = can;
            }
        }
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
    }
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
        assert!(Command::from_id(QUIT).is_none());
    }
}
