//! The primary button: always the next thing to do, on the way from a model to a print.

use rslicer_ui::Icon;

use super::command::Command;
use super::sending::{SendAct, SendButton};
use super::stage::{InspectorPage, Place, PrinterPage, Surface};
use super::steps::{Act, Step};
use super::workspace::{Workspace, counted};
use crate::printers::Printers;

/// What a click does.
#[derive(Clone, PartialEq, Debug)]
pub enum Press {
    Run(Command),
    /// Shows what keeps the plate from being sliced.
    Fix,
    /// Repairs the first of that.
    Repair,
    /// Something about a printer.
    Printer(Act),
    /// A button of the page that sends a print.
    Send(SendAct),
}

#[derive(Clone, PartialEq, Debug)]
pub enum MenuEntry {
    Run(Command),
    /// Something that is on or off.
    Check(Command, bool),
    Step(Step),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Primary {
    pub label: String,
    pub icon: Icon,
    pub press: Press,
    /// Why it cannot be pressed.
    pub obstacle: Option<&'static str>,
    /// At work, from 0 to 1 if that is known. A press then cancels it.
    pub progress: Option<Option<f32>>,
    /// Without entries there is no menu.
    pub menu: Vec<MenuEntry>,
}

impl Primary {
    fn new(label: impl Into<String>, icon: Icon, press: Press, menu: Vec<MenuEntry>) -> Self {
        Self { label: label.into(), icon, press, obstacle: None, progress: None, menu }
    }

    fn of_step(step: Step, menu: Vec<MenuEntry>) -> Self {
        let Step { label, icon, act, obstacle, sending } = step;
        Self { obstacle, progress: sending, ..Self::new(label, icon, Press::Printer(act), menu) }
    }

    pub fn is_enabled(&self) -> bool {
        self.obstacle.is_none()
    }

    /// The command whose shortcut does the same.
    pub fn command(&self) -> Option<Command> {
        match self.press {
            Press::Run(command) => Some(command),
            _ => None,
        }
    }
}

fn commands(commands: &[Command]) -> Vec<MenuEntry> {
    commands.iter().copied().map(MenuEntry::Run).collect()
}

impl Workspace {
    /// The next thing to do with what is on show: the plate, the page that sends it, or a printer.
    pub fn primary(&mut self, printers: &mut Printers) -> Primary {
        if self.stage.place() == Place::Printers {
            return self.next_with_printer(printers);
        }
        let mut next = self.next_with_plate();
        if next.press != Press::Run(Command::Print) {
            return next;
        }
        if let Some(step) = self.sending_step(printers, &self.prefs.send_to) {
            return Primary::of_step(step, Vec::new());
        }
        if *self.stage.page() == InspectorPage::Send
            && let Some(page) = self.send_page(printers)
            && let Some(SendButton { label, icon, act, obstacle }) = page.next
        {
            next.menu.retain(|entry| *entry != MenuEntry::Run(Command::SendFile));
            let progress = page.is_unloading.then_some(None);
            return Primary { obstacle, progress, ..Primary::new(label, icon, Press::Send(act), next.menu) };
        }
        next
    }

    /// In Printers it is about the printer on show. With all of them on show, the page that sends the file asks which.
    fn next_with_printer(&self, printers: &Printers) -> Primary {
        let is_adding = matches!(self.stage.printer(), PrinterPage::Adding | PrinterPage::Connection);
        let Some(entry) = self.printer_chip(printers).filter(|_| !is_adding) else {
            let step = if is_adding || self.prefs.connections.is_empty() {
                let obstacle = is_adding.then_some("Go on with the steps on this page.");
                Step { obstacle, ..Step::new("Add a printer", Icon::Plus, Act::AddPrinter) }
            } else {
                Step::new("Print a file…", Icon::Play, Act::PrintSomewhere)
            };
            return Primary::of_step(step, Vec::new());
        };
        let step = self.next_step(printers, &entry);
        let is_free = matches!(step.act, Act::PrintFile(_)) && step.obstacle.is_none();
        let again =
            entry.connection.as_ref().filter(|_| is_free).and_then(|id| self.again_step(printers, id));
        Primary::of_step(step, again.map(MenuEntry::Step).into_iter().collect())
    }

