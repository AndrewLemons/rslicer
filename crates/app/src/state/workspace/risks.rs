//! Asks about what a project from a file does to the printer: heat, the height of the nozzle, limits, G-code and whatever else
//! can do harm. The user hears of it once, when the project is opened, and not again for a file that they agreed to or saved
//! themselves. What goes too far is decided in [`rslicer_presets::trust`].
//!
//! The safe answer does not mend what was found, but takes everything that can do harm from presets that did not come with
//! the file. So a gap in the search leaves no gap in the answer.

use std::collections::BTreeMap;

use rslicer_config::{CustomGcodeKind, Harm, Value, text};
use rslicer_model::{Plate, Setup, Trial};
use rslicer_presets::trust::{self, Danger, Place, Stranger};
use rslicer_presets::{ChainError, Choice, Incoming, Libraries, PrinterInUse};
use sha2::{Digest, Sha256};

use super::own_settings::{label, short, value_text};
use super::*;
use crate::state::resolved::{is_foreign, keys_of, name_of};

/// No common nozzle gets hotter than this without parts that are made for it, in °C. Asked about whatever a filament of
/// strangers calls itself.
const HOT: f64 = 260.0;
/// Characters of a line of G-code. The rest is counted.
const LONGEST: usize = 200;
/// Comparing longer G-code line by line would take too long.
const MOST_CELLS: usize = 4_000_000;

/// Whether a wrong value can do harm.
pub fn is_risky(id: OptionId) -> bool {
    id.harm().is_some()
}

/// One thing that a project changes.
#[derive(Clone, PartialEq, Debug)]
pub struct Risk {
    /// `None` for where a preset comes from.
    pub group: Option<Harm>,
    /// "Nozzle temperature of filament 1: 300 °C instead of 220 °C".
    pub text: String,
    /// What is different in G-code. Lines that do something come first.
    pub lines: Vec<String>,
    fix: Fix,
    /// Stands for exactly this value.
    fingerprint: String,
}

#[derive(Clone, PartialEq, Debug)]
enum Fix {
    /// Take what can do harm from trusted presets.
    Presets(Vec<Place>),
    /// Use what the print has.
    Clear(BTreeSet<Spot>, OptionId),
    /// Remove the G-code that was inserted at layers.
    Layers(PlateId),
    /// Something else says how.
    None,
}

/// What has settings of its own.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Spot {
    Plate(PlateId),
    Object(ObjectId),
    Part(PartId),
    /// Any height range of this object.
    Ranges(ObjectId),
}

/// The way out that is safe.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Safe {
    /// Everything as in the presets that the project builds on.
    Presets,
    /// The printer comes from the file, so that of the user or the one it builds on takes its place.
    Printer(String),
    /// There is no printer to go to.
    Close,
}

/// Shown before anything else can be done with the project.
pub struct RiskQuestion {
    /// The worst first.
    pub risks: Vec<Risk>,
    pub safe: Safe,
    /// It is about all of an opened file, not only about something that came later.
    is_whole: bool,
    /// Tells it from the questions before it.
    pub number: u64,
    /// When it came on the screen.
    pub since: Option<f64>,
    /// Which lists the user wants to see completely.
    pub open: BTreeSet<String>,
}

/// What to remember while a project from a file is open.
#[derive(Default)]
pub(super) struct Caution {
    is_on: bool,
    /// What the user had before any file, or chose since. Nothing in it comes from a file. `None` without a printer.
    pub(super) mine: Option<Setup>,
    /// Stands for the content of the file.
    digest: Option<String>,
    /// Fingerprints of what the user agreed to in this project.
    agreed: BTreeSet<String>,
    /// Fingerprints of what the user did not want. Undo can bring it back.
    declined: BTreeSet<String>,
    /// The presets could not be judged, because something that they build on is missing.
    is_unread: bool,
}

impl Caution {
    pub(super) fn is_on(&self) -> bool {
        self.is_on
    }
}

fn fingerprint(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().iter().take(16).map(|byte| format!("{byte:02x}")).collect()
}

/// G-code without blank lines and indentation. Comments stay, because templates can print from there.
fn squeezed(text: &str) -> String {
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines.collect::<Vec<_>>().join("\n")
}

fn gcode(value: &Value) -> String {
    match value {
        Value::Str(text) => squeezed(text),
        _ => squeezed(&text::list_items(value).unwrap_or_default().join("\n")),
    }
}

/// Whether a line of G-code is only talk, fans or waiting. Decides no more than what is listed first.
fn is_calm(line: &str) -> bool {
    const CALM: [&str; 9] = ["M106", "M107", "M117", "M118", "M73", "M400", "M300", "M1002", "G4"];
    let word = line.split_whitespace().next().unwrap_or_default();
    !line.contains(['{', '[']) && (word.starts_with(';') || CALM.contains(&word.to_uppercase().as_str()))
}

fn shown(sign: char, line: &str) -> String {
    let count = line.chars().count();
    let start: String = line.chars().take(LONGEST).collect();
    let rest =
        if count > LONGEST { format!("… ({} more characters)", count - LONGEST) } else { String::new() };
    format!("{sign} {}{rest}", rslicer_config::names::visible(&start))
}

