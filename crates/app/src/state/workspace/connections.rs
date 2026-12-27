//! The user's printers. One of them is one thing here: its preset, its connection, and what it is doing.

use rslicer_device::{
    Error, HostKind, JobId, JobState, Link, PrinterConfig, PrinterStatus, discovery::Found,
};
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
    /// The only name that it has anywhere in the interface.
    pub name: String,
    /// With its maker: `Bambu Lab P1S`. Empty if nobody knows.
    pub model: String,
    /// The model that has a picture of it.
    pub picture: Option<PresetKey>,
    /// Absent for connections to something that there is no preset for.
    pub preset: Option<PresetKey>,
    /// The preset is the user's, so it can be renamed and deleted.
    pub is_own: bool,
    /// Id of the connection, if there is one.
    pub connection: Option<String>,
    /// The project is for this printer.
    pub is_in_use: bool,
    pub mood: Mood,
    /// "42% · 1 h 03 min left", "Paused", "Ready".
    pub text: String,
    /// What stopped it: "The filament ran out."
    pub reason: Option<String>,
    /// The same in fewer words, the shortest last.
    pub brief: Vec<String>,
    /// A file is on its way there: how much of it has arrived.
    pub sending: Option<f32>,
    /// The print that is running, and how much of it is done as far as that is known.
    pub job: Option<(String, Option<f32>)>,
    /// When that print is over, as a time on the clock.
    pub ends: Option<String>,
    /// "112 of 260".
    pub layer: Option<String>,
    /// Where its connection goes.
    pub address: String,
    /// The spools that are loaded, by their colors, and whether it is the one in use.
    pub spools: Vec<(Vec<[u8; 4]>, bool)>,
    /// The time on the clock when it last answered, if it does not any more.
    pub seen: Option<String>,
}

impl PrinterEntry {
    /// Everything about its state in a line.
    pub fn whole_state(&self) -> String {
        match &self.reason {
            Some(reason) => format!("{}: {reason}", self.text),
            None => self.text.clone(),
        }
    }
}

impl PrinterEntry {
    /// How long its print still takes, where how far it is stands beside it.
    pub fn left(&self) -> &str {
        self.text.split_once("% · ").map_or(&*self.text, |(_, left)| left)
    }

    /// The most important thing about it: what stopped it, what it prints, or where it is.
    pub fn about(&self) -> String {
        match (&self.reason, &self.job, self.mood) {
            (Some(reason), ..) => reason.clone(),
            (_, Some((job, _)), _) => job.clone(),
            (.., Mood::Offline) => self.address.clone(),
            _ => self.model.clone(),
        }
    }

    fn matches(&self, query: &str) -> bool {
        let job = self.job.as_ref().map(|(job, _)| job.as_str()).unwrap_or_default();
        let text = format!("{} {} {job} {}", self.name, self.model, self.whole_state()).to_lowercase();
        query.to_lowercase().split_whitespace().all(|word| text.contains(word))
    }
}

/// What printers have in common, for finding those that matter now among many.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Crowd {
    NeedsYou,
    Printing,
    Ready,
    Offline,
}

impl Crowd {
    pub const ALL: [Self; 4] = [Self::NeedsYou, Self::Printing, Self::Ready, Self::Offline];

    pub fn of(entry: &PrinterEntry) -> Self {
        match entry.mood {
            Mood::Paused | Mood::Stopped | Mood::Blocked => Self::NeedsYou,
            _ if entry.sending.is_some() => Self::Printing,
            Mood::Printing | Mood::GettingReady => Self::Printing,
            Mood::Ready | Mood::Finished | Mood::Online => Self::Ready,
            Mood::NotConnected | Mood::Connecting | Mood::Offline => Self::Offline,
        }
    }

    /// "4 printing".
    pub fn count(self, count: usize) -> String {
        match self {
            Self::NeedsYou if count == 1 => "1 needs you".into(),
            Self::NeedsYou => format!("{count} need you"),
            Self::Printing => format!("{count} printing"),
            Self::Ready => format!("{count} ready"),
            Self::Offline => format!("{count} offline"),
        }
    }
}

