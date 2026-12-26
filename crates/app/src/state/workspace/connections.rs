//! The user's printers. One of them is one thing here: its preset, its connection, and what it is doing.

use rslicer_device::{Error, HostKind, JobId, JobState, PrinterConfig, PrinterStatus, discovery::Found};
use rslicer_presets::MyPrinter;

use super::*;
use crate::printers::{Chosen, Event, Printers, is_same_printer};
use crate::state::connecting::ConnectionForm;
use crate::state::printer::{self, Mood, Section};

/// A printer of the user, for lists and for the chip at the top.
#[derive(Clone, PartialEq, Debug)]
pub struct PrinterEntry {
    /// Of the connection, or of the preset as long as there is none. See [`PrinterPage::One`].
    pub id: String,
    pub name: String,
    /// With its maker: `Bambu Lab P1S`. Empty if nobody knows.
    pub model: String,
    /// Absent for connections to something that there is no preset for.
    pub preset: Option<PresetKey>,
    /// Id of the connection, if there is one.
    pub connection: Option<String>,
    /// The project is for this printer.
    pub is_in_use: bool,
    pub mood: Mood,
    /// "42% · 1 h 03 min left", "Paused: the filament ran out", "Ready".
    pub text: String,
    /// The print that is running, and how much of it is done as far as that is known.
    pub job: Option<(String, Option<f32>)>,
}

/// A preset of a printer that the user has.
struct Mine {
    key: PresetKey,
    name: String,
    /// What G-code calls its model, if that is known.
    model: Option<String>,
    /// Id that its connection would have.
    kept_under: Option<String>,
    is_in_use: bool,
}

/// A file on its way to a printer.
#[derive(Clone, PartialEq, Debug)]
pub struct Transfer {
    pub job: JobId,
    pub printer: String,
    pub name: String,
    pub state: TransferState,
}

#[derive(Clone, PartialEq, Debug)]
pub enum TransferState {
    /// With the part that is there, unless it still waits for its turn.
    Sending { percent: u8, fraction: Option<f32> },
    /// With what can be done about it.
    Failed { why: String, again: Again },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Again {
    Possible,
    /// Without a connection nobody knows whether the spools are still the same.
    Waits,
    /// Other spools are in the printer now.
    OtherSpools,
}

/// Whether a printer that announced itself is one the user has already.
pub fn is_known(found: &Found, mine: &[PrinterConfig]) -> bool {
    mine.iter().any(|own| {
        own.kind == found.kind
            && (own.address == found.address || !own.serial.is_empty() && own.serial == found.serial)
    })
}

impl Workspace {
    pub fn connection(&self, id: &str) -> Option<&PrinterConfig> {
        self.prefs.connections.iter().find(|config| config.id == id)
    }

    fn connection_name(&self, id: &str) -> String {
        self.connection(id).map(|config| config.name.clone()).unwrap_or_default()
    }

    /// Whether a connection was changed so much that the stored key must not go there.
    pub fn is_elsewhere(&self, config: &PrinterConfig) -> bool {
        self.connection(&config.id).is_some_and(|known| !is_same_printer(known, config))
    }

    // ---- One printer, one thing ----

    /// All printers of the user: those with a preset, then connections without one.
    pub fn printer_entries(&self, printers: &Printers) -> Vec<PrinterEntry> {
        let mine = self.printers_here();
        let links = self.links(&mine);
        let mut entries: Vec<PrinterEntry> = mine
            .iter()
            .zip(&links)
            .map(|(printer, link)| {
                let connection = link.map(|index| &self.prefs.connections[index]);
                PrinterEntry {
                    id: connection.map_or_else(|| printer.key.to_string(), |config| config.id.clone()),
                    name: printer.name.clone(),
                    model: printer.model.as_deref().map(|model| self.model_name(model)).unwrap_or_default(),
                    preset: Some(printer.key.clone()),
                    is_in_use: printer.is_in_use,
                    ..self.reported(printers, connection)
                }
            })
            .collect();
        let alone = self.prefs.connections.iter().enumerate();
        let alone = alone.filter(|(index, _)| !links.contains(&Some(*index)));
        entries.extend(alone.map(|(_, config)| self.reported(printers, Some(config))));
        entries
    }

