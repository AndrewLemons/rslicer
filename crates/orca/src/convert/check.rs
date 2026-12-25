//! Proof that the new library says the same as Orca's presets.
//!
//! For every printer preset of Orca, the facts are taken from the new library alone. Under these, each filament and
//! process that Orca offers must be there, no others, and every setting must have the value that Orca's slicer would
//! read for each tool and nozzle.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rslicer_config::enums::ExtruderType;
use rslicer_config::{ConfigEnum, OptionId, Value, keys};

use super::corpus::{Corpus, Machine, Spot};
use super::model::{Extruder, Flow, Id, Interop, Mode, NewLibrary, NewPreset, Section};
use super::report::{Deviation, Report};
use super::resolve::{Context, Resolver, holds, is_offered};
use crate::kind::Kind;
use crate::pack::PackError;

/// What was compared, and every difference that nobody asked for.
#[derive(Debug, Default)]
pub struct Verdict {
    pub printers: usize,
    /// Presets of Orca, each counted once for every printer preset that it is offered for.
    pub uses: usize,
    /// Settings compared, for each preset, tool and nozzle.
    pub values: usize,
    pub differences: Vec<String>,
}

struct Checker<'a> {
    corpus: &'a Corpus,
    resolver: Resolver<'a>,
    library: &'a NewLibrary,
    interop: HashMap<(Kind, &'a str), &'a Interop>,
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
pub fn check(library: &NewLibrary, corpus: &Corpus, report: &mut Report) -> Result<Verdict, PackError> {
    let given_up = report.notes(Deviation::HiddenByNarrower).iter();
    let given_up = given_up.filter_map(|note| Some(note.split_once(" by ")?.0.to_owned()));
    let mut checker = Checker {
        corpus,
        resolver: Resolver::new(library),
        library,
        interop: library.interop.iter().map(|entry| ((entry.kind, &*entry.name), entry)).collect(),
        given_up: given_up.chain(report.notes(Deviation::ProcessForAll).iter().cloned()).collect(),
        duplicates: (report.notes(Deviation::Duplicate).iter())
            .filter_map(|note| Some(note.split_once(" of ")?.0.to_owned()))
            .collect(),
        lacks_tools: report.notes(Deviation::MissingTool).iter().cloned().collect(),
        known: HashSet::new(),
        verdict: Verdict::default(),
    };
    checker.structure();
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

    /// References exist, ids are well formed, and nothing is stated twice.
    fn structure(&mut self) {
        let mut ids = HashSet::new();
        for preset in &self.library.presets {
            let id = &preset.id;
            let is_segment = |part: &str| {
                !part.is_empty()
                    && part.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '.' | '-'))
                    && !part.starts_with(['.', '-'])
            };
            if !id.0.split('/').all(is_segment) || !ids.insert((preset.kind, id)) {
                self.fail(format!("bad or repeated id {id}"));
            }
            if self.resolver.chain(preset.kind, id).is_none() {
                self.fail(format!("{id} extends something that does not exist"));
            }
            if preset.when.iter().any(|when| when.facts.is_empty()) {
                self.fail(format!("{id} has a table without a condition"));
            }
            let chain = self.resolver.chain(preset.kind, id).unwrap_or_default();
            let parents = &chain[..chain.len().saturating_sub(1)];
            for (option, value) in &preset.settings {
                let depends =
                    |parent: &&&NewPreset| parent.when.iter().any(|when| when.settings.contains_key(option));
                if parents.iter().any(|parent| depends(&parent)) {
                    continue;
                }
                let default = self.corpus.options[preset.kind as usize].binary_search(option);
                let default =
                    default.map(|i| self.corpus.values.get(self.corpus.defaults[preset.kind as usize][i]));
                let stated = parents.iter().rev().find_map(|parent| parent.settings.get(option));
                if stated.or(default.ok()) == Some(value) {
                    self.fail(format!("{id} states {option}, which it inherits"));
                }
            }
            let facts = preset.when.iter().map(|when| &when.facts).chain(&preset.offered);
            let facts: Vec<_> = facts.collect();
            let dangling = |kind: Kind, id: &'a Id| self.resolver.get(kind, id).is_none();
            let printers =
                facts.iter().flat_map(|facts| &facts.printer).any(|id| dangling(Kind::Printer, id));
            let processes =
                facts.iter().flat_map(|facts| &facts.process).any(|id| dangling(Kind::Process, id));
            let named = match &preset.section {
                Section::Printer(section) => section
                    .starter_filaments
                    .iter()
                    .map(|id| (Kind::Filament, id))
                    .chain(section.runs_gcode_of.iter().map(|id| (Kind::Printer, id)))
                    .any(|(kind, id)| dangling(kind, id)),
                _ => false,
            };
            if printers || processes || named {
                self.fail(format!("{id} names a preset that does not exist"));
            }
        }
        for entry in &self.library.interop {
            if self.resolver.get(entry.kind, &entry.id).is_none() {
                self.fail(format!("{} is said to be {}, which does not exist", entry.name, entry.id));
            }
        }
    }

    /// The settings that differ in value between a preset of Orca and its successor.
    fn compare(
        &mut self,
        kind: Kind,
        id: &'a Id,
        chain: &[&'a NewPreset],
        row: usize,
        at: (&Machine, Spot),
        context: &Context,
    ) {
        let (machine, spot) = at;
        let old = &self.corpus.rows(kind)[row];
        let slot = old.slot(machine, spot);
        let tables = chain.iter().flat_map(|preset| &preset.when);
        let tables: Vec<_> = tables.map(|when| holds(&when.facts, context)).collect();
        // The tool only tells apart the lists of printers with several.
        let place = if kind == Kind::Filament {
            Spot { tool: 0, extruder: Extruder::DirectDrive, variant: Flow::Standard, mode: Mode::Normal }
        } else {
            spot
        };
        if !self.known.insert((kind, &id.0, tables, row, slot, place)) {
            return;
        }
        let settings = self.resolver.resolve(chain, context);
        let options: &[OptionId] = &self.corpus.options[kind as usize];
        for (i, option) in options.iter().enumerate() {
            let wanted = self.corpus.values.get(old.value(i, *option, slot, spot));
            let default = self.corpus.values.get(self.corpus.defaults[kind as usize][i]);
            let found = settings.get(option).copied().unwrap_or(default);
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
    ) -> Result<(), PackError> {
        self.verdict.printers += 1;
        let name = machine.preset.name();
        let Some(entry) = self.interop.get(&(Kind::Printer, name)).copied() else {
            self.fail(format!("nothing stands for {name}"));
            return Ok(());
        };
        let (id, facts) = (&entry.id, &entry.facts[0]);
        let chain = self.resolver.chain(Kind::Printer, id).unwrap_or_default();
        let Some(Section::Printer(section)) = chain.last().map(|preset| &preset.section) else {
            self.fail(format!("{id} has no printer section"));
            return Ok(());
        };
        let nozzle = facts.nozzle[0];
        let tools = machine.nozzles.len() as u8;
        if !section.nozzles.contains(&nozzle) || section.tools != tools && !self.lacks_tools.contains(name) {
            self.fail(format!("{id} does not have the nozzles of {name}"));
            return Ok(());
        }
        let family: Vec<_> = chain.iter().rev().map(|preset| preset.id.clone()).collect();
        let mut contexts: Vec<(Spot, Context)> = Vec::new();
        for tool in 1..=tools {
            let mut context = Context {
                printer: family.clone(),
                nozzle: section.tool_nozzles.get(usize::from(tool) - 1).copied().unwrap_or(nozzle),
                nozzle_flow: facts.nozzle_flow.first().copied().unwrap_or(section.nozzle_flows[0]),
                nozzle_material: (facts.nozzle_material.first())
                    .or(section.nozzle_materials.get(usize::from(tool) - 1))
                    .or(section.nozzle_materials.first())
                    .copied(),
                extruder: Extruder::DirectDrive,
                tool,
                mode: Mode::Normal,
            };
            let mut flows = &section.nozzle_flows;
            for when in chain.last().into_iter().flat_map(|preset| &preset.when) {
                if let Some(other) = when.nozzle_flows.as_ref().filter(|_| holds(&when.facts, &context)) {
                    flows = other;
                }
            }
            let flows: Vec<_> = flows
                .iter()
                .copied()
                .filter(|flow| facts.nozzle_flow.is_empty() || facts.nozzle_flow.contains(flow))
                .collect();
            if let Some(Value::Enums(list)) =
                self.resolver.resolve(&chain, &context).get(&keys::EXTRUDER_TYPE.id).copied()
                && list[0].is_some_and(|value| value.name() == ExtruderType::Bowden.name())
            {
                context.extruder = Extruder::Bowden;
            }
            for flow in flows {
                context.nozzle_flow = flow;
                for mode in [Mode::Normal, Mode::Quiet] {
                    // Presets that stand for a type of nozzle hide it from Orca's lists.
                    let own = &machine.flows[usize::from(tool) - 1];
                    let variant = if own.contains(&flow) { flow } else { own[0] };
                    let spot = Spot { tool: tool - 1, extruder: context.extruder, variant, mode };
                    contexts.push((spot, Context { mode, ..context.clone() }));
                }
            }
        }
        let spots: BTreeSet<_> = contexts.iter().map(|(spot, _)| *spot).collect();
        if spots != machine.spots(Kind::Printer).into_iter().collect() {
            self.fail(format!("{name} has other tools or nozzles: {spots:?}"));
        }
        let first = contexts[0].0.variant;
        if first != machine.flows[0][0] && facts.nozzle_flow.is_empty() {
            self.fail(format!("{name} comes with another nozzle than {first:?}"));
        }
        for (spot, context) in &contexts {
            self.compare(Kind::Printer, id, &chain, index, (machine, *spot), context);
        }

        let mut default = &section.default;
        for when in chain.last().into_iter().flat_map(|preset| &preset.when) {
            if let Some(other) = when.default.as_ref().filter(|_| holds(&when.facts, &contexts[0].1)) {
                default = other;
            }
        }
        for kind in [Kind::Process, Kind::Filament] {
            let ids = self.offered(kind, machine, &contexts);
            for (row, id) in &ids {
                self.verdict.uses += 1;
                let chain = self.resolver.chain(kind, id).unwrap_or_default();
                for (spot, context) in contexts.iter().filter(|(spot, _)| spot.mode == Mode::Normal) {
                    self.compare(kind, id, &chain, *row, (machine, *spot), context);
                    if kind == Kind::Filament {
                        let slot = self.corpus.rows(kind)[*row].slot(machine, *spot);
                        reached.entry(*row).or_default().insert(slot);
                    }
                }
            }
            let is_offered = |id: &Id| ids.iter().any(|(_, other)| *other == id);
            if kind == Kind::Process && default.process.as_ref().is_some_and(|id| !is_offered(id)) {
                self.fail(format!("{name} starts with a process that is not offered: {default:?}"));
            }
            if kind == Kind::Filament {
                for id in default.filaments.iter().filter(|id| !is_offered(id)) {
                    self.fail(format!("{name} starts with {id}, which is not offered"));
                }
                self.pairs(machine, &ids);
            }
        }
        Ok(())
    }

    /// Checks that Orca and the new library offer the same, and pairs them up.
    fn offered(
        &mut self,
        kind: Kind,
        machine: &Machine,
        contexts: &[(Spot, Context)],
    ) -> Vec<(usize, &'a Id)> {
        let name = machine.preset.name();
        let library = self.library;
        let presets = library.presets.iter().filter(|preset| preset.kind == kind && !preset.is_abstract);
        let new: Vec<_> = presets.filter(|preset| is_offered(preset, &contexts[0].1)).collect();
        let replaced: BTreeSet<&Id> = new.iter().filter_map(|preset| preset.replaces.as_ref()).collect();
        let new = new.iter().map(|preset| &preset.id).filter(|id| !replaced.contains(id));
        let new: BTreeSet<&Id> = new.collect();
        let mut old: Vec<(usize, &Id)> = Vec::new();
        for row in self.corpus.offered(machine, kind) {
            let own = self.corpus.rows(kind)[*row].preset.name();
            let entry = self.interop.get(&(kind, own)).copied();
            let applies = |entry: &&Interop| {
                entry.facts.is_empty() || entry.facts.iter().any(|facts| holds(facts, &contexts[0].1))
            };
            match entry.filter(applies) {
                Some(entry) if replaced.contains(&entry.id) && self.given_up.contains(own) => {}
                Some(entry) => {
                    let names = |row: usize| self.corpus.rows(kind)[row].preset.name();
                    let other = old.iter().find(|(_, id)| *id == &entry.id).map(|(row, _)| names(*row));
                    if let Some(other) = other
                        && !self.duplicates.contains(own)
                        && !self.duplicates.contains(other)
                    {
                        self.fail(format!("on {name}, {} stands for both {own} and {other}", entry.id));
                    }
                    old.push((*row, &entry.id));
                }
                None if self.given_up.contains(own) => {}
                None => self.fail(format!("nothing stands for {own} on {name}")),
            }
        }
        let stands: BTreeSet<&Id> = old.iter().map(|(_, id)| *id).collect();
        for id in new.difference(&stands) {
            self.fail(format!("{id} is offered for {name}"));
        }
        for id in stands.difference(&new) {
            self.fail(format!("{id} is not offered for {name}"));
        }
        old
    }

    /// Checks which processes the filaments of a printer go with.
    fn pairs(&mut self, machine: &Machine, filaments: &[(usize, &'a Id)]) {
        for (row, id) in filaments {
            let filament = self.corpus.rows(Kind::Filament)[*row].preset;
            let new = self.resolver.get(Kind::Filament, id);
            let new: BTreeSet<&Id> =
                new.iter().flat_map(|new| &new.offered).flat_map(|facts| &facts.process).collect();
            let Some(list) = filament.processes() else {
                if !new.is_empty() {
                    self.fail(format!("{id} is only offered for some processes"));
                }
                continue;
            };
            for process in &machine.processes {
                let process = self.corpus.rows(Kind::Process)[*process].preset;
                if self.given_up.contains(process.name()) {
                    continue;
                }
                let Some(entry) = self.interop.get(&(Kind::Process, process.name())) else { continue };
                if new.contains(&entry.id) != list.contains(&process.id.0) {
                    let message = format!("{id} and {} on {}", entry.id, machine.preset.name());
                    self.fail(message);
                }
            }
        }
    }
}
