//! Which filaments and processes go with a printer.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rslicer_config::{Condition, DynamicConfig, Lookup, MAX_FILAMENTS, Variables, Vars, keys};

use crate::catalog::{Catalog, Entry};
use crate::kind::Kind;
use crate::library::SystemPreset;
use crate::load::FILAMENT_LIBRARY;
use crate::pack::PackError;
use crate::preset::Preset;
use crate::selection::{Choice, Selection};

/// Answers what goes with one printer.
pub struct Fit<'a> {
    catalog: &'a Catalog,
    printer: Compatible,
    config: DynamicConfig,
    vars: Variables,
    /// The filaments that have a version made for this printer, by alias.
    tuned: HashSet<&'a str>,
    conditions: RefCell<HashMap<String, bool>>,
}

/// The names under which others can list a preset as compatible: its own, and those of the presets it is based on.
struct Compatible {
    names: Vec<Arc<str>>,
    /// As names, for those that vendors provide.
    ids: Vec<u32>,
}

impl Compatible {
    /// Orca: Preset.cpp::is_compatible_with_parent_printer
    fn new(catalog: &Catalog, preset: &Preset) -> Self {
        let chain = std::iter::successors(Some(preset), |preset| preset.parent.as_deref());
        let names: Vec<_> = chain.map(|preset| preset.name.clone()).collect();
        let system = names.iter().filter_map(|name| catalog.library.get(preset.kind, name));
        Self { ids: system.map(|preset| preset.id.0).collect(), names }
    }

    fn is_in(&self, list: &[u32]) -> bool {
        self.ids.iter().any(|id| list.binary_search(id).is_ok())
    }

    fn is_named(&self, list: &[Arc<str>]) -> bool {
        self.names.iter().any(|name| list.contains(name))
    }
}

impl<'a> Fit<'a> {
    pub fn new(catalog: &'a Catalog, printer: &Choice) -> Self {
        let config = printer.config();
        let mut vars = Variables::new();
        vars.set("printer_preset", &*printer.preset.name);
        vars.set("num_extruders", config.get_or_default(keys::NOZZLE_DIAMETER).len() as i32);
        let printer = Compatible::new(catalog, &printer.preset);
        let filaments = catalog.library.presets(Kind::Filament);
        let tuned = filaments.filter(|f| f.printers().is_some_and(|list| printer.is_in(list)));
        let tuned = tuned.map(SystemPreset::alias).collect();
        Self { catalog, printer, config, vars, tuned, conditions: RefCell::default() }
    }

    /// The processes to offer, sorted by name.
    pub fn processes(&self) -> Vec<Entry<'a>> {
        self.offered(Kind::Process)
    }

    /// The filaments to offer, sorted by name. `process` leaves out those that are made for others.
    pub fn filaments(&self, process: Option<&Choice>) -> Vec<Entry<'a>> {
        let mut filaments = self.offered(Kind::Filament);
        if let Some(process) = process {
            let process = Process::new(self.catalog, process);
            filaments.retain(|filament| process.accepts(*filament));
        }
        filaments
    }

    fn offered(&self, kind: Kind) -> Vec<Entry<'a>> {
        self.catalog.presets(kind).into_iter().filter(|entry| self.accepts(*entry)).collect()
    }

    /// Whether a filament or process can be used with the printer.
    ///
    /// Orca: Preset.cpp::is_compatible_with_printer
    pub fn accepts(&self, entry: Entry) -> bool {
        match entry {
            Entry::System(preset) => {
                if let Some(list) = preset.printers() {
                    return self.printer.is_in(list);
                }
                // A filament for this printer replaces the one for all printers.
                let is_replaced = preset.kind() == Kind::Filament
                    && preset.vendor().id() == FILAMENT_LIBRARY
                    && self.tuned.contains(preset.alias());
                !is_replaced && self.holds(preset.printers_condition())
            }
            Entry::Own(stored) => self.accepts_preset(&stored.preset),
        }
    }

    /// As [`accepts`](Self::accepts), for a preset with all settings.
    fn accepts_preset(&self, preset: &Preset) -> bool {
        if let Some(Entry::System(preset)) = self.catalog.get(preset.kind, &preset.name) {
            return self.accepts(Entry::System(preset));
        }
        let list = preset.config.get_or_default(keys::COMPATIBLE_PRINTERS);
        if list.is_empty() {
            self.holds(&preset.config.get_or_default(keys::COMPATIBLE_PRINTERS_CONDITION))
        } else {
            self.printer.is_named(&list)
        }
    }

    fn holds(&self, condition: &str) -> bool {
        if condition.is_empty() {
            return true;
        }
        let known = self.conditions.borrow().get(condition).copied();
        known.unwrap_or_else(|| {
            let holds = evaluate(condition, &[&self.vars, &self.config]);
            self.conditions.borrow_mut().insert(condition.to_owned(), holds);
            holds
        })
    }
}