    fn next_with_plate(&self) -> Primary {
        let print = Press::Run(Command::Print);
        if self.is_viewing() {
            return Primary::new("Print", Icon::Play, print, Vec::new());
        }
        let plate = self.plate();
        let label = if self.is_stale(plate) { "Slice again" } else { "Slice plate" };
        let slice = Primary::new(label, Icon::Slice, Press::Run(Command::Slice), Vec::new());
        if let Some(progress) = self.slicing_progress(plate) {
            let cancel = Press::Run(Command::StopSlicing);
            let label = match progress.fraction {
                Some(fraction) => format!("Slicing {:.0}%", fraction * 100.0),
                None => "Slicing".into(),
            };
            return Primary {
                progress: Some(progress.fraction),
                ..Primary::new(label, Icon::Slice, cancel, Vec::new())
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
                Primary::new("Export G-code…", Icon::Download, press, commands(&[Command::AddPrinter]))
            } else {
                let menu = commands(&[Command::ExportGcode, Command::SendFile]);
                Primary::new("Print", Icon::Play, print, menu)
            };
        }
        let count = self.obstacle_count();
        if count > 0 {
            let automatic = MenuEntry::Check(Command::AutoSlice, self.prefs.auto_slice);
            let menu = vec![MenuEntry::Run(Command::SliceAnyway), automatic];
            if *self.stage.page() != InspectorPage::Problems {
                let label = format!("Fix {}", counted(count, "problem"));
                return Primary::new(label, Icon::Wrench, Press::Fix, menu);
            }
            // They are on show, so this is about solving them.
            return match self.problem_groups().first().and_then(|first| first.fix) {
                Some(fix) => Primary::new(fix.label(), Icon::Wrench, Press::Repair, menu),
                None => Primary { obstacle: Some("Solve the problems on this page first"), menu, ..slice },
            };
        }
        let mut menu = Vec::new();
        if self.document().plates.len() > 1 {
            menu.push(MenuEntry::Run(Command::SliceAll));
        }
        menu.push(MenuEntry::Check(Command::AutoSlice, self.prefs.auto_slice));
        Primary { menu, ..slice }
    }

