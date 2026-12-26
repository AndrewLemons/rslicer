//! Proof that the files of the new library say the same as Orca's presets.
//!
//! The library is read back from its folder and asked as the program asks it. For every printer preset of Orca, each
//! filament and process that Orca offers must be offered, no others, and every setting must have the value that Orca's
//! slicer would read for each tool and nozzle.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use rslicer_config::{Lookup, OptionId, Value, keys};
use rslicer_presets::{
    Chain, ChainError, ComposeError, Found, IdError, Installed, Libraries, Library, LibraryError, PresetId,
    PresetKey, PrinterSection,
};

use super::corpus::{Corpus, Machine, Spot};
use super::interop::{self, InteropError, Names};
use super::model::{Extruder, Flow, Id, Interop, Mode};
use super::report::{Deviation, Report};
use super::write::{conditions, kind as kind_of_file};
use crate::kind::Kind;
use crate::profiles::PackError;

/// The proof could not be made.
#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    #[error(transparent)]
    Pack(#[from] PackError),
    #[error(transparent)]
    Library(#[from] LibraryError),
    #[error(transparent)]
    Chain(#[from] ChainError),
    #[error(transparent)]
    Interop(#[from] InteropError),
    #[error(transparent)]
    Id(#[from] IdError),
    #[error(transparent)]
    Compose(#[from] ComposeError),
    #[error("{printer} starts with {id}, which is not offered")]
    NotOffered { printer: String, id: String },
    #[error("{0}: {1}")]
    File(String, std::io::Error),
}

/// What was compared, and every difference that nobody asked for.
#[derive(Debug, Default)]
pub struct Verdict {
    pub printers: usize,
    /// Presets of Orca, each counted once for every printer preset that it is offered for.
    pub uses: usize,
    /// Settings compared, for each preset, tool and nozzle.
    pub values: usize,
    pub differences: Vec<String>,
    /// For each of [`Corpus::machines`], the filaments and processes that both offer, as positions in the corpus.
    pub offered: Vec<[Vec<usize>; 2]>,
}

/// A library as read from its folder, with the names that Orca has for its presets.
pub struct Written {
    pub libraries: Libraries,
    library: Arc<Library>,
    pub names: Names,
}

impl Written {
    pub fn open(folder: &Path) -> Result<Self, CheckError> {
        let library = Arc::new(Library::open_folder(folder)?);
        let mut libraries = Libraries::new();
        libraries.insert(library.clone());
        let text = std::fs::read_to_string(folder.join(interop::FILE));
        let text = text.map_err(|error| CheckError::File(interop::FILE.to_owned(), error))?;
        Ok(Self { libraries, library, names: interop::read(&text)? })
    }

    pub fn key(&self, id: &Id) -> Result<PresetKey, IdError> {
        Ok(PresetKey { library: self.library.id().clone(), id: PresetId::new(&id.0)? })
    }
}

/// What a printer is asked with for one of Orca's presets of it.
pub struct Place {
    pub spot: Spot,
    pub facts: rslicer_presets::Facts,
}

struct Checker<'a> {
    corpus: &'a Corpus,
    new: &'a Written,
    interop: HashMap<(Kind, &'a str), &'a Interop>,
    chains: HashMap<(Kind, &'a Id), Arc<Chain>>,
    /// Filaments that depend on the process.
    choosy: Vec<PresetKey>,
    /// Orca's names of presets that are hidden by others or not offered any more, by decision.
    given_up: HashSet<String>,
    /// Orca's names of presets that say the same as others for the same printers.
    duplicates: HashSet<String>,
    /// Printer presets of Orca that have fewer tools than their printer, by mistake.
    lacks_tools: HashSet<String>,
    /// Comparisons with a known result: the new preset, which of its tables apply, the old preset, and its slot.
    known: HashSet<(Kind, &'a str, Vec<bool>, usize, usize, Spot)>,
    verdict: Verdict,
}

/// Compares everything. `report` holds the decisions of the conversion.
pub fn check(new: &Written, corpus: &Corpus, report: &mut Report) -> Result<Verdict, CheckError> {
    // A preset that lost its name to others is one that no printer can have.
    let given_up = report.notes(Deviation::HiddenByNarrower).iter();
    let given_up = given_up.filter_map(|note| Some(note.split_once(" by ")?.0.to_owned()));
    let filaments = new.libraries.all(kind_of_file(Kind::Filament));
    let choosy = filaments.filter(|found| {
        let offers = found.entry().offered_for.iter().flatten();
        offers.into_iter().any(|conditions| !conditions.process.is_empty())
    });
    let mut checker = Checker {
        corpus,
        new,
        interop: new.names.presets.iter().map(|entry| ((entry.kind, &*entry.name), entry)).collect(),
        chains: HashMap::new(),
        choosy: choosy.map(Found::key).collect(),
        given_up: given_up.chain(report.notes(Deviation::ProcessForAll).iter().cloned()).collect(),
        duplicates: (report.notes(Deviation::Duplicate).iter())
            .filter_map(|note| Some(note.split_once(" of ")?.0.to_owned()))
            .collect(),
        lacks_tools: report.notes(Deviation::MissingTool).iter().cloned().collect(),
        known: HashSet::new(),
        verdict: Verdict::default(),
    };
    for entry in &new.names.presets {
        if new.libraries.find(kind_of_file(entry.kind), &new.key(&entry.id)?).is_none() {
            checker.fail(format!("{} is said to be {}, which does not exist", entry.name, entry.id));
        }
    }
    let mut reached: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for (index, machine) in corpus.machines.iter().enumerate() {
        checker.machine(index, machine, &mut reached)?;
    }
    for (row, slots) in reached {
        let row = &corpus.rows(Kind::Filament)[row];
        let options = &corpus.options[Kind::Filament as usize];
        let spot =
            Spot { tool: 0, extruder: Extruder::DirectDrive, variant: Flow::Standard, mode: Mode::Normal };
        let differs = |slot: usize| {
            let mut options = options.iter().enumerate();
            slots.iter().all(|known| {
                options.any(|(i, id)| row.value(i, *id, slot, spot) != row.value(i, *id, *known, spot))
            })
        };
        if (0..row.slot_count()).any(|slot| !slots.contains(&slot) && differs(slot)) {
            report.note(Deviation::UnreachableSlot, row.preset.name());
        }
    }
    Ok(checker.verdict)
}

impl<'a> Checker<'a> {
    fn fail(&mut self, message: String) {
        self.verdict.differences.push(message);
    }

    fn chain(&mut self, kind: Kind, id: &'a Id) -> Result<Arc<Chain>, CheckError> {
        if let Some(chain) = self.chains.get(&(kind, id)) {
            return Ok(chain.clone());
        }
        let chain = Arc::new(self.new.libraries.chain(kind_of_file(kind), &self.new.key(id)?)?);
        self.chains.insert((kind, id), chain.clone());
        Ok(chain)
    }

    /// The settings that differ in value between a preset of Orca and its successor.
    fn compare(
        &mut self,
        kind: Kind,
        id: &'a Id,
        chain: &Chain,
        row: usize,
        machine: &Machine,
        place: &Place,
    ) {
        let Place { spot, facts } = place;
        let spot = *spot;
        let old = &self.corpus.rows(kind)[row];
        let slot = old.slot(machine, spot);
        let tables =
            chain.presets().flat_map(|(key, preset)| preset.when.iter().map(move |when| (key, when)));
        let tables = tables.map(|(key, when)| when.conditions.hold(facts, &key.library)).collect();
        // The tool only tells apart the lists of printers with several.
        let place = if kind == Kind::Filament {
            Spot { tool: 0, extruder: Extruder::DirectDrive, variant: Flow::Standard, mode: Mode::Normal }
        } else {
            spot
        };
        if !self.known.insert((kind, &id.0, tables, row, slot, place)) {
            return;
        }
        let settings = chain.resolve(facts);
        let options: &[OptionId] = &self.corpus.options[kind as usize];
        for (i, option) in options.iter().enumerate() {
            let wanted = self.corpus.values.get(old.value(i, *option, slot, spot));
            let default = self.corpus.values.get(self.corpus.defaults[kind as usize][i]);
            let found = settings.value(*option).unwrap_or(default);
            self.verdict.values += 1;
            // The plate may come from the model's file.
            let is_plate = *option == keys::DEFAULT_BED_TYPE.id && *wanted == Value::from("");
            if !found.is_close(wanted) && !is_plate {
                let short = |value: &Value| format!("{value:?}").chars().take(60).collect::<String>();
                self.fail(format!(
                    "{} on {} ({spot:?}): {option} is {}, not {}",
                    old.preset.name(),
                    machine.preset.name(),
                    short(found),
                    short(wanted)
                ));
            }
        }
    }

    fn machine(
        &mut self,
        index: usize,
        machine: &Machine,
        reached: &mut BTreeMap<usize, BTreeSet<usize>>,
    ) -> Result<(), CheckError> {
        self.verdict.printers += 1;
        self.verdict.offered.push([Vec::new(), Vec::new()]);
        let name = machine.preset.name();
        let Some(entry) = self.interop.get(&(Kind::Printer, name)).copied() else {
            self.fail(format!("nothing stands for {name}"));
            return Ok(());
        };
        let id = &entry.id;
        let (places, section) = places(self.new, entry, machine)?;
        let nozzles: Vec<_> = places.iter().filter_map(|place| place.facts.nozzle).collect();
        let is_listed = nozzles.first().is_some_and(|nozzle| section.nozzles.contains(nozzle));
        let tools = section.tools.unwrap_or(1) as usize;
        if !is_listed || tools != machine.nozzles.len() && !self.lacks_tools.contains(name) {
            self.fail(format!("{id} does not have the nozzles of {name}"));
            return Ok(());
        }
        let spots: BTreeSet<_> = places.iter().map(|place| place.spot).collect();
        if spots != machine.spots(Kind::Printer).into_iter().collect() {
            self.fail(format!("{name} has other tools or nozzles: {spots:?}"));
        }
        let first = places[0].spot.variant;
        let is_flow_stated = entry.facts.iter().any(|facts| !facts.nozzle_flow.is_empty());
        if first != machine.flows[0][0] && !is_flow_stated {
            self.fail(format!("{name} comes with another nozzle than {first:?}"));
        }
        let chain = self.chain(Kind::Printer, id)?;
        for place in &places {
            self.compare(Kind::Printer, id, &chain, index, machine, place);
        }

        let default = &section.default;
        for kind in [Kind::Process, Kind::Filament] {
            let ids = self.offered(kind, machine, &places)?;
            self.verdict.offered[index][usize::from(kind == Kind::Process)] =
                ids.iter().map(|(row, _)| *row).collect();
            for (row, id) in &ids {
                self.verdict.uses += 1;
                let chain = self.chain(kind, id)?;
                for place in places.iter().filter(|place| place.spot.mode == Mode::Normal) {
                    self.compare(kind, id, &chain, *row, machine, place);
                    if kind == Kind::Filament {
                        let slot = self.corpus.rows(kind)[*row].slot(machine, place.spot);
                        reached.entry(*row).or_default().insert(slot);
                    }
                }
            }
            let is_offered = |id: &PresetId| ids.iter().any(|(_, other)| other.0 == id.as_str());
            if kind == Kind::Process && !default.process.as_ref().is_some_and(|one| is_offered(&one.id)) {
                self.fail(format!("{name} starts with a process that is not offered: {default:?}"));
            }
            if kind == Kind::Filament {
                for one in default.filaments.iter().flatten().filter(|one| !is_offered(&one.id)) {
                    self.fail(format!("{name} starts with {one}, which is not offered"));
                }
                self.pairs(machine, &places[0], &ids)?;
            }
        }
        Ok(())
    }

    /// Checks that Orca and the new library offer the same, and pairs them up.
    fn offered(
        &mut self,
        kind: Kind,
        machine: &Machine,
        places: &[Place],
    ) -> Result<Vec<(usize, &'a Id)>, CheckError> {
        let name = machine.preset.name();
        let libraries = &self.new.libraries;
        let facts = &places[0].facts;
        let mut new: BTreeSet<PresetKey> =
            libraries.offered(kind_of_file(kind), facts).map(Found::key).collect();
        let mut depends = false;
        for key in self.choosy.iter().filter(|_| kind == Kind::Filament) {
            // Orca lists a filament if it goes with any of the processes.
            for process in &machine.processes {
                let process = self.corpus.rows(Kind::Process)[*process].preset.name();
                let Some(entry) = self.interop.get(&(Kind::Process, process)) else { continue };
                let facts = libraries.with_process(facts.clone(), &self.new.key(&entry.id)?)?;
                let found = libraries.find(kind_of_file(kind), key).expect("it was found before");
                if libraries.is_offered(found, &facts) {
                    depends = true;
                    new.insert(key.clone());
                    break;
                }
            }
        }
        // What one of these stands in for.
        let replaced = |key: &PresetKey| {
            let entry = libraries.find(kind_of_file(kind), key)?.entry();
            Some(entry.replaces.as_ref()?.within(&key.library))
        };
        if depends {
            let hidden: Vec<_> = new.iter().filter_map(replaced).collect();
            new.retain(|key| !hidden.contains(key));
        }
        let new: BTreeSet<String> = new.iter().map(|key| key.id.to_string()).collect();
        let hides = |id: &Id| {
            let hidden = new.iter().filter_map(|id| replaced(&self.new.key(&Id(id.clone())).ok()?));
            hidden.into_iter().any(|key| key.id.as_str() == id.0)
        };

        let mut failures = Vec::new();
        let mut old: Vec<(usize, &Id)> = Vec::new();
        for row in self.corpus.offered(machine, kind) {
            let own = self.corpus.rows(kind)[*row].preset.name();
            let entry = self.interop.get(&(kind, own)).copied();
            let mut applies = false;
            for one in entry.iter().flat_map(|entry| &entry.facts) {
                applies |= conditions(one)?.hold(facts, self.new.library.id());
            }
            match entry.filter(|entry| entry.facts.is_empty() || applies) {
                Some(entry)
                    if self.given_up.contains(own) && (hides(&entry.id) || !new.contains(&entry.id.0)) => {}
                Some(entry) => {
                    let names = |row: usize| self.corpus.rows(kind)[row].preset.name();
                    let other = old.iter().find(|(_, id)| *id == &entry.id).map(|(row, _)| names(*row));
                    if let Some(other) = other
                        && !self.duplicates.contains(own)
                        && !self.duplicates.contains(other)
                    {
                        failures.push(format!("on {name}, {} stands for both {own} and {other}", entry.id));
                    }
                    old.push((*row, &entry.id));
                }
                None if self.given_up.contains(own) => {}
                None => failures.push(format!("nothing stands for {own} on {name}")),
            }
        }
        let stands: BTreeSet<&str> = old.iter().map(|(_, id)| &*id.0).collect();
        let new: BTreeSet<&str> = new.iter().map(|id| &**id).collect();
        failures.extend(new.difference(&stands).map(|id| format!("{id} is offered for {name}")));
        failures.extend(stands.difference(&new).map(|id| format!("{id} is not offered for {name}")));
        failures.into_iter().for_each(|failure| self.fail(failure));
        Ok(old)
    }

    /// Checks which processes the filaments of a printer go with.
    fn pairs(
        &mut self,
        machine: &Machine,
        place: &Place,
        filaments: &[(usize, &'a Id)],
    ) -> Result<(), CheckError> {
        let libraries = &self.new.libraries;
        for (row, id) in filaments {
            let filament = self.corpus.rows(Kind::Filament)[*row].preset;
            let key = self.new.key(id)?;
            let is_choosy = self.choosy.contains(&key);
            let Some(list) = filament.processes() else {
                if is_choosy {
                    self.fail(format!("{id} is only offered for some processes"));
                }
                continue;
            };
            let found = libraries.find(kind_of_file(Kind::Filament), &key).expect("it is offered");
            for process in &machine.processes {
                let process = self.corpus.rows(Kind::Process)[*process].preset;
                if self.given_up.contains(process.name()) {
                    continue;
                }
                let Some(entry) = self.interop.get(&(Kind::Process, process.name())) else { continue };
                let facts = libraries.with_process(place.facts.clone(), &self.new.key(&entry.id)?)?;
                if libraries.is_offered(found, &facts) != list.contains(&process.id.0) {
                    let message = format!("{id} and {} on {}", entry.id, machine.preset.name());
                    self.fail(message);
                }
            }
        }
        Ok(())
    }
}

/// What has to be installed in a new printer for it to be one of Orca's.
pub fn installed(entry: &Interop, section: &PrinterSection) -> Installed {
    let facts = entry.facts.first().cloned().unwrap_or_default();
    // Printers that come with different nozzles say so themselves.
    let nozzle = if section.installed.nozzle.is_empty() { facts.nozzle } else { Vec::new() };
    Installed {
        nozzle: nozzle.into_iter().map(|nozzle| f64::from(nozzle) / 1000.0).collect(),
        nozzle_flow: facts.nozzle_flow.iter().map(|flow| flow.name().to_owned()).collect(),
        nozzle_material: facts.nozzle_material.iter().map(|material| (*material).to_owned()).collect(),
    }
}

/// `[printer]` with the nozzle that a preset of Orca stands for.
pub fn section(new: &Written, entry: &Interop) -> Result<PrinterSection, CheckError> {
    let key = new.key(&entry.id)?;
    let kind = kind_of_file(Kind::Printer);
    let Some(found) = new.libraries.find(kind, &key) else {
        return Err(ChainError::Missing { kind, key, by: None }.into());
    };
    let section = new.libraries.printer(found, &rslicer_presets::Facts::default())?;
    let facts = new.libraries.facts_with(&key, &installed(entry, &section), Some(1))?;
    Ok(new.libraries.printer(found, &facts)?)
}

/// Every tool with every nozzle and mode that a printer preset of Orca stands for, as the files describe them, and what
/// the printer is with the nozzle that it comes with.
fn places(
    new: &Written,
    entry: &Interop,
    machine: &Machine,
) -> Result<(Vec<Place>, PrinterSection), CheckError> {
    let libraries = &new.libraries;
    let key = new.key(&entry.id)?;
    let kind = kind_of_file(Kind::Printer);
    let Some(found) = libraries.find(kind, &key) else {
        return Err(ChainError::Missing { kind, key, by: None }.into());
    };
    let section = libraries.printer(found, &rslicer_presets::Facts::default())?;
    let installed = installed(entry, &section);
    let mut places = Vec::new();
    let mut first = None;
    for (tool, own) in machine.flows.iter().enumerate() {
        let facts = libraries.facts_with(&key, &installed, Some(tool as u32 + 1))?;
        let section = libraries.printer(found, &facts)?;
        let extruder = match facts.extruder.as_deref() {
            Some(name) if name == Extruder::Bowden.name() => Extruder::Bowden,
            _ => Extruder::DirectDrive,
        };
        let usual = facts.nozzle_flow.clone().unwrap_or_default();
        // The nozzle that is mounted goes first.
        let mut flows: Vec<_> = Flow::ALL.into_iter().filter(|flow| flow.name() == usual).collect();
        if installed.nozzle_flow.is_empty() {
            let others = section.nozzle_flows.iter().filter(|name| **name != usual);
            flows.extend(others.filter_map(|name| Flow::ALL.into_iter().find(|flow| flow.name() == name)));
        }
        for flow in flows {
            // Presets that stand for a type of nozzle hide it from Orca's lists.
            let variant = if own.contains(&flow) { flow } else { own[0] };
            for mode in [Mode::Normal, Mode::Quiet] {
                let facts = facts.clone().with_nozzle_flow(flow.name()).with_mode(mode.name());
                places.push(Place { spot: Spot { tool: tool as u8, extruder, variant, mode }, facts });
            }
        }
        first.get_or_insert(section);
    }
    Ok((places, first.unwrap_or(section)))
}
