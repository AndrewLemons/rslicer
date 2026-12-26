//! Proof that whole configurations are the same: what the slicer gets for a printer with a process and filaments from the
//! new library, and from Orca's presets.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rayon::prelude::*;
use rslicer_config::validate::correct_misprints;
use rslicer_config::variants::{expand_to_extruders, is_filament_override, select_filament_variants};
use rslicer_config::{DynamicConfig, EnumValue, List, Lookup, OptionId, Value, keys};
use rslicer_presets::{PresetKey, Setup};

use super::check::{CheckError, Verdict, Written, installed};
use super::corpus::{Corpus, Machine, nozzle_of, tidied};
use super::model::Interop;
use super::report::{Deviation, Report};
use crate::kind::Kind;
use crate::profiles::Preset;
use crate::profiles::{Choice, Selection};

/// What Orca's configurations say about presets instead of the print. Only its importer and exporter care.
const BOOKKEEPING: [OptionId; 17] = [
    keys::BOOKKEEPING_PRINTER_NOZZLE.id,
    keys::BOOKKEEPING_PRINTER_PRESET.id,
    keys::BOOKKEEPING_PROCESS_PRESET.id,
    keys::BOOKKEEPING_FILAMENT_PRESETS.id,
    keys::BOOKKEEPING_FILAMENT_IDS.id,
    keys::BOOKKEEPING_INHERITS.id,
    keys::BOOKKEEPING_INHERITS_ALL.id,
    keys::BOOKKEEPING_CHANGED_SETTINGS.id,
    keys::BOOKKEEPING_COMPATIBLE_PRINTERS.id,
    keys::BOOKKEEPING_COMPATIBLE_PRINTERS_CONDITION.id,
    keys::BOOKKEEPING_COMPATIBLE_PROCESSES.id,
    keys::BOOKKEEPING_COMPATIBLE_PROCESSES_CONDITION.id,
    keys::BOOKKEEPING_PROCESS_COMPATIBLE_PRINTERS.id,
    keys::BOOKKEEPING_COMPATIBLE_PRINTERS_EXPRESSIONS.id,
    keys::BOOKKEEPING_COMPATIBLE_PROCESSES_EXPRESSIONS.id,
    keys::BOOKKEEPING_DEFAULT_PROCESS.id,
    keys::BOOKKEEPING_DEFAULT_FILAMENTS.id,
];

/// What the new library says elsewhere, in `runs_gcode_of` and `nozzle_flows` of the printer, and what each slot of the
/// lists was, which no longer matters once those of the mounted nozzles are picked.
const MOVED: [OptionId; 9] = [
    keys::BOOKKEEPING_DEFAULT_NOZZLE_FLOWS.id,
    keys::BOOKKEEPING_EXTRUDER_VARIANTS.id,
    keys::BOOKKEEPING_UPWARD_COMPATIBLE_PRINTERS.id,
    keys::BOOKKEEPING_PRINTER_VARIANT_EXTRUDERS.id,
    keys::BOOKKEEPING_PRINTER_VARIANTS.id,
    keys::BOOKKEEPING_PROCESS_VARIANT_EXTRUDERS.id,
    keys::BOOKKEEPING_PROCESS_VARIANTS.id,
    keys::BOOKKEEPING_FILAMENT_INDICES.id,
    keys::BOOKKEEPING_FILAMENT_VARIANTS.id,
];

/// How a printer is reached is up to the user's own printer in the new model.
const CONNECTION: [OptionId; 2] = [keys::CONNECTION_HOST_TYPE.id, keys::CONNECTION_AGENT.id];

/// Decisions of the conversion that show in whole configurations.
const DECISIONS: [(OptionId, Deviation); 4] = [
    (keys::NOZZLE_MATERIAL.id, Deviation::NozzleMaterial),
    (keys::BOOKKEEPING_PRINTER_MODEL.id, Deviation::WrongModel),
    (keys::BED_DEFAULT_TYPE.id, Deviation::PlateOfModel),
    (keys::NOZZLE_FLOW.id, Deviation::FlowOfModel),
];

/// What was compared.
#[derive(Debug, Default)]
pub struct Proof {
    pub configurations: usize,
    pub values: usize,
    /// Configurations in which filaments were assigned to other tools: to the first in Orca, and now in order.
    pub mapped: usize,
    /// How often a decision of the conversion showed.
    pub decisions: BTreeMap<Deviation, usize>,
    /// How often the kind of connection was lost, by option.
    pub connections: BTreeMap<&'static str, usize>,
    /// For each option with other differences, how many configurations have one, and an example.
    pub differences: BTreeMap<&'static str, (usize, String)>,
}

/// A printer with what is loaded, as positions in the corpus.
#[derive(Clone, Debug)]
struct Case {
    machine: usize,
    process: usize,
    filaments: Vec<usize>,
    /// The nozzle in each tool, as a position in its list.
    flows: Vec<usize>,
    /// For each filament the tool, counted from 1, where the printer leaves the choice.
    map: Option<Vec<i32>>,
}

/// The same sequence each time; how good it is does not matter here.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % sides.max(1)
    }
}

