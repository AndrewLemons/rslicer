//! Asks about what a project from a file does to the printer: heat, the height of the nozzle, limits, G-code and whatever else
//! can do harm. The user hears of it once, when the project is opened, and not again for a file that they agreed to or saved
//! themselves. What goes too far is decided in [`rslicer_presets::risks()`].
//!
//! The safe answer does not mend what was found, but takes everything that can do harm from presets that did not come with
//! the file. So a gap in the search leaves no gap in the answer.

use std::collections::BTreeMap;

use rslicer_config::{CustomGcodeKind, Harm, Value, text};
use rslicer_model::{Plate, Trial};
use rslicer_presets::{
    ForeignPrinter, Origin, Owner, PackError, Preset, Risk as Finding, Risks, Selection, Stranger,
    combined_risks, follow_undeclared, is_beyond, risks as risks_of, squeezed, trusted, trusted_config,
};
use sha2::{Digest, Sha256};

use super::own_settings::{label, short, value_text};
use super::*;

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
    Presets(Vec<Owner>),
    /// Use what the print has.
    Clear(BTreeSet<Place>, OptionId),
    /// Remove the G-code that was inserted at layers.
    Layers(PlateId),
    /// Something else says how.
    None,
}

/// What has settings of its own.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Place {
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
    /// What the user had before any file, or chose since. Nothing in it comes from a file.
    pub(super) mine: Option<Selection>,
    /// Stands for the content of the file.
    digest: Option<String>,
    /// Fingerprints of what the user agreed to in this project.
    agreed: BTreeSet<String>,
    /// Fingerprints of what the user did not want. Undo can bring it back.
    declined: BTreeSet<String>,
}