/// Answers which filaments go with a process.
struct Process {
    process: Compatible,
    config: DynamicConfig,
}

impl Process {
    fn new(catalog: &Catalog, process: &Choice) -> Self {
        // Unlike with printers, a copy of a process may well be too different from the original.
        let mut compatible = Compatible::new(catalog, &process.preset);
        compatible.names.truncate(1);
        compatible.ids.truncate(usize::from(process.preset.origin.is_system()));
        Self { process: compatible, config: process.config() }
    }

    /// Orca: Preset.cpp::is_compatible_with_print
    fn accepts(&self, filament: Entry) -> bool {
        let holds = |condition: &str| condition.is_empty() || evaluate(condition, &[&self.config]);
        match filament {
            Entry::System(preset) => match preset.processes() {
                Some(list) => self.process.is_in(list),
                None => holds(preset.processes_condition()),
            },
            Entry::Own(stored) => self.accepts_config(&stored.preset.config, holds),
        }
    }

    fn accepts_config(&self, config: &DynamicConfig, holds: impl Fn(&str) -> bool) -> bool {
        let list = config.get_or_default(keys::COMPATIBLE_PRINTS);
        if list.is_empty() {
            holds(&config.get_or_default(keys::COMPATIBLE_PRINTS_CONDITION))
        } else {
            self.process.is_named(&list)
        }
    }
}

/// Conditions that cannot be evaluated exclude nothing.
fn evaluate(condition: &str, vars: &[&dyn Vars]) -> bool {
    let holds = Condition::parse(condition).and_then(|condition| condition.evaluate(vars));
    holds.unwrap_or_else(|error| {
        tracing::warn!(condition, %error, "ignoring a condition for compatible presets");
        true
    })
}

/// One of the presets of a [`Selection`], other than the printer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Process,
    Filament(usize),
}

/// A preset that did not go with the printer.
#[derive(Clone, Debug)]
pub struct Replaced {
    pub slot: Slot,
    /// What was chosen before, with the changes made to it.
    pub old: Choice,
}

