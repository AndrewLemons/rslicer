//! The page that sends a print: to which printer, from which spools, and what speaks against it.

use std::sync::Arc;

use rslicer_device::{
    AfterUpload, Capabilities, HostKind, Link, Nozzle, PrintOptions, PrintSwitches, PrinterConfig,
    PrinterStatus, SlotId, Storage, UploadJob,
};

use rslicer_model::PlateId;

use super::printer::{Complaint, Mood, complaints, error_text, is_wished, progress_text};
use super::result::duration;
use super::tone::{Notice, Tone};
use super::workspace::{Details, Look, Order, Workspace, counted, plate_label};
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
    /// Filament from the holder has to come out first.
    pub unload: Option<Unload>,
    pub notices: Vec<Notice>,
    /// That the file can harm the printer, and whether the user accepts exactly that.
    pub harm: Option<(Notice, bool)>,
    accepted: Vec<String>,
    /// Absent for printers that only store files.
    pub print: Option<SendButton>,
    pub send: SendButton,
    /// Which of the two the page was opened for.
    pub is_file_only: bool,
}

/// A filament and where it comes from.
#[derive(Clone, PartialEq, Debug)]
pub struct SpoolLine {
    /// "1 PLA".
    pub name: String,
    pub color: [u8; 3],
    pub grams: f32,
    pub chosen: Option<SlotId>,
    pub chosen_color: Option<[u8; 4]>,
    /// What is not as the print needs it.
    pub notice: Option<Notice>,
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
    /// Whether it can be ordered from here, and whether that was done.
    pub can: bool,
    pub waits: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SendButton {
    pub label: &'static str,
    /// It can go wrong, and the user should know.
    pub is_risky: bool,
    /// Why it cannot be pressed.
    pub obstacle: Option<&'static str>,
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
            Self::Level => "Level the plate first",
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
            Some("The printer takes no orders until Developer Mode is on, see its page.")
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
        Some(SendPage { title, plate, time, amount, facts, exceptions, printers: targets, delivery, notices })
    }

    fn exceptions(&mut self) -> Option<Exceptions> {
        const FEW: usize = 5;
        const MOST: usize = 12;
        let own = self.own_settings();
        let mut lines = own.lines();
        if lines.is_empty() {
            return None;
        }
        let risky = own.risky();
        let shown = lines.len().min(risky.clamp(FEW, MOST));
        let rest = lines.len() - shown;
        lines.truncate(shown);
        let tone = if risky > 0 { Tone::Warning } else { Tone::Plain };
        let text = format!("Not as in the settings of the whole print:\n{}", lines.join("\n"));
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
            let text = "The printer says that filament from the spool holder is still in the extruder. It has to come out \
                        before the printer can load one of these spools.";
            unload = Some(Unload {
                notice: Notice::new(Tone::Warning, text),
                can: target.able.controls.change_filament && order.check(status.activity).is_ok(),
                waits: is_wished(printers, &id, &order),
            });
        }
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
        if let Some((needed, there)) = other {
            let text = format!(
                "This was sliced for a {needed} mm nozzle, but there is a {there} mm nozzle in the printer. Slice it for \
                 that one, or correct the size at the printer if it is wrong."
            );
            notices.push(Notice::new(Tone::Danger, text));
        }

        let is_risky = other.is_some() || checked.harm.is_some();
        let can_print = target.able.print_after_upload || target.able.start_stored;
        let print = can_print.then(|| SendButton {
            label: match (is_complete, is_risky) {
                (_, true) => "Print anyway",
                (false, _) => "Choose a spool",
                _ => "Start print",
            },
            is_risky,
            obstacle: obstacle
                .or(checked.obstacle)
                .or((!is_complete).then_some("Choose a spool for every filament first.")),
        });
        let no_connection = target.online().is_none().then_some(NO_CONNECTION);
        let send = SendButton {
            label: "Send without printing",
            is_risky: false,
            obstacle: checked.obstacle.or(no_connection),
        };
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
            unload,
            notices,
            harm: checked.harm,
            accepted: checked.accepted,
            print,
            send,
            is_file_only: sending.is_file_only,
        })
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

    /// Sends what the page shows and closes it. With `prints`, the print starts as soon as the file is there.
    pub fn send(&mut self, page: &Delivery, prints: bool) {
        let button = if prints { page.print.as_ref() } else { Some(&page.send) };
        if button.is_none_or(|button| button.obstacle.is_some()) {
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
            Some(Notice::new(Tone::Warning, "It will look different: this spool has another color."))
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
        name: format!("{} {}", need.slot + 1, need.material).trim().to_owned(),
        color: need.color,
        grams: need.grams,
        chosen: spool.map(|spool| spool.id),
        chosen_color: spool.and_then(|spool| spool.filament.colors.first().copied()),
        notice,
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

/// "Lamp.gcode.3mf" as "Lamp (7).gcode.3mf".
fn numbered(name: &str, number: u32) -> String {
    let lower = name.to_ascii_lowercase();
    let ending = [".gcode.3mf", ".gcode", ".3mf"].into_iter().find(|ending| lower.ends_with(ending));
    let (stem, ending) = name.split_at(name.len() - ending.map_or(0, str::len));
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
        assert!(notice.text.contains("another color"));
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
            let is_online = |delivery: &Delivery| delivery.send.obstacle.is_none();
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
        let print = delivery.print.clone().unwrap();
        assert_eq!((print.label, print.obstacle), ("Start print", None));
        w.send(&delivery, true);
        settle(&mut w);
        let parcel = w.parcels.pop().expect("it was packed");
        assert_eq!((&*parcel.printer, &*parcel.job.remote_name), ("p1s", "Lamp (1).gcode.3mf"));
        assert_eq!(parcel.spools.len(), 1);
        assert_eq!(parcel.job.options.spools.len(), 1);

        w.set_setting(&Of::Print, "wall.loops", Some("5"), None);
        assert!(w.send_page(&mut printers).is_none(), "it has to be sliced again first");
    }
}
