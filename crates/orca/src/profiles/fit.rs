//! Which filaments and processes go with a printer.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rslicer_config::{Condition, DynamicConfig, Lookup, MAX_FILAMENTS, Variables, Vars, keys};

use super::library::{Library, SystemPreset};
use super::pack::PackError;
use super::preset::Preset;
use super::selection::{Choice, Selection};
use crate::kind::Kind;
use crate::vendor::FILAMENT_LIBRARY;

/// Answers what goes with one printer of a vendor.
pub(crate) struct Fit<'a> {
    library: &'a Library,
    printer: SystemPreset<'a>,
    config: DynamicConfig,
    vars: Variables,
    /// The filaments that have a version made for this printer, by alias.
    tuned: HashSet<&'a str>,
    conditions: RefCell<HashMap<String, bool>>,
}

impl<'a> Fit<'a> {
    pub fn new(library: &'a Library, printer: SystemPreset<'a>) -> Result<Self, PackError> {
        let config = printer.resolve()?;
        let mut vars = Variables::new();
        vars.set("printer_preset", printer.name());
        vars.set("num_extruders", config.get_or_default(keys::NOZZLE_DIAMETER).len() as i32);
        let filaments = library.presets(Kind::Filament);
        let tuned = filaments.filter(|f| f.printers().is_some_and(|list| is_in(printer, list)));
        let tuned = tuned.map(SystemPreset::alias).collect();
        Ok(Self { library, printer, config, vars, tuned, conditions: RefCell::default() })
    }

    /// The processes to offer, sorted by name.
    pub fn processes(&self) -> Vec<SystemPreset<'a>> {
        self.offered(Kind::Process)
    }

    /// The filaments to offer with some process, sorted by name.
    pub fn filaments(&self) -> Vec<SystemPreset<'a>> {
        self.offered(Kind::Filament)
    }

    fn offered(&self, kind: Kind) -> Vec<SystemPreset<'a>> {
        let mut offered: Vec<_> = self.library.presets(kind).filter(|preset| self.accepts(*preset)).collect();
        offered.sort_by_key(|preset| preset.name());
        offered
    }

    /// Whether a filament or process can be used with the printer.
    ///
    /// Orca: Preset.cpp::is_compatible_with_printer
    fn accepts(&self, preset: SystemPreset) -> bool {
        if let Some(list) = preset.printers() {
            return is_in(self.printer, list);
        }
        // A filament for this printer replaces the one for all printers.
        let is_replaced = preset.kind() == Kind::Filament
            && preset.vendor().id() == FILAMENT_LIBRARY
            && self.tuned.contains(preset.alias());
        !is_replaced && self.holds(preset.printers_condition())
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

fn is_in(preset: SystemPreset, list: &[u32]) -> bool {
    list.binary_search(&preset.id.0).is_ok()
}

/// Whether a filament goes with a process.
///
/// Orca: Preset.cpp::is_compatible_with_print
fn goes_with(filament: SystemPreset, process: SystemPreset, config: &DynamicConfig) -> bool {
    match filament.processes() {
        Some(list) => is_in(process, list),
        None => {
            let condition = filament.processes_condition();
            condition.is_empty() || evaluate(condition, &[config])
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

impl Library {
    /// A new project for a printer, with the process and filaments that its vendor suggests. `None` if there are none for it.
    ///
    /// Orca: PresetBundle.cpp::update_compatible, update_multi_material_filament_presets
    pub fn start(&self, printer: SystemPreset) -> Result<Option<Selection>, PackError> {
        let fit = Fit::new(self, printer)?;
        // Profiles of printers may refer to others by their old names.
        let named = |kind: Kind, name: Arc<str>| {
            self.find(kind, &name).map_or(name.clone(), |preset| preset.name().into())
        };
        let preferred = named(Kind::Process, fit.config.get_or_default(keys::BOOKKEEPING_DEFAULT_PROCESS));
        let Some(process) = pick(&fit.processes(), &preferred, |_| false) else { return Ok(None) };
        let config = process.resolve()?;
        let mut offered = fit.filaments();
        offered.retain(|filament| goes_with(*filament, process, &config));
        let preferred = fit.config.get_or_default(keys::BOOKKEEPING_DEFAULT_FILAMENTS);
        let mut filaments = Vec::new();
        for index in 0..tools(&fit.config) {
            let preferred = preferred.get(index).or(preferred.first()).cloned().unwrap_or_default();
            let preferred = named(Kind::Filament, preferred);
            let Some(filament) = pick(&offered, &preferred, |one| one.material() == "PLA") else {
                return Ok(None);
            };
            filaments.push(Choice::from(Preset::new(filament)?));
        }
        Ok(Some(Selection::new(Preset::new(printer)?, Preset::new(process)?, filaments)))
    }
}

/// The first of the best.
///
/// Orca: PresetBundle.cpp::PreferedPrintProfileMatch
fn pick<'a>(
    presets: &[SystemPreset<'a>],
    preferred: &str,
    is_similar: impl Fn(SystemPreset) -> bool,
) -> Option<SystemPreset<'a>> {
    let score = |preset: &&SystemPreset| {
        let score = 2 + u32::from(preset.name() == preferred);
        if is_similar(**preset) { score * 10 } else { score }
    };
    presets.iter().rev().max_by_key(score).copied()
}

/// Tools that share no nozzle each need a filament.
///
/// Orca: PresetBundle.cpp::PresetBundle::min_filament_count
fn tools(printer: &DynamicConfig) -> usize {
    if printer.get_or_default(keys::MULTI_MATERIAL_SINGLE_EXTRUDER) {
        1
    } else {
        printer.get_or_default(keys::NOZZLE_DIAMETER).len().clamp(1, MAX_FILAMENTS)
    }
}