    /// The presets of the user's printers. The printer of the project is one of them in any case: if it is not one of the
    /// user's, it stands for one of the same model.
    fn printers_here(&self) -> Vec<Mine> {
        let models = self.shelf.models();
        let of = |printer: MyPrinter| {
            let model = printer.details.as_ref().ok().and_then(|details| details.model.as_ref());
            Mine {
                model: model.and_then(|(key, _)| Some(models.get(key)?.called.clone())),
                kept_under: Some(printer.connection.to_string()),
                key: printer.key,
                name: printer.name,
                is_in_use: false,
            }
        };
        let mut mine: Vec<Mine> = self.my_printers().into_iter().map(of).collect();
        if let Some(key) = self.key(Scope::Printer, 0).cloned() {
            let model = Some(self.printer_model()).filter(|model| !model.is_empty());
            let at = mine.iter().position(|printer| printer.key == key);
            let same = || mine.iter().position(|printer| model.is_some() && printer.model == model);
            match at.or_else(same) {
                Some(at) => mine[at].is_in_use = true,
                None => {
                    let name = self.printer_name();
                    mine.push(Mine { key, name, model, kept_under: None, is_in_use: true });
                }
            }
        }
        mine
    }

    pub fn printer_entry(&self, printers: &Printers, id: &str) -> Option<PrinterEntry> {
        self.printer_entries(printers).into_iter().find(|entry| entry.id == id)
    }

    /// The printer at the top of the window: that of the project, else the one that was last sent something.
    pub fn printer_chip(&self, printers: &Printers) -> Option<PrinterEntry> {
        let entries = self.printer_entries(printers);
        let rank =
            |entry: &PrinterEntry| (!entry.is_in_use, entry.connection.as_ref() != Some(&self.prefs.send_to));
        entries.into_iter().min_by_key(rank)
    }

    /// What there is to see and to do about a printer.
    pub fn printer_sections(&self, printers: &Printers, entry: &PrinterEntry) -> Vec<Section> {
        let mut sections = Vec::new();
        if let Some(id) = &entry.connection
            && let Some(status) = printers.status(id)
            && let Some(printer) = printers.printer(id)
            && !matches!(entry.mood, Mood::Connecting | Mood::Blocked)
        {
            let can = printer.capabilities().controls;
            let has_heat = !status.nozzles.is_empty() || status.bed.is_some() || status.chamber.is_some();
            sections.extend(has_heat.then_some(Section::Temperatures));
            let has_spools = status.filaments.iter().any(|unit| !unit.slots.is_empty());
            sections.extend(has_spools.then_some(Section::Spools));
            sections.extend(can.jog.then_some(Section::Move));
            let has_speed = printer::speed(printers, id, &status, &can).is_some();
            let has_fans = !status.fans.is_empty() || status.chamber_light.is_some();
            sections.extend((has_fans || has_speed).then_some(Section::FansAndSpeed));
        }
        sections.push(Section::Connection);
        sections.extend(entry.preset.is_some().then_some(Section::Profile));
        sections
    }

    /// What is known about a connection, or about none.
    fn reported(&self, printers: &Printers, config: Option<&PrinterConfig>) -> PrinterEntry {
        let status = config.and_then(|config| printers.status(&config.id));
        let mood = match config {
            // Nothing goes on the network before the user looks at printers.
            Some(config) if printers.is_followed(&config.id) => {
                Mood::of(status.as_deref(), printers.unusable(&config.id).is_some())
            }
            _ => Mood::NotConnected,
        };
        let model = config.map(|config| match config.model.as_str() {
            "" => config.kind.label().to_owned(),
            model => self.model_name(model),
        });
        let job = status.as_deref().filter(|status| status.activity.is_busy());
        PrinterEntry {
            id: config.map(|config| config.id.clone()).unwrap_or_default(),
            name: config.map(|config| config.name.clone()).unwrap_or_default(),
            model: model.unwrap_or_default(),
            preset: None,
            connection: config.map(|config| config.id.clone()),
            is_in_use: false,
            mood,
            text: printer::state_text(mood, status.as_deref()),
            job: job.and_then(|status| Some((status.job.as_ref()?.name.clone(), printer::progress(status)))),
        }
    }

