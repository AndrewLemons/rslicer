//! Puts the new library together.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rslicer_config::enums::{BedType, NozzleType};
use rslicer_config::{ConfigEnum, EnumValue, Lookup, Value, keys};

use super::bases::{ALL_FACTS, Builder, Leaf, Proposal};
use super::corpus::{Corpus, Machine, Row, micrometres, tidied};
use super::factor::{
    Class, Column, DIMS, EXTRUDER, FLOW, MATERIAL, MODE, NOZZLE, PRINTER, Place, Places, Scope, Solution,
    TOOL, are_apart, class_of, cover, matches, rank, said,
};
use super::group::{self, Family, Printer};
use super::model::{
    Bed, DefaultPresets, Extruder, Facts, FilamentSection, Flow, Id, Interop, Mode, NewLibrary, NewPreset,
    PrinterSection, Section, Settings, When, word,
};
use super::names::{Brand, Quality, slug, tidy};
use super::report::{Deviation, Report};
use crate::kind::Kind;
use crate::profiles::PackError;
use crate::profiles::generate_setting_id;
use crate::profiles::{Library, SystemId, SystemPreset};

/// The printers of the new library, and what turns their facts into numbers and back.
struct Facility {
    printers: Vec<Printer>,
    /// How many tools each has.
    tools: Vec<usize>,
    /// All diameters, in ascending order.
    sizes: Vec<u32>,
    /// For each of [`Corpus::machines`], the printer and the type of nozzle that the preset stands for.
    printer_of: Vec<(usize, Option<Flow>)>,
    /// For machines whose nozzle has a twin of another material, what it is made of.
    materials: BTreeMap<usize, NozzleType>,
    /// Bases of printers, with the printers that extend them.
    bases: Vec<(BTreeSet<u16>, Id)>,
}

impl Facility {
    fn size(&self, nozzle: u32) -> u16 {
        self.sizes.binary_search(&nozzle).expect("all diameters are known") as u16
    }

    /// The nozzle type of a machine under its new name.
    fn flow(&self, machine: usize, listed: Flow) -> Flow {
        self.printer_of[machine].1.unwrap_or(listed)
    }

    /// The number that stands for what the nozzle is made of. None is needed for most machines.
    fn material(&self, machine: usize) -> u16 {
        self.materials.get(&machine).map_or(0, |material| *material as u16 + 1)
    }

    fn flows(&self, machine: usize, of: &Machine, tool: usize) -> Vec<Flow> {
        match self.printer_of[machine].1 {
            Some(flow) => vec![flow],
            None => of.flows[tool].clone(),
        }
    }

    /// The places of a machine as tests for where a preset is offered see them.
    fn cells(&self, machine: usize, of: &Machine) -> Vec<Place> {
        let mut flows: Vec<_> = (0..of.flows.len()).flat_map(|tool| self.flows(machine, of, tool)).collect();
        flows.sort_unstable();
        flows.dedup();
        let cell = |flow: Flow| {
            let mut place = [0; DIMS];
            place[PRINTER] = self.printer_of[machine].0 as u16;
            place[NOZZLE] = self.size(of.nozzles[0]);
            place[FLOW] = flow as u16;
            place[MATERIAL] = self.material(machine);
            place
        };
        flows.into_iter().map(cell).collect()
    }

    fn facts(&self, scope: &Scope) -> Facts {
        let scope = said(scope);
        let mut left: BTreeSet<u16> = scope[PRINTER].iter().copied().collect();
        let mut printer = Vec::new();
        // The widest first, so that the narrower ones within it are not named as well.
        for (members, id) in &self.bases {
            if members.len() > 1 && members.is_subset(&left) {
                printer.push(id.clone());
                left.retain(|printer| !members.contains(printer));
            }
        }
        printer.extend(left.iter().map(|printer| Id(self.printers[*printer as usize].id())));
        printer.sort_unstable();
        Facts {
            printer,
            nozzle: scope[NOZZLE].iter().map(|size| self.sizes[*size as usize]).collect(),
            nozzle_flow: scope[FLOW].iter().map(|flow| Flow::ALL[*flow as usize]).collect(),
            extruder: (scope[EXTRUDER].iter())
                .map(|extruder| if *extruder == 0 { Extruder::DirectDrive } else { Extruder::Bowden })
                .collect(),
            nozzle_material: (scope[MATERIAL].iter())
                .filter_map(|material| NozzleType::from_index(material.checked_sub(1)? as u8))
                .map(word)
                .collect(),
            tool: scope[TOOL].iter().map(|tool| *tool as u8).collect(),
            mode: scope[MODE]
                .iter()
                .map(|mode| if *mode == 0 { Mode::Normal } else { Mode::Quiet })
                .collect(),
            ..Facts::default()
        }
    }
}

/// Converts all presets of a library.
pub fn convert(library: &'static Library) -> Result<(NewLibrary, Corpus, Report), PackError> {
    let mut report = Report::default();
    let corpus = Corpus::read(library, &mut report)?;
    let printers = group::printers(&corpus, &mut report);
    let mut sizes: Vec<u32> = corpus.machines.iter().flat_map(|machine| machine.nozzles.clone()).collect();
    sizes.sort_unstable();
    sizes.dedup();
    let mut printer_of = vec![(0, None); corpus.machines.len()];
    for (index, printer) in printers.iter().enumerate() {
        for member in &printer.members {
            printer_of[member.machine] = (index, member.flow);
        }
    }
    let mut materials = BTreeMap::new();
    for printer in &printers {
        for special in printer.members.iter().filter_map(|member| member.material.map(|_| member.machine)) {
            let key = |machine: usize| (&corpus.machines[machine].nozzles, printer_of[machine].1);
            let twins = printer.members.iter().map(|m| m.machine).filter(|other| key(*other) == key(special));
            materials.extend(twins.map(|machine| (machine, corpus.machines[machine].materials[0])));
        }
    }
    let tools_of = |printer: &Printer| {
        let members = printer.members.iter().map(|member| corpus.machines[member.machine].nozzles.len());
        members.max().unwrap_or(1)
    };
    let tools = printers.iter().map(tools_of).collect();
    let mut facility = Facility { tools, printers, sizes, printer_of, materials, bases: Vec::new() };
    let filaments = group::families(&corpus, Kind::Filament, &mut report)?;
    let processes = group::families(&corpus, Kind::Process, &mut report)?;

    let mut converter = Converter { corpus: &corpus, report: &mut report, library };
    let mut out = NewLibrary {
        presets: Vec::new(),
        interop: Vec::new(),
        bases: BTreeMap::new(),
        models: BTreeMap::new(),
        filament_ids: BTreeMap::new(),
    };
    converter.printers(&mut facility, &filaments, &processes, &mut out)?;
    converter.families(&facility, Kind::Process, &processes, None, &mut out)?;
    converter.families(&facility, Kind::Filament, &filaments, Some(&processes), &mut out)?;
    drop_repeated_codes(&mut out.presets);
    out.presets.sort_by(|a, b| (a.kind, &a.id).cmp(&(b.kind, &b.id)));
    out.bases = counterparts(library, &out);
    // Where a preset has a single name in Orca, that is the name wherever it is offered.
    let mut names: BTreeMap<(Kind, Id), usize> = BTreeMap::new();
    out.interop.iter().for_each(|entry| *names.entry((entry.kind, entry.id.clone())).or_default() += 1);
    for entry in &mut out.interop {
        if entry.kind != Kind::Printer && names[&(entry.kind, entry.id.clone())] == 1 {
            entry.facts.clear();
        }
    }
    out.interop.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
    report.lines = super::stats::statistics(library, &out)?;
    Ok((out, corpus, report))
}

