//! What the user has to answer before anything else goes on. One question at a time, the most urgent first.

use std::collections::VecDeque;

use rslicer_config::Harm;
use rslicer_device::{Command as Order, Link};

use super::units::Clock;
use super::workspace::{
    Details, Found, NoteKind, Pending, Request, Risk, RiskQuestion, Safe, ScriptQuestion, Workspace, counted,
    short,
};
use crate::printers::Printers;

/// Commands can run only after so many seconds without a click, so that a click meant for something else never does it.
const PAUSE: f64 = 1.0;
/// So many entries of a group and lines of G-code are shown before the user asks for all.
const FEW_RISKS: usize = 4;
const FEW_LINES: usize = 6;

#[derive(Default)]
pub struct Questions {
    /// The first of them is on show.
    queue: VecDeque<Pending>,
    answering: Answering,
    /// A list behind a message, which has to be closed.
    pub(super) details: Option<Details>,
}

/// How far the first question is.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Answering {
    /// Not on the screen yet.
    #[default]
    New,
    Asked,
    Saving,
}

/// What is to be shown now.
#[derive(Clone, PartialEq, Debug)]
pub enum Question {
    /// Answered by [`Workspace::reply`].
    Choice(Choice),
    /// Closed by [`Workspace::close_details`].
    Details(Details),
    /// In [`Workspace::risk_question`].
    Risks,
    /// In [`Workspace::script_question`].
    Scripts,
    /// In [`Workspace::layer_question`].
    Layer,
    /// What a crash left, in the session.
    Recovery,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Choice {
    pub title: String,
    pub body: String,
    /// The button that goes on.
    pub action: &'static str,
    /// Something is gone after that.
    pub is_loss: bool,
    /// Offers to save first, and whether that is possible right now.
    pub save: Option<bool>,
    /// The button that saves and then goes on.
    pub save_text: &'static str,
    /// The button that changes nothing.
    pub stay: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reply {
    Yes,
    /// Goes on once the work is saved.
    Save,
    No,
}

/// Risks of one kind, as far as they are shown.
pub struct RiskGroup<'a> {
    /// Also stands for the group in [`RiskQuestion::open`].
    pub title: &'static str,
    /// With the number, if some are not shown.
    pub heading: String,
    pub risks: &'a [Risk],
    pub hidden: usize,
}

impl Workspace {
    /// Asks something, after what is being asked already.
    pub fn ask(&mut self, pending: Pending) {
        if !self.questions.queue.contains(&pending) {
            self.questions.queue.push_back(pending);
        }
    }

    pub fn is_asked(&self, pending: &Pending) -> bool {
        self.questions.queue.contains(pending)
    }

    /// Shows a list that the user closes.
    pub fn explain(&mut self, details: Details) {
        self.questions.details = Some(details);
    }

    pub fn close_details(&mut self) {
        self.questions.details = None;
    }

    /// Whether something has to be answered before anything else can go on.
    pub fn is_asking(&self) -> bool {
        !self.questions.queue.is_empty() || self.next_other().is_some()
    }

    /// Whether nothing would be lost, neither unsaved work nor a file on its way.
    pub fn is_safe_to_quit(&self, printers: &Printers) -> bool {
        self.is_moot(printers, &Pending::Quit)
    }

    /// What to show now. Questions that answered themselves are done on the way.
    pub fn next_question(&mut self, printers: &mut Printers) -> Option<Question> {
        if let Some(at) = self.questions.queue.iter().position(|pending| is_over(printers, pending))
            && let Some(Pending::StopPrint { job, .. }) = self.questions.queue.remove(at)
        {
            self.note(NoteKind::Info, format!("“{job}” is not being printed any more"), None);
        }
        while let Some(pending) = self.questions.queue.front().cloned()
            && self.is_moot(printers, &pending)
        {
            let answering = std::mem::take(&mut self.questions.answering);
            self.questions.queue.pop_front();
            // Whoever was asked about a file on its way wants to know what became of it: nothing may have been printed.
            if pending == Pending::Quit && answering == Answering::Asked {
                self.note(NoteKind::Info, "rslicer stays open, so that you can see how that ended.", None);
            } else {
                self.confirm(printers, &pending);
            }
        }
        let Some(pending) = self.questions.queue.front().cloned() else { return self.next_other() };
        // Saving was the answer to another question.
        if self.questions.answering != Answering::Saving || !self.is_about_unsaved(&pending) {
            self.questions.answering = Answering::Asked;
        }
        Some(Question::Choice(self.choice(printers, &pending)))
    }

    /// What there is besides the queue. Harm comes before everything that can wait.
    fn next_other(&self) -> Option<Question> {
        if let Some(details) = &self.questions.details {
            Some(Question::Details(details.clone()))
        } else if self.risk_question.is_some() {
            Some(Question::Risks)
        } else if self.script_question.is_some() {
            Some(Question::Scripts)
        } else if self.layer_question().is_some() {
            Some(Question::Layer)
        } else {
            (!self.session.found.is_empty()).then_some(Question::Recovery)
        }
    }