    /// The connection of each printer, by index. The preset says under which name its connection is kept. Those that were set
    /// up by themselves go to a printer of the same model, first to one that is called the same.
    fn links(&self, mine: &[Mine]) -> Vec<Option<usize>> {
        let models = self.shelf.models();
        let connections = &self.prefs.connections;
        let model_there = |config: &PrinterConfig| models.find(&config.model).map(|model| &model.called);
        let is_kept_for = |printer: &Mine, config: &PrinterConfig| {
            let (here, there) = (printer.model.as_ref(), model_there(config));
            printer.kept_under.as_ref() == Some(&config.id)
                && (there.is_none() || here.is_none() || here == there)
        };
        let is_same_model = |printer: &Mine, config: &PrinterConfig| {
            model_there(config).is_some_and(|there| printer.model.as_ref() == Some(there))
        };
        let is_same = |printer: &Mine, config: &PrinterConfig| {
            is_same_model(printer, config) && printer.name.eq_ignore_ascii_case(config.name.trim())
        };
        let mut links = vec![None; mine.len()];
        let ways: [&dyn Fn(&Mine, &PrinterConfig) -> bool; 3] = [&is_kept_for, &is_same, &is_same_model];
        for goes in ways {
            for (at, printer) in mine.iter().enumerate() {
                if links[at].is_none() {
                    let mut free = (0..connections.len()).filter(|index| !links.contains(&Some(*index)));
                    links[at] = free.find(|index| goes(printer, &connections[*index]));
                }
            }
        }
        links
    }

    // ---- Setting up ----

    /// Begins to connect a printer that announced itself.
    pub fn connect_found(&mut self, found: &Found) {
        let mut config = found.to_config();
        let model = self.shelf.models().find(&found.model).map(|model| model.called.clone());
        let is_it = |printer: &Mine| model.is_some() && printer.model == model;
        config.id = self.free_connection(is_it).unwrap_or(config.id);
        self.show_form(ConnectionForm {
            lan_only: found.lan_only,
            is_found: true,
            ..ConnectionForm::new(config)
        });
    }

    /// Begins with the address of a printer that is not in the list, most likely the one in use.
    pub fn connect_by_hand(&mut self) {
        let kind = self.usual_connection();
        let mut config = PrinterConfig { kind, ..PrinterConfig::default() };
        config.id = self.free_connection(|printer| printer.is_in_use).unwrap_or(config.id);
        self.show_form(ConnectionForm::new(config));
    }

    /// What a printer without a connection keeps one under, if there is such a printer.
    fn free_connection(&self, is_it: impl Fn(&Mine) -> bool) -> Option<String> {
        let mine = self.printers_here();
        let links = self.links(&mine);
        let free = mine.iter().zip(links).filter(|(printer, link)| link.is_none() && is_it(printer));
        let mut ids = free.filter_map(|(printer, _)| printer.kept_under.clone());
        ids.find(|id| self.connection(id).is_none())
    }

    pub fn edit_connection(&mut self, id: &str) {
        if let Some(config) = self.connection(id).cloned() {
            self.show_form(ConnectionForm { is_new: false, ..ConnectionForm::new(config) });
        }
    }

    fn show_form(&mut self, form: ConnectionForm) {
        self.connecting = Some(Box::new(form));
        self.show(Surface::Printer(PrinterPage::Connection));
    }

    /// Forgets a printer on the network with everything that secures it.
    pub fn remove_connection(&mut self, printers: &mut Printers, id: &str) {
        self.prefs.connections.retain(|config| config.id != *id);
        self.prefs.sent.remove(id);
        printers.forget(id);
        self.show(Surface::Printer(PrinterPage::Overview));
    }

    // ---- What happened ----

    /// Takes in what printers report, and sends what is ready. To be called in every frame. Nothing goes on the network before
    /// the user first looks at printers or sends something; from then on, connections stay.
    pub fn follow_printers(&mut self, printers: &mut Printers) {
        let is_shown = self.shows_printers();
        printers.move_logins(&self.prefs.connections);
        if is_shown {
            printers.follow(&self.prefs.connections);
        }
        for event in printers.poll(is_shown) {
            self.printer_event(printers, event);
        }
        for parcel in std::mem::take(&mut self.parcels) {
            let (printer, name) = (parcel.printer.clone(), parcel.job.remote_name.clone());
            if printers.send(parcel) {
                let text = format!("Sending {name} to {}", self.connection_name(&printer));
                self.note(NoteKind::Info, text, Some(NoteAction::Watch(printer)));
            } else {
                self.fail("The file was not sent: there is no connection to the printer.");
            }
        }
    }

    /// Whether anything on the screen depends on what printers report.
    pub fn shows_printers(&self) -> bool {
        self.stage.sheet().is_none()
            && (self.stage.place() == Place::Printers || *self.stage.page() == InspectorPage::Send)
    }

