//! The page that sends a print: to which printer, from which spools, and what speaks against it.

use std::sync::Arc;

use rslicer_device::{
    AfterUpload, Capabilities, HostKind, Link, Nozzle, PrintOptions, PrintSwitches, PrinterConfig,
    PrinterStatus, SlotId, Storage, UploadJob,
};

use rslicer_model::PlateId;
use rslicer_ui::Icon;

use super::color_words::color_name;
use super::command::Command;
use super::printer::{Complaint, Mood, complaints, error_text, print_number, progress_text};
use super::result::duration;
use super::tone::{Notice, Tone};
use super::workspace::{
    Details, Look, NoteKind, NozzleChange, Order, PrinterEntry, Workspace, counted, plate_label,
};
use crate::printers::Printers;
use crate::printers::spools::{
    Fit, Need, Spool, assign, choice, fit, is_blocked_by_holder, is_other_color, spools,
};

/// Why a harmful file cannot be sent yet.
const NOT_ACCEPTED: &str = "This file can harm the printer. Say above that you want to send it anyway.";
const NO_CONNECTION: &str = "There is no connection to the printer.";

/// What the user chose on the page so far.
pub struct Sending {
    /// The spool for each filament, as far as there is one that fits or that the user chose. For this printer and these
    /// filaments only.
    chosen: Vec<Option<SlotId>>,
    chosen_for: (String, Vec<Need>),
    /// The name on the printer, if the user changed it.
    name: Option<String>,
    storage: String,
    options: PrintOptions,
    /// The harm that the user accepts, of the printer with this id.
    accepted: (String, Vec<String>),
    /// The page was opened to send the file without printing it.
    pub(super) is_file_only: bool,
    /// The print starts as soon as the filament of the spool holder has come out.
    pub(super) unloads: bool,
}

impl Default for Sending {
    fn default() -> Self {
        Self {
            chosen: Vec::new(),
            chosen_for: Default::default(),
            name: None,
            storage: String::new(),
            options: PrintOptions { level_bed: true, ..PrintOptions::default() },
            accepted: Default::default(),
            is_file_only: false,
            unloads: false,
        }
    }
}

impl Sending {
    /// Keeps the options, which people tend to want again.
    pub(super) fn close(&mut self) {
        *self = Self { options: std::mem::take(&mut self.options), ..Self::default() };
    }
}

/// Everything on the page.
pub struct SendPage {
    /// Of the plate, or of the file on show.
    pub title: String,
    /// To show a picture of it. `None` for a file.
    pub plate: Option<PlateId>,
    /// "4 h 57 min".
    pub time: String,
    /// "86 g · 160 layers".
    pub amount: String,
    /// The build surface; the printer it was sliced for.
    pub facts: Vec<String>,
    pub exceptions: Option<Exceptions>,
    /// The user's printers. Without any, the page offers to add one.
    pub printers: Vec<SendTarget>,
    /// The one that is chosen, as everywhere else.
    pub chosen: Option<PrinterEntry>,
    /// What the button at the top of the window does while the page is open. `None` without printers.
    pub next: Option<SendButton>,
    /// The same without heeding a warning.
    pub anyway: Option<SendButton>,
    /// Only sending the file, or printing it if the page is about sending.
    pub other: Option<SendButton>,
    /// Filament is on its way out, and then the print starts.
    pub is_unloading: bool,
    /// `None` until a printer is chosen and connected.
    pub delivery: Option<Delivery>,
    /// Said right below the printer.
    pub notices: Vec<Notice>,
}