    pub fn press(&mut self, printers: &mut Printers, press: Press) {
        match press {
            Press::Run(command) => self.run(command),
            Press::Printer(act) => self.take_step(printers, act),
            Press::Send(act) => self.press_send(printers, act),
            Press::Repair => {
                if let Some(first) = self.problem_groups().first() {
                    self.fix_problems(first);
                }
            }
            Press::Fix => {
                let only = self.problem_groups().into_iter().next().filter(|_| self.obstacle_count() == 1);
                self.show(Surface::Page(InspectorPage::Problems));
                let concerned: Vec<_> =
                    only.iter().flat_map(|only| &only.members).filter_map(|one| one.object).collect();
                if !concerned.is_empty() {
                    self.look_at(&concerned);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rslicer_device::{MemorySecretStore, PrinterConfig};

    use super::*;
    use crate::printers::pretend::Pretend;
    use crate::state::settings_list::Target;
    use crate::state::workspace::tests::{settle, workspace};

    fn printers() -> Printers {
        Printers::new(Arc::new(Pretend), Arc::new(MemorySecretStore::default()), || {})
    }

    fn in_menu(primary: &Primary) -> Vec<Command> {
        let command = |entry: &MenuEntry| match entry {
            MenuEntry::Run(command) | MenuEntry::Check(command, _) => Some(*command),
            MenuEntry::Step(_) => None,
        };
        primary.menu.iter().filter_map(command).collect()
    }

    /// Presses it, if it can be pressed.
    fn press_next(w: &mut Workspace) {
        let mut printers = printers();
        let next = w.primary(&mut printers);
        if next.is_enabled() {
            w.press(&mut printers, next.press);
        }
    }

    #[test]
    fn an_empty_plate_says_why_there_is_nothing_to_slice() {
        let mut w = workspace();
        let primary = w.primary(&mut printers());
        assert_eq!(
            (&*primary.label, primary.obstacle),
            ("Slice plate", Some("Add something to print first"))
        );
        assert!(!primary.is_enabled() && primary.menu.is_empty());
        press_next(&mut w);
        assert!(w.is_idle());
        w.run(Command::AddCube);
        w.run(Command::TogglePrintable);
        assert_eq!(
            w.primary(&mut printers()).obstacle,
            Some("Everything on this plate is set to be skipped")
        );
    }

    #[test]
    fn it_leads_from_a_model_to_its_gcode() {
        let mut w = workspace();
        w.run(Command::AddCube);
        settle(&mut w);
        let primary = w.primary(&mut printers());
        assert_eq!((&*primary.label, primary.is_enabled()), ("Slice plate", true));
        assert_eq!(primary.menu, [MenuEntry::Check(Command::AutoSlice, false)]);
        w.run(Command::NewPlate);
        w.run(Command::PreviousPlate);
        w.run(Command::AutoSlice);
        let menu = w.primary(&mut printers()).menu;
        assert_eq!(menu[0], MenuEntry::Run(Command::SliceAll), "there are several");
        assert_eq!(menu[1], MenuEntry::Check(Command::AutoSlice, true));
        w.run(Command::AutoSlice);

        press_next(&mut w);
        let primary = w.primary(&mut printers());
        assert!(primary.progress.is_some() && primary.menu.is_empty(), "{primary:?}");
        assert!(primary.label.starts_with("Slicing"), "{primary:?}");
        assert_eq!(primary.command(), Some(Command::StopSlicing));
        press_next(&mut w);
        settle(&mut w);
        assert_eq!(w.primary(&mut printers()).label, "Slice plate", "canceled");

        press_next(&mut w);
        settle(&mut w);
        let primary = w.primary(&mut printers());
        assert_eq!((&*primary.label, in_menu(&primary)), ("Export G-code…", vec![Command::AddPrinter]));
        w.prefs.connections.push(PrinterConfig { id: "p1s".into(), ..PrinterConfig::default() });
        let primary = w.primary(&mut printers());
        assert_eq!((&*primary.label, primary.command()), ("Print", Some(Command::Print)));
        assert_eq!(in_menu(&primary), [Command::ExportGcode, Command::SendFile]);
        press_next(&mut w);
        assert_eq!(*w.stage().page(), InspectorPage::Send);

        w.set_setting(&Target::Print, "wall.loops", Some("4"), None);
        assert_eq!(w.primary(&mut printers()).label, "Slice again", "out of date");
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
        let primary = w.primary(&mut printers());
        assert_eq!((&*primary.label, &primary.press), ("Fix 1 problem", &Press::Fix));
        assert_eq!(in_menu(&primary), [Command::SliceAnyway, Command::AutoSlice]);
        assert!(!w.can(Command::Slice));
        press_next(&mut w);
        assert_eq!(*w.stage().page(), InspectorPage::Problems);
        assert!(!w.selected_objects().is_empty(), "shows which");
        w.run(Command::SliceAnyway);
        settle(&mut w);
        assert!(w.is_sliced(w.plate()));
        assert_eq!(w.primary(&mut printers()).label, "Export G-code…");

        // Nothing can be printed beside the plate.
        put(&mut w, [-50.0, 500.0]);
        let primary = w.primary(&mut printers());
        assert_eq!(
            (&*primary.label, in_menu(&primary)),
            ("Arrange", vec![Command::SliceAnyway, Command::AutoSlice]),
            "the page is open: its first remedy"
        );
        assert!(!w.can(Command::SliceAnyway));
        press_next(&mut w);
        settle(&mut w);
        assert_ne!(w.primary(&mut printers()).label, "Arrange", "it helped");
    }
}