    fn printer_event(&mut self, printers: &mut Printers, event: Event) {
        match event {
            Event::Connected(mut config, info) => {
                if config.serial.is_empty() {
                    config.serial = info.serial;
                }
                if config.model.is_empty() {
                    config.model = info.model;
                }
                if config.name.trim().is_empty() {
                    let names = [info.name, config.model.clone(), config.address.clone()];
                    config.name = names.into_iter().find(|name| !name.is_empty()).unwrap_or_default();
                }
                printers.adopt(&config);
                let id = config.id.clone();
                match self.prefs.connections.iter_mut().find(|known| known.id == id) {
                    Some(known) => *known = *config,
                    None => {
                        self.note(NoteKind::Success, format!("Connected to {}", config.name), None);
                        self.suggest_presets(&config);
                        self.prefs.connections.push(*config);
                    }
                }
                self.show_connected(&id);
            }
            Event::LoginMoved(config) => {
                if let Some(known) = self.prefs.connections.iter_mut().find(|known| known.id == config.id) {
                    (known.address, known.user) = (config.address, config.user);
                }
            }
            Event::NotKept(error) => {
                let text = format!("You will be asked for the access code again next time: {error}");
                self.note(NoteKind::Info, text, None);
            }
            Event::Refused(id, error) => self.fail(format!("{}: {error}", self.connection_name(&id))),
            Event::Began(id, sent) => _ = self.prefs.sent.insert(id, sent),
            Event::Rests(id) => _ = self.prefs.sent.remove(&id),
            Event::Uploaded(job) => {
                let printer = self.connection_name(&job.printer);
                let watch = Some(NoteAction::Watch(job.printer.clone()));
                match &job.state {
                    JobState::Done(done) => {
                        let text = match (&done.message, done.started) {
                            (Some(message), _) => format!("{printer}: {message}"),
                            (None, true) => format!("{printer} starts printing {}", job.name),
                            (None, false) => format!("Sent {} to {printer}", job.name),
                        };
                        self.note(NoteKind::Success, text, watch);
                        if let Some(url) = &done.open_url {
                            self.requests.push(Request::OpenPage(url.clone()));
                        }
                    }
                    JobState::Failed(error) => {
                        let text = match &**error {
                            Error::NotStarted(reason) => {
                                format!("{} is on {printer}, but the print did not start: {reason}", job.name)
                            }
                            error => format!("{} was not sent to {printer}: {error}", job.name),
                        };
                        self.note(NoteKind::Error, text, watch);
                    }
                    _ => {}
                }
            }
        }
    }