struct Converter<'a> {
    corpus: &'a Corpus,
    report: &'a mut Report,
    library: &'static Library,
}

/// Where a table stands in a file: those for all printers first, then by printers, then general ones before special ones.
type Rank = (bool, Vec<u16>, (bool, u32, Class));

/// A level of bases: for each leaf, the key of its group, and what the base is called.
type Level<'a> = Box<dyn Fn(usize) -> Option<(String, String)> + 'a>;

impl Converter<'_> {
    /// The leaf for presets of Orca on some machines.
    fn leaf(&mut self, facility: &Facility, kind: Kind, id: &str, uses: &[(usize, Vec<usize>)]) -> Leaf {
        let rows = self.corpus.rows(kind);
        let mut known: HashMap<Place, usize> = HashMap::new();
        let mut places = Vec::new();
        // For each place, the preset, the slot in it and the spot.
        let mut sources = Vec::new();
        let mut clashes = Vec::new();
        for (row, machines) in uses {
            for index in machines {
                let machine = &self.corpus.machines[*index];
                for spot in machine.spots(kind) {
                    let mut place = [0; DIMS];
                    place[MODE] = spot.mode as u16;
                    place[FLOW] = facility.flow(*index, spot.variant) as u16;
                    place[NOZZLE] = facility.size(machine.nozzles[spot.tool as usize]);
                    place[MATERIAL] = facility.material(*index);
                    if kind != Kind::Printer {
                        place[PRINTER] = facility.printer_of[*index].0 as u16;
                        place[EXTRUDER] = spot.extruder as u16;
                    }
                    if kind != Kind::Filament {
                        place[TOOL] = u16::from(spot.tool) + 1;
                    }
                    let source = (*row, rows[*row].slot(machine, spot), spot);
                    match known.entry(place) {
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert(places.len());
                            places.push(place);
                            sources.push(source);
                        }
                        std::collections::hash_map::Entry::Occupied(entry) => {
                            clashes.push((*entry.get(), source));
                        }
                    }
                }
            }
        }
        let options = &self.corpus.options[kind as usize];
        let value = |option: usize, (row, slot, spot): (usize, usize, super::corpus::Spot)| {
            rows[row].value(option, options[option], slot, spot)
        };
        let wanted = (0..options.len())
            .map(|option| Column::new(sources.iter().map(|source| value(option, *source)).collect()));
        let wanted: Vec<_> = wanted.collect();
        for (place, source) in clashes {
            for (option, column) in wanted.iter().enumerate() {
                if value(option, source) != column.at(place) {
                    self.report.note(Deviation::Ambiguous, format!("{id} {}", options[option]));
                }
            }
        }
        Leaf { places: Places::new(places), wanted, inherited: self.defaults(kind), parent: None }
    }

    /// What applies if no preset says anything.
    fn defaults(&self, kind: Kind) -> Vec<Column> {
        let values = self.corpus.defaults[kind as usize].iter();
        let mut defaults: Vec<_> = values.map(|value| Column::Same(*value)).collect();
        // Lists show these, so that a file has to say them even where they are what the program uses anyway.
        let kept =
            if kind == Kind::Filament { vec![self.option(kind, keys::FILAMENT_TYPE)] } else { Vec::new() };
        for option in kept.into_iter().chain(self.own(kind)) {
            defaults[option] = Column::Same(self.corpus.unstated);
        }
        defaults
    }

    /// Settings that every preset states itself.
    fn own(&self, kind: Kind) -> Vec<usize> {
        match kind {
            Kind::Printer => Vec::new(),
            Kind::Filament => vec![self.option(kind, keys::FILAMENT_VENDOR)],
            Kind::Process => vec![self.option(kind, keys::LAYER_HEIGHT)],
        }
    }

    fn option(&self, kind: Kind, id: impl Into<rslicer_config::OptionId>) -> usize {
        self.corpus.options[kind as usize].binary_search(&id.into()).expect("a setting of this kind")
    }

    /// The text of a setting that is the same, or nearly, wherever the leaf is used.
    fn text(&self, leaf: &Leaf, option: usize) -> String {
        match self.corpus.values.get(leaf.wanted[option].at(0)) {
            Value::Str(text) => text.to_string(),
            Value::Strs(list) => list.first().map(|text| text.to_string()).unwrap_or_default(),
            Value::Enum(value) => EnumValue::name(*value).to_owned(),
            _ => String::new(),
        }
    }

    fn add_levels(&self, builder: &mut Builder, levels: &[Level]) {
        let mut groups: Vec<Vec<usize>> = vec![(0..builder.leaves.len()).collect()];
        for level in levels {
            let mut next = Vec::new();
            for group in groups {
                let mut parts: BTreeMap<Option<(String, String)>, Vec<usize>> = BTreeMap::new();
                group.iter().for_each(|leaf| parts.entry(level(*leaf)).or_default().push(*leaf));
                for (key, leaves) in parts {
                    if let Some((id, name)) = key {
                        // What all brands share does not name their printers, and is about nozzles at most.
                        let facts = if id.starts_with("base/") { 1 << NOZZLE } else { ALL_FACTS };
                        let proposal = builder.propose(&leaves, facts);
                        builder.add(&leaves, id, name, proposal, facts);
                    }
                    next.push(leaves);
                }
            }
            groups = next;
        }
    }

    /// Bases within the groups that have the same parent, for what candidates have in common. The best goes first.
    fn add_best(&self, builder: &mut Builder, candidates: &[(String, String, BTreeSet<usize>)]) {
        let mut candidates: Vec<_> = candidates.to_vec();
        loop {
            let mut best: Option<(usize, Vec<usize>, Proposal)> = None;
            for (index, (_, _, leaves)) in candidates.iter().enumerate() {
                let leaves: Vec<_> = leaves.iter().copied().collect();
                if leaves.len() < 2 {
                    continue;
                }
                let proposal = builder.propose(&leaves, ALL_FACTS);
                if best.as_ref().is_none_or(|(_, _, other)| proposal.gain > other.gain) {
                    best = Some((index, leaves, proposal));
                }
            }
            let Some((index, leaves, proposal)) = best else { return };
            let (id, name, _) = candidates.swap_remove(index);
            if !builder.add(&leaves, id, name, proposal, ALL_FACTS) {
                return;
            }
            // One such level is enough.
            candidates.iter_mut().for_each(|(_, _, others)| others.retain(|leaf| !leaves.contains(leaf)));
        }
    }

    fn settings(
        &mut self,
        facility: &Facility,
        kind: Kind,
        id: &str,
        solutions: &BTreeMap<usize, Solution>,
    ) -> (Settings, Vec<When>) {
        let options = &self.corpus.options[kind as usize];
        let mut settings = Settings::new();
        let mut scoped: BTreeMap<(Rank, Scope), Settings> = BTreeMap::new();
        // Files are easier to read if all about a printer is in one place, where the order does not matter.
        let by_printer = |scope: &Scope| (class_of(scope) & 1 << PRINTER != 0, scope[PRINTER].clone());
        let is_free = solutions.values().all(|solution| {
            solution.rules.iter().enumerate().all(|(i, (first, value))| {
                solution.rules[i + 1..].iter().all(|(second, other)| {
                    value == other || by_printer(first) <= by_printer(second) || are_apart(first, second)
                })
            })
        });
        for (option, solution) in solutions {
            let stated = solution.base.iter().chain(solution.rules.iter().map(|(_, value)| value));
            if stated.clone().any(|value| self.corpus.values.is_nil(*value)) {
                self.report.note(Deviation::Unset, format!("{id} {}", options[*option]));
            }
            if let Some(value) = solution.base {
                settings.insert(options[*option], self.corpus.values.get(value).clone());
            }
            for (scope, value) in &solution.rules {
                let rank = rank(class_of(scope));
                let printers = if is_free { scope[PRINTER].clone() } else { Vec::new() };
                let table = scoped.entry(((rank.0, printers, rank), scope.clone())).or_default();
                table.insert(options[*option], self.corpus.values.get(*value).clone());
            }
        }
        let when = scoped.into_iter().map(|((_, scope), settings)| When {
            facts: facility.facts(&scope),
            settings,
            ..When::default()
        });
        (settings, when.collect())
    }

    fn bases(&mut self, facility: &Facility, kind: Kind, builder: &Builder, out: &mut NewLibrary) {
        for base in builder.bases.iter().filter(|base| !base.is_choice) {
            let (settings, when) = self.settings(facility, kind, &base.id, &base.solutions);
            out.presets.push(NewPreset {
                kind,
                id: Id(base.id.clone()),
                name: base.name.clone(),
                extends: base.parent.map(|parent| Id(builder.bases[parent].id.clone())),
                is_abstract: true,
                description: String::new(),
                formerly: Vec::new(),
                replaces: None,
                offered: Vec::new(),
                settings,
                when,
                section: Section::None,
            });
        }
    }

    fn printers(
        &mut self,
        facility: &mut Facility,
        filaments: &[Family],
        processes: &[Family],
        out: &mut NewLibrary,
    ) -> Result<(), PackError> {
        let kind = Kind::Printer;
        let mut leaves = Vec::new();
        for printer in &facility.printers {
            let uses: Vec<_> = printer.members.iter().map(|m| (m.machine, vec![m.machine])).collect();
            leaves.push(self.leaf(facility, kind, &printer.id(), &uses));
        }
        let flavor = self.option(kind, keys::GCODE_FLAVOR);
        let flavors: Vec<_> = leaves.iter().map(|leaf| slug(&self.text(leaf, flavor))).collect();
        let mut builder = Builder {
            values: &self.corpus.values,
            leaves,
            bases: Vec::new(),
            defaults: self.defaults(kind),
            own: self.own(kind),
            groups: Vec::new(),
        };
        let brand = |leaf: usize| facility.printers[leaf].brand.slug.clone();
        let mut flavors_of: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
        for (leaf, flavor) in flavors.iter().enumerate() {
            flavors_of.entry(brand(leaf)).or_default().insert(flavor);
        }
        let levels: [Level; 2] = [
            Box::new(|leaf| {
                Some((format!("base/{}", flavors[leaf]), format!("{} base", flavor_name(&flavors[leaf]))))
            }),
            Box::new(|leaf| {
                let Brand { slug, name, .. } = &facility.printers[leaf].brand;
                let flavor = &flavors[leaf];
                Some(if flavors_of[slug].len() == 1 {
                    (format!("{slug}/base"), format!("{name} base"))
                } else {
                    (format!("{slug}/{flavor}-base"), format!("{name} {} base", flavor_name(flavor)))
                })
            }),
        ];
        self.add_levels(&mut builder, &levels);
        let candidates = self.series(facility, &builder);
        for candidates in candidates.values() {
            self.add_best(&mut builder, candidates);
        }

        // Named bases stand for all printers that extend them.
        let mut members: BTreeMap<usize, BTreeSet<u16>> = BTreeMap::new();
        for (index, leaf) in builder.leaves.iter().enumerate() {
            let mut next = leaf.parent;
            while let Some(base) = next {
                members.entry(base).or_default().insert(index as u16);
                next = builder.bases[base].parent;
            }
        }
        let mut bases: Vec<_> = members
            .into_iter()
            .map(|(base, members)| (members, Id(builder.bases[base].id.clone())))
            .collect();
        bases.sort_by(|a, b| (b.0.len(), &a.1).cmp(&(a.0.len(), &b.1)));
        facility.bases = bases;

        self.bases(facility, kind, &builder, out);
        let families = Families::new(self.corpus, filaments, processes);
        for (index, leaf) in builder.leaves.iter().enumerate() {
            let printer = &facility.printers[index];
            let id = printer.id();
            let solutions = builder.finish(leaf);
            let (mut settings, mut when) = self.settings(facility, kind, &id, &solutions);
            if let Some(plate) = self.plate_of_model(printer, leaf) {
                settings.insert(keys::DEFAULT_BED_TYPE.id, plate);
            }
            let section = self.section(facility, printer, &families, &mut when)?;
            for member in &printer.members {
                let machine = &self.corpus.machines[member.machine];
                let facts = Facts {
                    printer: vec![Id(id.clone())],
                    nozzle: vec![machine.nozzles[0]],
                    nozzle_flow: self.stated_flow(facility, printer, member.machine),
                    nozzle_material: facility
                        .materials
                        .get(&member.machine)
                        .copied()
                        .map(word)
                        .into_iter()
                        .collect(),
                    ..Facts::default()
                };
                out.interop.push(interop(machine.preset, &id, vec![facts])?);
            }
            for model in &printer.models {
                let is_own =
                    printer.shared.is_none() || printer.name == tidy(printer.brand.strip(model.name()));
                if is_own {
                    out.models.insert(model.name().to_owned(), Id(id.clone()));
                }
            }
            out.presets.push(NewPreset {
                kind,
                id: Id(id),
                name: printer.name.clone(),
                extends: leaf.parent.map(|base| Id(builder.bases[base].id.clone())),
                is_abstract: false,
                description: String::new(),
                formerly: Vec::new(),
                replaces: None,
                offered: Vec::new(),
                settings,
                when,
                section: Section::Printer(Box::new(section)),
            });
        }
        Ok(())
    }

    /// The nozzle type that tells a preset from others for the same printer and diameter.
    fn stated_flow(&self, facility: &Facility, printer: &Printer, machine: usize) -> Vec<Flow> {
        if printer.members.iter().all(|member| member.flow.is_none()) {
            return Vec::new();
        }
        let of = &self.corpus.machines[machine];
        facility.flows(machine, of, 0)
    }

    /// Groups of printers that may share a base: variants of one model, and what shares a parent in Orca. They are
    /// kept apart by the base that they already have.
    fn series(
        &self,
        facility: &Facility,
        builder: &Builder,
    ) -> BTreeMap<(String, Option<usize>), Vec<(String, String, BTreeSet<usize>)>> {
        let mut found: BTreeMap<(String, Option<usize>, String), (String, BTreeSet<usize>)> = BTreeMap::new();
        for (index, printer) in facility.printers.iter().enumerate() {
            let brand = &printer.brand.slug;
            let mut add = |slug: String, name: String| {
                let key = (brand.clone(), builder.leaves[index].parent, slug);
                found.entry(key).or_insert_with(|| (name, BTreeSet::new())).1.insert(index);
            };
            if let Some((slug, name)) = &printer.shared {
                add(slug.clone(), format!("{name} base"));
            }
            let machine = &self.corpus.machines[printer.members[0].machine];
            for parent in std::iter::successors(machine.preset.parent(), |preset| preset.parent()) {
                let words = slug(&parent.name().replace('_', " "));
                let words = words.split('-').filter(|word| {
                    !["fdm", "common", "machine", "nozzle", "0.4", "bbl", brand].contains(word)
                });
                let words = words.collect::<Vec<_>>().join("-");
                if !parent.is_visible() && !words.is_empty() {
                    // Bambu Lab only numbers its two.
                    let name = match &*words {
                        "3dp-001" => "Single nozzle".into(),
                        "3dp-002" => "Dual nozzle".into(),
                        words => title_case(words),
                    };
                    add(format!("{}-base", slug(&name)), format!("{name} base"));
                }
            }
        }
        let mut series: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for ((brand, parent, slug), (name, leaves)) in found {
            let id = format!("{brand}/{slug}");
            let is_taken = builder.bases.iter().any(|base| base.id == id);
            if leaves.len() > 1 && !is_taken {
                series.entry((brand, parent)).or_default().push((id, name, leaves));
            }
        }
        series
    }

    /// Orca keeps the usual build plate in the model's file unless the preset has one.
    fn plate_of_model(&mut self, printer: &Printer, leaf: &Leaf) -> Option<Value> {
        let option = self.option(Kind::Printer, keys::DEFAULT_BED_TYPE);
        let plate = printer.models[0].field("default_bed_type").filter(|plate| !plate.is_empty())?;
        if !self.text(leaf, option).is_empty() {
            return None;
        }
        self.report.note(Deviation::PlateOfModel, printer.id());
        Some(tidied(keys::DEFAULT_BED_TYPE.id, plate.into()))
    }

    fn section(
        &mut self,
        facility: &Facility,
        printer: &Printer,
        families: &Families,
        when: &mut Vec<When>,
    ) -> Result<PrinterSection, PackError> {
        let machines = &self.corpus.machines;
        let first = &machines[printer.members[0].machine];
        let model = printer.models[0];
        let mut nozzles: Vec<u32> = printer.members.iter().map(|m| machines[m.machine].nozzles[0]).collect();
        nozzles.sort_unstable();
        nozzles.dedup();
        let tools = facility.tools[facility.printer_of[printer.members[0].machine].0];
        for member in &printer.members {
            if machines[member.machine].nozzles.len() != tools {
                self.report.note(Deviation::MissingTool, machines[member.machine].preset.name());
            }
        }
        let is_mixed = first.nozzles.iter().any(|nozzle| *nozzle != first.nozzles[0]);
        let first_listed = model.variants().find_map(|v| v.parse::<f64>().ok()).map(micrometres);
        let default_nozzle = [Some(400), first_listed];
        let default_nozzle = default_nozzle.into_iter().flatten().find(|nozzle| nozzles.contains(nozzle));

        // Which nozzle types there are depends on the diameter, and sometimes on the tool.
        let mut flows: BTreeMap<Place, Vec<Flow>> = BTreeMap::new();
        let mut defaults: BTreeMap<Place, DefaultPresets> = BTreeMap::new();
        let mut names: BTreeMap<Place, &str> = BTreeMap::new();
        for member in &printer.members {
            let machine = &machines[member.machine];
            let chosen = self.chosen(member.machine, families)?;
            // Presets that state another printer's model by mistake get their own.
            let own =
                machine.preset.model().filter(|own| printer.models.iter().any(|m| m.name() == own.name()));
            let own = own.unwrap_or(model).name();
            for tool in 0..machine.flows.len() {
                let mut place = [0; DIMS];
                place[NOZZLE] = facility.size(machine.nozzles[tool]);
                place[TOOL] = tool as u16 + 1;
                let all = flows.entry(place).or_default();
                for flow in facility.flows(member.machine, machine, tool) {
                    if !all.contains(&flow) {
                        all.push(flow);
                    }
                }
                for flow in facility.flows(member.machine, machine, tool) {
                    place[FLOW] = flow as u16;
                    place[NOZZLE] = facility.size(machine.nozzles[0]);
                    place[TOOL] = 0;
                    defaults.insert(place, chosen.clone());
                    names.insert(place, own);
                }
            }
        }
        flows.values_mut().for_each(|flows| {
            // The first is the one that the printer comes with. High-flow presets are always the second choice.
            if printer.members.iter().any(|member| member.flow.is_some()) {
                flows.sort_unstable();
            }
        });
        let (nozzle_flows, exceptions) = choose(&flows, default_nozzle.map(|n| facility.size(n)));
        for (scope, flows) in exceptions {
            table(when, facility.facts(&scope)).nozzle_flows = Some(flows);
        }
        let (default, exceptions) = choose(&defaults, default_nozzle.map(|n| facility.size(n)));
        for (scope, default) in exceptions {
            table(when, facility.facts(&scope)).default = Some(default);
        }
        // Templates print this name, and the slicer knows some printers by it.
        let (name, exceptions) = choose(&names, default_nozzle.map(|n| facility.size(n)));
        for (scope, name) in exceptions {
            table(when, facility.facts(&scope)).model = Some(name.to_owned());
        }
        let (nozzle_materials, exceptions) = self.nozzle_materials(facility, printer, default_nozzle);
        for (scope, materials) in exceptions {
            table(when, facility.facts(&scope)).nozzle_materials = Some(materials);
        }
        let maker = &printer.brand.name;
        let is_plain = !printer.name.starts_with(maker) && name == format!("{maker} {}", printer.name);

        let find = |name: &str| {
            let machine = machines.iter().position(|m| m.preset.name() == name)?;
            Some(Id(facility.printers[facility.printer_of[machine].0].id()))
        };
        let mut runs_gcode_of = BTreeSet::new();
        for member in &printer.members {
            // One vendor names itself or its models, which says nothing.
            let names = group::runs_gcode_of(&machines[member.machine])?;
            runs_gcode_of.extend(names.iter().filter_map(|name| find(name)));
        }
        runs_gcode_of.remove(&Id(printer.id()));

        let mut starter_filaments: Vec<Id> = Vec::new();
        for model in &printer.models {
            for preset in model.default_materials() {
                // The usual nozzle comes first.
                let mut members: Vec<_> = printer.members.iter().map(|member| member.machine).collect();
                members.sort_by_key(|machine| Some(machines[*machine].nozzles[0]) != default_nozzle);
                match members.into_iter().find_map(|machine| families.filament(preset, machine)) {
                    Some(id) if !starter_filaments.contains(&id) => starter_filaments.push(id),
                    Some(_) => {}
                    None => {
                        let note = format!("{}: {:?} -> none", printer.id(), preset.name());
                        self.report.note(Deviation::UnsuitableStarter, note);
                    }
                }
            }
        }
        let mut codes = BTreeMap::new();
        if !model.model_id().is_empty() && slug(model.model_id()) != slug(model.name()) {
            codes.insert(printer.brand.slug.clone(), model.model_id().to_owned());
        }
        let plates = model.field("not_support_bed_type").unwrap_or_default().split(';');
        let plates = plates.filter_map(|name| EnumValue::from_name(BedType::INFO, name));
        Ok(PrinterSection {
            maker: printer.brand.name.clone(),
            model: (!is_plain).then(|| name.to_owned()),
            tools: tools as u8,
            default_nozzle: default_nozzle.unwrap_or(nozzles[0]),
            nozzles: nozzles.clone(),
            tool_nozzles: if is_mixed { first.nozzles.clone() } else { Vec::new() },
            nozzle_flows,
            tags: Vec::new(),
            image: model.cover(),
            bed: Bed {
                model: model.bed_model(),
                texture: model.bed_texture(),
                unsupported_plates: plates.map(|plate| plate.canonical().to_owned()).collect(),
            },
            nozzle_materials,
            hotend: model.hotend_model(),
            host: first.host,
            default,
            starter_filaments,
            runs_gcode_of: runs_gcode_of.into_iter().collect(),
            codes,
        })
    }

    /// What the nozzles are made of that a printer comes with, and which are made of something else.
    fn nozzle_materials(
        &mut self,
        facility: &Facility,
        printer: &Printer,
        default_nozzle: Option<u32>,
    ) -> (Vec<&'static str>, Vec<(Scope, Vec<&'static str>)>) {
        let machines = &self.corpus.machines;
        let mut found: BTreeMap<Place, Vec<&'static str>> = BTreeMap::new();
        // The facts of the others say it.
        for member in printer.members.iter().filter(|member| member.material.is_none()) {
            let machine = &machines[member.machine];
            let mut materials: Vec<_> = machine.materials.iter().map(|material| word(*material)).collect();
            if machine.materials.iter().all(|material| *material == NozzleType::Undefined) {
                materials.clear();
            } else if materials.iter().all(|material| *material == materials[0]) {
                materials.truncate(1);
            }
            for flow in facility.flows(member.machine, machine, 0) {
                let mut place = [0; DIMS];
                place[NOZZLE] = facility.size(machine.nozzles[0]);
                place[FLOW] = flow as u16;
                found.insert(place, materials.clone());
            }
        }
        let (usual, mut exceptions) = choose(&found, default_nozzle.map(|nozzle| facility.size(nozzle)));
        // A table cannot take back what the printer says of all its nozzles.
        if !usual.is_empty() && exceptions.iter().any(|(_, materials)| materials.is_empty()) {
            for member in &printer.members {
                let machine = &machines[member.machine];
                if machine.materials.iter().all(|material| *material == NozzleType::Undefined) {
                    self.report.note(Deviation::NozzleMaterial, machine.preset.name());
                }
            }
            exceptions.retain(|(_, materials)| !materials.is_empty());
        }
        (usual, exceptions)
    }

    /// The process and filaments that a printer starts with, or what comes closest if the profile is wrong.
    fn chosen(&mut self, machine: usize, families: &Families) -> Result<DefaultPresets, PackError> {
        let of = &self.corpus.machines[machine];
        let printer = of.preset.name();
        let config = of.preset.resolve()?;
        let wanted = config.get_or_default(keys::DEFAULT_PRINT_PROFILE);
        let known = self.library.find(Kind::Process, &wanted);
        let mut process = known.and_then(|preset| families.process(preset, machine));
        if process.is_none() {
            let why = if known.is_some() { Deviation::UnsuitableDefault } else { Deviation::DanglingDefault };
            let offered = families.processes.iter().filter(|family| family.is_offered(machine));
            let quality = Quality::parse(crate::profiles::alias(&wanted));
            let nozzle = f64::from(of.nozzles[0]) / 1000.0;
            let height = quality.height.parse::<f64>().ok();
            // Many vendors name the process of the usual nozzle for all sizes.
            let height = height.filter(|height| (0.3..=0.75).contains(&(height / nozzle)));
            let height = height.unwrap_or(nozzle / 2.0);
            let distance = |family: &&Family| {
                let own = family.members.iter().find(|(_, machines)| machines.contains(&machine));
                let own =
                    own.and_then(|(row, _)| self.corpus.rows(Kind::Process)[*row].preset.layer_height());
                let off = (own.unwrap_or(0.0) - height).abs() * 1000.0;
                (off.round() as u32, family.name != quality.name, family.name != "Standard", family.id())
            };
            process = offered.min_by_key(distance).map(|family| Id(family.id()));
            let why = if process.is_some() { why } else { Deviation::NoDefault };
            let new = process.as_ref().map_or("none", |id| &id.0);
            self.report.note(why, format!("{printer}: {wanted:?} -> {new}"));
        }
        let mut filaments = Vec::new();
        let names = config.get_or_default(keys::DEFAULT_FILAMENT_PROFILE);
        let names: Vec<&str> = names.iter().map(|name| &**name).filter(|name| !name.is_empty()).collect();
        // Some printers name none. A new project needs one all the same.
        for name in if names.is_empty() { vec![""] } else { names } {
            let known = self.library.find_or_generic(Kind::Filament, name);
            let found = known.and_then(|preset| families.filament(preset, machine)).or_else(|| {
                let material = known.map_or("PLA", |preset| preset.material());
                let new = families.of_material(self.corpus, material, machine);
                let new = new.or_else(|| families.of_material(self.corpus, "PLA", machine));
                let why =
                    if known.is_some() { Deviation::UnsuitableDefault } else { Deviation::DanglingDefault };
                let why = if new.is_some() { why } else { Deviation::NoDefault };
                let to = new.as_ref().map_or("none", |id| &id.0);
                self.report.note(why, format!("{printer}: {name:?} -> {to}"));
                new
            });
            filaments.extend(found);
        }
        filaments.truncate(of.nozzles.len());
        if filaments.iter().all(|id| *id == filaments[0]) {
            filaments.truncate(1);
        }
        Ok(DefaultPresets { process, filaments })
    }

    fn families(
        &mut self,
        facility: &Facility,
        kind: Kind,
        families: &[Family],
        processes: Option<&[Family]>,
        out: &mut NewLibrary,
    ) -> Result<(), PackError> {
        let mut leaves = Vec::new();
        let mut kept = Vec::new();
        for family in families {
            if family.members.iter().all(|(_, machines)| machines.is_empty()) {
                continue;
            }
            leaves.push(self.leaf(facility, kind, &family.id(), &family.members));
            kept.push(family);
        }
        let groups = facility.bases.iter().map(|(members, _)| members.clone()).collect();
        let mut builder = Builder {
            values: &self.corpus.values,
            leaves,
            bases: Vec::new(),
            defaults: self.defaults(kind),
            own: self.own(kind),
            groups,
        };
        if kind == Kind::Process {
            let levels: [Level; 2] = [
                Box::new(|_| Some(("base/common".into(), "Common base".into()))),
                Box::new(|leaf| {
                    let brand = &kept[leaf].brand;
                    Some((format!("{}/base", brand.slug), format!("{} base", brand.name)))
                }),
            ];
            self.add_levels(&mut builder, &levels);
        } else {
            let option = self.option(kind, keys::FILAMENT_TYPE);
            let materials: Vec<_> = builder.leaves.iter().map(|leaf| self.text(leaf, option)).collect();
            let level: Level = Box::new(|leaf| {
                Some((format!("base/{}", slug(&materials[leaf])), format!("{} base", materials[leaf])))
            });
            self.add_levels(&mut builder, &[level]);
            add_makers(&mut builder, &kept, &materials);
        }
        self.bases(facility, kind, &builder, out);

        for (leaf, family) in builder.leaves.iter().zip(&kept) {
            let id = family.id();
            let solutions = builder.finish(leaf);
            let (settings, when) = self.settings(facility, kind, &id, &solutions);
            let offered = self.offered(facility, family, kind, processes);
            let rows = self.corpus.rows(kind);
            // Some presets have the description of another filament by mistake, so the most common one counts.
            let mut descriptions: BTreeMap<String, usize> = BTreeMap::new();
            for (row, machines) in family.members.iter().filter(|(_, machines)| !machines.is_empty()) {
                let preset = rows[*row].preset;
                let text = tidy(&preset.description()?);
                // That of PVA was copied to filaments that do not dissolve.
                if text.contains("water-soluble") && !["PVA", "BVOH"].contains(&preset.material()) {
                    self.report.note(Deviation::Misprint, format!("{}: description", preset.name()));
                } else {
                    *descriptions.entry(text).or_default() += 1;
                }
                if kind == Kind::Filament {
                    let ids = out.filament_ids.entry(preset.filament_id().to_owned()).or_default();
                    ids.insert(Id(id.clone()));
                }
                let facts = self.boxes(facility, machines);
                out.interop.push(interop(preset, &id, facts)?);
            }
            for (row, machines) in &family.duplicates {
                let facts = self.boxes(facility, machines);
                match out
                    .interop
                    .iter_mut()
                    .find(|entry| entry.kind == kind && entry.name == rows[*row].preset.name())
                {
                    Some(entry) => entry.facts.extend(facts),
                    None => out.interop.push(interop(rows[*row].preset, &id, facts)?),
                }
            }
            descriptions.remove("");
            let description = descriptions.into_iter().max_by_key(|(_, count)| *count);
            let mut codes = BTreeMap::new();
            for (row, _) in &family.members {
                if let Some(bambu) = bambu_filament_id(rows[*row].preset.filament_id()) {
                    codes.insert("bambu".to_owned(), bambu.to_owned());
                }
            }
            let section = match kind {
                Kind::Filament => Section::Filament(FilamentSection { codes }),
                _ => Section::None,
            };
            out.presets.push(NewPreset {
                kind,
                id: Id(id),
                name: family.name.clone(),
                extends: leaf.parent.map(|base| Id(builder.bases[base].id.clone())),
                is_abstract: false,
                description: description.map(|(text, _)| text).unwrap_or_default(),
                formerly: Vec::new(),
                replaces: family.replaces.clone().map(Id),
                offered,
                settings,
                when,
                section,
            });
        }
        Ok(())
    }

    /// Where a family is offered. Filaments may name processes, which can differ between printers.
    fn offered(
        &self,
        facility: &Facility,
        family: &Family,
        kind: Kind,
        processes: Option<&[Family]>,
    ) -> Vec<Facts> {
        let rows = self.corpus.rows(kind);
        let mut parts: BTreeMap<Vec<Id>, Vec<usize>> = BTreeMap::new();
        for (row, machines) in &family.members {
            let mut names = Vec::new();
            if let (Some(list), Some(processes)) = (rows[*row].preset.processes(), processes) {
                for process in processes {
                    let is_listed = |row: &Row| list.contains(&row.preset.id.0);
                    let row = |(row, _): &(usize, _)| is_listed(&self.corpus.rows(Kind::Process)[*row]);
                    if process.members.iter().any(row) {
                        names.push(Id(process.id()));
                    }
                }
            }
            parts.entry(names).or_default().extend(machines);
        }
        let mut offered = Vec::new();
        for (process, machines) in parts {
            let boxes = self.boxes(facility, &machines);
            if boxes.is_empty() && process.is_empty() {
                return Vec::new();
            }
            let boxes = if boxes.is_empty() { vec![Facts::default()] } else { boxes };
            offered.extend(boxes.into_iter().map(|facts| Facts { process: process.clone(), ..facts }));
        }
        offered
    }

    /// Conditions that hold for these machines and no others. Empty for all machines.
    fn boxes(&self, facility: &Facility, machines: &[usize]) -> Vec<Facts> {
        let all = &self.corpus.machines;
        let chosen: BTreeSet<_> = machines.iter().copied().collect();
        if chosen.len() == all.len() {
            return Vec::new();
        }
        let cells = |wanted: bool| {
            let machines = (0..all.len()).filter(|machine| chosen.contains(machine) == wanted);
            machines.flat_map(|machine| facility.cells(machine, &all[machine])).collect::<Vec<_>>()
        };
        let (needed, forbidden) = (cells(true), cells(false));
        let printers: BTreeSet<_> = needed.iter().map(|place| place[PRINTER]).collect();
        let near: Vec<_> = forbidden.iter().filter(|p| printers.contains(&p[PRINTER])).copied().collect();
        let only = |places: &[Place], class: Class| -> Vec<Place> {
            let mask =
                |place: &Place| std::array::from_fn(|i| if class & 1 << i != 0 { place[i] } else { 0 });
            places.iter().map(mask).collect()
        };
        let mut class = 0;
        for dim in [PRINTER, NOZZLE, FLOW, MATERIAL] {
            class |= 1 << dim;
            let (needed, near) = (only(&needed, class), only(&near, class));
            if needed.iter().any(|place| near.contains(place)) {
                continue;
            }
            let mut scopes = cover(&needed, &near, class);
            for scope in &mut scopes {
                for dim in [MATERIAL, FLOW, NOZZLE] {
                    let mut wider = scope.clone();
                    wider[dim].clear();
                    if !near.iter().any(|place| matches(&wider, place)) {
                        *scope = wider;
                    }
                }
            }
            return scopes.iter().map(|scope| facility.facts(scope)).collect();
        }
        unreachable!("every preset for a printer has its own nozzle or type of nozzle")
    }
}