impl Caution {
    pub(super) fn is_on(&self) -> bool {
        self.mine.is_some()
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
    // Those that are in no list have only their key.
    let name = if name.contains('_') { sentence(name.replace('_', " ")) } else { name.to_owned() };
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
fn origin(stranger: &Stranger) -> String {
    let Stranger { slot, name, base, material, hottest } = stranger;
    let base = match base {
        Some(base) => format!("It is based on “{}”", short(base)),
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

/// The printer of a file, with what it is built on.
fn foreign_printer(preset: &Arc<Preset>) -> Option<ForeignPrinter> {
    let base = trusted_parent(preset).filter(|_| is_foreign(preset))?;
    ForeignPrinter::new(&preset.name, &base.name)
}

/// The names of a printer to show in lists: its own, and what it is built on if it comes from a file.
pub(super) fn names_of_printer(preset: &Arc<Preset>) -> (String, Option<String>) {
    match foreign_printer(preset) {
        Some(printer) => (printer.shown_name(), Some(format!("built on {}", short(&printer.base)))),
        None if is_foreign(preset) && trusted_parent(preset).is_none() => {
            (short(&preset.name), Some("built on no known printer".into()))
        }
        None => (preset.name.to_string(), None),
    }
}

/// The model that a printer really is. A file can write any other into its preset.
pub(super) fn model_of(printer: &Choice) -> String {
    let own = || printer.get(keys::PRINTER_MODEL);
    let model = trusted(printer).map_or_else(own, |base| base.config.get(keys::PRINTER_MODEL));
    model.map(|model| model.to_string()).unwrap_or_default()
}

/// What goes too far in the presets. `own_models` are those of the printers that the user has.
fn of_presets(presets: &Selection, own_models: &BTreeSet<String>) -> Vec<Risk> {
    let Risks { found, unknown_printer, foreign_printer, strangers } = risks_of(presets);
    let mut risks = Vec::new();
    if let Some(name) = unknown_printer {
        let printer = &presets.printer;
        let all = printer.preset.config.ids().filter(|id| is_risky(*id));
        let all =
            all.filter_map(|id| Some(format!("{} {}", id.key(), text::format_value(printer.value(id)?))));
        risks.push(Risk {
            group: None,
            text: format!(
                "The printer “{}” is not known here. Its size, its limits and its G-code are those of the file.",
                short(&name)
            ),
            lines: Vec::new(),
            fix: Fix::Presets(vec![Owner::Printer]),
            fingerprint: fingerprint(&["printer", &name, &all.collect::<Vec<_>>().join("\n")]),
        });
    }
    if let Some(printer) = foreign_printer {
        // Friends give the same printer another name.
        let is_own = own_models.contains(&model_of(&presets.printer)) && printer.other_model().is_none();
        let is_harmless = is_own || !printer.is_disguised();
        let ForeignPrinter { name, base } = &printer;
        risks.push(Risk {
            group: None,
            text: format!("The printer “{}” comes from this file. {}", printer.shown_name(), built_on(base)),
            lines: Vec::new(),
            fix: if is_harmless { Fix::None } else { Fix::Presets(vec![Owner::Printer]) },
            fingerprint: fingerprint(&["printer", name, base]),
        });
    }
    for stranger in &strangers {
        let owner = Owner::Filament(stranger.slot);
        let is_hot = stranger.hottest > HOT;
        if is_hot || found.iter().any(|risk| risk.owner == owner) {
            let base = stranger.base.as_deref().unwrap_or_default();
            let hottest = if is_hot { stranger.hottest.to_string() } else { String::new() };
            risks.push(Risk {
                group: is_hot.then_some(Harm::Heat),
                text: origin(stranger),
                lines: Vec::new(),
                fix: if is_hot { Fix::Presets(vec![owner]) } else { Fix::None },
                fingerprint: fingerprint(&["filament", &stranger.name, base, &stranger.material, &hottest]),
            });
        }
    }
    // The same for several filaments is said once.
    let mut same: Vec<(Finding, Vec<usize>)> = Vec::new();
    for risk in found {
        let slot = match risk.owner {
            Owner::Filament(slot) => Some(slot),
            _ => None,
        };
        let is_same = |other: &&mut (Finding, Vec<usize>)| {
            let (other, slots) = &**other;
            slot.is_some()
                && !slots.is_empty()
                && other.id == risk.id
                && other.value == risk.value
                && other.usual == risk.usual
        };
        match same.iter_mut().find(is_same) {
            Some((_, slots)) => slots.extend(slot),
            None => same.push((risk, slot.into_iter().collect())),
        }
    }
    let has_several = presets.filaments.len() > 1;
    for (found, slots) in same {
        let whose = if has_several { of_filaments(&slots) } else { String::new() };
        let owners = if slots.is_empty() {
            vec![found.owner]
        } else {
            slots.into_iter().map(Owner::Filament).collect()
        };
        let fix = Fix::Presets(owners);
        risks.push(risk(found.harm, &whose, found.id, &found.value, &found.usual, fix));
    }
    risks
}

/// The settings of the trusted presets together. Where filaments differ, the coolest one decides, unless it is about a
/// certain one.
fn trusted_print(presets: &Selection, filament: Option<usize>) -> DynamicConfig {
    let mut base = trusted_config(&presets.printer).into_owned();
    base.apply(&trusted_config(&presets.process));
    let one = filament.and_then(|slot| presets.filaments.get(slot)).map(std::slice::from_ref);
    let mut filaments: Vec<_> = one.unwrap_or(&presets.filaments).iter().map(trusted_config).collect();
    let heat = |config: &DynamicConfig| config.get_or_default(keys::NOZZLE_TEMPERATURE).iter().copied().max();
    filaments.sort_by_key(|config| std::cmp::Reverse(heat(config)));
    filaments.iter().for_each(|config| base.apply(config));
    base
}

/// What goes too far on plates, objects, parts and height ranges.
fn of_document(document: &Document, presets: &Selection) -> Vec<Risk> {
    /// The same value in several places is said once.
    struct Same {
        harm: Harm,
        value: Value,
        usual: Value,
        places: BTreeSet<Place>,
        /// Of the first place.
        name: String,
    }
    let mut found: BTreeMap<(OptionId, String), Same> = BTreeMap::new();
    let mut common = None;
    // `all` is what the place has for itself, and then what it belongs to has.
    let mut look = |place: Place, name: &str, all: &[&DynamicConfig], trial: Option<&Trial>| {
        let settings = all[0];
        if settings.is_empty() {
            return;
        }
        let mut own = None;
        for (id, value) in settings.iter().filter(|(id, _)| is_risky(*id)) {
            // A test print has settings of its own. How hot it may get depends on the filament that it is for.
            let base = match trial.filter(|trial| trial.allows(id, settings)) {
                Some(_) if id.harm() != Some(Harm::Heat) => continue,
                Some(trial) => own.get_or_insert_with(|| trusted_print(presets, Some(trial.filament))),
                None => common.get_or_insert_with(|| trusted_print(presets, None)),
            };
            if let Some(harm) = is_beyond(id, value, &*base) {
                let same = found.entry((id, text::format_value(value))).or_insert_with(|| Same {
                    harm,
                    value: value.clone(),
                    usual: base.value(id).unwrap_or_else(|| id.default_value()).clone(),
                    places: BTreeSet::new(),
                    name: short(name),
                });
                same.places.insert(place);
            }
        }
        // Each for itself may be fine, also for a test print.
        for Finding { id, harm, value, usual, .. } in combined_risks(all, presets) {
            let same = found.entry((id, text::format_value(&value))).or_insert_with(|| Same {
                harm,
                value,
                usual,
                places: BTreeSet::new(),
                name: short(name),
            });
            same.places.insert(place);
        }
    };
    for plate in &document.plates {
        look(
            Place::Plate(plate.id),
            &document.plate_name(plate.id),
            &[&plate.settings],
            plate.trial.as_ref(),
        );
    }
    for object in &document.objects {
        let plates = document.plates.iter();
        let plates = plates.filter(|plate| object.instances.iter().any(|copy| copy.plate == Some(plate.id)));
        let around: Vec<_> =
            [&object.settings].into_iter().chain(plates.map(|plate| &plate.settings)).collect();
        look(Place::Object(object.id), &object.name, &around, None);
        for part in &object.parts {
            look(Place::Part(part.id), &part.name, &[&[&part.settings], &*around].concat(), None);
        }
        for range in &object.height_ranges {
            look(Place::Ranges(object.id), &object.name, &[&[&range.settings], &*around].concat(), None);
        }
    }
    let mut risks: Vec<_> = found
        .into_iter()
        .map(|((id, _), Same { harm, value, usual, places, name })| {
            let whose = match places.len() {
                1 => format!(" for “{name}”"),
                n => format!(" for “{name}” and {} more", n - 1),
            };
            risk(harm, &whose, id, &value, &usual, Fix::Clear(places, id))
        })
        .collect();
    risks.extend(document.plates.iter().filter_map(|plate| of_layers(plate, document, presets)));
    risks
}

/// The G-code that a plate inserts between layers.
fn of_layers(plate: &Plate, document: &Document, presets: &Selection) -> Option<Risk> {
    let items = plate.custom_gcode.items.iter().filter(|item| item.kind == CustomGcodeKind::Custom);
    let mut texts: BTreeSet<String> = items.map(|item| squeezed(&item.extra)).collect();
    texts.remove("");
    let mut about = format!("G-code inserted between layers on {}", short(&document.plate_name(plate.id)));
    if let Some(trial) = plate.trial.as_ref().filter(|_| !texts.is_empty()) {
        // The steps of a test need no question, unless they get too hot.
        let base = trusted_print(presets, Some(trial.filament));
        let is_step = |command: &String| {
            crate::engine::step_of(trial, &base, command).is_some_and(|value| {
                let heat = Value::Ints(vec![Some(value as i32)].into());
                trial.kind != Calibration::Temperature
                    || is_beyond(keys::NOZZLE_TEMPERATURE.id, &heat, &base).is_none()
            })
        };
        if texts.iter().all(is_step) {
            return None;
        }
        about += ". Without it, the plate is no calibration any more";
    }
    let all = texts.into_iter().collect::<Vec<_>>().join("\n");
    (!all.is_empty()).then(|| Risk {
        group: Some(Harm::Gcode),
        text: about,
        lines: changed_lines(&all, ""),
        fix: Fix::Layers(plate.id),
        fingerprint: fingerprint(&["layers", &all]),
    })
}

/// Everything in a project that goes too far.
pub(super) fn risks(project: &Project, own_models: &BTreeSet<String>) -> Vec<Risk> {
    let mut risks = of_presets(&project.presets, own_models);
    risks.extend(of_document(&project.document, &project.presets));
    risks.sort_by_key(|risk| risk.group);
    risks
}

/// Lets harmful values that the file does not declare follow the presets here, and says which.
pub(super) fn follow_presets(presets: &mut Selection, file: &DynamicConfig) -> Vec<String> {
    let replaced = follow_undeclared(presets, file);
    let text = |Finding { owner, id, harm, value, usual }: &Finding| {
        let choice = choice_of(presets, *owner);
        let whose = choice.map(|c| format!(" of “{}”", short(&c.preset.name))).unwrap_or_default();
        risk(*harm, &whose, *id, value, usual, Fix::None).text
    };
    replaced.iter().map(text).collect()
}

/// What imported presets do that others for the same purpose do not, by preset. From now on they count as the user's own, so
/// nothing asks about them any more.
pub(super) fn of_import(imported: &rslicer_presets::Imported) -> Vec<(String, Vec<String>)> {
    let mut all: Vec<_> = imported
        .printers()
        .into_iter()
        .filter(|p| p.is_disguised())
        .map(|p| (p.name, vec![built_on(&p.base)]))
        .collect();
    for (preset, found) in imported.risks() {
        let risks = found.iter().map(|f| risk(f.harm, "", f.id, &f.value, &f.usual, Fix::None));
        let lines = risks.flat_map(|risk| std::iter::once(risk.text).chain(risk.lines));
        match all.iter_mut().find(|(name, _)| preset.kind == Kind::Printer && *name == preset.name) {
            Some((_, known)) => known.extend(lines),
            None => all.push((preset.name.clone(), lines.collect())),
        }
    }
    all.into_iter()
        .map(|(name, lines)| (short(&name), lines))
        .filter(|(_, lines)| !lines.is_empty())
        .collect()
}

pub(super) fn is_foreign(preset: &Preset) -> bool {
    matches!(preset.origin, Origin::Project | Origin::File)
}

/// The presets of the user for as many filaments as `old` has, in its colours.
fn instead_of(old: &Selection, mut mine: Selection) -> Selection {
    while mine.filaments.len() < old.filaments.len()
        && let Some(last) = mine.filaments.last().cloned()
    {
        mine.add_filament(last);
    }
    for (slot, color) in old.project.get_or_default(keys::FILAMENT_COLOUR).iter().enumerate() {
        if slot < mine.filaments.len() {
            mine.set_color(slot, color);
        }
    }
    mine
}

pub(super) fn has_foreign(presets: &Selection) -> bool {
    presets.choices().any(|(_, choice)| is_foreign(&choice.preset))
}

fn is_same(choice: &Choice, other: &Choice) -> bool {
    Arc::ptr_eq(&choice.preset, &other.preset) && choice.edits == other.edits
}

fn choice_of(presets: &Selection, owner: Owner) -> Option<&Choice> {
    match owner {
        Owner::Process => Some(&presets.process),
        Owner::Filament(slot) => presets.filaments.get(slot),
        Owner::Printer => Some(&presets.printer),
        Owner::Project => None,
    }
}

/// The printer to use instead of one from a file: that of the user, or else the one it builds on.
fn printer_instead(presets: &Selection, mine: Option<&Selection>) -> Option<Arc<Preset>> {
    let mine = mine.map(|mine| &mine.printer.preset).filter(|preset| preset.origin != Origin::Default);
    mine.cloned().or_else(|| trusted_parent(&presets.printer.preset))
}

/// The nearest preset that does not come from a file: this one, or one that it builds on.
pub(super) fn trusted_parent(preset: &Arc<Preset>) -> Option<Arc<Preset>> {
    let mut parent = Some(preset.clone());
    while let Some(preset) = parent.take_if(|preset| is_foreign(preset)) {
        parent = preset.parent.clone();
    }
    parent
}

/// The same presets without anything from the file that can do harm. `owners` are those to look at. `None` if there is no
/// printer to go to. `catalog` must not offer presets from files.
fn made_safe(
    presets: &Selection,
    owners: impl Fn(Owner) -> bool,
    mine: Option<&Selection>,
    catalog: &Catalog,
) -> Result<Option<Selection>, PackError> {
    let mut safe = presets.clone();
    if is_foreign(&presets.printer.preset) {
        let Some(printer) = printer_instead(presets, mine) else { return Ok(None) };
        if let Some(mine) = mine.filter(|mine| Arc::ptr_eq(&mine.printer.preset, &printer)) {
            return Ok(Some(instead_of(presets, mine.clone())));
        }
        safe.set_printer(printer);
    }
    let usual = catalog.start(safe.printer.preset.clone())?;
    let clean = |choice: &mut Choice, mine: Option<&Choice>, usual: Option<&Choice>| {
        // The changes of the user are not the file's.
        if mine.is_some_and(|mine| is_same(choice, mine)) {
            return;
        }
        if is_foreign(&choice.preset) {
            let known = trusted_parent(&choice.preset).map(Choice::from);
            if let Some(known) = known.or_else(|| usual.cloned()) {
                *choice = known;
            }
        } else {
            choice.edits.retain(|id, _| !is_risky(id));
        }
    };
    if owners(Owner::Printer) {
        clean(&mut safe.printer, mine.map(|mine| &mine.printer), None);
    }
    if owners(Owner::Process) {
        clean(&mut safe.process, mine.map(|mine| &mine.process), Some(&usual.process));
    }
    for (slot, choice) in safe.filaments.iter_mut().enumerate() {
        if owners(Owner::Filament(slot)) {
            clean(choice, mine.and_then(|mine| mine.filaments.get(slot)), usual.filaments.first());
        }
    }
    if has_foreign(presets) {
        // What takes the place of others may be meant for another printer.
        catalog.adapt(&mut safe)?;
    }
    Ok(Some(safe))
}

/// Removes everything from plates, objects, parts and height ranges that can do harm.
fn strip(project: &mut Project) {
    let document = &mut project.document;
    let has_any = |settings: &DynamicConfig| settings.ids().any(is_risky);
    let plates: Vec<_> = document.plates.iter().filter(|p| has_any(&p.settings)).map(|p| p.id).collect();
    for plate in plates {
        let Some(plate) = document.plates.get_mut(plate) else { continue };
        let (trial, all) = (plate.trial.clone(), plate.settings.clone());
        // A test print has settings of its own. Those that go too far are found below.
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
    for risk in of_document(&project.document, &project.presets) {
        risk.fix.apply(&mut project.document);
    }
}

impl Fix {
    /// What there is to do outside of presets.
    fn apply(&self, document: &mut Document) {
        match self {
            Self::Clear(places, id) => clear(document, places, *id),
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
        let choice = self.presets().filaments.get(slot).filter(|choice| is_foreign(&choice.preset))?;
        let base = trusted(choice).map_or("no known preset".into(), |base| short(&base.name));
        let material = choice.get_or_default(keys::FILAMENT_TYPE).first().map(|name| short(name));
        Some(format!("{} from this file, based on {base}", material.unwrap_or_default()).trim().into())
    }

    /// What the printer in use is, if it comes from the open file.
    pub fn printer_origin(&self) -> Option<String> {
        let (_, base) = names_of_printer(&self.presets().printer.preset);
        Some(format!("From this file, {}", base?))
    }

    /// The name of the printer in use, in one line.
    pub fn printer_name(&self) -> String {
        names_of_printer(&self.presets().printer.preset).0
    }

    /// The models of the printers that the user has: added, connected, or chosen.
    fn own_models(&self) -> BTreeSet<String> {
        let added = self.prefs.printers.iter().map(|printer| printer.model.clone());
        let connected = self.prefs.connections.iter().filter_map(|c| super::sending::find_model(&c.model));
        let chosen = self.caution.mine.as_ref().map(|mine| model_of(&mine.printer));
        added.chain(connected.map(|model| model.name().to_owned())).chain(chosen).collect()
    }

    /// Begins to watch over a project from a file. `mine` is what the user had before, `digest` stands for the content of
    /// the file. `is_known` says that the user has seen it already.
    pub(super) fn be_careful(&mut self, mine: Selection, digest: Option<String>, is_known: bool) {
        let is_known =
            is_known || digest.as_ref().is_some_and(|digest| self.prefs.known_files.contains(digest));
        self.caution = Caution { mine: Some(mine.clone()), digest, ..Default::default() };
        let mut risks = risks(self.project(), &self.own_models());
        let presets = self.presets();
        risks.retain(|risk| {
            let is_mine = |owner: &Owner| {
                let both = choice_of(presets, *owner).zip(choice_of(&mine, *owner));
                both.is_some_and(|(choice, mine)| is_same(choice, mine))
            };
            // A file without a printer, say, goes on with that of the user, who needs no question about it.
            !matches!(&risk.fix, Fix::Presets(owners) if owners.iter().all(is_mine))
        });
        if is_known {
            self.caution.agreed = risks.into_iter().map(|risk| risk.fingerprint).collect();
        } else {
            self.ask_about(risks, true);
            self.name_foreign_printer();
        }
    }

    /// Says what the printer of a file is, unless that is asked about.
    fn name_foreign_printer(&mut self) {
        let presets = self.presets();
        let Some(printer) = foreign_printer(&presets.printer.preset) else { return };
        if self.risk_question.is_some() {
            return;
        }
        let other = match self.own_models().contains(&model_of(&presets.printer)) {
            true => "",
            false => ", which is none of your printers",
        };
        let text = format!("“{}” is built on “{}”{other}", printer.shown_name(), short(&printer.base));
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
        let presets = self.presets();
        let safe = if !is_foreign(&presets.printer.preset) {
            Safe::Presets
        } else {
            let printer = printer_instead(presets, self.caution.mine.as_ref());
            printer.map_or(Safe::Close, |printer| Safe::Printer(printer.name.to_string()))
        };
        self.questions += 1;
        let (number, open) = (self.questions, BTreeSet::new());
        self.risk_question = Some(RiskQuestion { risks, safe, is_whole, number, since: None, open });
    }

    /// Undo and redo can bring back what the user turned down.
    pub(super) fn look_again(&mut self) {
        if !self.caution.declined.is_empty() {
            let mut risks = risks(self.project(), &self.own_models());
            risks.retain(|risk| self.caution.declined.contains(&risk.fingerprint));
            self.ask_about(risks, true);
        }
    }

    /// Presets from the file that were not in use are offered in lists, and asked about once the user takes one.
    pub(super) fn look_at_new_presets(&mut self, before: &Selection) {
        let foreign = |presets: &Selection| {
            let all = [&presets.printer, &presets.process].into_iter().chain(&presets.filaments);
            all.map(|choice| choice.preset.clone()).filter(|preset| is_foreign(preset)).collect::<Vec<_>>()
        };
        let new = foreign(self.presets());
        if new.is_empty() {
            return;
        }
        let known = foreign(before);
        if new.iter().any(|preset| !known.iter().any(|known| Arc::ptr_eq(known, preset))) {
            let own = self.own_models();
            let mut risks = of_presets(self.presets(), &own);
            let before = of_presets(before, &own);
            risks.retain(|risk| !before.iter().any(|old| old.fingerprint == risk.fingerprint));
            if !risks.is_empty() {
                self.ask_about(risks, false);
            }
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
        of_document(self.document(), self.presets())
    }

    /// Whether a file with the project as it is would raise a question that the user has answered already. What they save
    /// is what they want.
    pub(super) fn is_settled(&self) -> bool {
        self.risk_question.is_none() && !risks(self.project(), &self.own_models()).is_empty()
    }

    /// Does something with a catalog that has nothing from the open project. What is picked from it can be trusted.
    pub(super) fn without_foreign<R>(&mut self, pick: impl FnOnce(&Catalog, &Prefs) -> R) -> R {
        let foreign = self.catalog.project_presets();
        self.catalog.set_project_presets([]);
        let picked = pick(&self.catalog, &self.prefs);
        let foreign =
            foreign.into_iter().map(|(kind, file)| (kind, file, rslicer_config::LoadReport::default()));
        self.catalog.set_project_presets(foreign);
        picked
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
        let asked = |owner| {
            is_whole
                || risks.iter().any(|risk| matches!(&risk.fix, Fix::Presets(all) if all.contains(&owner)))
        };
        let (presets, mine) = (self.presets().clone(), self.caution.mine.clone());
        let picked = self.without_foreign(|catalog, _| made_safe(&presets, asked, mine.as_ref(), catalog));
        let presets = match picked {
            Ok(Some(presets)) => presets,
            Ok(None) => {
                // Recovered work is nowhere else, so it is offered again next time.
                self.session.release();
                return self.start_new();
            }
            Err(error) => {
                self.fail(format!("The preset library is damaged: {error}"));
                self.session.release();
                return self.start_new();
            }
        };
        self.caution.declined.extend(risks.iter().map(|risk| risk.fingerprint.clone()));
        let label = match &safe {
            Safe::Printer(name) => format!("Switch to {name}"),
            _ => "Use the values of the presets".into(),
        };
        self.edit_project(&label, None, |project| {
            project.presets = presets;
            risks.iter().for_each(|risk| risk.fix.apply(&mut project.document));
            if is_whole {
                strip(project);
            }
            project.sync();
        });
        self.requests.push(Request::Frame(self.plate_bounds(self.plate)));
    }
}

fn clear(document: &mut Document, places: &BTreeSet<Place>, id: OptionId) {
    for place in places {
        match place {
            Place::Plate(plate) => {
                document.plates.get_mut(*plate).map(|plate| plate.settings.remove(id));
            }
            Place::Object(object) => {
                document.object_mut(*object).map(|object| object.settings.remove(id));
            }
            Place::Part(part) => {
                document.part_mut(*part).map(|part| part.settings.remove(id));
            }
            Place::Ranges(object) => {
                if let Some(object) = document.object_mut(*object) {
                    object.height_ranges.iter_mut().for_each(|range| _ = range.settings.remove(id));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rslicer_presets::Library;
    use tempfile::TempDir;

    use super::*;
    use crate::state::project::tests::PRINTER;
    use crate::state::workspace::tests::{settle, with_catalog, workspace};

    const PLA: Target = Target::Filament(0);

    /// A project that somebody else made with presets of their own.
    fn from_a_stranger(change: impl Fn(&mut Workspace)) -> (TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let prefs = Prefs { printer: PRINTER.into(), ..Prefs::default() };
        let mut w = with_catalog(Catalog::open(Library::embedded(), folder.path().join("presets")).0, prefs);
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

    /// Makes a preset of the first filament that is stored in the project.
    fn keep_in_project(w: &mut Workspace, name: &str) {
        let choice = w.presets().filaments[0].clone();
        let how = rslicer_presets::SaveAs { name, in_project: true, detach: false, replace: false };
        let saved = w.catalog.save_as(&choice, how).unwrap();
        w.edit_project("Save", None, |project| {
            project.presets.filaments[0] = saved;
            project.sync();
        });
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
            (PLA, "nozzle_temperature_range_high", "480", "480 °C instead of 240 °C"),
            (PLA, "filament_retraction_length", "900", "900 mm"),
            (PLA, "fan_max_speed", "0", "0% instead of 100%"),
            (Target::Printer, "extruder_clearance_radius", "1", "1 mm instead of"),
            (Target::Printer, "nozzle_height", "1000", "Nozzle height: 1000"),
            (Target::Printer, "extruder_offset", "120x120", "120x120 instead of 0x2"),
            (Target::Printer, "retraction_length", "900", "900 mm"),
        ];
        for (target, key, value, text) in cases {
            let asked = asked_about(|w| set(w, target.clone(), key, value));
            assert!(asked.contains(text), "{key}: {asked}");
        }
    }

    #[test]
    fn gcode_that_can_print_anything_is_asked_about_whatever_it_looks_like() {
        for hidden in ["; {\"\\nM104 S400\"}", "{\"\\nM104 S400\"}", "M106 S255 {\"\\nM104 S400\"}"] {
            for is_new in [false, true] {
                let asked = asked_about(|w| {
                    set(w, PLA, "filament_start_gcode", &format!("M117 Thank you\n{hidden}"));
                    if is_new {
                        w.save_preset(Scope::Filament, 0, Some("My PLA"));
                        w.detach_preset(Scope::Filament, "My PLA");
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
            w.choose_filament(0, "Generic PPA-CF @BBL X1C");
            keep_in_project(w, "PLA at home");
        });
        for text in ["“PLA at home”", "“Generic PPA-CF @BBL X1C”", "PPA-CF, and heats"] {
            assert!(based.contains(text), "{text}: {based}");
        }
        // Under its own name it hides nothing.
        assert_eq!(asked_about(|w| w.choose_filament(0, "Generic PPA-CF @BBL X1C")), "");
        let alone = asked_about(|w| {
            w.choose_filament(0, "Bambu PC @BBL X1C");
            w.save_preset(Scope::Filament, 0, Some("PLA at home"));
            w.detach_preset(Scope::Filament, "PLA at home");
        });
        assert!(alone.contains("no preset that is known here, says that it is PC"), "{alone}");
        let cool = asked_about(|w| keep_in_project(w, "My PLA"));
        assert_eq!(cool, "", "a name is no reason to ask");
    }

    #[test]
    fn a_strange_printer_gives_way_to_that_of_the_user() {
        let (_folder, path) = from_a_stranger(|w| {
            set(w, Target::Printer, "z_offset", "-2");
            w.save_preset(Scope::Printer, 0, Some("Bambu Lab P1S 0.4 nozzle (fast)"));
            w.detach_preset(Scope::Printer, "Bambu Lab P1S 0.4 nozzle (fast)");
            w.add_filament();
        });
        let mut w = workspace();
        open(&mut w, &path);
        assert!(asked(&w)[0].contains("is not known here"));
        assert_eq!(w.risk_question.as_ref().unwrap().safe, Safe::Printer(PRINTER.into()));
        w.answer_risks(false);
        assert_eq!(&*w.presets().printer.preset.name, PRINTER);
        assert_eq!(w.config().get_or_default(keys::Z_OFFSET), 0.0);
        assert_eq!((w.presets().filaments.len(), w.document().objects.len()), (2, 1));
        // Without a printer to go to, there is only the way back.
        let mut w = with_catalog(Catalog::new(Library::embedded()), Prefs::default());
        open(&mut w, &path);
        assert_eq!(w.risk_question.as_ref().unwrap().safe, Safe::Close);
        w.answer_risks(false);
        assert!(w.document().objects.is_empty() && w.risk_question.is_none());
    }

    #[test]
    fn undo_does_not_bring_back_what_was_turned_down() {
        let (_folder, path) = from_a_stranger(|w| set(w, Target::Printer, "z_offset", "-2"));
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
        let (_folder, path) = from_a_stranger(|w| set(w, Target::Printer, "z_offset", "-2"));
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
            w.save_preset(Scope::Printer, 0, Some("Odd"));
            w.detach_preset(Scope::Printer, "Odd");
        });
        let mut w = with_catalog(Catalog::new(Library::embedded()), Prefs::default());
        w.keep_copies(data.path());
        open(&mut w, &path);
        w.run(Command::AddCube);
        w.keep_now();
        settle(&mut w);
        drop(w);
        for _ in 0..2 {
            let mut w = with_catalog(Catalog::new(Library::embedded()), Prefs::default());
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
        let (_other, other) = from_a_stranger(|w| set(w, Target::Printer, "extruder_offset", "90x90"));
        let mut w = workspace();
        open(&mut w, &other);
        w.import(&path);
        settle(&mut w);
        assert_eq!(asked(&w).len(), 2, "{:?}", asked(&w));
    }

    #[test]
    fn a_preset_from_the_file_is_looked_at_when_it_is_chosen() {
        let (_folder, path) = from_a_stranger(|w| {
            set(w, PLA, "nozzle_temperature", "350");
            keep_in_project(w, "Sun");
            w.choose_filament(0, "Bambu PLA Basic @BBL X1C");
        });
        let mut w = workspace();
        open(&mut w, &path);
        assert!(w.risk_question.is_none(), "it is not in use");
        assert!(!w.presets().filaments.iter().any(|choice| is_foreign(&choice.preset)));
        w.choose_filament(0, "Sun");
        assert!(asked(&w).iter().any(|text| text.contains("350 °C")), "{:?}", asked(&w));
    }

    #[test]
    fn imported_presets_say_what_is_unusual() {
        for (celsius, is_usual) in [("235", true), ("350", false)] {
            let (folder, _) = from_a_stranger(|_| {});
            let file = folder.path().join("Sun.json");
            let of = |name: &str| Catalog::open(Library::embedded(), folder.path().join(name)).0;
            let prefs = Prefs { printer: PRINTER.into(), ..Prefs::default() };
            let mut w = with_catalog(of("theirs"), prefs.clone());
            set(&mut w, PLA, "nozzle_temperature", celsius);
            w.save_preset(Scope::Filament, 0, Some("Sun"));
            w.export_preset(Scope::Filament, 0, &file);
            let mut w = with_catalog(of("mine"), prefs);
            w.import_presets(&file);
            let note = w.notes.iter().find(|note| note.text.starts_with("Check 1 preset"));
            assert_eq!(note.is_none(), is_usual, "{celsius}");
            let Some(Some(NoteAction::Explain(details))) = note.map(|note| &note.action) else { continue };
            assert!(details.sections[0].1[0].contains("350 °C instead of 220 °C"), "{details:?}");
        }
    }

    #[test]
    fn imported_printers_say_what_they_are_built_on() {
        let folder = tempfile::tempdir().unwrap();
        for (base, is_told) in [("Bambu Lab A1 0.4 nozzle", false), ("Bambu Lab P1S 0.4 nozzle", true)] {
            let name = "Bambu Lab P1S 0.4 nozzle home";
            let file = folder.path().join("home.json");
            let json = serde_json::json!({
                "type": "machine", "from": "User", "name": name, "inherits": base, "printer_settings_id": name,
                "version": "2.0.0.0",
            });
            std::fs::write(&file, json.to_string()).unwrap();
            let store = folder.path().join(base);
            let prefs = Prefs { printer: PRINTER.into(), ..Prefs::default() };
            let mut w = with_catalog(Catalog::open(Library::embedded(), store).0, prefs);
            w.import_presets(&file);
            assert!(w.has_own_preset(Scope::Printer, name), "{:?}", w.notes);
            let note = w.notes.iter().find(|note| note.text.starts_with("Check 1 preset"));
            assert_eq!(note.is_none(), is_told, "{base}");
            let Some(Some(NoteAction::Explain(details))) = note.map(|note| &note.action) else { continue };
            assert!(details.sections[0].1[0].contains(&format!("built on “{base}”")), "{details:?}");
        }
    }

    #[test]
    fn tests_of_our_own_are_no_strangers() {
        for filament in ["Bambu PLA Basic @BBL X1C", "Bambu ABS @BBL X1C", "Generic PPA-CF @BBL X1C"] {
            for kind in Calibration::ALL {
                let asked = asked_about(|w| {
                    w.add_filament();
                    w.choose_filament(1, filament);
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
                    set(w, Target::Printer, "z_offset", offset);
                    w.calibrate(kind, w.wish(0));
                    let plate = w.plate();
                    w.edit("Change", None, |document| {
                        let settings = &mut document.plates.get_mut(plate).unwrap().settings;
                        settings.set(keys::INITIAL_LAYER_PRINT_HEIGHT, height);
                    });
                });
                assert!(
                    asked.contains("first layer") || asked.contains("First layer"),
                    "{offset} {kind:?}: {asked}"
                );
            }
        }
    }

    #[test]
    fn what_vendors_changed_since_is_no_question() {
        let (folder, path) = from_a_stranger(|w| {
            // As the vendor had it at that time, so the file does not call it a change.
            set(w, Target::Printer, "machine_start_gcode", "G28 ; an older one");
            set(w, Target::Printer, "machine_max_speed_x", "900");
            set(w, Target::Print, "wall_loops", "5");
        });
        let mut w = workspace();
        let read = w.engine.open(&path, false, Default::default(), &engine::JobCtx::detached()).unwrap();
        let Opened::Project(mut old) = read else { panic!("a project") };
        for declared in [Some("wall_loops;"), None] {
            let setup = &mut old.document.setup.edit().project;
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
        set(&mut w, Target::Printer, "z_offset", "-2");
        let read = w.engine.open(&path, false, Default::default(), &engine::JobCtx::detached()).unwrap();
        let Opened::Project(mut file) = read else { panic!("a project") };
        // Without a printer.
        let ids: Vec<_> = file.document.setup.project.ids().filter(|id| Kind::Printer.has(*id)).collect();
        let ids = ids.into_iter().chain([keys::PRINTER_SETTINGS_ID.id]);
        ids.for_each(|id| _ = file.document.setup.edit().project.remove(id));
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