    /// Answers the first question of the queue.
    pub fn reply(&mut self, printers: &mut Printers, reply: Reply) {
        if reply == Reply::Save {
            // It goes on once the work is saved. If that fails, the question is still there.
            self.questions.answering = Answering::Saving;
            return self.save_project();
        }
        let Some(pending) = self.questions.queue.pop_front() else { return };
        self.questions.answering = Answering::default();
        match reply {
            Reply::Yes => self.confirm(printers, &pending),
            _ => self.turn_away(&pending),
        }
    }

    fn confirm(&mut self, printers: &mut Printers, pending: &Pending) {
        match pending {
            Pending::StopPrint { printer, print, .. } => {
                printers.command_on(printer, print.clone(), Order::Stop);
            }
            Pending::ClearPlate { printer, order } => printers.command(printer, order.clone()),
            Pending::PrintAgain { printer } => self.print_again(printers, printer),
            Pending::RemovePrinter { id, .. } => self.remove_printer(printers, id),
            Pending::Quit => self.requests.push(Request::Quit),
            _ => self.proceed(pending),
        }
    }

    /// Whether there is nothing left to lose, so that a question needs no answer: the work was saved, or is gone since an
    /// earlier question.
    fn is_moot(&self, printers: &Printers, pending: &Pending) -> bool {
        match pending {
            Pending::New | Pending::Open => !self.has_unsaved_work(),
            Pending::Quit => !self.has_unsaved_work() && !self.is_writing() && !printers.is_sending(),
            _ => false,
        }
    }

    fn is_about_unsaved(&self, pending: &Pending) -> bool {
        matches!(pending, Pending::New | Pending::Open | Pending::Quit) && self.has_unsaved_work()
    }

    fn choice(&self, printers: &Printers, pending: &Pending) -> Choice {
        let unsaved = || {
            let name = self.project_name();
            format!("“{name}” has changes that are not saved. They cannot be brought back.")
        };
        let (title, body, action) = match pending {
            Pending::New => ("Start a new project?".into(), unsaved(), "Start without saving"),
            Pending::Open => ("Open another project?".into(), unsaved(), "Open without saving"),
            Pending::Quit if self.has_unsaved_work() => {
                let more = if printers.is_sending() { " A file is on its way to a printer." } else { "" };
                ("Quit without saving?".into(), unsaved() + more, "Quit without saving")
            }
            Pending::Quit if printers.is_sending() => {
                let body =
                    "A file is on its way to a printer. It would not arrive, and nothing would be printed.";
                ("Quit while sending?".into(), body.into(), "Quit anyway")
            }
            Pending::Quit => {
                let body = "A file is being written. It would be missing or stay as it was.";
                ("Quit while saving?".into(), body.into(), "Quit anyway")
            }
            Pending::StopPrint { name, job, .. } => {
                let body = format!("“{job}” cannot be continued after that.");
                (format!("Stop the print on {name}?"), body, "Stop the print")
            }
            Pending::ClearPlate { .. } => {
                let body = "The printer moves the nozzle down to the bed. If the last print is still there, they collide.";
                ("Is the bed clear?".into(), body.into(), "It is clear")
            }
            Pending::PrintAgain { .. } => {
                let body = "The print starts as soon as the file is there. If the last one is still on the bed, they collide.";
                ("Is the bed clear?".into(), body.into(), "It is clear, print")
            }
            Pending::RemovePrinter { id, name } => {
                let entry = self.printer_entry(printers, id);
                let has_connection = entry.as_ref().is_none_or(|entry| entry.connection.is_some());
                if !has_connection {
                    let body =
                        "Its settings are deleted from your library. Presets that you made for it stay.";
                    (format!("Remove {name}?"), body.into(), "Remove")
                } else if entry.is_some_and(|entry| entry.preset.is_some()) {
                    let body = "rslicer forgets its address and access code, and keeps its settings. Nothing changes on the \
                                printer.";
                    (format!("Disconnect {name}?"), body.into(), "Disconnect")
                } else {
                    let body = "rslicer forgets its address and access code. Nothing changes on the printer.";
                    (format!("Remove {name}?"), body.into(), "Remove")
                }
            }
            Pending::Large { name, size } => {
                let millions = size.triangles as f64 / 1e6;
                let body = format!(
                    "It is very large: {} with {millions:.0} million triangles together. Showing it will be slow, and slicing it can \
                     need more memory than this computer has.",
                    counted(size.copies, "model")
                );
                (format!("Open “{name}”?"), body, "Open anyway")
            }
        };
        Choice {
            title,
            body,
            action,
            is_loss: !matches!(pending, Pending::Large { .. }),
            save: self.is_about_unsaved(pending).then(|| !self.is_writing()),
            save_text: match pending {
                Pending::New => "Save and start new",
                Pending::Open => "Save and open",
                _ => "Save and quit",
            },
            stay: match pending {
                Pending::StopPrint { .. } => "Keep printing",
                _ => "Cancel",
            },
        }
    }
}

/// Whether a question about a printer came too late.
fn is_over(printers: &Printers, pending: &Pending) -> bool {
    let status = |id: &str| printers.status(id).filter(|status| status.link == Link::Online);
    match pending {
        Pending::StopPrint { printer, print, .. } => status(printer).is_some_and(|status| {
            let running = status.job.as_ref().filter(|_| status.activity.is_busy());
            running.is_none_or(|job| print.is_some() && job.id != *print)
        }),
        Pending::PrintAgain { printer } => status(printer).is_some_and(|status| status.activity.is_busy()),
        Pending::ClearPlate { printer, order } => {
            status(printer).is_some_and(|status| order.check(status.activity).is_err())
        }
        _ => false,
    }
}

/// Seconds until a question that came on the screen at `since` can be answered. Who goes on clicking has not read it, so
/// that `is_pressed` starts it anew.
pub fn pause_left(since: &mut Option<f64>, now: f64, is_pressed: bool) -> f64 {
    let since = since.get_or_insert(now);
    if now - *since < PAUSE && is_pressed {
        *since = now;
    }
    (PAUSE - (now - *since)).max(0.0)
}

impl RiskQuestion {
    pub const TITLE: &str = "This project could damage your printer";
    pub const ABOUT: &str = "It has settings that your presets do not have. That can be right, such as for another nozzle \
        or with presets of an older version. Keep them only if you know why they are there, or trust whoever made it.";

