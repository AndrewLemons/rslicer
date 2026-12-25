//! Asks about what a project from a file does to the printer: heat, the height of the nozzle, limits, G-code and whatever else
//! can do harm. The user hears of it once, when the project is opened, and not again for values that they agreed to or saved
//! themselves. What goes too far is decided in [`rslicer_presets::risks()`].

use std::collections::BTreeMap;

use rslicer_config::{CustomGcodeKind, Harm, Value, text};
use rslicer_model::{Plate, Trial};
use rslicer_presets::{
    Origin, Owner, Preset, Risk as Finding, Risks, Selection, Stranger, is_beyond, risks as risks_of,
    squeezed, trusted, trusted_config,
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
    /// Take this value.
    Set(Vec<Owner>, OptionId, Value),
    /// Use what the print has.
    Clear(BTreeSet<Place>, OptionId),
    /// Remove the G-code that was inserted at layers.
    Layers(PlateId),
    /// Take another preset, because this one is only known from the file.
    Swap(Vec<Owner>),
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
    /// The printer is a stranger, so one of the user's takes its place.
    Printer(String),
    /// There is no printer to go to.
    Close,
}

/// Shown before anything else can be done with the project.
pub struct RiskQuestion {
    /// The worst first.
    pub risks: Vec<Risk>,
    pub safe: Safe,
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
    /// What the user had before.
    mine: Option<Selection>,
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

/// What goes too far in the presets.
fn of_presets(presets: &Selection) -> Vec<Risk> {
    let Risks { found, unknown_printer, strangers } = risks_of(presets);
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
            fix: Fix::Swap(vec![Owner::Printer]),
            fingerprint: fingerprint(&["printer", &name, &all.collect::<Vec<_>>().join("\n")]),
        });
    }
    let is_new = |owner: Owner| match owner {
        Owner::Process => trusted(&presets.process).is_none(),
        Owner::Filament(slot) => presets.filaments.get(slot).is_some_and(|choice| trusted(choice).is_none()),
        _ => false,
    };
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
                fix: if is_hot || is_new(owner) { Fix::Swap(vec![owner]) } else { Fix::None },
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
        let fix = if owners.iter().any(|owner| is_new(*owner)) {
            Fix::Swap(owners)
        } else {
            Fix::Set(owners, found.id, found.usual.clone())
        };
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
    let mut look = |place: Place, name: &str, settings: &DynamicConfig, trial: Option<&Trial>| {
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
    };
    for plate in &document.plates {
        look(Place::Plate(plate.id), &document.plate_name(plate.id), &plate.settings, plate.trial.as_ref());
    }
    for object in &document.objects {
        look(Place::Object(object.id), &object.name, &object.settings, None);
        for part in &object.parts {
            look(Place::Part(part.id), &part.name, &part.settings, None);
        }
        for range in &object.height_ranges {
            look(Place::Ranges(object.id), &object.name, &range.settings, None);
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
fn risks(project: &Project) -> Vec<Risk> {
    let mut risks = of_presets(&project.presets);
    risks.extend(of_document(&project.document, &project.presets));
    risks.sort_by_key(|risk| risk.group);
    risks
}

/// Takes the value of the trusted preset. `usual` is what applies if that says nothing.
fn restore(choice: &mut Choice, id: OptionId, usual: &Value) {
    let value = trusted(choice).and_then(|preset| preset.config.value(id)).unwrap_or(usual).clone();
    // Fails only for options that the preset does not have.
    _ = choice.set(id, value);
}

/// Vendors change their G-code and limits all the time, so most projects of others differ from the presets that they name.
/// If the file does not say that somebody changed a preset, the one here is what it means wherever it matters for safety.
/// Returns what was different.
pub(super) fn follow_presets(presets: &mut Selection, file: &DynamicConfig) -> Vec<String> {
    let declared = file.get_or_default(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
    let missing = rslicer_presets::missing_presets(file);
    let last = presets.filaments.len() + 1;
    let mut replaced = Vec::new();
    for Finding { owner, id, harm, value, usual } in risks_of(presets).found {
        let (choice, index) = match owner {
            Owner::Process => (&mut presets.process, 0),
            Owner::Filament(slot) => (&mut presets.filaments[slot], slot + 1),
            Owner::Printer => (&mut presets.printer, last),
            Owner::Project => continue,
        };
        let is_declared = declared.get(index).is_some_and(|names| !names.trim().is_empty());
        // Presets that the file says nothing about are the user's.
        let is_from_file = !missing.contains(&choice.preset.kind);
        if !is_declared && is_from_file && !is_foreign(&choice.preset) {
            let whose = format!(" of “{}”", short(&choice.preset.name));
            restore(choice, id, &usual);
            replaced.push(risk(harm, &whose, id, &value, &usual, Fix::None).text);
        }
    }
    replaced
}

/// What imported presets do that others for the same purpose do not, by preset. From now on they count as the user's own, so
/// nothing asks about them any more.
pub(super) fn of_import(imported: &rslicer_presets::Imported) -> Vec<(String, Vec<String>)> {
    let lines = |found: Vec<Finding>| {
        let risks = found.iter().map(|f| risk(f.harm, "", f.id, &f.value, &f.usual, Fix::None));
        risks.flat_map(|risk| std::iter::once(risk.text).chain(risk.lines)).collect()
    };
    let risks = imported.risks().into_iter().filter(|(_, found)| !found.is_empty());
    risks.map(|(preset, found)| (short(&preset.name), lines(found))).collect()
}

fn is_foreign(preset: &Preset) -> bool {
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

/// Puts trusted presets in the place of those that only the file knows.
fn swap(presets: &mut Selection, owners: &[Owner], catalog: &Catalog) -> Result<(), EngineError> {
    let failed = |error| EngineError::Other(format!("The preset library is damaged: {error}"));
    let usual = catalog.start(presets.printer.preset.clone()).map_err(failed)?;
    for owner in owners {
        match owner {
            Owner::Process => presets.process = usual.process.clone(),
            Owner::Filament(slot) => {
                let Some(choice) = presets.filaments.get_mut(*slot) else { continue };
                let mut parent = Some(choice.preset.clone());
                while let Some(preset) = parent.take_if(|preset| is_foreign(preset)) {
                    parent = preset.parent.clone();
                }
                if let Some(other) = parent.map(Choice::from).or_else(|| usual.filaments.first().cloned()) {
                    *choice = other;
                }
            }
            Owner::Printer | Owner::Project => {}
        }
    }
    Ok(())
}

impl Workspace {
    /// What a filament that comes from the open file is, whatever it calls itself.
    pub fn filament_origin(&self, slot: usize) -> Option<String> {
        let choice = self.presets().filaments.get(slot).filter(|choice| is_foreign(&choice.preset))?;
        let base = trusted(choice).map_or("no known preset".into(), |base| short(&base.name));
        let material = choice.get_or_default(keys::FILAMENT_TYPE).first().map(|name| short(name));
        Some(format!("{} from this file, based on {base}", material.unwrap_or_default()).trim().into())
    }

    /// Begins to watch over a project from a file. `mine` is what the user had before.
    pub(super) fn be_careful(&mut self, mine: Selection) {
        self.caution = Caution { mine: Some(mine), declined: BTreeSet::new() };
        self.ask_about(risks(self.project()));
    }

    /// Asks about those that the user has not agreed to, together with those that still wait for an answer.
    fn ask_about(&mut self, mut risks: Vec<Risk>) {
        risks.retain(|risk| !self.prefs.known_risks.contains(&risk.fingerprint));
        if let Some(waiting) = &self.risk_question {
            let old = waiting
                .risks
                .iter()
                .filter(|old| !risks.iter().any(|new| new.fingerprint == old.fingerprint));
            let old: Vec<_> = old.cloned().collect();
            if old.len() == waiting.risks.len() && risks.is_empty() {
                return;
            }
            risks.extend(old);
            risks.sort_by_key(|risk| risk.group);
        }
        // Where something comes from is only said with what it does.
        if risks.iter().all(|risk| risk.fix == Fix::None) {
            return;
        }
        let safe = if risks_of(self.presets()).unknown_printer.is_none() {
            Safe::Presets
        } else {
            let mine = self.caution.mine.as_ref().map(|mine| &mine.printer.preset);
            match mine.filter(|preset| preset.origin != Origin::Default && !is_foreign(preset)) {
                Some(preset) => Safe::Printer(preset.name.to_string()),
                None => Safe::Close,
            }
        };
        self.questions += 1;
        let (number, open) = (self.questions, BTreeSet::new());
        self.risk_question = Some(RiskQuestion { risks, safe, number, since: None, open });
    }

    /// Undo and redo can bring back what the user turned down.
    pub(super) fn look_again(&mut self) {
        if !self.caution.declined.is_empty() {
            let mut risks = risks(self.project());
            risks.retain(|risk| self.caution.declined.contains(&risk.fingerprint));
            self.ask_about(risks);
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
            let mut risks = of_presets(self.presets());
            let before = of_presets(before);
            risks.retain(|risk| !before.iter().any(|old| old.fingerprint == risk.fingerprint));
            if !risks.is_empty() {
                self.ask_about(risks);
            }
        }
    }

    /// Models can bring settings of their own. `before` is what the project had to say without them.
    pub(super) fn look_at_models(&mut self, before: &[Risk]) {
        let mut risks = self.risks_of_objects();
        risks.retain(|risk| !before.iter().any(|old| old.fingerprint == risk.fingerprint));
        if !risks.is_empty() {
            self.ask_about(risks);
        }
    }

    pub(super) fn risks_of_objects(&self) -> Vec<Risk> {
        of_document(self.document(), self.presets())
    }

    /// What the user saves is what they want. So is what they are working on, unless they still have to answer.
    pub(super) fn know_risks(&mut self) {
        if self.risk_question.is_none() {
            let known = risks(self.project()).into_iter().map(|risk| risk.fingerprint);
            self.prefs.known_risks.extend(known);
        }
    }

    /// Goes on with the project as it is, or in the safe way.
    pub fn answer_risks(&mut self, is_kept: bool) {
        let Some(RiskQuestion { risks, safe, .. }) = self.risk_question.take() else { return };
        if is_kept {
            for risk in risks {
                self.caution.declined.remove(&risk.fingerprint);
                self.prefs.known_risks.insert(risk.fingerprint);
            }
            return;
        }
        if safe == Safe::Close {
            // Recovered work is nowhere else, so it is offered again next time.
            self.session.release();
            return self.start_new();
        }
        self.caution.declined.extend(risks.iter().map(|risk| risk.fingerprint.clone()));
        let mut presets = self.presets().clone();
        let mine = self.caution.mine.clone().filter(|_| matches!(safe, Safe::Printer(_)));
        if let Some(mine) = mine {
            presets = instead_of(&presets, mine);
        } else {
            for risk in &risks {
                if let Fix::Set(owners, id, value) = &risk.fix {
                    for owner in owners {
                        let choice = match owner {
                            Owner::Printer => Some(&mut presets.printer),
                            Owner::Process => Some(&mut presets.process),
                            Owner::Filament(slot) => presets.filaments.get_mut(*slot),
                            Owner::Project => None,
                        };
                        choice.into_iter().for_each(|choice| restore(choice, *id, value));
                    }
                }
            }
            for risk in &risks {
                if let Fix::Swap(owners) = &risk.fix
                    && let Err(error) = swap(&mut presets, owners, &self.catalog)
                {
                    self.fail(error.to_string());
                    return self.start_new();
                }
            }
        }
        let label = match &safe {
            Safe::Printer(name) => format!("Switch to {name}"),
            _ => "Use the values of the presets".into(),
        };
        self.edit_project(&label, None, |project| {
            project.presets = presets;
            for risk in &risks {
                match &risk.fix {
                    Fix::Clear(places, id) => clear(&mut project.document, places, *id),
                    Fix::Layers(plate) => {
                        if let Some(plate) = project.document.plates.get_mut(*plate) {
                            plate.custom_gcode.items.retain(|item| item.kind != CustomGcodeKind::Custom);
                            // What is left cannot be read as a test.
                            plate.trial = None;
                        }
                    }
                    _ => {}
                }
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
            w.prefs.known_risks = prefs.take().unwrap_or_default();
            w.keep_copies(data.path());
            assert_eq!(w.session.found.len(), 1);
            w.recover(0);
            settle(&mut w);
            assert_eq!(asked(&w), ["Z offset: -2 mm instead of 0 mm"], "{is_kept:?}");
            if is_kept == Some(true) {
                w.answer_risks(true);
                prefs = Some(w.prefs.known_risks.clone());
            }
        }
        let mut w = workspace();
        w.prefs.known_risks = prefs.unwrap();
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