    /// What of a print can be skipped: known for what this computer sent, and only while it is printing.
    pub fn skippable(&self, id: &str, status: &PrinterStatus) -> Option<&Sent> {
        let job = status.job.as_ref().filter(|_| status.activity.is_busy())?;
        let sent = self.prefs.sent.get(id)?;
        let left = sent.objects.iter().filter(|object| !job.skipped.contains(&object.number)).count();
        (job.id.as_ref().is_some_and(|id| id.text == sent.print) && left > 1).then_some(sent)
    }
}

/// Files on their way to printers, or to one of them, and those that did not arrive.
pub fn transfers(printers: &Printers, only: Option<&str>) -> Vec<Transfer> {
    let jobs = printers.jobs().into_iter().filter(|job| only.is_none_or(|id| job.printer == id));
    let of = |job: rslicer_device::QueuedJob| {
        let state = match &job.state {
            JobState::Done(_) | JobState::Cancelled => return None,
            JobState::Failed(error) => TransferState::Failed {
                why: sentence(format!("{}: {error}", job.name)),
                again: match printers.spools_for(&job) {
                    Chosen::Same => Again::Possible,
                    Chosen::Unknown => Again::Waits,
                    Chosen::Other => Again::OtherSpools,
                },
            },
            state => {
                let percent = job.progress.percent();
                let fraction = matches!(state, JobState::Sending).then(|| f32::from(percent) / 100.0);
                TransferState::Sending { percent, fraction }
            }
        };
        Some(Transfer { job: job.id, printer: job.printer, name: job.name, state })
    };
    jobs.filter_map(of).collect()
}

/// The kinds of connections that the user can choose from.
pub fn connection_kinds() -> impl Iterator<Item = HostKind> {
    HostKind::ALL.into_iter().filter(|kind| *kind != HostKind::Simulated)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use rslicer_device::MemorySecretStore;
    use rslicer_presets::Installed;

    use super::*;
    use crate::printers::pretend::{self, Pretend};
    use crate::state::project::tests::{P1S, key};
    use crate::state::workspace::tests::workspace;

    fn printers() -> Printers {
        Printers::new(Arc::new(Pretend), Arc::new(MemorySecretStore::default()), || {})
    }

    fn until(w: &mut Workspace, printers: &mut Printers, is_so: impl Fn(&Workspace, &Printers) -> bool) {
        let start = Instant::now();
        while !is_so(w, printers) {
            assert!(start.elapsed() < Duration::from_secs(20), "{:?}", w.printer_entries(printers));
            w.follow_printers(printers);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_printer_is_one_thing_with_its_connection() {
        let mut w = workspace();
        let mut printers = printers();
        let entry = w.printer_chip(&printers).expect("also a printer that is not the user's own");
        assert!(entry.is_in_use && entry.model.contains("X1"), "{entry:?}");
        w.add_printer(&key(P1S), Some("Garage"), &Installed::default());
        let mine = w.my_printers().remove(0);
        let entry = w.printer_chip(&printers).expect("the one in use");
        assert_eq!(
            (&entry.name, entry.mood, &*entry.text),
            (&mine.name, Mood::NotConnected, "Not connected")
        );
        assert_eq!(w.printer_sections(&printers, &entry), [Section::Connection, Section::Profile]);

        // A P1S by its code goes with the preset, whatever it is called. The other one has none.
        let voron = PrinterConfig { id: "voron".into(), name: "Voron".into(), ..PrinterConfig::default() };
        w.prefs.connections = vec![voron, pretend::config("p1s", "Workshop")];
        let entries = w.printer_entries(&printers);
        assert_eq!(entries.len(), 2);
        assert_eq!((entries[0].connection.as_deref(), &entries[0].name), (Some("p1s"), &mine.name));
        assert_eq!((&*entries[1].name, &entries[1].preset), ("Voron", &None));
        assert_eq!(entries[0].mood, Mood::NotConnected, "nobody looked at it yet");
        w.follow_printers(&mut printers);
        assert!(printers.status("p1s").is_none(), "nothing goes on the network by itself");

        w.show(Surface::Place(Place::Printers));
        until(&mut w, &mut printers, |w, p| w.printer_chip(p).unwrap().mood == Mood::Ready);
        let entry = w.printer_chip(&printers).unwrap();
        assert_eq!((entry.id.as_str(), entry.is_in_use, &*entry.text), ("p1s", true, "Ready"));
        let sections = w.printer_sections(&printers, &entry);
        for section in [Section::Temperatures, Section::Spools, Section::Move, Section::Profile] {
            assert!(sections.contains(&section), "{section:?} of {sections:?}");
        }
        w.remove_connection(&mut printers, "p1s");
        assert_eq!(w.printer_entries(&printers)[0].connection, None, "the preset stays");
    }

    #[test]
    fn a_new_connection_belongs_to_the_printer_that_has_none() {
        let mut w = workspace();
        let mut printers = printers();
        w.add_printer(&key(P1S), Some("Garage"), &Installed::default());
        let kept_under = w.my_printers()[0].connection.to_string();
        w.show(Surface::Printer(PrinterPage::Adding));
        printers.start_search();
        until(&mut w, &mut printers, |_, p| !p.search.is_running && p.search.found.len() == 2);
        let found = printers.search.found.clone();
        w.connect_found(&found[1]);
        assert_ne!(w.connecting.as_ref().unwrap().config.id, kept_under, "it is no P1S");
        w.connect_found(&found[0]);
        assert_eq!(*w.stage().printer(), PrinterPage::Connection);
        let form = w.connecting.as_mut().unwrap();
        assert!(form.is_found && !form.is_shut() && form.config.id == kept_under);
        form.access_code = pretend::ACCESS_CODE.into();
        let (mut config, credentials) = form.filled_in();
        config.trust = pretend::config("p1s", "").trust;
        printers.attempt(config, credentials);
        until(&mut w, &mut printers, |w, _| !w.prefs.connections.is_empty());
        assert_eq!(*w.stage().printer(), PrinterPage::One(kept_under));
        assert!(w.notes.iter().any(|note| note.text == "Connected to Workshop P1S"));
        w.tick();
        assert!(w.connecting.is_none(), "what was typed is gone with the page");
        assert!(is_known(&found[0], &w.prefs.connections) && !is_known(&found[1], &w.prefs.connections));
    }
}