    /// By what can come of it. Long lists are cut, but say how much there is.
    pub fn groups(&self) -> Vec<RiskGroup<'_>> {
        let group = |risks| {
            let title = title(risks);
            let is_cut = risks.len() > FEW_RISKS + 1 && !self.open.contains(title);
            let shown = if is_cut { FEW_RISKS } else { risks.len() };
            RiskGroup {
                title,
                heading: match is_cut {
                    true => format!("{title}: {}", counted(risks.len(), "value")),
                    false => title.into(),
                },
                risks: &risks[..shown],
                hidden: risks.len() - shown,
            }
        };
        self.risks.chunk_by(|a, b| a.group == b.group).map(group).collect()
    }

    /// The lines of G-code of a risk that are shown, and whether there are more.
    pub fn lines<'a>(&self, risk: &'a Risk) -> (&'a [String], bool) {
        let is_cut = risk.lines.len() > FEW_LINES + 1 && !self.open.contains(&risk.text);
        (&risk.lines[..if is_cut { FEW_LINES } else { risk.lines.len() }], is_cut)
    }

    /// The button with the safe answer, and what it does.
    pub fn way_out(&self) -> (String, &'static str) {
        match &self.safe {
            Safe::Presets => (
                "Use the preset’s values".into(),
                "Takes heat, limits, G-code and whatever else can do harm from the presets",
            ),
            Safe::Printer(name) => {
                (format!("Switch to {}", short(name)), "Prints it with this printer and its presets")
            }
            Safe::Close => ("Close the project".into(), "Choose your printer first, then open it again"),
        }
    }
}

fn title(risks: &[Risk]) -> &'static str {
    match risks.first().and_then(|risk| risk.group) {
        None => "Where it comes from",
        Some(Harm::Heat) => "Heat",
        Some(Harm::Collision) => "Nozzle, plate and size",
        Some(Harm::Gcode) => "G-code",
        Some(Harm::Limit) => "Speeds and limits",
        Some(Harm::Cooling) => "Cooling",
        Some(Harm::Other) => "Other",
    }
}

impl ScriptQuestion {
    /// Nobody reads more than this, in bytes.
    const READABLE: usize = 2_000;
    pub const TOO_LONG: &str = "This is more than fits on the screen, so nobody could check it, and it cannot run. The \
        commands are in the quality settings, under “Post-processing scripts”.";

    pub const ALWAYS: &str = "Always run exactly these commands";

    pub fn title(&self) -> String {
        format!("Run {} on this computer?", counted(self.scripts.commands().len(), "command"))
    }

    pub fn about(&self) -> String {
        format!(
            "This comes from {} and would change the finished G-code. A command can do everything that you can, such as \
             reading and deleting your files. Run only what you know.",
            self.source
        )
    }

    /// The commands, unless nobody would read that much. Then they must not run.
    pub fn text(&self) -> Option<String> {
        Some(self.scripts.to_string()).filter(|text| text.len() <= Self::READABLE)
    }
}