/// Compares every printer preset with the process and the filaments that it starts with, and `samples` other combinations
/// of what goes together, half of them on printers with several tools.
pub fn prove(
    new: &Written,
    corpus: &Corpus,
    verdict: &Verdict,
    report: &Report,
    samples: usize,
) -> Result<Proof, CheckError> {
    let entries: HashMap<(Kind, &str), &Interop> =
        new.names.presets.iter().map(|entry| ((entry.kind, &*entry.name), entry)).collect();
    // Those that lack a tool by mistake cannot be compared as a whole.
    let lacks_tool = report.notes(Deviation::MissingTool);
    let machines: Vec<_> = (0..corpus.machines.len())
        .filter(|index| !lacks_tool.iter().any(|name| name == corpus.machines[*index].preset.name()))
        .collect();
    let mut cases = Vec::new();
    for index in machines.iter().copied() {
        cases.push(defaults(new, corpus, verdict, &entries, index)?);
    }
    let of_several: Vec<_> =
        machines.iter().copied().filter(|index| corpus.machines[*index].nozzles.len() > 1).collect();
    let mut dice = Dice(2_054);
    while cases.len() < machines.len() + samples {
        let machine = if cases.len() % 2 == 0 {
            of_several[dice.roll(of_several.len())]
        } else {
            machines[dice.roll(machines.len())]
        };
        let [filaments, processes] = &verdict.offered[machine];
        if filaments.is_empty() || processes.is_empty() {
            continue;
        }
        let of = &corpus.machines[machine];
        let process = processes[dice.roll(processes.len())];
        // Some filaments only go with some processes.
        let name = corpus.rows(Kind::Process)[process].preset.id.0;
        let goes = |row: &usize| {
            corpus.rows(Kind::Filament)[*row].preset.processes().is_none_or(|list| list.contains(&name))
        };
        let filaments: Vec<_> = filaments.iter().copied().filter(goes).collect();
        let count = of.nozzles.len().max(1 + dice.roll(4));
        let tools = of.nozzles.len();
        cases.push(Case {
            machine,
            process,
            filaments: (0..count).map(|_| filaments[dice.roll(filaments.len())]).collect(),
            flows: of.flows.iter().map(|flows| dice.roll(flows.len())).collect(),
            map: (is_bambu(of) && tools > 1)
                .then(|| (0..count).map(|_| dice.roll(tools) as i32 + 1).collect()),
        });
    }

    let results: Result<Vec<_>, CheckError> =
        cases.par_iter().map(|case| compare(new, corpus, &entries, case)).collect();
    let mut proof = Proof::default();
    for outcome in results? {
        proof.configurations += 1;
        proof.values += outcome.values;
        proof.mapped += usize::from(outcome.is_mapped);
        for (id, example) in outcome.differences {
            let name = corpus.machines[outcome.machine].preset.name();
            let decision = DECISIONS.iter().find(|(option, deviation)| {
                *option == id && report.notes(*deviation).iter().any(|note| is_about(note, name, &outcome.id))
            });
            if let Some((_, deviation)) = decision {
                *proof.decisions.entry(*deviation).or_default() += 1;
            } else if CONNECTION.contains(&id) {
                *proof.connections.entry(id.path()).or_default() += 1;
            } else {
                proof.differences.entry(id.path()).or_insert((0, example)).0 += 1;
            }
        }
    }
    Ok(proof)
}

/// Whether a note of the conversion is about a printer preset of Orca, or the printer that it became.
fn is_about(note: &str, name: &str, id: &str) -> bool {
    note == id || note.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with(": "))
}

fn is_bambu(machine: &Machine) -> bool {
    machine.preset.vendor().id() == "BBL"
}

/// What the new library puts on a new project for the printer, as presets of Orca.
fn defaults(
    new: &Written,
    corpus: &Corpus,
    verdict: &Verdict,
    entries: &HashMap<(Kind, &str), &Interop>,
    index: usize,
) -> Result<Case, CheckError> {
    let machine = &corpus.machines[index];
    let entry = entries[&(Kind::Printer, machine.preset.name())];
    let section = super::check::section(new, entry)?;
    let row = |kind: Kind, id: &str| {
        let [filaments, processes] = &verdict.offered[index];
        let rows = if kind == Kind::Filament { filaments } else { processes };
        let found = rows.iter().copied().find(|row| {
            let name = corpus.rows(kind)[*row].preset.name();
            entries.get(&(kind, name)).is_some_and(|entry| entry.id.0 == id)
        });
        found.ok_or_else(|| CheckError::NotOffered { printer: machine.preset.name().into(), id: id.into() })
    };
    let process = section.default.process.as_ref().map_or("", |process| process.id.as_str());
    let listed = section.default.filaments.unwrap_or_default();
    let listed =
        listed.iter().map(|one| row(Kind::Filament, one.id.as_str())).collect::<Result<Vec<_>, _>>()?;
    let count = machine.nozzles.len().max(listed.len());
    let filaments = (0..count).filter_map(|i| listed.get(i).or(listed.first()).copied()).collect();
    Ok(Case {
        machine: index,
        process: row(Kind::Process, process)?,
        filaments,
        flows: vec![0; machine.nozzles.len()],
        map: None,
    })
}