/// Finds the families that presets of Orca went into.
struct Families<'a> {
    processes: &'a [Family],
    filaments: &'a [Family],
    /// Presets of Orca, with the position of their family.
    of: HashMap<SystemId, usize>,
}

impl<'a> Families<'a> {
    fn new(corpus: &Corpus, filaments: &'a [Family], processes: &'a [Family]) -> Self {
        let mut of = HashMap::new();
        for (kind, families) in [(Kind::Filament, filaments), (Kind::Process, processes)] {
            for (index, family) in families.iter().enumerate() {
                let presets = family.members.iter().chain(&family.duplicates);
                of.extend(presets.map(|(row, _)| (corpus.rows(kind)[*row].preset.id, index)));
            }
        }
        Self { processes, filaments, of }
    }

    /// The new process for one of Orca, if it is offered for the machine. Another member of the family may be the one
    /// that applies there.
    fn process(&self, preset: SystemPreset, machine: usize) -> Option<Id> {
        let family = &self.processes[*self.of.get(&preset.id)?];
        family.is_offered(machine).then(|| Id(family.id()))
    }

    /// The new filament for one of Orca, if it is offered for the machine, or else what is there in its place: makers
    /// name their own one for printers that it is not made for, or the general one that theirs stands in for.
    fn filament(&self, preset: SystemPreset, machine: usize) -> Option<Id> {
        let family = &self.filaments[*self.of.get(&preset.id)?];
        if self.is_shown(family, machine) {
            return Some(Id(family.id()));
        }
        let id = family.id();
        let is_near =
            |other: &&Family| family.replaces == Some(other.id()) || other.replaces.as_ref() == Some(&id);
        let mut near = self.filaments.iter().filter(is_near);
        near.find(|other| self.is_shown(other, machine)).map(|other| Id(other.id()))
    }