/// Those that need somebody come first, then those that are free soonest.
fn by_need(entries: &mut [PrinterEntry]) {
    entries.sort_by_key(|entry| {
        let done = entry.job.as_ref().and_then(|(_, done)| *done).unwrap_or(0.0);
        (Crowd::of(entry), -(done * 1000.0) as i32)
    });
}

/// Those that are looked for, in the order of `by_need`.
pub fn among(entries: &[PrinterEntry], crowd: Option<Crowd>, query: &str) -> Vec<PrinterEntry> {
    let is_meant =
        |entry: &&PrinterEntry| crowd.is_none_or(|crowd| Crowd::of(entry) == crowd) && entry.matches(query);
    let mut shown: Vec<_> = entries.iter().filter(is_meant).cloned().collect();
    by_need(&mut shown);
    shown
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

impl Mine {
    /// The preset is in the library of the user, not in that of a maker or a project.
    fn is_own(&self) -> bool {
        self.kept_under.is_some()
    }

    /// The name that the user gave it, whichever part of it has that.
    fn name_with(&self, connection: Option<&PrinterConfig>) -> String {
        match connection {
            Some(config) if !self.is_own() && !config.name.trim().is_empty() => config.name.clone(),
            _ => self.name.clone(),
        }
    }
}

/// A printer of the user that waits for a connection.
#[derive(Clone, PartialEq, Debug)]
pub struct FreePrinter {
    /// What its connection has to be kept under.
    pub id: String,
    /// `None` if the user has not named it.
    pub name: Option<String>,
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
    /// With what can be done about it, and the error as it came up.
    Failed { why: String, is_file_gone: bool, raw: String, again: Again },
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

    /// What the user calls the printer behind a connection.
    pub fn name_of_connection(&self, id: &str) -> String {
        let mine = self.printers_here();
        let links = self.links(&mine);
        let connections = &self.prefs.connections;
        let index = connections.iter().position(|config| config.id == id);
        let printer = index.and_then(|index| mine.iter().zip(links).find(|(_, link)| *link == Some(index)));
        match (printer, index) {
            (Some((printer, _)), Some(index)) => printer.name_with(Some(&connections[index])),
            (None, Some(index)) => connections[index].name.clone(),
            _ => String::new(),
        }
    }

    /// The printer that is on show in Printers, unless it is about all of them or a new one. See [`PrinterEntry::id`].
    pub fn shown_printer(&self) -> Option<String> {
        let ids = || {
            let mine = self.printers_here();
            let links = self.links(&mine);
            let connections = &self.prefs.connections;
            let with_preset = mine.iter().zip(&links).map(|(printer, link)| match link {
                Some(index) => connections[*index].id.clone(),
                None => printer.key.to_string(),
            });
            let mut ids: Vec<String> = with_preset.collect();
            let alone = connections.iter().enumerate().filter(|(index, _)| !links.contains(&Some(*index)));
            ids.extend(alone.map(|(_, config)| config.id.clone()));
            ids
        };
        match self.stage.printer() {
            PrinterPage::One(id) => ids().contains(id).then(|| id.clone()),
            // There is nothing to choose from.
            PrinterPage::Overview => match <[String; 1]>::try_from(ids()) {
                Ok([only]) => Some(only),
                Err(_) => None,
            },
            PrinterPage::Adding | PrinterPage::Connection => None,
        }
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
                    name: printer.name_with(connection),
                    model: printer.model.as_deref().map(|model| self.model_name(model)).unwrap_or_default(),
                    picture: printer.model.as_deref().and_then(|model| self.pictured(model)),
                    preset: Some(printer.key.clone()),
                    is_own: printer.is_own(),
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

    fn pictured(&self, model: &str) -> Option<PresetKey> {
        self.shelf.models().find(model).map(|model| model.key.clone())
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

    /// What the user calls the printer of the project: the same name as at the top of the window.
    pub fn name_of_printer(&self) -> Option<String> {
        let mine = self.printers_here();
        let at = mine.iter().position(|printer| printer.is_in_use)?;
        let connection = self.links(&mine)[at].map(|index| &self.prefs.connections[index]);
        Some(mine[at].name_with(connection))
    }

    pub fn printer_entry(&self, printers: &Printers, id: &str) -> Option<PrinterEntry> {
        self.printer_entries(printers).into_iter().find(|entry| entry.id == id)
    }

    /// The printer at the top of the window. In Printers, it is the one on show, as the button beside it is about that; with
    /// all of them on show, there is none. Elsewhere it is that of the project, else the one that was last sent something.
    pub fn printer_chip(&self, printers: &Printers) -> Option<PrinterEntry> {
        let entries = self.printer_entries(printers);
        if self.stage.place() == Place::Printers {
            let shown = self.shown_printer()?;
            return entries.into_iter().find(|entry| entry.id == shown);
        }
        let rank =
            |entry: &PrinterEntry| (!entry.is_in_use, entry.connection.as_ref() != Some(&self.prefs.send_to));
        entries.into_iter().min_by_key(rank)
    }

    /// The settings of the printer that the project is for.
    pub fn show_printer_settings(&mut self) {
        self.show(Surface::Page(InspectorPage::Settings));
        self.show_scope(Scope::Printer, 0);
    }

    /// What there is to see and to do about a printer.
    pub fn printer_sections(&self, printers: &Printers, entry: &PrinterEntry) -> Vec<Section> {
        let mut sections = Vec::new();
        if let Some(id) = &entry.connection
            && let Some(status) = printers.status(id)
            && let Some(printer) = printers.printer(id)
            && !matches!(entry.mood, Mood::NotConnected | Mood::Connecting | Mood::Offline | Mood::Blocked)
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
            sections
                .extend((!printer::upkeep(printers, id, &can).is_empty()).then_some(Section::Maintenance));
        }
        sections.extend(entry.connection.is_some().then_some(Section::Connection));
        sections.extend((entry.preset.is_some() && entry.is_in_use).then_some(Section::Profile));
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
        let now = status.as_deref().filter(|status| status.link == Link::Online);
        let model = config.map(|config| match config.model.as_str() {
            "" => config.kind.label().to_owned(),
            model => self.model_name(model),
        });
        let job = now.filter(|status| status.activity.is_busy());
        let left = job.and_then(|status| printer::job(status)?.left);
        let is_stopped = matches!(mood, Mood::Paused | Mood::Stopped);
        let can = config.and_then(|config| printers.printer(&config.id));
        let can = can.map(|printer| printer.capabilities().controls).unwrap_or_default();
        let loaded = now.into_iter().flat_map(|status| {
            let used = crate::printers::spools::slot_in_use(status);
            let there = crate::printers::spools::spools(status).into_iter();
            let there = there.filter(|spool| spool.filament.loaded && !spool.filament.colors.is_empty());
            there.map(move |spool| (spool.filament.colors, used == Some(spool.id)))
        });
        let sending = config.and_then(|config| {
            transfers(printers, Some(&config.id)).into_iter().find_map(|transfer| match transfer.state {
                TransferState::Sending { fraction, .. } => Some(fraction.unwrap_or(0.0)),
                TransferState::Failed { .. } => None,
            })
        });
        let arrived = sending.map(|done| format!("{:.0}%", done * 100.0));
        PrinterEntry {
            id: config.map(|config| config.id.clone()).unwrap_or_default(),
            name: config.map(|config| config.name.clone()).unwrap_or_default(),
            model: model.unwrap_or_default(),
            picture: config.and_then(|config| self.pictured(&config.model)),
            preset: None,
            is_own: false,
            connection: config.map(|config| config.id.clone()),
            is_in_use: false,
            mood,
            text: match &arrived {
                Some(arrived) => format!("Receiving the file · {arrived}"),
                None => printer::state_text(mood, status.as_deref()),
            },
            reason: now.filter(|_| is_stopped).and_then(|status| printer::reason(status, &can)),
            brief: match arrived {
                Some(arrived) => vec![format!("Receiving {arrived}"), arrived],
                None => printer::brief_texts(mood, status.as_deref()),
            },
            sending,
            job: job.and_then(|status| {
                Some((printer::print_name(&status.job.as_ref()?.name), printer::progress(status)))
            }),
            // Nobody knows how long a pause lasts.
            ends: left
                .filter(|_| mood != Mood::Paused)
                .and_then(|left| printer::done_at(self.clock, &chrono::Local::now(), left)),
            layer: job.and_then(|status| printer::job(status)?.layer),
            address: config.map(|config| config.address.clone()).unwrap_or_default(),
            spools: loaded.collect(),
            seen: config
                .filter(|_| mood == Mood::Offline)
                .and_then(|config| printers.last_seen(&config.id))
                .map(|seen| self.clock.time(&seen)),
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
        if let Some(printer) = self.printer_for(found) {
            (config.id, config.name) = (printer.id, printer.name.unwrap_or(config.name));
        }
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
        if let Some(printer) = self.free_printer(|printer| printer.is_in_use) {
            (config.id, config.name) = (printer.id, printer.name.unwrap_or_default());
        }
        self.show_form(ConnectionForm::new(config));
    }

    /// Which of the user's printers one that announced itself most likely is.
    pub fn printer_for(&self, found: &Found) -> Option<FreePrinter> {
        let model = &self.shelf.models().find(&found.model)?.called;
        self.free_printer(|printer| printer.model.as_ref() == Some(model))
    }

    /// A printer that has no connection yet.
    fn free_printer(&self, is_it: impl Fn(&Mine) -> bool) -> Option<FreePrinter> {
        let mine = self.printers_here();
        let links = self.links(&mine);
        let free = mine.iter().zip(links).filter(|(printer, link)| link.is_none() && is_it(printer));
        let mut free = free.filter_map(|(printer, _)| {
            let id = printer.kept_under.clone()?;
            let model = printer.model.as_deref().and_then(|model| self.shelf.models().find(model));
            // As long as it is called like its model, the user has not named it.
            let is_named = model.is_none_or(|model| ![&model.name, &model.called].contains(&&printer.name));
            Some(FreePrinter { id, name: is_named.then(|| printer.name.clone()) })
        });
        free.find(|printer| self.connection(&printer.id).is_none())
    }

    pub fn edit_connection(&mut self, id: &str) {
        if let Some(mut config) = self.connection(id).cloned() {
            config.name = self.name_of_connection(id);
            self.show_form(ConnectionForm { is_new: false, ..ConnectionForm::new(config) });
        }
    }

    /// What to have at hand for connecting the printer of the project.
    pub fn what_it_takes(&self) -> &'static str {
        match self.usual_connection() {
            HostKind::BambuLan => "You need the access code from the printer’s screen.",
            _ => "It has to be switched on and in the same network as this computer.",
        }
    }

    /// Gives a printer another name, wherever it is noted down.
    pub fn rename_printer(&mut self, id: &str, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let mine = self.printers_here();
        let at = self.prefs.connections.iter().position(|config| config.id == id);
        let links = self.links(&mine);
        let is_it = |printer: &Mine, link: Option<usize>| match at {
            Some(at) => link == Some(at),
            None => printer.key.to_string() == id,
        };
        let printer = mine.iter().zip(links).find(|(printer, link)| is_it(printer, *link));
        if let Some(at) = at {
            self.prefs.connections[at].name = name.into();
        }
        if let Some((printer, _)) = printer.filter(|(printer, _)| printer.is_own() && printer.name != name) {
            self.rename_preset(Kind::Printer, &printer.key.clone(), name);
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

    /// Forgets the connection of a printer, or the printer if it has none. The settings come back with *Undo*.
    pub fn remove_printer(&mut self, printers: &mut Printers, id: &str) {
        if self.connection(id).is_some() {
            return self.remove_connection(printers, id);
        }
        let Some(entry) = self.printer_entry(printers, id).filter(|entry| entry.is_own) else { return };
        if let Some(preset) = entry.preset {
            self.delete_preset(Kind::Printer, &preset);
            self.show(Surface::Printer(PrinterPage::Overview));
        }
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
        self.go_on_after_unloading(printers);
        for job in std::mem::take(&mut self.retries) {
            printers.retry(job);
        }
        for parcel in std::mem::take(&mut self.parcels) {
            // How far it is stands on the button that sent it, and what became of it is said when it is over.
            if !printers.send(parcel) {
                self.fail("The file was not sent: there is no connection to the printer.");
            }
        }
    }

    /// Whether anything on the screen depends on what printers report.
    pub fn shows_printers(&self) -> bool {
        !self.is_hidden
            && self.stage.sheet().is_none()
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
                let (id, name) = (config.id.clone(), config.name.clone());
                match self.prefs.connections.iter_mut().find(|known| known.id == id) {
                    Some(known) => *known = *config,
                    None => {
                        self.note(NoteKind::Success, format!("Connected to {name}"), None);
                        self.suggest_presets(&config);
                        self.prefs.connections.push(*config);
                    }
                }
                // The form had the name that the printer has here, or that the user would rather have.
                self.rename_printer(&id, &name);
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
            Event::Refused(id, error) => self.order_refused(&id, &error),
            Event::Began(id, sent) => _ = self.prefs.sent.insert(id, sent),
            Event::Rests(id) => _ = self.prefs.sent.remove(&id),
            Event::Uploaded(job) => {
                let printer = self.name_of_connection(&job.printer);
                let name = printer::print_name(&job.name);
                match &job.state {
                    JobState::Done(done) => {
                        let text = match (&done.message, done.started) {
                            (Some(message), _) => format!("{printer}: {message}"),
                            (None, true) => format!("{printer} starts printing {name}"),
                            (None, false) => format!("{name} is on {printer} now"),
                        };
                        let is_seen = self.watches(&job.printer);
                        let watch = NoteAction::Watch(job.printer.clone());
                        self.note(NoteKind::Success, text, (done.started && !is_seen).then_some(watch));
                        if let Some(url) = &done.open_url {
                            self.requests.push(Request::OpenPage(url.clone()));
                        }
                    }
                    JobState::Failed(error) => {
                        // Its page says it already, with what can be done.
                        let is_sending = *self.stage.page() == InspectorPage::Send
                            && self.stage.place().is_of_project()
                            && self.prefs.send_to == job.printer;
                        if !is_sending && !self.watches(&job.printer) {
                            let text = format!("{name} was not printed. {}", printer::error_text(error));
                            let again = NoteAction::SendAgain(job.printer.clone(), job.id);
                            self.note(NoteKind::Error, text, Some(again));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Whether the page of this printer is on show.
    pub fn watches(&self, id: &str) -> bool {
        self.stage.place() == Place::Printers && self.shown_printer().as_deref() == Some(id)
    }

    fn order_refused(&mut self, id: &str, error: &Error) {
        self.sending.unloads = false;
        self.fail(format!("{}: {}", self.name_of_connection(id), printer::error_text(error)));
    }

    /// Prints what was sent to a printer last once more.
    pub(in crate::state) fn print_again(&mut self, printers: &mut Printers, id: &str) {
        let Some(mut parcel) = printers.last_parcel(id) else { return };
        if printer::print_number(&parcel.job.remote_name).1.is_some() {
            parcel.job.remote_name =
                crate::state::sending::numbered(&parcel.job.remote_name, self.prefs.next_print());
        }
        if let Some(sent) = &mut parcel.sent {
            sent.name.clone_from(&parcel.job.remote_name);
        }
        self.parcels.push(parcel);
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
                why: printer::error_text(error),
                is_file_gone: matches!(&**error, Error::File(e) if e.kind() == std::io::ErrorKind::NotFound),
                raw: format!("{}: {error}", job.name),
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
        Some(Transfer { job: job.id, printer: job.printer, name: printer::print_name(&job.name), state })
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
        assert_eq!(w.printer_sections(&printers, &entry), [Section::Profile]);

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
        until(&mut w, &mut printers, |w, p| w.printer_entries(p)[0].mood == Mood::Ready);
        assert!(w.printer_chip(&printers).is_none(), "all of them are on show, so none is the one");
        let entry = w.printer_entries(&printers).swap_remove(0);
        assert_eq!((entry.id.as_str(), entry.is_in_use, &*entry.text), ("p1s", true, "Ready"));
        let sections = w.printer_sections(&printers, &entry);
        for section in [Section::Temperatures, Section::Spools, Section::Move, Section::Profile] {
            assert!(sections.contains(&section), "{section:?} of {sections:?}");
        }
        w.remove_connection(&mut printers, "p1s");
        assert_eq!(w.printer_entries(&printers)[0].connection, None, "the preset stays");
        let id = w.printer_entries(&printers)[0].id.clone();
        w.remove_printer(&mut printers, &id);
        assert!(w.my_printers().is_empty());
    }

    #[test]
    fn a_printer_has_one_name_everywhere() {
        let mut w = workspace();
        let printers = printers();
        w.add_printer(&key(P1S), None, &Installed::default());
        w.prefs.connections = vec![pretend::config("p1s", "Workshop P1S")];
        let entry = w.printer_entries(&printers).remove(0);
        assert_eq!((entry.name.as_str(), w.name_of_connection("p1s").as_str()), ("P1S", "P1S"));
        w.rename_printer("p1s", " Garage ");
        let entry = w.printer_entries(&printers).remove(0);
        assert_eq!((&*entry.name, &*w.connection("p1s").unwrap().name), ("Garage", "Garage"));
        assert_eq!(w.preset_name(Scope::Printer, 0), "Garage");
        w.edit_connection("p1s");
        assert_eq!(w.connecting.as_ref().unwrap().config.name, "Garage");

        assert_eq!(w.name_of_printer().as_deref(), Some("Garage"));
        // The printer of the maker stands for that of the user.
        w.choose_printer(&key(P1S));
        assert_eq!(w.name_of_printer().as_deref(), Some("Garage"));

        // Without a preset of the user's, the connection has the name.
        w.prefs.connections.push(PrinterConfig {
            id: "v".into(),
            name: "Voron".into(),
            ..Default::default()
        });
        w.rename_printer("v", "Trident");
        assert_eq!(w.name_of_connection("v"), "Trident");
        w.rename_printer("v", "  ");
        assert_eq!(w.name_of_connection("v"), "Trident");
    }

    #[test]
    fn one_printer_is_on_show_without_choosing_it() {
        let mut w = workspace();
        w.add_printer(&key(P1S), Some("Garage"), &Installed::default());
        w.show(Surface::Place(Place::Printers));
        let id = w.printer_entries(&printers())[0].id.clone();
        assert_eq!((w.shown_printer(), w.has_inspector()), (Some(id.clone()), true));
        w.prefs.connections.push(PrinterConfig {
            id: "v".into(),
            name: "Voron".into(),
            ..Default::default()
        });
        assert_eq!((w.shown_printer(), w.has_inspector()), (None, false), "there are several");
        w.show(Surface::Printer(PrinterPage::One(id.clone())));
        assert_eq!(w.shown_printer(), Some(id));
        w.show(Surface::Printer(PrinterPage::One("gone".into())));
        assert_eq!(w.shown_printer(), None);
        w.show(Surface::Printer(PrinterPage::Adding));
        assert!(!w.has_inspector());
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
        assert!(w.notes.iter().any(|note| note.text == "Connected to Garage"), "that is its name here");
        w.tick();
        assert!(w.connecting.is_none(), "what was typed is gone with the page");
        assert!(is_known(&found[0], &w.prefs.connections) && !is_known(&found[1], &w.prefs.connections));
    }
}