/// What came of a case.
struct Outcome {
    machine: usize,
    /// The new id of the printer.
    id: String,
    values: usize,
    is_mapped: bool,
    differences: Vec<(OptionId, String)>,
}

fn compare(
    new: &Written,
    corpus: &Corpus,
    entries: &HashMap<(Kind, &str), &Interop>,
    case: &Case,
) -> Result<Outcome, CheckError> {
    let machine = &corpus.machines[case.machine];
    let choice = |kind: Kind, row: usize| -> Result<Choice, CheckError> {
        Ok(Choice::from(Preset::new(corpus.rows(kind)[row].preset)?))
    };
    let filaments = case.filaments.iter().map(|row| choice(Kind::Filament, *row));
    let filaments = filaments.collect::<Result<Vec<_>, _>>()?;
    let printer = Choice::from(Preset::new(machine.preset)?);
    let mut old = Selection::new(printer, choice(Kind::Process, case.process)?, filaments);
    let flows = case.flows.iter().zip(&machine.flows).map(|(flow, flows)| nozzle_of(flows[*flow]));
    let flows: List<_> = flows.collect();
    old.project.set(keys::NOZZLE_FLOW, flows.clone());
    old.use_default_bed();
    old.update_flush_volumes();

    let entry = entries[&(Kind::Printer, machine.preset.name())];
    let key = |kind: Kind, row: usize| -> Result<PresetKey, CheckError> {
        Ok(new.key(&entries[&(kind, corpus.rows(kind)[row].preset.name())].id)?)
    };
    let filaments =
        case.filaments.iter().map(|row| key(Kind::Filament, *row)).collect::<Result<Vec<_>, _>>()?;
    let mut setup = Setup::new(new.key(&entry.id)?, key(Kind::Process, case.process)?, filaments);
    setup.printer.installed = installed(entry, &super::check::section(new, entry)?);
    if setup.printer.installed.nozzle_flow.is_empty() {
        let words = flows.iter().map(|flow| EnumValue::new(*flow).name().to_owned());
        setup.printer.installed.nozzle_flow = words.collect();
    }
    if let Some(map) = &case.map {
        let map: List<i32> = map.iter().copied().collect();
        old.project.set(keys::PROJECT_FILAMENT_TO_EXTRUDER, map.clone());
        setup.project.set(keys::PROJECT_FILAMENT_TO_EXTRUDER, map);
    }
    let mut new = new.libraries.compose(&setup)?.config;
    let mut old = old.full_config();
    correct_misprints(&mut old);

    let map = new.get_or_default(keys::PROJECT_FILAMENT_TO_EXTRUDER);
    let is_mapped = old.get_or_default(keys::PROJECT_FILAMENT_TO_EXTRUDER) != map;
    old.set(keys::PROJECT_FILAMENT_TO_EXTRUDER, map);
    // The lists have slots for nozzles that are not mounted, and which ones is up to each preset of Orca. This leaves what
    // the slicer reads.
    for config in [&mut new, &mut old] {
        expand_to_extruders(config);
        select_filament_variants(config, &[]);
    }
    let mut differences = Vec::new();
    let is_compared = |id: &OptionId| !BOOKKEEPING.contains(id) && !MOVED.contains(id);
    let ids: BTreeSet<OptionId> = new.ids().chain(old.ids()).filter(is_compared).collect();
    for id in &ids {
        let (found, wanted) = (usual(&new, *id), usual(&old, *id));
        let len = |value: &Value| value.list_len().unwrap_or(0);
        let count = len(&found).max(len(&wanted));
        if !stretched(*id, found.clone(), count).is_close(&stretched(*id, wanted.clone(), count)) {
            let short = |value: &Value| format!("{value:?}").chars().take(150).collect::<String>();
            let name = machine.preset.name();
            differences.push((*id, format!("{} instead of {} on {name}", short(&found), short(&wanted))));
        }
    }
    Ok(Outcome { machine: case.machine, id: entry.id.0.clone(), values: ids.len(), is_mapped, differences })
}

/// The value of an option in one spelling.
fn usual(config: &DynamicConfig, id: OptionId) -> Value {
    let value = config.value(id).unwrap_or(id.default_value());
    // `nil` only means something where a filament leaves the choice to the printer.
    let value = if is_filament_override(id) { value.clone() } else { value.or_from(id.default_value()) };
    match value.list_len() {
        Some(count) if id.def().per.is_some() && count > 0 => {
            let each: Vec<_> = (0..count).map(|index| tidied(id, value.select([index]))).collect();
            Value::concat(&each).unwrap_or_else(|| value.clone())
        }
        _ => tidied(id, value),
    }
}

/// A list for tools and the like as the slicer reads it: what is missing at the end is as the first.
fn stretched(id: OptionId, value: Value, count: usize) -> Value {
    match value.list_len() {
        Some(len) if len > 0 && len < count && id.def().per.is_some() => {
            value.select((0..count).map(|index| if index < len { index } else { 0 }))
        }
        _ => value,
    }
}