impl Found {
    /// "Yesterday, 14:05".
    pub fn when(&self, clock: Clock) -> String {
        let time = chrono::DateTime::<chrono::Local>::from(self.time);
        let days = chrono::Local::now().date_naive().signed_duration_since(time.date_naive()).num_days();
        let day = match days {
            0 => "Today".into(),
            1 => "Yesterday".into(),
            _ => time.format("%B %-d, %Y").to_string(),
        };
        format!("{day}, {}", clock.time(&time))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rslicer_device::MemorySecretStore;

    use super::*;
    use crate::printers::pretend::{self, Pretend};
    use crate::state::command::Command;
    use crate::state::workspace::Size;
    use crate::state::workspace::tests::{settle, workspace};

    fn printers() -> Printers {
        Printers::new(Arc::new(Pretend), Arc::new(MemorySecretStore::default()), || {})
    }

    fn title_of(question: Option<Question>) -> String {
        match question {
            Some(Question::Choice(choice)) => choice.title,
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn questions_come_one_after_the_other() {
        let (mut w, mut printers) = (workspace(), printers());
        assert!(!w.is_asking() && w.is_safe_to_quit(&printers));
        w.ask(Pending::New);
        assert_eq!(w.next_question(&mut printers), None, "there is nothing to lose");
        w.run(Command::AddCube);
        settle(&mut w);
        assert!(!w.is_safe_to_quit(&printers));
        w.explain(Details::default());
        w.ask(Pending::New);
        w.ask(Pending::New);
        let size = Size { copies: 3, triangles: 90_000_000 };
        w.ask(Pending::Large { name: "City".into(), size });
        let Some(Question::Choice(choice)) = w.next_question(&mut printers) else { panic!() };
        assert_eq!((&*choice.title, choice.save), ("Start a new project?", Some(true)));
        w.reply(&mut printers, Reply::No);
        assert_eq!(w.document().objects.len(), 1);
        let Some(Question::Choice(choice)) = w.next_question(&mut printers) else { panic!() };
        assert!(choice.title.contains("City") && !choice.is_loss && choice.save.is_none());
        w.reply(&mut printers, Reply::No);
        assert!(matches!(w.next_question(&mut printers), Some(Question::Details(_))));
        assert!(w.is_asking());
        w.close_details();
        assert!(!w.is_asking());
    }

    #[test]
    fn saving_answers_what_was_asked_about_unsaved_work() {
        let folder = tempfile::tempdir().unwrap();
        let (mut w, mut printers) = (workspace(), printers());
        w.run(Command::AddCube);
        w.requests.clear();
        w.ask(Pending::Quit);
        assert_eq!(title_of(w.next_question(&mut printers)), "Quit without saving?");
        w.reply(&mut printers, Reply::Save);
        assert_eq!(w.requests, [Request::PickProject], "it has no file yet");
        w.requests.clear();
        assert_eq!(title_of(w.next_question(&mut printers)), "Quit without saving?", "in case that fails");
        w.save(&folder.path().join("a.3mf"));
        settle(&mut w);
        assert_eq!(w.next_question(&mut printers), None);
        assert_eq!(w.requests, [Request::Quit]);
    }

    #[test]
    fn no_question_outlives_its_printer() {
        let (mut w, mut printers) = (workspace(), printers());
        w.prefs.connections = vec![pretend::config("p1s", "Workshop")];
        let gone = Pending::RemovePrinter { id: "p1s".into(), name: "Workshop".into() };
        w.ask(gone);
        assert_eq!(title_of(w.next_question(&mut printers)), "Remove Workshop?");
        w.reply(&mut printers, Reply::Yes);
        assert!(w.prefs.connections.is_empty());

        printers.follow(&[pretend::config("p1s", "Workshop")]);
        let start = std::time::Instant::now();
        while !printers.status("p1s").is_some_and(|status| status.link == Link::Online) {
            printers.poll(true);
            assert!(start.elapsed().as_secs() < 20);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let (printer, name, job) = ("p1s".into(), "Workshop".into(), "Lamp".into());
        w.ask(Pending::StopPrint { printer, name, job, print: None });
        assert_eq!(w.next_question(&mut printers), None);
        assert!(w.notes.iter().any(|note| note.text.contains("not being printed")), "{:?}", w.notes);
    }

    #[test]
    fn commands_run_only_after_a_quiet_second() {
        let mut since = None;
        assert_eq!(pause_left(&mut since, 10.0, false), 1.0);
        assert_eq!(pause_left(&mut since, 10.5, true), 1.0, "still clicking");
        assert_eq!(pause_left(&mut since, 11.25, false), 0.25);
        assert_eq!(pause_left(&mut since, 11.5, true), 0.0);
        assert_eq!(pause_left(&mut since, 20.0, true), 0.0, "it stays ready");
    }
}