impl Catalog {
    /// Finds out what goes with a printer. To check many presets, keep the result.
    pub fn fit(&self, printer: &Choice) -> Fit<'_> {
        Fit::new(self, printer)
    }

    /// A new project for a printer, with the process and filament that its vendor suggests.
    pub fn start(&self, printer: impl Into<Choice>) -> Result<Selection, PackError> {
        let printer = printer.into();
        let fit = self.fit(&printer);
        let process = self.pick_process(&fit, None)?;
        let filaments = 0..min_filaments(&printer.preset.config);
        let filaments = filaments.map(|i| self.pick_filament(&fit, &process, None, i));
        let filaments = filaments.collect::<Result<Vec<_>, _>>()?;
        Ok(Selection::new(printer, process, filaments))
    }

    /// Replaces the presets that do not go with the printer by similar ones, preferably those made for it under the
    /// same alias, and adds filaments for tools that have none. Returns what was replaced, so that changes to
    /// those presets can be carried over.
    ///
    /// Orca: PresetBundle.cpp::update_compatible, update_multi_material_filament_presets
    pub fn adapt(&self, selection: &mut Selection) -> Result<Vec<Replaced>, PackError> {
        let printer = selection.printer.clone();
        let fit = self.fit(&printer);
        let mut replaced = Vec::new();
        if !fit.accepts_preset(&selection.process.preset) {
            let new = self.pick_process(&fit, Some(&selection.process))?;
            let old = std::mem::replace(&mut selection.process, new);
            replaced.push(Replaced { slot: Slot::Process, old });
        }
        let process = Process::new(self, &selection.process);
        for index in 0..selection.filaments.len() {
            let filament = &selection.filaments[index];
            let goes_with_process = match self.get(Kind::Filament, &filament.preset.name) {
                Some(entry) => process.accepts(entry),
                None => true,
            };
            if goes_with_process && fit.accepts_preset(&filament.preset) {
                continue;
            }
            let new = self.pick_filament(&fit, &selection.process, Some(filament), index)?;
            let old = std::mem::replace(&mut selection.filaments[index], new);
            replaced.push(Replaced { slot: Slot::Filament(index), old });
        }
        while selection.filaments.len() < min_filaments(&printer) {
            let filament = match selection.filaments.last() {
                Some(last) => last.clone(),
                None => self.pick_filament(&fit, &selection.process, None, 0)?,
            };
            selection.add_filament(filament);
        }
        Ok(replaced)
    }

    fn pick_process(&self, fit: &Fit, old: Option<&Choice>) -> Result<Choice, PackError> {
        let preferred =
            self.current_name(Kind::Process, fit.config.get_or_default(keys::DEFAULT_PRINT_PROFILE));
        let height = old.map(|old| old.get_or_default(keys::LAYER_HEIGHT));
        let alias = old.map(|old| self.alias_of(&old.preset));
        let score = |entry: &Entry| {
            if alias.as_deref() == Some(entry.alias()) {
                return u32::MAX;
            }
            let is_same = height.is_some_and(|height| {
                entry.layer_height().is_some_and(|other| (other - height).abs() < 0.0005)
            });
            score(*entry, &preferred, is_same)
        };
        pick(fit.processes(), score, Kind::Process)
    }

    fn pick_filament(
        &self,
        fit: &Fit,
        process: &Choice,
        old: Option<&Choice>,
        index: usize,
    ) -> Result<Choice, PackError> {
        let preferred = fit.config.get_or_default(keys::DEFAULT_FILAMENT_PROFILE);
        let preferred = preferred.get(index).or(preferred.first()).cloned().unwrap_or_default();
        let preferred = self.current_name(Kind::Filament, preferred);
        let material = old.map_or("PLA".into(), |old| old.get_or_default(keys::FILAMENT_TYPE).at(0));
        let alias = old.map(|old| self.alias_of(&old.preset));
        let score = |entry: &Entry| {
            if alias.as_deref() == Some(entry.alias()) {
                return u32::MAX;
            }
            score(*entry, &preferred, entry.material() == material)
        };
        pick(fit.filaments(Some(process)), score, Kind::Filament)
    }

    /// Profiles of printers may refer to others by their old names.
    fn current_name(&self, kind: Kind, name: Arc<str>) -> Arc<str> {
        self.find(kind, &name).map_or(name, |entry| entry.name().into())
    }

    fn alias_of(&self, preset: &Preset) -> String {
        match self.get(preset.kind, &preset.name) {
            Some(entry) => entry.alias().to_owned(),
            None => preset.name.to_string(),
        }
    }
}

/// Orca: PresetBundle.cpp::PreferedPrintProfileMatch
fn score(entry: Entry, preferred: &str, is_similar: bool) -> u32 {
    let score = 2 + u32::from(entry.name() == preferred);
    if is_similar { score * 10 } else { score }
}

/// The first of the best. Falls back to the defaults, with which users at least see that something is missing.
fn pick(entries: Vec<Entry>, score: impl Fn(&Entry) -> u32, kind: Kind) -> Result<Choice, PackError> {
    let best = entries.into_iter().rev().max_by_key(|entry| score(entry));
    Ok(match best {
        Some(entry) => entry.preset()?.into(),
        None => Preset::default(kind).into(),
    })
}

/// Tools that share no nozzle each need a filament.
///
/// Orca: PresetBundle.cpp::PresetBundle::min_filament_count
fn min_filaments(printer: &impl Lookup) -> usize {
    if printer.get_or_default(keys::SINGLE_EXTRUDER_MULTI_MATERIAL) {
        1
    } else {
        printer.get_or_default(keys::NOZZLE_DIAMETER).len().clamp(1, MAX_FILAMENTS)
    }
}