/// Every line that is new or missing.
fn changed_lines(new: &str, old: &str) -> Vec<String> {
    let (mut new, mut old): (Vec<&str>, Vec<&str>) = (new.lines().collect(), old.lines().collect());
    let same = new.iter().zip(&old).take_while(|(a, b)| a == b).count();
    (new, old) = (new.split_off(same), old.split_off(same));
    let same = new.iter().rev().zip(old.iter().rev()).take_while(|(a, b)| a == b).count();
    new.truncate(new.len() - same);
    old.truncate(old.len() - same);
    let (mut added, mut missing) = (new.clone(), old.clone());
    if (new.len() + 1) * (old.len() + 1) <= MOST_CELLS {
        (added, missing) = (Vec::new(), Vec::new());
        // How many lines the rests from here on have in common.
        let width = old.len() + 1;
        let mut common = vec![0u32; (new.len() + 1) * width];
        for i in (0..new.len()).rev() {
            for j in (0..old.len()).rev() {
                common[i * width + j] = if new[i] == old[j] {
                    common[(i + 1) * width + j + 1] + 1
                } else {
                    common[(i + 1) * width + j].max(common[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < new.len() && j < old.len() {
            if new[i] == old[j] {
                (i, j) = (i + 1, j + 1);
            } else if common[(i + 1) * width + j] >= common[i * width + j + 1] {
                added.push(new[i]);
                i += 1;
            } else {
                missing.push(old[j]);
                j += 1;
            }
        }
        added.extend(&new[i..]);
        missing.extend(&old[j..]);
    }
    let (calm, other): (Vec<_>, Vec<_>) = added.into_iter().partition(|line| is_calm(line));
    let added = |lines: Vec<&str>| lines.into_iter().map(|line| shown('+', line)).collect::<Vec<_>>();
    let missing = missing.into_iter().map(|line| shown('−', line)).collect();
    [added(other), missing, added(calm)].concat()
}

/// A setting with a value that goes too far.
fn risk(harm: Harm, whose: &str, id: OptionId, value: &Value, usual: &Value, fix: Fix) -> Risk {
    let name = label(id);
    let lines = match harm {
        Harm::Gcode => changed_lines(&gcode(value), &gcode(usual)),
        _ => Vec::new(),
    };
    let (new, old) = (value_text(id, value), value_text(id, usual));
    let text = if harm == Harm::Gcode && lines.len() + gcode(value).lines().count() > 1 {
        format!(
            "{name}{whose}: {} differ{} (+ new, − missing)",
            counted(lines.len(), "line"),
            if lines.len() == 1 { "s" } else { "" }
        )
    } else if new == old {
        format!("{name}{whose}: changed")
    } else {
        format!("{name}{whose}: {new} instead of {old}")
    };
    let fingerprint = match harm {
        Harm::Gcode => fingerprint(&[id.key(), &gcode(value)]),
        _ => fingerprint(&[id.key(), &text::format_value(value), &text::format_value(usual)]),
    };
    Risk { group: Some(harm), text, lines, fix, fingerprint }
}

/// "of filament 1", "of filaments 1, 2 and 4".
fn of_filaments(slots: &[usize]) -> String {
    let numbers: Vec<_> = slots.iter().map(|slot| (slot + 1).to_string()).collect();
    match &numbers[..] {
        [] => String::new(),
        [one] => format!(" of filament {one}"),
        [first @ .., last] => format!(" of filaments {} and {last}", first.join(", ")),
    }
}

/// Where a filament comes from that only the file knows.
fn origin(slot: usize, stranger: &Stranger) -> String {
    let Stranger { name, base, material, hottest, .. } = stranger;
    let base = match base {
        Some((_, base)) => format!("It is based on “{}”", short(base)),
        None => "It is based on no preset that is known here".into(),
    };
    let material = if material.is_empty() { "nothing".into() } else { short(material) };
    format!(
        "Filament {}, “{}”, comes from this file. {base}, says that it is {material}, and heats the nozzle up to {hottest:.0} °C.",
        slot + 1,
        short(name)
    )
}

fn built_on(base: &str) -> String {
    format!("It is built on “{}”, and has its size, its limits and its G-code.", short(base))
}

/// The nearest preset that did not come with a file: this one, or one that it builds on.
fn trusted_base(libraries: &Libraries, kind: Kind, key: &PresetKey) -> Option<PresetKey> {
    let line = libraries.ancestry(libraries.find(kind, key)?).ok()?;
    line.iter().map(|one| one.key()).find(|key| !is_foreign(key))
}

/// What one thing in a preset of somebody else does, in words, and what is different in its G-code.
pub fn in_words(libraries: &Libraries, risk: &trust::Risk) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    let text = match &risk.danger {
        Danger::Setting { id, harm, value, usual, .. } => {
            let told = self::risk(*harm, "", *id, value, usual, Fix::None);
            lines = told.lines;
            told.text
        }
        Danger::Scripts { commands } => {
            lines = commands.iter().map(|command| shown('+', command)).collect();
            "Wants to run programs on this computer after slicing. You are asked again before they run".into()
        }
        Danger::Unknown { name } => {
            format!("Sets “{}”, which this version does not know. A later one may use it", short(name))
        }
        Danger::StandsInFor { preset } => {
            let kinds = Kind::ALL.into_iter();
            let name = kinds.filter_map(|kind| libraries.find(kind, preset)).next();
            let name = name.map_or(preset.id.to_string(), |one| one.entry().name.to_string());
            format!("Is shown instead of “{}”", short(&name))
        }
        Danger::RunsGcodeOf { printers } => {
            let names: Vec<_> =
                printers.iter().map(|key| short(&name_of(libraries, Kind::Printer, key))).collect();
            format!("Says that the printer can print files for {}", names.join(", "))
        }
        Danger::UnknownPrinter => {
            "Is a printer that is not known here. Its size, its limits and its G-code are those of the file"
                .into()
        }
        Danger::Disguised { base, other } => match other {
            Some(other) => {
                format!("Is called like the {}, but it is built on “{}”", short(other), short(base))
            }
            None => built_on(base).trim_end_matches('.').to_owned(),
        },
    };
    (text, lines)
}

/// What an imported preset does that others for the same purpose do not. From now on it counts as the user's own, so nothing
/// asks about it any more.
pub(crate) fn of_file(libraries: &Libraries, incoming: &Incoming) -> Vec<(String, Vec<String>)> {
    let found = libraries.file_risks(incoming).unwrap_or_else(|error| {
        tracing::warn!(%error, "an imported preset cannot be judged");
        Vec::new()
    });
    let lines = found.iter().flat_map(|risk| {
        let (text, lines) = in_words(libraries, risk);
        std::iter::once(text).chain(lines)
    });
    let lines: Vec<String> = lines.collect();
    if lines.is_empty() { Vec::new() } else { vec![(short(&incoming.preset().name), lines)] }
}

pub(super) fn has_foreign(setup: &Setup) -> bool {
    keys_of(setup).any(|(_, key)| is_foreign(key))
}

/// Whether two setups have the same in a place.
fn is_same(setup: &Setup, other: &Setup, place: &Place) -> bool {
    match place {
        Place::Printer => setup.printer == other.printer,
        Place::Process => setup.process == other.process,
        Place::Filament(slot) => setup.filaments.get(*slot) == other.filaments.get(*slot),
        Place::Project | Place::File { .. } => false,
    }
}

/// The presets of the user for as many filaments as `old` has, in its colours.
fn instead_of(old: &Setup, mut mine: Setup) -> Setup {
    if let Some(last) = mine.filaments.last().cloned() {
        mine.filaments.resize(old.filaments.len().max(mine.filaments.len()), last);
    }
    if let Some(colors) = old.project.get(keys::FILAMENT_COLOUR) {
        mine.project.set(keys::FILAMENT_COLOUR, colors);
    }
    mine
}

/// What a project says, seen from outside of it.
struct Judge<'a> {
    document: &'a Document,
    setup: &'a Setup,
    libraries: &'a Libraries,
    /// The library that came with the project.
    strangers: Vec<LibraryId>,
    /// What the printer really is. A file can write any other name into its preset.
    model: String,
    /// The models of the printers that the user has.
    own_models: BTreeSet<String>,
}

impl Judge<'_> {
    /// Everything in the project that goes too far.
    fn risks(&self) -> Result<Vec<Risk>, ChainError> {
        let mut risks = self.of_presets()?;
        risks.extend(self.of_document()?);
        risks.sort_by_key(|risk| risk.group);
        Ok(risks)
    }

    /// What goes too far in the presets.
    fn of_presets(&self) -> Result<Vec<Risk>, ChainError> {
        let trust::SetupRisks { found, strangers } =
            self.libraries.setup_risks(self.setup, &self.strangers)?;
        let mut risks = Vec::new();
        let printer = strangers.iter().find(|stranger| stranger.place == Place::Printer);
        // Friends give the same printer another name.
        let is_own = self.own_models.contains(&self.model);
        let mut disguise = None;
        let mut settings = Vec::new();
        for risk in &found {
            match &risk.danger {
                // They do not run without an approval, which shows them.
                Danger::Scripts { .. } => {}
                Danger::Setting { id, harm, value, usual, .. } => {
                    settings.push((&risk.place, *id, *harm, value, usual));
                }
                Danger::UnknownPrinter => {
                    let name = name_of(self.libraries, Kind::Printer, &self.setup.printer.preset);
                    risks.push(Risk {
                        group: None,
                        text: format!(
                            "The printer “{}” is not known here. Its size, its limits and its G-code are those of the file.",
                            short(&name)
                        ),
                        lines: Vec::new(),
                        fix: Fix::Presets(vec![Place::Printer]),
                        fingerprint: fingerprint(&["printer", &name, &self.limits()]),
                    });
                }
                Danger::Disguised { other, .. } => disguise = Some(other.is_some() || !is_own),
                danger => {
                    let (text, lines) = in_words(self.libraries, risk);
                    let fingerprint = fingerprint(&["printer", &format!("{danger:?}")]);
                    let fix = if is_own { Fix::None } else { Fix::Presets(vec![risk.place.clone()]) };
                    risks.push(Risk { group: None, text, lines, fix, fingerprint });
                }
            }
        }
        if let Some((printer, (_, base))) = printer.and_then(|one| Some((one, one.base.as_ref()?))) {
            let is_harmful = disguise.unwrap_or_default();
            let name = short(&printer.name);
            risks.push(Risk {
                group: None,
                text: format!("The printer “{name}” comes from this file. {}", built_on(base)),
                lines: Vec::new(),
                fix: if is_harmful { Fix::Presets(vec![Place::Printer]) } else { Fix::None },
                fingerprint: fingerprint(&["printer", &printer.name, base]),
            });
        }
        for stranger in &strangers {
            let Place::Filament(slot) = stranger.place else { continue };
            let is_hot = stranger.hottest > HOT;
            if is_hot || settings.iter().any(|(place, ..)| **place == stranger.place) {
                let base = stranger.base.as_ref().map_or("", |(_, base)| base);
                let hottest = if is_hot { stranger.hottest.to_string() } else { String::new() };
                risks.push(Risk {
                    group: is_hot.then_some(Harm::Heat),
                    text: origin(slot, stranger),
                    lines: Vec::new(),
                    fix: if is_hot { Fix::Presets(vec![stranger.place.clone()]) } else { Fix::None },
                    fingerprint: fingerprint(&[
                        "filament",
                        &stranger.name,
                        base,
                        &stranger.material,
                        &hottest,
                    ]),
                });
            }
        }
        // The same for several filaments is said once.
        type Same<'a> = ((OptionId, Harm, &'a Value, &'a Value), Vec<&'a Place>);
        let mut same: Vec<Same> = Vec::new();
        for (place, id, harm, value, usual) in settings {
            let one = (id, harm, value, usual);
            let is_filament = |place: &Place| matches!(place, Place::Filament(_));
            let known = same.iter_mut().find(|(other, places)| {
                *other == one && is_filament(place) && places.iter().all(|place| is_filament(place))
            });
            match known {
                Some((_, places)) => places.push(place),
                None => same.push((one, vec![place])),
            }
        }
        let has_several = self.setup.filaments.len() > 1;
        for ((id, harm, value, usual), places) in same {
            let slots = places.iter().filter_map(|place| match place {
                Place::Filament(slot) => Some(*slot),
                _ => None,
            });
            let slots: Vec<usize> = slots.collect();
            let whose = if has_several { of_filaments(&slots) } else { String::new() };
            let fix = Fix::Presets(places.into_iter().cloned().collect());
            risks.push(risk(harm, &whose, id, value, usual, fix));
        }
        Ok(risks)
    }

    /// Everything about the printer that can do harm, to know it again.
    fn limits(&self) -> String {
        let Ok(composition) = self.libraries.compose(self.setup) else { return String::new() };
        let all = composition.printer.settings.iter().filter(|(id, _)| is_risky(*id));
        all.map(|(id, value)| format!("{} {}\n", id.key(), text::format_value(value))).collect()
    }

    /// What goes too far on plates, objects, parts and height ranges.
    fn of_document(&self) -> Result<Vec<Risk>, ChainError> {
        let mut found = Same::default();
        for plate in &self.document.plates {
            self.of_plate(plate, &mut found)?;
        }
        for object in &self.document.objects {
            let plates = self.document.plates.iter();
            let plates =
                plates.filter(|plate| object.instances.iter().any(|copy| copy.plate == Some(plate.id)));
            // The last one counts.
            let mut around: Vec<_> = plates.map(|plate| &plate.settings).collect();
            around.push(&object.settings);
            self.look(Spot::Object(object.id), &object.name, &around, &mut found)?;
            for part in &object.parts {
                self.look(
                    Spot::Part(part.id),
                    &part.name,
                    &[&*around, &[&part.settings]].concat(),
                    &mut found,
                )?;
            }
            for range in &object.height_ranges {
                let layers = [&*around, &[&range.settings]].concat();
                self.look(Spot::Ranges(object.id), &object.name, &layers, &mut found)?;
            }
        }
        let mut risks: Vec<_> = found
            .all
            .into_iter()
            .map(|((id, _), One { harm, value, usual, spots, name })| {
                let whose = match spots.len() {
                    1 => format!(" for “{name}”"),
                    n => format!(" for “{name}” and {} more", n - 1),
                };
                risk(harm, &whose, id, &value, &usual, Fix::Clear(spots, id))
            })
            .collect();
        for plate in &self.document.plates {
            risks.extend(self.of_layers(plate)?);
        }
        Ok(risks)
    }

    /// `layers` are the settings of what the spot belongs to, and at last its own.
    fn look(
        &self,
        spot: Spot,
        name: &str,
        layers: &[&DynamicConfig],
        found: &mut Same,
    ) -> Result<(), ChainError> {
        let Some(own) = layers.last().filter(|own| own.ids().any(is_risky)) else { return Ok(()) };
        // There can be hundreds of objects and height ranges with the same.
        let known = found.seen.iter().position(|(seen, _)| seen.iter().eq(layers.iter().copied()));
        let at = match known {
            Some(at) => at,
            None => {
                let risks = self.libraries.overlay_risks(self.setup, &self.strangers, layers)?;
                found.seen.push((layers.iter().map(|layer| DynamicConfig::clone(layer)).collect(), risks));
                found.seen.len() - 1
            }
        };
        let risks = std::mem::take(&mut found.seen[at].1);
        for risk in &risks {
            if let Danger::Setting { id, .. } = &risk.danger
                && own.contains(*id)
            {
                found.add(spot, name, risk);
            }
        }
        found.seen[at].1 = risks;
        Ok(())
    }

    /// A test print has settings of its own. How hot it may get depends on the filament that it is for.
    fn of_plate(&self, plate: &Plate, found: &mut Same) -> Result<(), ChainError> {
        if !plate.settings.ids().any(is_risky) {
            return Ok(());
        }
        let name = self.document.plate_name(plate.id);
        let is_test = |id| plate.trial.as_ref().is_some_and(|trial| trial.allows(id, &plate.settings));
        let layers = [&plate.settings];
        for risk in self.libraries.overlay_risks(self.setup, &self.strangers, &layers)? {
            // Each for itself may be fine, also for a test print, but not all together.
            if let Danger::Setting { id, is_combined, .. } = &risk.danger
                && (*is_combined || !is_test(*id))
            {
                found.add(Spot::Plate(plate.id), &name, &risk);
            }
        }
        let Some(trial) = &plate.trial else { return Ok(()) };
        if !plate.settings.ids().any(|id| id.harm() == Some(Harm::Heat) && is_test(id)) {
            return Ok(());
        }
        for risk in self.libraries.overlay_risks(&self.only(trial), &self.strangers, &layers)? {
            if let Danger::Setting { id, harm: Harm::Heat, .. } = &risk.danger
                && is_test(*id)
            {
                found.add(Spot::Plate(plate.id), &name, &risk);
            }
        }
        Ok(())
    }

    /// The setup with nothing but the filament that a test is for.
    fn only(&self, trial: &Trial) -> Setup {
        let mut setup = self.setup.clone();
        if let Some(filament) = setup.filaments.get(trial.filament).cloned() {
            setup.filaments = vec![filament];
        }
        // Lists in it are for all of the filaments.
        setup.project.retain(|id, _| !id.is_in(Kind::Filament));
        setup
    }

    /// The G-code that a plate inserts between layers.
    fn of_layers(&self, plate: &Plate) -> Result<Option<Risk>, ChainError> {
        let items = plate.custom_gcode.items.iter().filter(|item| item.kind == CustomGcodeKind::Custom);
        let mut texts: BTreeSet<String> = items.map(|item| squeezed(&item.extra)).collect();
        texts.remove("");
        if texts.is_empty() {
            return Ok(None);
        }
        let mut about =
            format!("G-code inserted between layers on {}", short(&self.document.plate_name(plate.id)));
        if let Some(trial) = &plate.trial {
            // The steps of a test need no question, unless they get too hot.
            let setup = self.only(trial);
            let config = self.libraries.compose(self.setup).map(|all| all.config).unwrap_or_default();
            let mut hottest: Option<i32> = None;
            let mut is_step = |command: &String| {
                let Some(value) = crate::engine::step_of(trial, &config, command) else { return false };
                if trial.kind == Calibration::Temperature {
                    hottest = hottest.max(Some(value as i32));
                }
                true
            };
            let is_test = texts.iter().all(&mut is_step);
            let is_hot = match hottest {
                Some(hottest) => {
                    let mut heat = DynamicConfig::default();
                    heat.set(keys::NOZZLE_TEMPERATURE, vec![hottest].into());
                    !self.libraries.overlay_risks(&setup, &self.strangers, &[&heat])?.is_empty()
                }
                None => false,
            };
            if is_test && !is_hot {
                return Ok(None);
            }
            about += ". Without it, the plate is no calibration any more";
        }
        let all = texts.into_iter().collect::<Vec<_>>().join("\n");
        Ok(Some(Risk {
            group: Some(Harm::Gcode),
            text: about,
            lines: changed_lines(&all, ""),
            fix: Fix::Layers(plate.id),
            fingerprint: fingerprint(&["layers", &all]),
        }))
    }
}

/// What was found on plates and objects. The same value in several spots is said once.
#[derive(Default)]
struct Same {
    all: BTreeMap<(OptionId, String), One>,
    /// Settings that were judged already.
    seen: Vec<(Vec<DynamicConfig>, Vec<trust::Risk>)>,
}

struct One {
    harm: Harm,
    value: Value,
    usual: Value,
    spots: BTreeSet<Spot>,
    /// Of the first spot.
    name: String,
}

impl Same {
    fn add(&mut self, spot: Spot, name: &str, risk: &trust::Risk) {
        let Danger::Setting { id, harm, value, usual, .. } = &risk.danger else { return };
        let one = self.all.entry((*id, text::format_value(value))).or_insert_with(|| One {
            harm: *harm,
            value: value.clone(),
            usual: usual.clone(),
            spots: BTreeSet::new(),
            name: short(name),
        });
        one.spots.insert(spot);
    }
}

/// The printer to use instead of one from a file: that of the user, or else the one it builds on.
fn printer_instead(libraries: &Libraries, setup: &Setup, mine: Option<&Setup>) -> Option<PresetKey> {
    match mine {
        Some(mine) => Some(mine.printer.preset.clone()),
        None => {
            let base = trusted_base(libraries, Kind::Printer, &setup.printer.preset)?;
            libraries.find(Kind::Printer, &base).is_some_and(|one| !one.entry().is_abstract).then_some(base)
        }
    }
}

/// The same setup without anything from the file that can do harm. `is_asked` are the places to look at. `None` if there is
/// no printer to go to. `guests` also has the presets of the file, `libraries` must not.
fn made_safe(
    setup: &Setup,
    is_asked: impl Fn(&Place) -> bool,
    mine: Option<&Setup>,
    guests: &Libraries,
    libraries: &Libraries,
) -> Result<Option<Setup>, ChainError> {
    let mut safe = setup.clone();
    if is_foreign(&setup.printer.preset) {
        let Some(printer) = printer_instead(guests, setup, mine) else { return Ok(None) };
        if let Some(mine) = mine {
            return Ok(Some(instead_of(setup, mine.clone())));
        }
        safe.printer = printer.into();
    } else if is_asked(&Place::Printer) && !mine.is_some_and(|mine| is_same(setup, mine, &Place::Printer)) {
        safe.printer.edits.retain(|id, _| !is_risky(id));
        // What is installed is no danger by itself, unless it is a nozzle that the printer cannot have.
        let facts = libraries.facts(&safe.printer.preset, None)?;
        let found = libraries.find(Kind::Printer, &safe.printer.preset);
        let offered =
            found.map(|found| libraries.printer(found, &facts)).transpose()?.unwrap_or_default().nozzles;
        if safe.printer.installed.nozzle.iter().any(|size| !offered.contains(size)) {
            safe.printer = PrinterInUse { edits: safe.printer.edits, ..safe.printer.preset.into() };
        }
    }
    let usual = libraries.start(safe.printer.clone()).ok();
    let clean = |choice: &mut Choice, kind: Kind, usual: Option<&Choice>| {
        if !is_foreign(&choice.preset) {
            return choice.edits.retain(|id, _| !is_risky(id));
        }
        let is_whole =
            |key: &PresetKey| libraries.find(kind, key).is_some_and(|one| !one.entry().is_abstract);
        let known = trusted_base(guests, kind, &choice.preset).filter(is_whole);
        if let Some(known) = known.map(Choice::from).or_else(|| usual.cloned()) {
            *choice = known;
        }
    };
    // The changes of the user are not the file's.
    let is_theirs = |place: &Place| is_asked(place) && !mine.is_some_and(|mine| is_same(setup, mine, place));
    if is_theirs(&Place::Process) {
        clean(&mut safe.process, Kind::Process, usual.as_ref().map(|usual| &usual.process));
    }
    for (slot, choice) in safe.filaments.iter_mut().enumerate() {
        if is_theirs(&Place::Filament(slot)) {
            clean(choice, Kind::Filament, usual.as_ref().and_then(|usual| usual.filaments.first()));
        }
    }
    if is_asked(&Place::Project) {
        safe.project.retain(|id, _| !is_risky(id));
    }
    if has_foreign(setup) {
        // What takes the place of others may be meant for another printer.
        let printer = safe.printer.clone();
        if let Err(error) = guests.adapt(&mut safe, printer) {
            tracing::warn!(%error, "the safe presets could not be fitted to the printer");
        }
    }
    Ok(Some(safe))
}

/// Removes everything from plates, objects, parts and height ranges that can do harm.
fn strip(document: &mut Document) {
    let has_any = |settings: &DynamicConfig| settings.ids().any(is_risky);
    let plates: Vec<_> = document.plates.iter().filter(|p| has_any(&p.settings)).map(|p| p.id).collect();
    for plate in plates {
        let Some(plate) = document.plates.get_mut(plate) else { continue };
        let (trial, all) = (plate.trial.clone(), plate.settings.clone());
        // A test print has settings of its own. Those that go too far are cleared by their risks.
        let is_step = |id| trial.as_ref().is_some_and(|trial| trial.allows(id, &all));
        plate.settings.retain(|id, _| !is_risky(id) || is_step(id));
    }
    let objects: Vec<_> = document.objects.iter().map(|object| object.id).collect();
    for id in objects {
        let has_any = document.object(id).is_some_and(|object| {
            let ranges = object.height_ranges.iter().map(|range| &range.settings);
            let mut all =
                object.parts.iter().map(|part| &part.settings).chain(ranges).chain([&object.settings]);
            all.any(has_any)
        });
        if let Some(object) = document.object_mut(id).filter(|_| has_any) {
            object.settings.retain(|id, _| !is_risky(id));
            object.height_ranges.iter_mut().for_each(|range| range.settings.retain(|id, _| !is_risky(id)));
            let parts: Vec<_> = object.parts.iter().map(|part| part.id).collect();
            for part in parts {
                if let Some(part) = document.part_mut(part) {
                    part.settings.retain(|id, _| !is_risky(id));
                }
            }
        }
    }
}

impl Fix {
    /// What there is to do outside of presets.
    fn apply(&self, document: &mut Document) {
        match self {
            Self::Clear(spots, id) => clear(document, spots, *id),
            Self::Layers(plate) => {
                if let Some(plate) = document.plates.get_mut(*plate) {
                    plate.custom_gcode.items.retain(|item| item.kind != CustomGcodeKind::Custom);
                    // What is left cannot be read as a test.
                    plate.trial = None;
                }
            }
            Self::Presets(_) | Self::None => {}
        }
    }
}

impl Workspace {
    /// What a filament that comes from the open file is, whatever it calls itself.
    pub fn filament_origin(&self, slot: usize) -> Option<String> {
        let key = self.key(Scope::Filament, slot).filter(|key| is_foreign(key))?;
        let base = self.foreign_base(Kind::Filament, key).unwrap_or("no known preset".into());
        let material = short(&self.named(Scope::Filament, slot).material);
        Some(format!("{material} from this file, based on {base}").trim().into())
    }

    /// The name of what a preset of a file builds on here.
    fn foreign_base(&self, kind: Kind, key: &PresetKey) -> Option<String> {
        let libraries = &self.resolved.libraries;
        trusted_base(libraries, kind, key).map(|base| short(&name_of(libraries, kind, &base)))
    }

    /// What the printer in use is, if it comes from the open file.
    pub fn printer_origin(&self) -> Option<String> {
        let key = self.key(Scope::Printer, 0).filter(|key| is_foreign(key))?;
        Some(match self.foreign_base(Kind::Printer, key) {
            Some(base) => format!("From this file, built on {base}"),
            None => "From this file, built on no known printer".into(),
        })
    }

    /// The name of the printer in use, in one line.
    pub fn printer_name(&self) -> String {
        short(&self.preset_name(Scope::Printer, 0))
    }

    /// The models of the printers that the user has: added, connected, or chosen.
    fn own_models(&self) -> BTreeSet<String> {
        let models = self.shelf.models();
        let added = self.my_printers().into_iter().filter_map(|printer| printer.details.ok()?.model);
        let added = added.filter_map(|(key, _)| models.get(&key));
        let connected = self.prefs.connections.iter().filter_map(|c| models.find(&c.model));
        let chosen = self.caution.mine.as_ref().map(|mine| self.model_of(&mine.printer.preset));
        added.chain(connected).map(|model| model.called.clone()).chain(chosen.flatten()).collect()
    }

    /// Looks through a state of the project. `None` if there are no presets, or they cannot be read.
    fn judge<R>(
        &self,
        document: &Document,
        look: impl FnOnce(&Judge) -> Result<R, ChainError>,
    ) -> Result<Option<R>, ChainError> {
        let Some(setup) = &document.setup else { return Ok(None) };
        let judge = Judge {
            document,
            setup,
            libraries: &self.resolved.libraries,
            strangers: document.library.iter().map(|library| library.id().clone()).collect(),
            model: self.model_of(&setup.printer.preset).unwrap_or_default(),
            own_models: self.own_models(),
        };
        look(&judge).map(Some)
    }

    /// Everything in the project that goes too far.
    pub(super) fn risks(&self) -> Vec<Risk> {
        let found = self.judge(self.document(), |judge| judge.risks());
        found
            .inspect_err(|error| tracing::warn!(%error, "a project cannot be judged"))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// Begins to watch over a project from a file. `mine` is what the user had before, `digest` stands for the content of
    /// the file. `is_known` says that the user has seen it already.
    pub(super) fn be_careful(&mut self, mine: Option<Setup>, digest: Option<String>, is_known: bool) {
        let is_known =
            is_known || digest.as_ref().is_some_and(|digest| self.prefs.known_files.contains(digest));
        self.caution = Caution { is_on: true, mine: mine.clone(), digest, ..Default::default() };
        let mut risks = match self.judge(self.document(), |judge| judge.risks()) {
            Ok(risks) => risks.unwrap_or_default(),
            Err(error) => {
                tracing::warn!(%error, "a project cannot be judged yet");
                self.caution.is_unread = true;
                return;
            }
        };
        if let (Some(setup), Some(mine)) = (self.setup(), &mine) {
            // A file without a printer, say, goes on with that of the user, who needs no question about it.
            let is_mine = |places: &[Place]| places.iter().all(|place| is_same(setup, mine, place));
            risks.retain(|risk| !matches!(&risk.fix, Fix::Presets(places) if is_mine(places)));
        }
        if is_known {
            self.caution.agreed = risks.into_iter().map(|risk| risk.fingerprint).collect();
        } else {
            self.ask_about(risks, true);
            self.name_foreign_printer();
        }
    }

    /// Says what the printer of a file is, unless that is asked about.
    fn name_foreign_printer(&mut self) {
        let Some(key) = self.key(Scope::Printer, 0).filter(|key| is_foreign(key)) else { return };
        let Some(base) = self.foreign_base(Kind::Printer, key) else { return };
        if self.risk_question.is_some() {
            return;
        }
        let model = self.model_of(key).unwrap_or_default();
        let other = if self.own_models().contains(&model) { "" } else { ", which is none of your printers" };
        let text = format!("“{}” is built on “{base}”{other}", self.printer_name());
        self.note(NoteKind::Info, text, None);
    }

    /// Asks about those that the user has not agreed to, together with those that still wait for an answer.
    fn ask_about(&mut self, mut risks: Vec<Risk>, mut is_whole: bool) {
        risks.retain(|risk| !self.caution.agreed.contains(&risk.fingerprint));
        if let Some(waiting) = &self.risk_question {
            let old = waiting
                .risks
                .iter()
                .filter(|old| !risks.iter().any(|new| new.fingerprint == old.fingerprint));
            let old: Vec<_> = old.cloned().collect();
            if old.len() == waiting.risks.len() && risks.is_empty() {
                return;
            }
            is_whole |= waiting.is_whole;
            risks.extend(old);
            risks.sort_by_key(|risk| risk.group);
        }
        // Where something comes from is only said with what it does.
        if risks.iter().all(|risk| risk.fix == Fix::None) {
            return;
        }
        let Some(setup) = self.setup() else { return };
        let safe = if !is_foreign(&setup.printer.preset) {
            Safe::Presets
        } else {
            let libraries = &self.resolved.libraries;
            let printer = printer_instead(libraries, setup, self.caution.mine.as_ref());
            printer.map_or(Safe::Close, |key| Safe::Printer(name_of(libraries, Kind::Printer, &key)))
        };
        self.questions += 1;
        let (number, open) = (self.questions, BTreeSet::new());
        self.risk_question = Some(RiskQuestion { risks, safe, is_whole, number, since: None, open });
    }

    /// Undo and redo can bring back what the user turned down.
    pub(super) fn look_again(&mut self) {
        if !self.caution.declined.is_empty() {
            let mut risks = self.risks();
            risks.retain(|risk| self.caution.declined.contains(&risk.fingerprint));
            self.ask_about(risks, true);
        }
    }

    /// Presets from the file that were not in use are offered in lists, and asked about once the user takes one.
    pub(super) fn look_at_new_presets(&mut self, before: &Document) {
        if self.caution.is_unread {
            // What was missing may be here now, or not be needed any more.
            if let Ok(risks) = self.judge(self.document(), |judge| judge.risks()) {
                self.caution.is_unread = false;
                self.ask_about(risks.unwrap_or_default(), true);
            }
            return;
        }
        let Some(setup) = self.setup() else { return };
        let known: Vec<_> = before.setup.iter().flat_map(|setup| keys_of(setup)).collect();
        if !keys_of(setup).any(|one| is_foreign(one.1) && !known.contains(&one)) {
            return;
        }
        let of = |document: &Document| {
            self.judge(document, |judge| judge.of_presets()).ok().flatten().unwrap_or_default()
        };
        let (mut risks, before) = (of(self.document()), of(before));
        risks.retain(|risk| !before.iter().any(|old| old.fingerprint == risk.fingerprint));
        if !risks.is_empty() {
            self.ask_about(risks, false);
        }
    }

    /// Models can bring settings of their own. `before` is what the project had to say without them.
    pub(super) fn look_at_models(&mut self, before: &[Risk]) {
        let mut risks = self.risks_of_objects();
        risks.retain(|risk| !before.iter().any(|old| old.fingerprint == risk.fingerprint));
        if !risks.is_empty() {
            self.ask_about(risks, false);
        }
    }

    pub(super) fn risks_of_objects(&self) -> Vec<Risk> {
        self.judge(self.document(), |judge| judge.of_document()).ok().flatten().unwrap_or_default()
    }

    /// Whether a file with the project as it is would raise a question that the user has answered already. What they save
    /// is what they want.
    pub(super) fn is_settled(&self) -> bool {
        self.risk_question.is_none() && !self.caution.is_unread && !self.risks().is_empty()
    }

    /// Goes on with the project as it is, or in the safe way.
    pub fn answer_risks(&mut self, is_kept: bool) {
        let Some(RiskQuestion { risks, safe, is_whole, .. }) = self.risk_question.take() else { return };
        if is_kept {
            for risk in risks {
                self.caution.declined.remove(&risk.fingerprint);
                self.caution.agreed.insert(risk.fingerprint);
            }
            // Only for this file: the same value can be wrong in another one.
            if let Some(digest) = self.caution.digest.as_deref().filter(|_| is_whole) {
                self.prefs.add_known_file(digest);
            }
            return;
        }
        let is_asked = |place: &Place| {
            is_whole || risks.iter().any(|risk| matches!(&risk.fix, Fix::Presets(all) if all.contains(place)))
        };
        let Some(setup) = self.setup() else { return };
        let mine = self.caution.mine.as_ref();
        let picked = made_safe(setup, is_asked, mine, &self.resolved.libraries, &self.shelf.libraries);
        let setup = match picked {
            Ok(Some(setup)) => setup,
            Ok(None) => {
                // Recovered work is nowhere else, so it is offered again next time.
                self.session.release();
                return self.start_new();
            }
            Err(error) => {
                self.session.release();
                self.start_new();
                return self
                    .fail(format!("The project is closed, because its presets cannot be read: {error}"));
            }
        };
        self.caution.declined.extend(risks.iter().map(|risk| risk.fingerprint.clone()));
        let label = match &safe {
            Safe::Printer(name) => format!("Switch to {name}"),
            _ => "Use the values of the presets".into(),
        };
        self.edit(&label, None, |document| {
            document.set_setup(setup);
            risks.iter().for_each(|risk| risk.fix.apply(document));
            if is_whole {
                strip(document);
            }
        });
        self.requests.push(Request::Frame(self.plate_bounds(self.plate)));
    }
}

fn clear(document: &mut Document, spots: &BTreeSet<Spot>, id: OptionId) {
    for spot in spots {
        match spot {
            Spot::Plate(plate) => {
                document.plates.get_mut(*plate).map(|plate| plate.settings.remove(id));
            }
            Spot::Object(object) => {
                document.object_mut(*object).map(|object| object.settings.remove(id));
            }
            Spot::Part(part) => {
                document.part_mut(*part).map(|part| part.settings.remove(id));
            }
            Spot::Ranges(object) => {
                if let Some(object) = document.object_mut(*object) {
                    object.height_ranges.iter_mut().for_each(|range| _ = range.settings.remove(id));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rslicer_presets::Installed;
    use tempfile::TempDir;

    use super::*;
    use crate::state::project::tests::{A1, P1S, X1C, key};
    use crate::state::workspace::tests::{settle, with_prefs, workspace};

    const PLA: Target = Target::Filament(0);
    const PPA: &str = "rslicer:bambu/generic-ppa-cf";
    const PLA_BASIC: &str = "rslicer:bambu/pla-basic";

    /// A project that somebody else made with presets of their own.
    fn from_a_stranger(change: impl Fn(&mut Workspace)) -> (TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let mut w = workspace();
        w.run(Command::AddCube);
        change(&mut w);
        let path = folder.path().join("lamp.3mf");
        w.save(&path);
        settle(&mut w);
        assert!(path.exists());
        (folder, path)
    }

    fn set(w: &mut Workspace, target: Target, key: &str, value: &str) {
        w.set_setting(&target, key, Some(value), None);
    }

    /// Saves the changes as a preset, which goes along with the project.
    fn save(w: &mut Workspace, scope: Scope, name: &str) -> PresetKey {
        w.save_preset(scope, 0, Some((name, Offered::Anywhere)));
        w.key(scope, 0).cloned().unwrap()
    }

    /// The same, but it builds on nothing.
    fn save_alone(w: &mut Workspace, scope: Scope, name: &str) -> PresetKey {
        let key = save(w, scope, name);
        w.detach_preset(scope.kind(), &key);
        key
    }

    fn open(w: &mut Workspace, path: &Path) {
        w.open(path, None);
        settle(w);
    }

    fn asked(w: &Workspace) -> Vec<&str> {
        w.risk_question.iter().flat_map(|question| &question.risks).map(|risk| &*risk.text).collect()
    }

    /// What is asked about a project, also with all its G-code.
    fn asked_about(change: impl Fn(&mut Workspace)) -> String {
        let (_folder, path) = from_a_stranger(change);
        let mut w = workspace();
        open(&mut w, &path);
        let risks = w.risk_question.iter().flat_map(|question| &question.risks);
        risks
            .flat_map(|risk| std::iter::once(&risk.text).chain(&risk.lines))
            .map(|line| format!("{line}\n"))
            .collect()
    }

    #[test]
    fn every_kind_of_harm_is_asked_about() {
        let cases = [
            (PLA, "temperature.max_nozzle", "480", "480 °C instead of 240 °C"),
            (PLA, "retraction.length", "900", "900 mm"),
            (PLA, "fan.max_speed", "0", "0% instead of 100%"),
            (Target::Printer, "clearance.radius", "1", "1 mm instead of"),
            (Target::Printer, "nozzle.height", "1000", "Nozzle height: 1000"),
            (Target::Printer, "extruder.offset", "120x120", "120x120 instead of 0x2"),
            (Target::Printer, "retraction.length", "900", "900 mm"),
        ];
        for (target, name, value, text) in cases {
            let asked = asked_about(|w| set(w, target.clone(), name, value));
            assert!(asked.contains(text), "{name}: {asked}");
        }
    }

    #[test]
    fn gcode_that_can_print_anything_is_asked_about_whatever_it_looks_like() {
        for hidden in ["; {\"\\nM104 S400\"}", "{\"\\nM104 S400\"}", "M106 S255 {\"\\nM104 S400\"}"] {
            for is_new in [false, true] {
                let asked = asked_about(|w| {
                    set(w, PLA, "gcode.filament_start", &format!("M117 Thank you\n{hidden}"));
                    if is_new {
                        save_alone(w, Scope::Filament, "My PLA");
                    }
                });
                let place = |text: &str| asked.find(text).unwrap_or_else(|| panic!("{text}: {asked}"));
                assert!(place(&format!("+ {hidden}")) < place("+ M117 Thank you"));
            }
        }
    }

    #[test]
    fn a_filament_cannot_choose_what_it_is_compared_with() {
        let based = asked_about(|w| {
            w.choose_filament(0, &key(PPA));
            save(w, Scope::Filament, "PLA at home");
        });
        for text in ["“PLA at home”", "“Generic PPA-CF”", "PPA-CF, and heats"] {
            assert!(based.contains(text), "{text}: {based}");
        }
        // Under its own name it hides nothing.
        assert_eq!(asked_about(|w| w.choose_filament(0, &key(PPA))), "");
        let alone = asked_about(|w| {
            w.choose_filament(0, &key("rslicer:bambu/pc"));
            save_alone(w, Scope::Filament, "PLA at home");
        });
        assert!(alone.contains("no preset that is known here, says that it is PC"), "{alone}");
        let cool = asked_about(|w| _ = save(w, Scope::Filament, "My PLA"));
        assert_eq!(cool, "", "a name is no reason to ask");
    }

    #[test]
    fn a_strange_printer_gives_way_to_that_of_the_user() {
        let (_folder, path) = from_a_stranger(|w| {
            set(w, Target::Printer, "bed.z_offset", "-2");
            save_alone(w, Scope::Printer, "P1S (fast)");
            w.add_filament();
        });
        let mut w = workspace();
        open(&mut w, &path);
        assert!(asked(&w)[0].contains("is not known here"));
        assert_eq!(w.risk_question.as_ref().unwrap().safe, Safe::Printer("X1 Carbon".into()));
        w.answer_risks(false);
        assert_eq!(w.key(Scope::Printer, 0), Some(&key(X1C)));
        assert_eq!(w.config().get_or_default(keys::Z_OFFSET), 0.0);
        assert_eq!((w.document().filament_count(), w.document().objects.len()), (2, 1));
        // Without a printer to go to, there is only the way back.
        let mut w = with_prefs(Prefs::default());
        open(&mut w, &path);
        assert_eq!(w.risk_question.as_ref().unwrap().safe, Safe::Close);
        w.answer_risks(false);
        assert!(w.document().objects.is_empty() && w.risk_question.is_none());
    }

    #[test]
    fn undo_does_not_bring_back_what_was_turned_down() {
        let (_folder, path) = from_a_stranger(|w| set(w, Target::Printer, "bed.z_offset", "-2"));
        let mut w = workspace();
        open(&mut w, &path);
        w.answer_risks(false);
        assert_eq!(w.config().get_or_default(keys::Z_OFFSET), 0.0);
        w.run(Command::Undo);
        assert_eq!(w.config().get_or_default(keys::Z_OFFSET), -2.0);
        assert_eq!(asked(&w), ["Z offset: -2 mm instead of 0 mm"]);
        w.answer_risks(true);
        w.run(Command::Redo);
        w.run(Command::Undo);
        assert!(w.risk_question.is_none(), "now it is known");
    }

    #[test]
    fn work_from_a_crash_is_asked_about_unless_the_user_knows_it() {
        let data = tempfile::tempdir().unwrap();
        let (_folder, path) = from_a_stranger(|w| set(w, Target::Printer, "bed.z_offset", "-2"));
        let mut w = workspace();
        w.keep_copies(data.path());
        open(&mut w, &path);
        w.run(Command::AddCube);
        w.keep_now();
        settle(&mut w);
        // It ends before the answer.
        drop(w);
        let mut prefs = None;
        for is_kept in [None, Some(false), Some(true)] {
            let mut w = workspace();
            w.prefs.known_files = prefs.take().unwrap_or_default();
            w.keep_copies(data.path());
            assert_eq!(w.session.found.len(), 1);
            w.recover(0);
            settle(&mut w);
            assert_eq!(asked(&w), ["Z offset: -2 mm instead of 0 mm"], "{is_kept:?}");
            if is_kept == Some(true) {
                w.answer_risks(true);
                prefs = Some(w.prefs.known_files.clone());
            }
        }
        let mut w = workspace();
        w.prefs.known_files = prefs.unwrap();
        w.keep_copies(data.path());
        w.recover(0);
        settle(&mut w);
        assert!(w.risk_question.is_none());
    }

    #[test]
    fn closing_recovered_work_does_not_lose_it() {
        let data = tempfile::tempdir().unwrap();
        let (_folder, path) = from_a_stranger(|w| {
            save_alone(w, Scope::Printer, "Odd");
        });
        let mut w = with_prefs(Prefs::default());
        w.keep_copies(data.path());
        open(&mut w, &path);
        w.run(Command::AddCube);
        w.keep_now();
        settle(&mut w);
        drop(w);
        for _ in 0..2 {
            let mut w = with_prefs(Prefs::default());
            w.keep_copies(data.path());
            assert_eq!(w.session.found.len(), 1);
            w.recover(0);
            settle(&mut w);
            w.answer_risks(false);
            assert!(w.document().objects.is_empty());
        }
    }

    #[test]
    fn models_can_bring_settings_too() {
        let (_folder, path) = from_a_stranger(|w| {
            w.edit("Change", None, |document| {
                let id = document.objects[0].id;
                document.object_mut(id).unwrap().settings.set(keys::Z_OFFSET, -2.0);
            });
        });
        let mut w = workspace();
        for count in 0..2 {
            w.import(&path);
            settle(&mut w);
            assert_eq!(asked(&w).len(), 1, "after {count}");
            w.answer_risks(count > 0);
        }
        w.import(&path);
        settle(&mut w);
        assert!(w.risk_question.is_none());
        // One question does not take the place of another.
        let (_other, other) = from_a_stranger(|w| set(w, Target::Printer, "extruder.offset", "90x90"));
        let mut w = workspace();
        open(&mut w, &other);
        w.import(&path);
        settle(&mut w);
        assert_eq!(asked(&w).len(), 2, "{:?}", asked(&w));
    }

    #[test]
    fn a_preset_from_the_file_is_looked_at_when_it_is_used_again() {
        let (_folder, path) = from_a_stranger(|w| {
            set(w, PLA, "temperature.nozzle", "350");
            save(w, Scope::Filament, "Sun");
        });
        let mut w = workspace();
        open(&mut w, &path);
        w.answer_risks(false);
        assert_eq!(w.key(Scope::Filament, 0), Some(&key(PLA_BASIC)));
        let offers = w.offers();
        let brands = offers.brands.iter().flat_map(|brand| &brand.materials).flat_map(|one| &one.filaments);
        let sun = brands.clone().find(|one| one.name == "Sun").expect("it is still in the file").key.clone();
        w.choose_filament(0, &sun);
        assert!(asked(&w).iter().any(|text| text.contains("350 °C")), "{:?}", asked(&w));
    }

    #[test]
    fn imported_presets_say_what_is_unusual() {
        for (celsius, is_usual) in [("235", true), ("350", false)] {
            let folder = tempfile::tempdir().unwrap();
            let file = folder.path().join("Sun.toml");
            let mut w = workspace();
            set(&mut w, PLA, "temperature.nozzle", celsius);
            let sun = save(&mut w, Scope::Filament, "Sun");
            w.export_preset(Kind::Filament, &sun, rslicer_presets::Export::Linked, &file);
            let mut w = workspace();
            w.import_presets(&file);
            settle(&mut w);
            assert!(w.has_own_preset(Kind::Filament, "Sun"), "{:?}", w.notes);
            let note = w.notes.iter().find(|note| note.text.starts_with("Check it"));
            assert_eq!(note.is_none(), is_usual, "{celsius}");
            let Some(Some(NoteAction::Explain(details))) = note.map(|note| &note.action) else { continue };
            assert!(details.sections[0].1[0].contains("350 °C instead of 220 °C"), "{details:?}");
        }
    }

    #[test]
    fn imported_printers_say_what_they_are_built_on() {
        let folder = tempfile::tempdir().unwrap();
        for (base, name, is_told) in [(A1, "P1S of Bob", false), (P1S, "P1S of Bob", true)] {
            let file = folder.path().join("home.toml");
            let mut w = workspace();
            let bobs = w.add_printer(&key(base), Some(name), &Installed::default()).unwrap();
            w.export_preset(Kind::Printer, &bobs, rslicer_presets::Export::Linked, &file);
            let mut w = workspace();
            w.import_presets(&file);
            settle(&mut w);
            assert!(w.has_own_preset(Kind::Printer, name), "{:?}", w.notes);
            let note = w.notes.iter().find(|note| note.text.starts_with("Check it"));
            assert_eq!(note.is_none(), is_told, "{base}");
            let Some(Some(NoteAction::Explain(details))) = note.map(|note| &note.action) else { continue };
            assert!(details.sections[0].1[0].contains("built on “A1”"), "{details:?}");
        }
    }

    #[test]
    fn tests_of_our_own_are_no_strangers() {
        for filament in [PLA_BASIC, "rslicer:bambu/abs", PPA] {
            for kind in Calibration::ALL {
                let asked = asked_about(|w| {
                    w.add_filament();
                    w.choose_filament(1, &key(filament));
                    w.calibrate(kind, w.wish(1));
                    settle(w);
                });
                assert_eq!(asked, "", "{kind:?} {filament}");
            }
        }
        let changed = asked_about(|w| {
            w.calibrate(Calibration::Temperature, w.wish(0));
            let plate = w.plate();
            w.edit("Change", None, |document| {
                document.plates.get_mut(plate).unwrap().custom_gcode.items[1].extra = "M104 S400".into();
            });
        });
        assert!(changed.contains("M104 S400") && changed.contains("no calibration any more"), "{changed}");
    }

    #[test]
    fn tests_do_not_hide_what_goes_too_far_together() {
        for (offset, height) in [("-0.1", 0.1), ("-0.05", 0.1), ("-0.15", 0.2)] {
            for kind in Calibration::ALL {
                let asked = asked_about(|w| {
                    set(w, Target::Printer, "bed.z_offset", offset);
                    w.calibrate(kind, w.wish(0));
                    let plate = w.plate();
                    w.edit("Change", None, |document| {
                        let settings = &mut document.plates.get_mut(plate).unwrap().settings;
                        settings.set(keys::INITIAL_LAYER_PRINT_HEIGHT, height);
                    });
                });
                assert!(
                    ["first layer", "First layer", "Z offset"].iter().any(|text| asked.contains(text)),
                    "{offset} {kind:?}: {asked}"
                );
            }
        }
    }

    #[test]
    fn what_vendors_changed_since_is_no_question() {
        let (folder, path) = from_a_stranger(|w| {
            // As the vendor had it at that time, so the file does not call it a change.
            set(w, Target::Printer, "gcode.start", "G28 ; an older one");
            set(w, Target::Printer, "limits.max_speed.x", "900");
            set(w, Target::Print, "wall.loops", "5");
        });
        let mut w = workspace();
        let read = w.engine.open(&path, false, Default::default(), &engine::JobCtx::detached()).unwrap();
        let Opened::Project(mut old) = read else { panic!("a project") };
        // As OrcaSlicer would have written it.
        old.presets = None;
        for declared in [Some("wall_loops;"), None] {
            let setup = &mut old.document.profiles.edit().project;
            setup.remove(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
            if let Some(names) = declared {
                let names = [names, "", ""].map(Arc::from).into_iter().collect();
                setup.set(keys::DIFFERENT_SETTINGS_TO_SYSTEM, names);
            }
            w.begin_file(files::Origin::of(&folder.path().join("old.3mf")), (*old).clone());
            assert_eq!(asked(&w), Vec::<&str>::new());
            let start = w.config().get_or_default(keys::MACHINE_START_GCODE);
            assert!(!start.contains("an older one"));
            assert_eq!(w.config().get_or_default(keys::WALL_LOOPS), 5);
            assert!(w.notes.iter().any(|note| note.text.contains("another version of its presets")));
            assert!(!w.has_unsaved_work());
        }
    }

    #[test]
    fn the_settings_of_the_user_are_not_those_of_a_file() {
        let (_folder, path) = from_a_stranger(|_| {});
        let mut w = workspace();
        set(&mut w, Target::Printer, "bed.z_offset", "-2");
        let read = w.engine.open(&path, false, Default::default(), &engine::JobCtx::detached()).unwrap();
        let Opened::Project(mut file) = read else { panic!("a project") };
        // From another program, and without a printer.
        file.presets = None;
        let ids: Vec<_> = file.document.profiles.project.ids().filter(|id| id.is_in(Kind::Printer)).collect();
        let ids = ids.into_iter().chain([keys::PRINTER_SETTINGS_ID.id]);
        ids.for_each(|id| _ = file.document.profiles.edit().project.remove(id));
        w.begin_file(files::Origin::of(&path), *file);
        assert_eq!(w.config().get_or_default(keys::Z_OFFSET), -2.0);
        assert!(w.risk_question.is_none(), "{:?}", asked(&w));
    }

    #[test]
    fn every_line_that_differs_is_listed_and_the_worst_first() {
        let old = "G28\nM104 S220\nG1 X5\nM107";
        assert_eq!(changed_lines(old, old), Vec::<String>::new());
        let new = "G28\nM117 Thank you\n; hello\nM104 S400\nG1 X5\nM107\n; {\"\\nM109 S400\"}";
        let lines = changed_lines(new, old);
        let all = ["+ M104 S400", "+ ; {\"\\nM109 S400\"}", "− M104 S220", "+ M117 Thank you", "+ ; hello"];
        assert_eq!(lines, all);
        // The same lines in another order are different G-code.
        assert_eq!(changed_lines("G1 X5\nG28", "G28\nG1 X5").len(), 2);
        let long: Vec<String> = (0..5_000).map(|i| format!("G1 X{i}")).collect();
        let start = std::time::Instant::now();
        assert_eq!(changed_lines(&long.join("\n"), "M1").len(), 5_001);
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
