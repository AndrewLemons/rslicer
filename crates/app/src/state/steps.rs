//! The next step with a printer: the same at the top of the window, on its card and on its page.

use rslicer_device::{Command as Order, JobId, PrintId};
use rslicer_ui::Icon;

use super::printer::{self, Mood};
use super::stage::{PrinterPage, Surface};
use super::workspace::{Pending, PrinterEntry, Request, TransferState, Workspace, transfers};
use crate::printers::{Chosen, Printers};

/// What a click does.
#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    AddPrinter,
    /// Change the connection of this printer, which does not work.
    Repair(String),
    TryNow(String),
    /// Choose a file for this printer.
    PrintFile(String),
    /// Choose a file, and then the printer.
    PrintSomewhere,
    /// Something about the print that is running, or about none.
    Order(String, Option<PrintId>, Order),
    /// Send what was printed last once more.
    PrintAgain(String),
    CancelSending(JobId),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Step {
    pub label: String,
    pub icon: Icon,
    pub act: Act,
    /// Why it cannot be done now.
    pub obstacle: Option<&'static str>,
    /// Of a file on its way. A press cancels that.
    pub sending: Option<Option<f32>>,
}

impl Step {
    pub fn new(label: impl Into<String>, icon: Icon, act: Act) -> Self {
        Self { label: label.into(), icon, act, obstacle: None, sending: None }
    }
}

impl Workspace {
    /// A file that is on its way to a printer.
    pub fn sending_step(&self, printers: &Printers, id: &str) -> Option<Step> {
        transfers(printers, Some(id)).into_iter().find_map(|transfer| match transfer.state {
            TransferState::Sending { percent, fraction } => {
                let cancel = Act::CancelSending(transfer.job);
                let label = if fraction.is_some() { format!("Sending {percent}%") } else { "Sending".into() };
                Some(Step { sending: Some(fraction), ..Step::new(label, Icon::Upload, cancel) })
            }
            TransferState::Failed { .. } => None,
        })
    }

    /// What most likely comes next for a printer. Nothing that spoils a print.
    pub fn next_step(&self, printers: &Printers, entry: &PrinterEntry) -> Step {
        let Some(id) = entry.connection.clone() else {
            return Step::new("Connect", Icon::Plug, Act::AddPrinter);
        };
        if let Some(step) = self.sending_step(printers, &id) {
            return step;
        }
        match entry.mood {
            Mood::NotConnected | Mood::Connecting => Step {
                obstacle: Some("The printer has not answered yet."),
                ..Step::new("Connecting", Icon::Plug, Act::TryNow(id))
            },
            Mood::Offline => Step::new("Check again", Icon::RefreshCw, Act::TryNow(id)),
            Mood::Blocked => Step::new("Repair the connection", Icon::Plug, Act::Repair(id)),
            Mood::Online | Mood::Ready | Mood::Finished | Mood::Stopped => {
                Step::new("Print a file…", Icon::Play, Act::PrintFile(id))
            }
            Mood::GettingReady | Mood::Printing | Mood::Paused => {
                self.pause_step(printers, &id).unwrap_or_else(|| Step {
                    obstacle: Some("The printer is busy."),
                    ..Step::new("Print a file…", Icon::Play, Act::PrintFile(id))
                })
            }
        }
    }

    /// *Pause* or *Resume*.
    pub fn pause_step(&self, printers: &Printers, id: &str) -> Option<Step> {
        let (status, printer) = (printers.status(id)?, printers.printer(id)?);
        status.job.as_ref()?;
        let button = printer::pause(printers, id, &status, &printer.capabilities().controls)?;
        let icon = if button.order == Order::Resume { Icon::Play } else { Icon::Pause };
        let act = Act::Order(id.into(), None, button.order);
        Some(Step { obstacle: button.obstacle, ..Step::new(button.label, icon, act) })
    }

    /// *Load filament in A1*, if a print waits for that, with the place.
    pub fn load_step(&self, printers: &Printers, id: &str) -> Option<(String, Step)> {
        let (status, printer) = (printers.status(id)?, printers.printer(id)?);
        let (place, order) = printer::spool_to_load(&status, &printer.capabilities().controls)?;
        let act = Act::Order(id.into(), None, order);
        let step = Step::new(format!("Load filament in {place}"), Icon::ArrowDownToLine, act);
        Some((place, step))
    }

    /// *Print again: Lamp shade*, for what was sent there last.
    pub fn again_step(&self, printers: &Printers, id: &str) -> Option<Step> {
        let (name, chosen) = printers.last_print(id)?;
        let status = printers.status(id)?;
        let obstacle = match chosen {
            _ if status.commands_locked => Some(printer::LOCKED),
            Chosen::Same => None,
            Chosen::Other => {
                Some("Other spools are in the printer now. Print it from the project to choose from them.")
            }
            Chosen::Unknown => Some("There is no connection to the printer."),
        };
        let label = format!("Print again: {}", printer::print_name(name));
        Some(Step { obstacle, ..Step::new(label, Icon::Play, Act::PrintAgain(id.into())) })
    }

    pub fn take_step(&mut self, printers: &mut Printers, act: Act) {
        match act {
            Act::AddPrinter => self.show(Surface::Printer(PrinterPage::Adding)),
            Act::Repair(id) => self.edit_connection(&id),
            Act::TryNow(id) => {
                if let Some(config) = self.connection(&id).cloned() {
                    printers.reconnect(&config);
                }
            }
            Act::PrintFile(id) => {
                self.prefs.send_to = id;
                self.requests.push(Request::PickPrint);
            }
            Act::PrintSomewhere => {
                // The page that sends it proposes a printer that is free and fits the file.
                self.prefs.send_to.clear();
                self.requests.push(Request::PickPrint);
            }
            Act::Order(id, print, order) => printers.command_on(&id, print, order),
            // What was printed before is still on the bed.
            Act::PrintAgain(id) => self.ask(Pending::PrintAgain { printer: id }),
            Act::CancelSending(job) => printers.cancel(job),
        }
    }
}