    /// Whether a filament is offered, and no other one in its place.
    fn is_shown(&self, family: &Family, machine: usize) -> bool {
        let id = family.id();
        let is_other = |other: &&Family| other.replaces.as_ref() == Some(&id);
        family.is_offered(machine)
            && !self.filaments.iter().filter(is_other).any(|other| other.is_offered(machine))
    }

    /// The plainest filament of a material that is offered for the machine.
    fn of_material(&self, corpus: &Corpus, material: &str, machine: usize) -> Option<Id> {
        let is_made_of = |family: &&Family| {
            let (row, _) = family.members[0];
            corpus.rows(Kind::Filament)[row].preset.material() == material && self.is_shown(family, machine)
        };
        let candidates = self.filaments.iter().filter(is_made_of);
        candidates.map(|family| (family.brand.slug != "generic", family.id())).min().map(|(_, id)| Id(id))
    }
}

/// The table for these facts. A new one goes before those that ask for more facts.
fn table(when: &mut Vec<When>, facts: Facts) -> &mut When {
    let index = when.iter().position(|table| table.facts == facts).unwrap_or_else(|| {
        let next = when.iter().position(|table| table.facts.len() > facts.len()).unwrap_or(when.len());
        when.insert(next, When { facts, ..When::default() });
        next
    });
    &mut when[index]
}