/// What is printed otherwise than the settings of the print say: the last chance to see it.
pub struct Exceptions {
    pub notice: Notice,
    /// How many more there are, with all of them.
    pub more: Option<(usize, Details)>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SendTarget {
    pub id: String,
    pub name: String,
    /// How it is doing, or what it is if that speaks against it.
    pub detail: String,
    pub mood: Mood,
    pub is_chosen: bool,
}

pub struct Delivery {
    config: PrinterConfig,
    is_bundle: bool,
    /// `None` if the printer does not take a choice of spools.
    pub spools: Option<Vec<SpoolLine>>,
    /// What there is to choose from for each of them.
    pub choices: Vec<Spool>,
    pub switches: Vec<Switch>,
    /// Only if there are several.
    pub storages: Vec<StorageLine>,
    pub name: String,
    /// What it is called if the user does not say.
    pub usual_name: String,
    /// What the printer reports.
    pub complaints: Vec<Complaint>,
    /// The print was sliced for another nozzle than the one in the printer.
    pub nozzle: Option<Notice>,
    /// Filament from the holder has to come out first.
    pub unload: Option<Unload>,
    pub notices: Vec<Notice>,
    /// That the file can harm the printer, and whether the user accepts exactly that.
    pub harm: Option<(Notice, bool)>,
    accepted: Vec<String>,
    /// Why it cannot be printed, or not even be sent.
    pub print: Result<(), &'static str>,
    pub store: Result<(), &'static str>,
    /// The nozzle that is needed and the one that is there, in mm.
    other_nozzle: Option<(f64, f64)>,
}

/// A filament and where it comes from.
#[derive(Clone, PartialEq, Debug)]
pub struct SpoolLine {
    /// As in the project.
    pub number: usize,
    pub material: String,
    pub color: [u8; 3],
    pub grams: f32,
    pub chosen: Option<SlotId>,
    pub chosen_color: Option<[u8; 4]>,
    /// What is not as the print needs it.
    pub notice: Option<Notice>,
    /// Nothing that is loaded fits.
    pub is_missing: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SwitchKind {
    Level,
    CalibrateFlow,
    CalibrateVibration,
    InspectFirstLayer,
    SelfTest,
    Timelapse,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Switch {
    pub kind: SwitchKind,
    pub is_on: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct StorageLine {
    pub path: String,
    pub name: String,
    /// "12.4 GB free", as far as it is known.
    pub detail: String,
    pub is_chosen: bool,
}

pub struct Unload {
    pub notice: Notice,
    /// Whether it can be ordered from here.
    pub can: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SendAct {
    Print,
    /// Only send the file.
    Store,
    /// Slice for a nozzle of this size, in mm.
    SliceFor(f64),
    /// Empty the spool holder first.
    UnloadAndPrint,
    /// Do not print after that.
    StayUnloaded,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SendButton {
    pub label: String,
    pub icon: Icon,
    pub act: SendAct,
    /// Why it cannot be pressed.
    pub obstacle: Option<&'static str>,
}

impl SendButton {
    fn new(label: impl Into<String>, icon: Icon, act: SendAct) -> Self {
        Self { label: label.into(), icon, act, obstacle: None }
    }

    fn unless(self, able: Result<(), &'static str>) -> Self {
        Self { obstacle: able.err(), ..self }
    }
}

impl SwitchKind {
    const ALL: [Self; 6] = [
        Self::Level,
        Self::CalibrateFlow,
        Self::CalibrateVibration,
        Self::InspectFirstLayer,
        Self::SelfTest,
        Self::Timelapse,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Level => "Level the bed first",
            Self::CalibrateFlow => "Calibrate the flow",
            Self::CalibrateVibration => "Calibrate vibrations",
            Self::InspectFirstLayer => "Check the first layer",
            Self::SelfTest => "Test the printer first",
            Self::Timelapse => "Record a timelapse",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Level => "Takes a few minutes and avoids first layer trouble",
            Self::CalibrateFlow => "For filaments the printer does not know",
            Self::CalibrateVibration => "After moving the printer",
            Self::InspectFirstLayer => "Stops if it went wrong",
            Self::SelfTest => "Checks motors, heaters and sensors before it starts",
            Self::Timelapse => "The video stays on the printer",
        }
    }

    fn is_offered(self, able: &PrintSwitches) -> bool {
        match self {
            Self::Level => able.level_bed,
            Self::CalibrateFlow => able.calibrate_flow,
            Self::CalibrateVibration => able.calibrate_vibration,
            Self::InspectFirstLayer => able.inspect_first_layer,
            Self::SelfTest => able.self_test,
            Self::Timelapse => able.timelapse,
        }
    }

    fn of(self, options: &mut PrintOptions) -> &mut bool {
        match self {
            Self::Level => &mut options.level_bed,
            Self::CalibrateFlow => &mut options.calibrate_flow,
            Self::CalibrateVibration => &mut options.calibrate_vibration,
            Self::InspectFirstLayer => &mut options.inspect_first_layer,
            Self::SelfTest => &mut options.self_test,
            Self::Timelapse => &mut options.timelapse,
        }
    }
}

/// What is known about the printer that a print could go to.
struct Target {
    config: PrinterConfig,
    status: Option<Arc<PrinterStatus>>,
    able: Capabilities,
}

impl Target {
    fn online(&self) -> Option<&PrinterStatus> {
        self.status.as_deref().filter(|status| status.link == Link::Online)
    }

    /// Why no print can start.
    fn obstacle(&self) -> Option<&'static str> {
        let Some(status) = self.online() else { return Some(NO_CONNECTION) };
        if status.commands_locked {
            Some("This printer can be watched but not controlled yet. Its page says why.")
        } else if status.activity.is_busy() {
            Some("The printer is busy. You can send the file now and start it later.")
        } else if status.storage_ready == Some(false) {
            Some("The printer has no memory card or USB stick to put the file on.")
        } else {
            None
        }
    }
}

/// What became of the look through a file that was not made here.
#[derive(Default)]
struct Checked {
    notices: Vec<Notice>,
    harm: Option<(Notice, bool)>,
    accepted: Vec<String>,
    obstacle: Option<&'static str>,
}

impl Workspace {
    /// The page as it is now. `None` if there is nothing to send, because the plate has to be sliced first.
    pub fn send_page(&mut self, printers: &mut Printers) -> Option<SendPage> {
        let plate = self.plate();
        let is_viewing = self.is_viewing();
        let summary = self.summary(plate).filter(|_| is_viewing || self.is_sliced(plate))?;
        let title = if is_viewing { self.name() } else { self.document().plate_name(plate) };
        let amount = format!("{:.0} g · {}", summary.grams, counted(summary.layers, "layer"));
        let time = duration(summary.seconds);
        let mut facts = Vec::new();
        let mut exceptions = None;
        if !is_viewing {
            let (surfaces, surface) = self.build_plates();
            if surfaces.len() > 1 {
                // The printer does not notice when another one is on it.
                facts.push(format!("On the {}", plate_label(surface)));
            }
            if let Some(origin) = self.printer_origin() {
                facts.push(format!("For “{}”. {origin}", self.name_of_printer().unwrap_or_default()));
            }
            exceptions = self.exceptions();
        }
        let mut notices = Vec::new();
        let targets = self.targets(printers);
        let target = self.target(printers, &mut notices);
        let delivery = target.and_then(|target| self.delivery(printers, target, &mut notices));
        let plate = (!is_viewing).then_some(plate);
        let entries = self.printer_entries(printers);
        let send_to = &self.prefs.send_to;
        let chosen = entries.into_iter().find(|entry| entry.connection.as_ref() == Some(send_to));
        let [next, anyway, other] = self.send_buttons(delivery.as_ref(), chosen.is_some());
        let next = next.filter(|_| !targets.is_empty());
        Some(SendPage {
            title,
            plate,
            time,
            amount,
            facts,
            exceptions,
            printers: targets,
            chosen,
            next,
            anyway,
            other,
            is_unloading: self.sending.unloads,
            delivery,
            notices,
        })
    }

    /// What the page is called: "Print Plate 1".
    pub fn send_title(&self) -> String {
        let name = if self.is_viewing() { self.name() } else { self.document().plate_name(self.plate()) };
        format!("{} {name}", if self.sending.is_file_only { "Send" } else { "Print" })
    }

    fn exceptions(&mut self) -> Option<Exceptions> {
        const FEW: usize = 5;
        const MOST: usize = 12;
        let own = self.own_settings();
        let (heading, mut lines) = own.told();
        if lines.is_empty() {
            return None;
        }
        let risky = own.risky();
        let shown = lines.len().min(risky.clamp(FEW, MOST));
        let rest = lines.len() - shown;
        lines.truncate(shown);
        let tone = if risky > 0 { Tone::Warning } else { Tone::Plain };
        let text = format!("{heading}\n{}", lines.join("\n"));
        Some(Exceptions { notice: Notice::new(tone, text), more: (rest > 0).then(|| (rest, own.details())) })
    }

    /// Whether what is on show was sliced for another model than this printer is.
    fn is_other_model(&self, config: &PrinterConfig) -> bool {
        let model = self.sliced_for();
        !model.is_empty()
            && self.shelf.models().find(&config.model).is_some_and(|known| known.called != model)
    }

    fn targets(&mut self, printers: &Printers) -> Vec<SendTarget> {
        let connections = self.prefs.connections.clone();
        let offers: Vec<_> = connections
            .iter()
            .map(|config| {
                let status = printers.status(&config.id);
                let mood = Mood::of(status.as_deref(), printers.unusable(&config.id).is_some());
                (config, status, mood, self.is_other_model(config))
            })
            .collect();
        if !offers.iter().any(|(config, ..)| config.id == self.prefs.send_to) {
            // The likely one is of the right kind and idle.
            let best = offers.iter().min_by_key(|(_, status, _, is_other)| {
                let is_idle =
                    status.as_ref().is_some_and(|s| s.link == Link::Online && !s.activity.is_busy());
                (*is_other, !is_idle)
            });
            // Not stored while printers are still connecting, or the first one would always win.
            let is_settled = offers.iter().all(|(.., mood, _)| *mood != Mood::Connecting);
            if let Some((config, ..)) = best.filter(|_| is_settled) {
                self.prefs.send_to.clone_from(&config.id);
            }
        }
        let line = |(config, status, mood, is_other): &(&PrinterConfig, Option<Arc<_>>, Mood, bool)| {
            let progress = status.as_deref().and_then(progress_text);
            SendTarget {
                id: config.id.clone(),
                name: self.name_of_connection(&config.id),
                detail: match progress {
                    Some(progress) => progress,
                    None if *is_other => self.model_name(&config.model),
                    None => mood.label().to_owned(),
                },
                mood: *mood,
                is_chosen: config.id == self.prefs.send_to,
            }
        };
        offers.iter().map(line).collect()
    }

    fn target(&self, printers: &Printers, notices: &mut Vec<Notice>) -> Option<Target> {
        let chosen = &self.prefs.send_to;
        let config = self.prefs.connections.iter().find(|config| config.id == *chosen)?.clone();
        // Files on show are looked through, which finds this too.
        if !self.is_viewing() && self.is_other_model(&config) {
            let model = self.sliced_for();
            let text = format!(
                "This was sliced for the {model}. On {}, it may fail or cause damage.",
                self.name_of_connection(&config.id)
            );
            notices.push(Notice::new(Tone::Warning, text));
        }
        let status = printers.status(&config.id);
        if let Some(status) = &status
            && let Link::Offline(error) | Link::Blocked(error) = &status.link
        {
            notices.push(Notice::new(Tone::Plain, error_text(error)));
        }
        let able = printers.printer(&config.id)?.capabilities();
        Some(Target { config, status, able })
    }

    /// `None` if the printer cannot read the file at all.
    fn delivery(
        &mut self,
        printers: &mut Printers,
        target: Target,
        above: &mut Vec<Notice>,
    ) -> Option<Delivery> {
        let is_viewing = self.is_viewing();
        let is_package = self.viewed_file().is_some_and(|path| {
            path.file_name().is_some_and(|name| name.to_string_lossy().to_lowercase().ends_with(".3mf"))
        });
        let is_bambu = target.config.kind == HostKind::BambuLan;
        let is_bundle = if is_viewing { is_package } else { target.able.accepts_3mf };
        if is_viewing && is_bundle != target.able.accepts_3mf && (is_bambu || is_package) {
            let text = if is_package {
                "This printer cannot read .gcode.3mf files."
            } else {
                "This printer only prints .gcode.3mf files. Open the project and slice it to print it here."
            };
            above.push(Notice::new(Tone::Warning, text));
            return None;
        }

        let id = target.config.id.clone();
        let needs = self.needs();
        let has_spools = target.able.assign_spools
            && target.status.as_ref().is_some_and(|status| !status.filaments.is_empty());
        let mut choices = Vec::new();
        let mut lines = None;
        let mut is_complete = true;
        if let Some(status) = target.status.as_ref().filter(|_| has_spools) {
            choices = spools(status);
            // Nothing can be printed from an empty slot.
            choices.retain(|spool| spool.filament.loaded || spool.id.is_external());
            let extruders = status.nozzles.len();
            self.sending.map(&id, &needs, &choices, extruders);
            let of = |(need, chosen): (&Need, &Option<SlotId>)| line(need, *chosen, &choices, extruders);
            let (all, fits): (Vec<_>, Vec<_>) = needs.iter().zip(&self.sending.chosen).map(of).unzip();
            is_complete = fits.into_iter().all(|fits| fits);
            lines = Some(all);
        }

        let complaints_now = target.online().map(complaints).unwrap_or_default();
        let mut notices: Vec<Notice> = Vec::new();
        let mut unload = None;
        if let Some(status) = target.online().filter(|_| has_spools)
            && is_blocked_by_holder(status, self.sending.chosen.iter().flatten().copied())
        {
            let order = rslicer_device::Command::UnloadFilament;
            let text = "Filament from the spool holder is still in the extruder.\nIt has to come out before the printer \
                        can load one of these spools.";
            unload = Some(Unload {
                notice: Notice::new(Tone::Warning, text),
                can: target.able.controls.change_filament && order.check(status.activity).is_ok(),
            });
        }
        notices.extend(self.shortages(&needs, &choices));
        let obstacle = target.obstacle();
        if let Some(text) = obstacle.filter(|_| target.online().is_some()) {
            notices.push(Notice::new(Tone::Plain, text));
        }
        let nozzles = target.status.as_ref().map_or(&[][..], |status| &status.nozzle_info);
        let mut other = other_nozzle(&self.nozzles_needed(), nozzles);
        let mut checked = Checked::default();
        if is_viewing {
            let is_told = nozzles.iter().any(|nozzle| nozzle.diameter.is_some());
            let sizes = if is_told { Vec::new() } else { self.usual_nozzles(&target.config) };
            let other = other.take().or_else(|| other_size(&self.nozzles_needed(), &sizes));
            checked = self.check_file(&target.config, other);
            notices.append(&mut checked.notices);
        }
        let nozzle = other.map(|(needed, there)| {
            let text = format!(
                "There is a {there} mm nozzle in the printer.\nThis was sliced for {needed} mm. Slice again, or change the \
                 nozzle at the printer."
            );
            Notice::new(Tone::Warning, text)
        });
        let can_print = target.able.print_after_upload || target.able.start_stored;
        let print = match obstacle.or(checked.obstacle) {
            _ if !can_print => Err("This printer only takes files."),
            Some(why) => Err(why),
            None if !is_complete => Err("Choose a spool for every filament first."),
            None => Ok(()),
        };
        let no_connection = target.online().is_none().then_some(NO_CONNECTION);
        let store = checked.obstacle.or(no_connection).map_or(Ok(()), Err);
        let usual_name = self.remote_name(is_bundle);
        let sending = &mut self.sending;
        let switches = SwitchKind::ALL.into_iter().filter(|kind| kind.is_offered(&target.able.print_options));
        let switches = switches.map(|kind| Switch { kind, is_on: *kind.of(&mut sending.options) }).collect();
        Some(Delivery {
            config: target.config,
            is_bundle,
            spools: lines,
            choices,
            switches,
            storages: storage_lines(printers.storages(&id), &sending.storage),
            name: sending.name.clone().unwrap_or_else(|| usual_name.clone()),
            usual_name,
            complaints: complaints_now,
            nozzle,
            unload,
            notices,
            harm: checked.harm,
            accepted: checked.accepted,
            print,
            store,
            other_nozzle: other,
        })
    }

    /// The next step, the same step against a warning, and the other thing to do with the file.
    fn send_buttons(&self, page: Option<&Delivery>, has_printer: bool) -> [Option<SendButton>; 3] {
        let print = SendButton::new("Start print", Icon::Play, SendAct::Print);
        let store = SendButton::new("Send without printing", Icon::Upload, SendAct::Store);
        let Some(page) = page else {
            // The page says why.
            let why = if has_printer {
                "This cannot be printed on this printer now."
            } else {
                "Choose a printer first."
            };
            return [Some(print.unless(Err(why))), None, None];
        };
        let store = store.unless(page.store);
        let print = print.unless(page.print);
        if self.sending.is_file_only {
            return [Some(store), None, page.print.is_ok().then_some(print)];
        }
        let anyway = SendButton { label: "Print anyway".into(), ..print.clone() };
        let is_incomplete = page.spools.iter().flatten().any(|line| line.chosen.is_none());
        let is_blocked = page.store.is_err() || page.print.is_err() && !is_incomplete;
        let next = match (&page.other_nozzle, &page.unload) {
            _ if self.sending.unloads => SendButton::new("Unloading", Icon::ArrowUp, SendAct::StayUnloaded),
            _ if page.harm.is_some() => return [Some(anyway), None, Some(store)],
            _ if is_blocked => print,
            _ if is_incomplete => SendButton { label: "Choose a spool".into(), icon: Icon::Spool, ..print },
            (Some((_, there)), _) => match self.nozzle_of_size(*there) {
                Some(size) => {
                    let label = format!("Slice again for {size} mm");
                    SendButton::new(label, Icon::Layers, SendAct::SliceFor(size))
                }
                None => return [Some(anyway), None, Some(store)],
            },
            (None, Some(unload)) if unload.can => {
                SendButton::new("Unload and print", Icon::ArrowUp, SendAct::UnloadAndPrint)
            }
            _ => print,
        };
        let is_other_way = matches!(next.act, SendAct::SliceFor(_) | SendAct::UnloadAndPrint);
        [Some(next), is_other_way.then_some(anyway), Some(store)]
    }

    /// A size that the only nozzle of the project's printer can have.
    fn nozzle_of_size(&self, wanted: f64) -> Option<f64> {
        let cards = self.nozzle_cards();
        let [card] = &cards[..] else { return None };
        let sizes = card.sizes.iter().map(|(size, _)| *size);
        sizes.into_iter().find(|size| !self.is_viewing() && (size - wanted).abs() < 0.02)
    }

    /// Spools that run out before the print is done, as far as the printer knows what is left.
    fn shortages(&self, needs: &[Need], spools: &[Spool]) -> Vec<Notice> {
        let short = |spool: &Spool| {
            let taken =
                needs.iter().zip(&self.sending.chosen).filter(|(_, chosen)| **chosen == Some(spool.id));
            let needed: f32 = taken.map(|(need, _)| need.grams).sum();
            let left = spool.filament.grams_left().filter(|left| *left < needed)?;
            // Weights are only known roughly.
            let text = format!(
                "{} has about {left:.0} g, this needs {:.0} g.\nThe print pauses when it runs out, until another spool is loaded.",
                spool.name,
                needed.ceil()
            );
            Some(Notice::new(Tone::Warning, text))
        };
        spools.iter().filter_map(short).collect()
    }

    /// Says what is known about a file that was not made here.
    fn check_file(&mut self, printer: &PrinterConfig, other_nozzle: Option<(f64, f64)>) -> Checked {
        let look = self.inspect(printer);
        let mut text = "This file was not sliced here, so it cannot be checked completely.".to_owned();
        match &look {
            Look::Running => text += " Looking through it…",
            Look::Done(inspected) if !inspected.is_known => {
                text += " It is not known what printer this is, so only temperatures were checked.";
            }
            _ => {}
        }
        if let Look::Done(inspected) = &look
            && let Some(note) = &inspected.note
        {
            text += "\n";
            text += note;
        }
        let mut checked = Checked { notices: vec![Notice::new(Tone::Plain, text)], ..Checked::default() };
        let inspected = match look {
            Look::Running => {
                checked.obstacle = Some("The file is still being checked.");
                return checked;
            }
            Look::Failed(error) => {
                checked.notices.push(Notice::new(Tone::Danger, error));
                checked.obstacle = Some("The file could not be checked.");
                return checked;
            }
            Look::Done(inspected) => inspected,
        };
        let mut harms = inspected.harms.clone();
        harms.extend(other_nozzle.map(|(needed, there)| {
            format!("It was made for a {needed} mm nozzle, but there is a {there} mm nozzle in the printer.")
        }));
        if harms.is_empty() {
            return checked;
        }
        let text = format!("This file can harm the printer:\n{}", harms.join("\n"));
        // An answer counts for exactly this.
        let is_accepted = self.sending.accepted == (printer.id.clone(), harms.clone());
        if !is_accepted {
            self.sending.accepted = Default::default();
            checked.obstacle = Some(NOT_ACCEPTED);
        }
        checked.harm = Some((Notice::new(Tone::Danger, text), is_accepted));
        checked.accepted = harms;
        checked
    }

    // ---- What the user decides ----

    pub fn send_to(&mut self, id: &str) {
        self.prefs.send_to = id.into();
    }

    /// Takes a filament of the print from a spool, whatever is on it.
    pub fn choose_spool(&mut self, index: usize, spool: SlotId) {
        if let Some(chosen) = self.sending.chosen.get_mut(index) {
            *chosen = Some(spool);
        }
    }

    pub fn set_send_switch(&mut self, kind: SwitchKind, is_on: bool) {
        *kind.of(&mut self.sending.options) = is_on;
    }

    pub fn store_on(&mut self, path: &str) {
        self.sending.storage = path.into();
    }

    /// An empty name stands for the usual one.
    pub fn name_print(&mut self, page: &Delivery, name: &str) {
        let is_own = !name.trim().is_empty() && *name != page.usual_name;
        self.sending.name = is_own.then(|| name.to_owned());
    }

    /// Says yes to exactly the harm that the page lists, or takes that back.
    pub fn accept_harm(&mut self, page: &Delivery, is_accepted: bool) {
        self.sending.accepted = match is_accepted {
            true => (page.config.id.clone(), page.accepted.clone()),
            false => Default::default(),
        };
    }

    /// Does what a button of the page is for.
    pub fn press_send(&mut self, printers: &mut Printers, act: SendAct) {
        let Some(SendPage { delivery: Some(page), .. }) = self.send_page(printers) else { return };
        match act {
            SendAct::Print => self.send(&page, true),
            SendAct::Store => self.send(&page, false),
            SendAct::SliceFor(size) => {
                self.change_nozzle(0, &NozzleChange::Size(size));
                self.run(Command::Slice);
            }
            SendAct::UnloadAndPrint => {
                if page.print.is_ok() && page.unload.is_some_and(|unload| unload.can) {
                    self.sending.unloads = true;
                    printers.command(&page.config.id, rslicer_device::Command::UnloadFilament);
                }
            }
            SendAct::StayUnloaded => self.sending.unloads = false,
        }
    }

    /// Prints what waited for the spool holder to be empty, if nothing else has come up. To be called in every frame.
    pub(super) fn go_on_after_unloading(&mut self, printers: &mut Printers) {
        if !self.sending.unloads {
            return;
        }
        let Some(page) = self.send_page(printers) else { return self.sending.unloads = false };
        let Some(delivery) = page.delivery.filter(|delivery| delivery.unload.is_none()) else { return };
        let is_changing =
            printers.status(&delivery.config.id).is_none_or(|status| status.is_changing_filament);
        if is_changing {
            return;
        }
        self.sending.unloads = false;
        if delivery.print.is_ok() {
            self.send(&delivery, true);
        } else {
            self.note(NoteKind::Info, "The spool holder is empty now, but the print cannot start yet.", None);
        }
    }

    /// Notes that the page was left.
    pub(super) fn end_sending(&mut self) {
        if self.sending.unloads {
            let printer = self.name_of_connection(&self.prefs.send_to);
            self.note(NoteKind::Info, format!("The print on {printer} was not started"), None);
        }
        self.sending.close();
    }

    /// Sends what the page shows and closes it. With `prints`, the print starts as soon as the file is there.
    pub fn send(&mut self, page: &Delivery, prints: bool) {
        if if prints { page.print } else { page.store }.is_err() {
            return;
        }
        let after = if prints { AfterUpload::Print } else { AfterUpload::Nothing };
        let mut options = self.sending.options.clone();
        let mut chosen_spools = Vec::new();
        if page.spools.is_some() {
            let needs = self.needs();
            let pairs = needs.iter().zip(&self.sending.chosen).filter_map(|(need, chosen)| {
                Some((need, page.choices.iter().find(|spool| Some(spool.id) == *chosen)?))
            });
            for (need, spool) in pairs {
                options.spools.push(choice(need, spool));
                chosen_spools.push(spool.clone());
            }
        }
        let mut remote_name = page.name.clone();
        let ending = if page.is_bundle { ".gcode.3mf" } else { ".gcode" };
        // Printers go by the ending.
        if !self.is_viewing() && !remote_name.to_lowercase().ends_with(ending) {
            let stem = remote_name.trim_end_matches(".3mf").trim_end_matches(".gcode");
            remote_name = format!("{stem}{ending}");
        }
        // Those that do not number their prints tell them apart by name only, and "Stop" must not mean the next one.
        if page.config.kind == HostKind::BambuLan && prints {
            remote_name = numbered(&remote_name, self.prefs.next_print());
        }
        let storage = self.sending.storage.clone();
        let job = UploadJob { remote_name, after, storage, options, ..UploadJob::default() };
        self.dispatch(Order {
            printer: page.config.id.clone(),
            is_bundle: page.is_bundle,
            job,
            spools: chosen_spools,
            accepted: page.accepted.clone(),
        });
        self.back();
    }
}

impl Sending {
    /// Suggests spools where the user has chosen none.
    // Orca: SelectMachine.cpp::SelectMachineDialog::sync_ams_mapping_result
    fn map(&mut self, printer: &str, needs: &[Need], spools: &[Spool], extruders: usize) {
        if self.chosen_for.0 != printer || self.chosen_for.1 != needs {
            self.chosen_for = (printer.into(), needs.into());
            self.chosen = Vec::new();
        }
        // Spools come and go while this is open.
        self.chosen.resize(needs.len(), None);
        let suggested = assign(needs, spools, extruders);
        for (chosen, suggested) in self.chosen.iter_mut().zip(suggested) {
            // Another material is for the user to choose. Another color is only remarked on: the one in the project is often
            // no more than a choice for the screen.
            if !spools.iter().any(|spool| Some(spool.id) == *chosen) {
                *chosen = suggested;
            }
        }
    }
}

/// A line for a filament, and whether it can be printed like this.
fn line(need: &Need, chosen: Option<SlotId>, spools: &[Spool], extruders: usize) -> (SpoolLine, bool) {
    let spool = spools.iter().find(|spool| Some(spool.id) == chosen);
    let fits = spool.map(|spool| fit(need, spool, extruders));
    let material = if need.material.is_empty() { "filament" } else { &need.material };
    let notice = match (fits, spool) {
        (Some(Fit::Good), Some(spool)) if is_other_color(need, spool) => {
            let there = spool.filament.colors.first().map_or([128; 3], |[r, g, b, _]| [*r, *g, *b]);
            let text = match (color_name(there), color_name(need.color)) {
                (there, wanted) if there == wanted => format!("Prints in another shade of {wanted}"),
                (there, wanted) => format!("Prints in {there} instead of {wanted}"),
            };
            Some(Notice::new(Tone::Warning, text))
        }
        (Some(Fit::Good), _) => None,
        (Some(Fit::Unknown), _) => {
            Some(Notice::new(Tone::Warning, "The printer does not know what is on this spool."))
        }
        (Some(Fit::OtherMaterial), Some(spool)) => {
            let there = &spool.filament.material;
            Some(Notice::new(
                Tone::Warning,
                format!("This is {there}, but the print is made for {material}."),
            ))
        }
        (Some(Fit::OtherNozzle), _) => Some(Notice::new(Tone::Warning, "This spool feeds the other nozzle.")),
        (Some(Fit::Empty), _) => Some(Notice::new(Tone::Warning, "There is no spool in this place.")),
        _ => Some(Notice::new(Tone::Warning, format!("No {material} is loaded."))),
    };
    let line = SpoolLine {
        number: need.slot + 1,
        material: need.material.clone(),
        color: need.color,
        grams: need.grams,
        chosen: spool.map(|spool| spool.id),
        chosen_color: spool.and_then(|spool| spool.filament.colors.first().copied()),
        notice,
        is_missing: spool.is_none(),
    };
    (line, fits.is_some_and(|fits| !matches!(fits, Fit::Empty | Fit::OtherNozzle)))
}

fn storage_lines(storages: &[Storage], chosen: &str) -> Vec<StorageLine> {
    if storages.len() < 2 {
        return Vec::new();
    }
    let at = storages.iter().position(|storage| storage.path == chosen).unwrap_or(0);
    let line = |(index, storage): (usize, &Storage)| StorageLine {
        path: storage.path.clone(),
        name: storage.name.clone(),
        detail: storage
            .free_bytes
            .map(|bytes| format!("{:.1} GB free", bytes as f64 / 1e9))
            .unwrap_or_default(),
        is_chosen: index == at,
    };
    storages.iter().enumerate().map(line).collect()
}

/// The first nozzle that is not of the size the G-code needs, as (needed, installed). Unknown ones are given the benefit of
/// the doubt.
fn other_nozzle(needed: &[(usize, f64)], installed: &[Nozzle]) -> Option<(f64, f64)> {
    needed.iter().find_map(|(extruder, size)| {
        let there = f64::from(installed.get(*extruder)?.diameter?);
        ((there - size).abs() > 0.02).then_some((*size, (there * 100.0).round() / 100.0))
    })
}

/// The same for a printer that does not tell, but whose preset does.
fn other_size(needed: &[(usize, f64)], usual: &[f64]) -> Option<(f64, f64)> {
    needed.iter().find_map(|(extruder, size)| {
        let there = *usual.get(*extruder)?;
        ((there - size).abs() > 0.02).then_some((*size, there))
    })
}

/// "Lamp.gcode.3mf" as "Lamp (7).gcode.3mf", also if it had another number.
pub(super) fn numbered(name: &str, number: u32) -> String {
    let (stem, _, ending) = print_number(name);
    format!("{stem} ({number}){ending}")
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use rslicer_device::{FilamentSlot, MemorySecretStore};

    use super::*;
    use crate::printers::pretend::{self, Pretend};
    use crate::state::command::Command;
    use crate::state::settings_list::Target as Of;
    use crate::state::workspace::tests::{settle, workspace};

    fn spool(slot: u8, material: &str, [r, g, b]: [u8; 3]) -> Spool {
        let filament = FilamentSlot {
            index: slot,
            loaded: true,
            material: material.into(),
            colors: vec![[r, g, b, 255]],
            ..FilamentSlot::default()
        };
        Spool { id: SlotId { unit: 0, slot }, name: format!("A{}", slot + 1), extruder: None, filament }
    }

    #[test]
    fn a_mismatch_is_chosen_deliberately() {
        let (white, blue) = ([255; 3], [20, 40, 200]);
        let need = Need { material: "PLA".into(), color: white, ..Need::default() };
        let spools = [spool(0, "ABS", blue), spool(1, "PETG", white)];
        let mut sending = Sending::default();
        sending.map("p", std::slice::from_ref(&need), &spools, 1);
        assert_eq!(sending.chosen, [None], "not a spool of another material, whatever its color");
        let (row, is_ready) = line(&need, None, &spools, 1);
        assert_eq!((row.notice.unwrap().text.as_str(), is_ready), ("No PLA is loaded.", false));
        let (row, is_ready) = line(&need, Some(spools[0].id), &spools, 1);
        assert!(is_ready && row.notice.unwrap().tone == Tone::Warning);
        let (row, is_ready) = line(&need, Some(spools[1].id), &spools, 1);
        assert_eq!(row.notice.unwrap().text, "This is PETG, but the print is made for PLA.");
        assert!(is_ready, "the user may know better");

        // What the user chose stays, until the spool is gone or the print is another one.
        sending.chosen = vec![Some(spools[1].id)];
        sending.map("p", std::slice::from_ref(&need), &spools, 1);
        assert_eq!(sending.chosen, [Some(spools[1].id)]);
        sending.map("p", std::slice::from_ref(&need), &spools[..1], 1);
        assert_eq!(sending.chosen, [None]);
        let abs = Need { material: "ABS".into(), ..need };
        sending.map("p", std::slice::from_ref(&abs), &spools, 1);
        assert_eq!(sending.chosen, [Some(spools[0].id)], "this one fits");
        let (row, is_ready) = line(&abs, sending.chosen[0], &spools, 1);
        let notice = row.notice.unwrap();
        assert!(is_ready && notice.tone == Tone::Warning, "but it is remarked on");
        assert_eq!(notice.text, "Prints in blue instead of white");
    }

    #[test]
    fn prints_of_the_same_project_have_names_of_their_own() {
        assert_eq!(numbered("Lamp.gcode.3mf", 7), "Lamp (7).gcode.3mf");
        assert_eq!(numbered("Lamp 2.GCODE", 8), "Lamp 2 (8).GCODE");
        assert_eq!(numbered("Lamp", 9), "Lamp (9)");
        let mut prefs = crate::state::prefs::Prefs::default();
        let numbers: Vec<u32> = (0..100).map(|_| prefs.next_print()).collect();
        assert_eq!((numbers[0], numbers[98], numbers[99]), (1, 99, 1));
    }

    #[test]
    fn a_plate_goes_to_the_printer_that_is_ready() {
        let mut w = workspace();
        let mut printers = Printers::new(Arc::new(Pretend), Arc::new(MemorySecretStore::default()), || {});
        w.prefs.connections = vec![pretend::config("away", "Attic"), pretend::config("p1s", "Workshop")];
        assert!(w.send_page(&mut printers).is_none(), "nothing is sliced");
        w.run(Command::AddCube);
        w.run(Command::Slice);
        settle(&mut w);
        w.run(Command::Print);
        printers.follow(&w.prefs.connections);
        let page = w.send_page(&mut printers).unwrap();
        assert_eq!(page.printers.len(), 2);
        let start = Instant::now();
        let delivery = loop {
            printers.poll(true);
            let page = w.send_page(&mut printers).unwrap();
            let is_online = |delivery: &Delivery| delivery.store.is_ok();
            if let Some(delivery) = page.delivery.filter(is_online) {
                break delivery;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "{:?}", page.printers);
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(w.prefs.send_to, "p1s");
        assert!(delivery.switches.iter().any(|one| one.kind == SwitchKind::Level && one.is_on));
        assert!(delivery.usual_name.ends_with(".gcode.3mf"));

        // Whatever is in the printer: with a spool chosen it can start, and the name gets an ending and a number.
        w.choose_spool(0, delivery.choices[0].id);
        w.name_print(&delivery, "Lamp");
        let delivery = w.send_page(&mut printers).unwrap().delivery.unwrap();
        assert_eq!(delivery.print, Ok(()));
        let next = w.primary(&mut printers);
        assert_eq!((&*next.label, next.obstacle), ("Start print", None));
        w.press(&mut printers, next.press);
        settle(&mut w);
        let parcel = w.parcels.pop().expect("it was packed");
        assert_eq!((&*parcel.printer, &*parcel.job.remote_name), ("p1s", "Lamp (1).gcode.3mf"));
        assert_eq!(parcel.spools.len(), 1);
        assert_eq!(parcel.job.options.spools.len(), 1);

        w.set_setting(&Of::Print, "wall.loops", Some("5"), None);
        assert!(w.send_page(&mut printers).is_none(), "it has to be sliced again first");
    }
}
