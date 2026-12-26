//! The primary button: always the next thing to do, on the way from a model to a print.

use rslicer_ui::Icon;

use super::command::Command;
use super::stage::{InspectorPage, Surface};
use super::workspace::{Workspace, counted};
use crate::engine::{Problem, Severity};
use crate::jobs::Progress;

/// What a click does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press {
    Run(Command),
    /// Shows what keeps the plate from being sliced.
    Fix,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MenuEntry {
    pub command: Command,
    /// For what is on or off.
    pub is_on: Option<bool>,
}

impl MenuEntry {
    fn new(command: Command) -> Self {
        Self { command, is_on: None }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Primary {
    pub label: String,
    pub icon: Icon,
    pub press: Press,
    /// Why it cannot be pressed.
    pub obstacle: Option<&'static str>,
    /// While slicing, which a press then cancels.
    pub progress: Option<Progress>,
    /// Without entries there is no menu.
    pub menu: Vec<MenuEntry>,
}

impl Primary {
    fn new(label: impl Into<String>, icon: Icon, press: Press, menu: Vec<MenuEntry>) -> Self {
        Self { label: label.into(), icon, press, obstacle: None, progress: None, menu }
    }

    pub fn is_enabled(&self) -> bool {
        self.obstacle.is_none()
    }

    /// The command whose shortcut does the same.
    pub fn command(&self) -> Option<Command> {
        match self.press {
            Press::Run(command) => Some(command),
            Press::Fix => None,
        }
    }
}

impl Workspace {
    pub fn primary(&self) -> Primary {
        let entries = |commands: &[Command]| commands.iter().copied().map(MenuEntry::new).collect::<Vec<_>>();
        let print = Press::Run(Command::Print);
        if self.is_viewing() {
            return Primary::new("Print", Icon::Printer, print, Vec::new());
        }
        let plate = self.plate();
        let slice = Primary::new("Slice plate", Icon::Layers, Press::Run(Command::Slice), Vec::new());
        if let Some(progress) = self.slicing_progress(plate) {
            let cancel = Press::Run(Command::StopSlicing);
            let label = match progress.fraction {
                Some(fraction) => format!("Slicing {:.0}%", fraction * 100.0),
                None => "Slicing".into(),
            };
            return Primary {
                progress: Some(progress),
                ..Primary::new(label, Icon::Layers, cancel, Vec::new())
            };
        }
        if !self.has_printable(plate) {
            let is_empty = self.document().on_plate(plate).next().is_none();
            let why = if is_empty {
                "Add something to print first"
            } else {
                "Everything on this plate is set to be skipped"
            };
            return Primary { obstacle: Some(why), ..slice };
        }
        if self.is_sliced(plate) {
            return if self.prefs.connections.is_empty() {
                let press = Press::Run(Command::ExportGcode);
                let menu = entries(&[Command::AddPrinter]);
                Primary::new("Export G-code…", Icon::Download, press, menu)
            } else {
                let menu = entries(&[Command::ExportGcode, Command::SendFile]);
                Primary::new("Print", Icon::Printer, print, menu)
            };
        }
        let count = self.obstacles().count();
        if count > 0 {
            let menu = entries(&[Command::SliceAnyway]);
            let menu = if self.can(Command::SliceAnyway) { menu } else { Vec::new() };
            let label = format!("Fix {}", counted(count, "problem"));
            return Primary::new(label, Icon::TriangleAlert, Press::Fix, menu);
        }
        let mut menu = Vec::new();
        if self.document().plates.len() > 1 {
            menu.push(MenuEntry::new(Command::SliceAll));
        }
        menu.push(MenuEntry { command: Command::AutoSlice, is_on: Some(self.prefs.auto_slice) });
        Primary { menu, ..slice }
    }

    /// What keeps the plate from being sliced.
    fn obstacles(&self) -> impl Iterator<Item = &Problem> {
        self.problems(self.plate()).filter(|problem| problem.severity == Severity::Error)
    }

    pub fn press_primary(&mut self) {
        let primary = self.primary();
        if !primary.is_enabled() {
            return;
        }
        match primary.press {
            Press::Run(command) => self.run(command),
            Press::Fix => {
                let only = self.obstacles().next().cloned().filter(|_| self.obstacles().count() == 1);
                self.show(Surface::Page(InspectorPage::Problems));
                if let Some(object) = only.and_then(|only| only.object) {
                    self.look_at(&[object]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rslicer_device::PrinterConfig;

    use super::*;
    use crate::state::settings_list::Target;
    use crate::state::workspace::tests::{settle, workspace};

    fn commands(primary: &Primary) -> Vec<Command> {
        primary.menu.iter().map(|entry| entry.command).collect()
    }

    #[test]
    fn an_empty_plate_says_why_there_is_nothing_to_slice() {
        let mut w = workspace();
        let primary = w.primary();
        assert_eq!(
            (&*primary.label, primary.obstacle),
            ("Slice plate", Some("Add something to print first"))
        );
        assert!(!primary.is_enabled() && primary.menu.is_empty());
        w.press_primary();
        assert!(w.is_idle());
        w.run(Command::AddCube);
        w.run(Command::TogglePrintable);
        assert_eq!(w.primary().obstacle, Some("Everything on this plate is set to be skipped"));
    }

    #[test]
    fn it_leads_from_a_model_to_its_gcode() {
        let mut w = workspace();
        w.run(Command::AddCube);
        settle(&mut w);
        let primary = w.primary();
        assert_eq!((&*primary.label, primary.is_enabled()), ("Slice plate", true));
        assert_eq!(primary.menu, [MenuEntry { command: Command::AutoSlice, is_on: Some(false) }]);
        w.run(Command::NewPlate);
        w.run(Command::PreviousPlate);
        w.run(Command::AutoSlice);
        let menu = w.primary().menu;
        assert_eq!(menu[0].command, Command::SliceAll, "there are several");
        assert_eq!(menu[1].is_on, Some(true));
        w.run(Command::AutoSlice);

        w.press_primary();
        let primary = w.primary();
        assert!(primary.progress.is_some() && primary.menu.is_empty(), "{primary:?}");
        assert!(primary.label.starts_with("Slicing"), "{primary:?}");
        assert_eq!(primary.command(), Some(Command::StopSlicing));
        w.press_primary();
        settle(&mut w);
        assert_eq!(w.primary().label, "Slice plate", "canceled");

        w.press_primary();
        settle(&mut w);
        let primary = w.primary();
        assert_eq!((&*primary.label, commands(&primary)), ("Export G-code…", vec![Command::AddPrinter]));
        w.prefs.connections.push(PrinterConfig { id: "p1s".into(), ..PrinterConfig::default() });
        let primary = w.primary();
        assert_eq!((&*primary.label, primary.command()), ("Print", Some(Command::Print)));
        assert_eq!(commands(&primary), [Command::ExportGcode, Command::SendFile]);
        w.press_primary();
        assert_eq!(*w.stage().page(), InspectorPage::Send);

        w.set_setting(&Target::Print, "wall.loops", Some("4"), None);
        assert_eq!(w.primary().label, "Slice plate", "out of date");
    }

    #[test]
    fn problems_come_first_and_can_be_passed_only_where_that_works() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::AddCube);
        let copies: Vec<_> = w.document().objects.iter().flat_map(|o| &o.instances).map(|c| c.id).collect();
        let put = |w: &mut Workspace, x: [f64; 2]| {
            w.edit("Move", None, |d| {
                for (id, x) in copies.iter().zip(x) {
                    d.edit_instances(&[*id], |_, copy| {
                        (copy.transform.translation.x, copy.transform.translation.y) = (x, 100.0)
                    });
                }
            });
            settle(w);
        };
        put(&mut w, [100.0, 105.0]);
        let primary = w.primary();
        assert_eq!((&*primary.label, primary.press), ("Fix 1 problem", Press::Fix));
        assert_eq!(commands(&primary), [Command::SliceAnyway]);
        assert!(!w.can(Command::Slice));
        w.press_primary();
        assert_eq!(*w.stage().page(), InspectorPage::Problems);
        assert!(!w.selected_objects().is_empty(), "shows which");
        w.run(Command::SliceAnyway);
        settle(&mut w);
        assert!(w.is_sliced(w.plate()));
        assert_eq!(w.primary().label, "Export G-code…");

        // Nothing can be printed beside the plate.
        put(&mut w, [-50.0, 500.0]);
        let primary = w.primary();
        assert_eq!((&*primary.label, commands(&primary)), ("Fix 2 problems", vec![]));
        assert!(!w.can(Command::SliceAnyway));
    }
}