/// The value for the default nozzle, and where others are needed.
fn choose<T: Clone + Ord>(values: &BTreeMap<Place, T>, default_nozzle: Option<u16>) -> (T, Vec<(Scope, T)>) {
    let mut counts: BTreeMap<&T, (bool, usize)> = BTreeMap::new();
    for (place, value) in values {
        let count = counts.entry(value).or_default();
        count.0 |= Some(place[NOZZLE]) == default_nozzle && place[FLOW] == 0 && place[TOOL] <= 1;
        count.1 += 1;
    }
    let base = counts.into_iter().max_by_key(|(_, count)| *count).map(|(value, _)| value.clone());
    let base = base.expect("every printer has a nozzle");
    let classes: [&[usize]; 5] =
        [&[NOZZLE], &[FLOW], &[NOZZLE, FLOW], &[NOZZLE, TOOL], &[NOZZLE, FLOW, TOOL]];
    for class in classes {
        let class = class.iter().fold(0, |class, dim| class | 1 << dim);
        let only = |place: &Place| std::array::from_fn(|i| if class & 1 << i != 0 { place[i] } else { 0 });
        let mut found: BTreeMap<Place, &T> = BTreeMap::new();
        if values.iter().any(|(place, value)| *found.entry(only(place)).or_insert(value) != value) {
            continue;
        }
        let others: BTreeSet<&T> = found.values().copied().filter(|value| **value != base).collect();
        let rules = others.into_iter().flat_map(|value| {
            let split = |same: bool| {
                let places = found.iter().filter(|(_, other)| (**other == value) == same);
                places.map(|(place, _)| *place).collect::<Vec<_>>()
            };
            cover(&split(true), &split(false), class).into_iter().map(|scope| (scope, value.clone()))
        });
        return (base, rules.collect());
    }
    unreachable!("all facts together tell nozzles apart")
}

/// What a printer of Bambu Lab calls the filament with this id in the presets, for example `GFA00` for `OFoiVqVM`.
///
// Orca: PresetBundle.cpp::PresetBundle::load_bambu_filament_ids
fn bambu_filament_id(preset: &str) -> Option<&'static str> {
    const IDS: &str = include_str!("../../data/bambu_filament_ids.tsv");
    let mut pairs = IDS.lines().filter_map(|line| line.split_once('\t'));
    pairs.find(|(_, rest)| rest.split('\t').next() == Some(preset)).map(|(bambu, _)| bambu)
}

/// What presets for one flavor of G-code are called.
fn flavor_name(flavor: &str) -> String {
    match flavor {
        "marlin2" => "Marlin 2".into(),
        "reprapfirmware" => "RepRapFirmware".into(),
        flavor => title_case(flavor),
    }
}

fn title_case(words: &str) -> String {
    let word = |word: &str| {
        let mut chars = word.chars();
        let first = chars.next().map(|c| c.to_ascii_uppercase());
        first.into_iter().chain(chars).collect::<String>()
    };
    words.split('-').map(word).collect::<Vec<_>>().join(" ")
}

/// Bases for the filaments that each maker has of one material. Those that stand in for a general filament extend that
/// one where this leaves less to say.
fn add_makers(builder: &mut Builder, families: &[&Family], materials: &[String]) {
    let mut groups: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for (leaf, family) in families.iter().enumerate() {
        groups.entry((&family.brand.slug, &materials[leaf])).or_default().push(leaf);
    }
    let index: HashMap<String, usize> =
        families.iter().enumerate().map(|(leaf, family)| (family.id(), leaf)).collect();
    let replaced = |leaf: usize| families[leaf].replaces.as_ref().map(|id| index[id]);
    let needed: BTreeSet<usize> = (0..families.len()).filter_map(replaced).collect();
    // Where the general filaments are among the bases.
    let mut known: HashMap<usize, usize> = HashMap::new();
    let mut left: Vec<_> = groups.into_iter().collect();
    while !left.is_empty() {
        let is_ready = |group: &[usize]| {
            group.iter().all(|leaf| {
                replaced(*leaf).is_none_or(|other| known.contains_key(&other) || group.contains(&other))
            })
        };
        // Makers that stand in for filaments of each other do without one of the parents.
        let position = left.iter().position(|(_, group)| is_ready(group)).unwrap_or(0);
        let ((maker, material), group) = left.remove(position);
        let other = |leaf: usize| known.get(&replaced(leaf)?).copied();
        let costs: BTreeMap<usize, f32> =
            group.iter().filter_map(|leaf| Some((*leaf, builder.cost_under(*leaf, other(*leaf)?)))).collect();
        // The filaments of no maker have the base of their material.
        let mut members = if maker == "generic" { Vec::new() } else { group.clone() };
        loop {
            let proposal = builder.propose(&members, ALL_FACTS);
            let is_best = |leaf: &usize| {
                costs.get(leaf).is_none_or(|cost| builder.cost_with(*leaf, &proposal.solutions) <= *cost)
            };
            let staying: Vec<_> = members.iter().copied().filter(is_best).collect();
            if staying.len() == members.len() {
                let brand = &families[group[0]].brand.name;
                let id = format!("{maker}/{}-base", slug(material));
                // There are filaments called "PETG Base".
                let id =
                    if index.contains_key(&id) { format!("{maker}/{}-common", slug(material)) } else { id };
                builder.add(&members, id, format!("{brand} {material} base"), proposal, ALL_FACTS);
                break;
            }
            members = staying;
        }
        for (leaf, cost) in &costs {
            if *cost < builder.cost_with(*leaf, &BTreeMap::new())
                && let Some(parent) = other(*leaf)
            {
                builder.set_parent(*leaf, parent);
            }
        }
        for leaf in group.into_iter().filter(|leaf| needed.contains(leaf)) {
            known.insert(leaf, builder.publish(leaf, families[leaf].id()));
        }
    }
}

/// Filaments have the codes of what they extend.
fn drop_repeated_codes(presets: &mut [NewPreset]) {
    let codes = |preset: &NewPreset| match &preset.section {
        Section::Filament(section) => Some(section.codes.clone()),
        _ => None,
    };
    let known: HashMap<Id, _> =
        presets.iter().filter_map(|preset| Some((preset.id.clone(), codes(preset)?))).collect();
    for preset in presets {
        let parent = preset.extends.as_ref().and_then(|parent| known.get(parent));
        if let (Section::Filament(section), Some(parent)) = (&mut preset.section, parent) {
            section.codes.retain(|maker, code| parent.get(maker) != Some(code));
        }
    }
}

fn interop(preset: SystemPreset, id: &str, facts: Vec<Facts>) -> Result<Interop, PackError> {
    // Those that Orca makes up from the name mean nothing to a printer.
    let made_up = generate_setting_id(preset.vendor().id(), preset.kind(), preset.name());
    let setting_id =
        Some(preset.setting_id()?).filter(|id| preset.kind() == Kind::Filament && *id != made_up);
    Ok(Interop {
        kind: preset.kind(),
        name: preset.name().to_owned(),
        old_names: preset.old_names(),
        id: Id(id.to_owned()),
        facts,
        setting_id,
    })
}

/// For each base of Orca, the narrowest new one that all of its descendants have in common.
fn counterparts(library: &Library, new: &NewLibrary) -> BTreeMap<(Kind, String), Id> {
    let presets: HashMap<(Kind, &Id), &NewPreset> =
        new.presets.iter().map(|preset| ((preset.kind, &preset.id), preset)).collect();
    let became: HashMap<(Kind, &str), &Id> =
        new.interop.iter().map(|entry| ((entry.kind, &*entry.name), &entry.id)).collect();
    let mut shared: BTreeMap<(Kind, String), Vec<&Id>> = BTreeMap::new();
    for kind in Kind::ALL {
        for preset in library.presets(kind) {
            let Some(id) = became.get(&(kind, preset.name())) else { continue };
            let above = std::iter::successors(presets.get(&(kind, *id)).copied(), |preset| {
                presets.get(&(kind, preset.extends.as_ref()?)).copied()
            });
            let above: Vec<_> = above.filter(|preset| preset.is_abstract).map(|preset| &preset.id).collect();
            for parent in std::iter::successors(preset.parent(), |preset| preset.parent()) {
                if !parent.is_visible() {
                    let key = (kind, parent.name().to_owned());
                    let known = shared.entry(key).or_insert_with(|| above.clone());
                    known.retain(|id| above.contains(id));
                }
            }
        }
    }
    shared.into_iter().filter_map(|(key, ids)| Some((key, (*ids.first()?).clone()))).collect()
}
