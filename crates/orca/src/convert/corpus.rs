//! Orca's presets as the slicer sees them: the value of each setting for one tool, nozzle and mode of a printer.
//!
//! Orca's files hold lists by position, whose meaning is in other lists of the same preset or of the printer. All of
//! that is settled here, once, for the conversion and for the proof that it is right.

use std::collections::BTreeMap;

use rslicer_config::enums::{ExtruderType, NozzleFlow, NozzleMaterial};
use rslicer_config::file_value::{Holds, decode_value, encode};
use rslicer_config::validate::correct_misprints;
use rslicer_config::variants::{Columns, Table, nozzle_type_of, variant_name};
use rslicer_config::{ConfigEnum, DynamicConfig, List, Lookup, OptionId, Per, PresetKind, Value, keys};
use rslicer_presets::HOST_TYPES;

use super::model::{Extruder, Flow, Mode};
use super::report::{Deviation, Report};
use super::values::{ValueId, Values};
use crate::kind::Kind;
use crate::profiles::Fit;
use crate::profiles::PackError;
use crate::profiles::{Library, SystemPreset};

/// One nozzle in one tool of a printer, in one mode: all that a value can depend on, besides the preset it is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Spot {
    /// Counted from zero.
    pub tool: u8,
    pub extruder: Extruder,
    /// As Orca's lists name it.
    pub variant: Flow,
    pub mode: Mode,
}

/// A printer preset of Orca, which stands for one size of nozzle.
pub struct Machine {
    pub preset: SystemPreset<'static>,
    /// The diameter in each tool, in micrometres.
    pub nozzles: Vec<u32>,
    /// The nozzles that can be mounted in each tool, the one it comes with first.
    pub flows: Vec<Vec<Flow>>,
    /// What the nozzle in each tool is made of.
    pub materials: Vec<NozzleMaterial>,
    /// How such a printer is reached, as far as presets have a word for it.
    pub host: Option<&'static str>,
    extruders: Vec<ExtruderType>,
    columns: Columns,
    /// Whether the slicer picks list elements at all: printers without a choice always read the first one.
    has_choice: bool,
    /// The filaments and processes that Orca offers, as positions in [`Corpus::rows`].
    pub filaments: Vec<usize>,
    pub processes: Vec<usize>,
}

/// A preset that users can choose, with all its settings.
pub struct Row {
    pub preset: SystemPreset<'static>,
    /// For each of [`Corpus::options`], the elements of the list, or the single value.
    cells: Vec<Box<[ValueId]>>,
    columns: Columns,
}

pub struct Corpus {
    pub values: Values,
    pub machines: Vec<Machine>,
    /// Filaments and processes by their kind, printers in the order of `machines`.
    pub rows: [Vec<Row>; 3],
    /// The settings that new presets hold.
    pub options: [Vec<OptionId>; 3],
    /// What the program uses if no preset says anything.
    pub defaults: [Vec<ValueId>; 3],
    /// Stands for the default of settings that lists show, so that presets state them in any case.
    pub unstated: ValueId,
}

/// Whether new presets hold a setting. What presets of Orca say about themselves or about other presets, the new ones say
/// in their header, their section or not at all. What nozzle is installed is no setting either.
fn is_kept(kind: Kind, id: OptionId) -> bool {
    let nozzle = [keys::NOZZLE_DIAMETER.id, keys::NOZZLE_FLOW.id, keys::NOZZLE_MATERIAL.id];
    kind.has(id)
        && id.is_in(PresetKind::ALL[kind as usize])
        && !(kind == Kind::Printer && nozzle.contains(&id))
}

pub fn micrometres(diameter: f64) -> u32 {
    (diameter * 1000.0).round() as u32
}

fn flow_of(nozzle: NozzleFlow) -> Flow {
    match nozzle {
        NozzleFlow::Standard | NozzleFlow::Hybrid => Flow::Standard,
        NozzleFlow::High => Flow::High,
        NozzleFlow::E3dHigh => Flow::E3dHigh,
        NozzleFlow::TpuHigh => Flow::TpuHigh,
        NozzleFlow::ExtraHigh => Flow::ExtraHigh,
    }
}

pub fn nozzle_of(flow: Flow) -> NozzleFlow {
    match flow {
        Flow::Standard => NozzleFlow::Standard,
        Flow::High => NozzleFlow::High,
        Flow::E3dHigh => NozzleFlow::E3dHigh,
        Flow::TpuHigh => NozzleFlow::TpuHigh,
        Flow::ExtraHigh => NozzleFlow::ExtraHigh,
    }
}

/// Printers of Bambu Lab have a protocol of their own, which Orca knows by the maker. The agent of others tells more than
/// the type of their host if there is one.
fn host(preset: SystemPreset<'static>, config: &DynamicConfig) -> Option<&'static str> {
    let agent = config.get(keys::CONNECTION_AGENT).unwrap_or_default().to_lowercase();
    let host = config.get(keys::CONNECTION_HOST_TYPE).map(|host| host.name());
    let own = (preset.vendor().id() == "BBL").then_some("bambu");
    let known = |name: &str| HOST_TYPES.iter().copied().find(|known| *known == name);
    own.or_else(|| known(&agent)).or_else(|| known(host?))
}

impl Machine {
    fn new(preset: SystemPreset<'static>, config: &DynamicConfig) -> Self {
        let diameters = config.get_or_default(keys::NOZZLE_DIAMETER);
        let count = diameters.len().max(1);
        let types = config.get_or_default(keys::EXTRUDER_TYPE);
        let materials = config.get_or_default(keys::NOZZLE_MATERIAL);
        let first = config.get_or_default(keys::BOOKKEEPING_DEFAULT_NOZZLE_FLOWS);
        let lists = config.get_or_default(keys::BOOKKEEPING_EXTRUDER_VARIANTS);
        let flows: Vec<_> = (0..count)
            .map(|tool| {
                let list = lists.at(tool);
                let named = list.split(',').filter_map(nozzle_type_of).map(flow_of);
                let mut flows: Vec<_> = named.collect();
                let first = flow_of(first.at(tool));
                flows.sort_by_key(|flow| (*flow != first, *flow));
                flows.dedup();
                if flows.is_empty() { vec![first] } else { flows }
            })
            .collect();
        Self {
            preset,
            nozzles: (0..count).map(|tool| micrometres(diameters.at(tool))).collect(),
            materials: (0..count).map(|tool| materials.at(tool)).collect(),
            host: host(preset, config),
            extruders: (0..count).map(|tool| types.at(tool)).collect(),
            columns: Columns::of(config, Table::Printer),
            has_choice: count > 1 || flows.iter().any(|flows| flows.len() > 1),
            flows,
            filaments: Vec::new(),
            processes: Vec::new(),
        }
    }

    /// Everything a value can depend on. Only printer presets know modes.
    pub fn spots(&self, kind: Kind) -> Vec<Spot> {
        let modes: &[Mode] =
            if kind == Kind::Printer { &[Mode::Normal, Mode::Quiet] } else { &[Mode::Normal] };
        let mut spots = Vec::new();
        for (tool, flows) in self.flows.iter().enumerate() {
            let extruder = match self.extruders[tool] {
                ExtruderType::DirectDrive => Extruder::DirectDrive,
                ExtruderType::Bowden => Extruder::Bowden,
            };
            for variant in flows {
                let spot = |mode: &Mode| Spot { tool: tool as u8, extruder, variant: *variant, mode: *mode };
                spots.extend(modes.iter().map(spot));
            }
        }
        spots
    }
}

fn variant(spot: Spot) -> String {
    let extruder = match spot.extruder {
        Extruder::DirectDrive => ExtruderType::DirectDrive,
        Extruder::Bowden => ExtruderType::Bowden,
    };
    variant_name(extruder, nozzle_of(spot.variant)).expect("only mixed nozzles have no name")
}

impl Row {
    fn new(
        preset: SystemPreset<'static>,
        config: &DynamicConfig,
        options: &[OptionId],
        values: &mut Values,
    ) -> Self {
        let cells = options.iter().map(|id| {
            let value = config.value(*id).unwrap_or_else(|| id.default_value());
            cells(*id, value, values)
        });
        let columns = Columns::of(config, preset.kind().table());
        Self { preset, cells: cells.collect(), columns }
    }

    /// The slot of this preset's lists that a nozzle reads.
    ///
    /// Orca: DynamicPrintConfig::update_values_to_printer_extruders,
    /// DynamicPrintConfig::update_values_to_printer_extruders_for_multiple_filaments
    pub fn slot(&self, machine: &Machine, spot: Spot) -> usize {
        let name = variant(spot);
        let tool = Some(i32::from(spot.tool) + 1);
        match self.preset.kind() {
            // Filaments need not know a nozzle; then the first slot applies.
            Kind::Filament => self.columns.find(None, &name).unwrap_or(0),
            _ if !machine.has_choice => 0,
            Kind::Printer => self.columns.exact(tool, &name).unwrap_or(0),
            // Presets that do not list every tool are read by the position in the printer's own table.
            Kind::Process => {
                let own = &self.columns;
                if own.names.len() > 1 && own.ids.len() >= own.names.len() {
                    return own.exact(tool, &name).unwrap_or(0);
                }
                let supported = &machine.columns;
                match own.names.len() {
                    0 | 1 => 0,
                    n => (0..n)
                        .find(|i| *own.names[*i] == *name && supported.ids.get(*i).copied() == tool)
                        .unwrap_or(0),
                }
            }
        }
    }

    /// How many kinds of nozzles its lists tell apart.
    pub fn slot_count(&self) -> usize {
        self.columns.len()
    }

    /// The value of an option, given by its position in [`Corpus::options`].
    pub fn value(&self, option: usize, id: OptionId, slot: usize, spot: Spot) -> ValueId {
        let cells = &self.cells[option];
        let index = match id.def().per {
            None | Some(Per::Filament) => 0,
            Some(Per::Extruder) => spot.tool as usize,
            Some(Per::MachineMode) => slot * 2 + usize::from(spot.mode == Mode::Quiet),
            Some(_) => slot,
        };
        cells.get(index).copied().unwrap_or(cells[0])
    }
}

/// Splits a value into those for single slots.
fn cells(id: OptionId, value: &Value, values: &mut Values) -> Box<[ValueId]> {
    let len = value.list_len().unwrap_or(0);
    let is_per_slot = id.def().is_list && id.def().per.is_some() && id.def().holds() != Holds::List;
    if !is_per_slot || len == 0 {
        return [values.intern(tidied(id, value.clone()))].into();
    }
    // `nil` in one slot of a list that is not optional reads as the default.
    let is_optional = rslicer_config::variants::is_filament_override(id);
    let value = if is_optional { value.clone() } else { value.or_from(id.default_value()) };
    let first = value.select([0]);
    if (1..len).all(|i| value.select([i]) == first) {
        return [values.intern(tidied(id, first))].into();
    }
    (0..len).map(|i| values.intern(tidied(id, value.select([i])))).collect()
}

/// The value as a file of the new library gives it back: some texts hold numbers, which have several spellings.
pub fn tidied(id: OptionId, value: Value) -> Value {
    let Ok(written) = encode(id, &value) else { return value };
    decode_value(id, &written).unwrap_or_else(|error| {
        tracing::error!(%error, "a value cannot be written to files");
        value
    })
}

impl Corpus {
    pub fn read(library: &'static Library, report: &mut Report) -> Result<Self, PackError> {
        let mut values = Values::default();
        let unstated = values.intern("\0unstated".into());
        // In the order of Orca's names. Where several values would do equally well as the common one, the first to come up
        // is taken, so another order, as after renaming a setting here, would shuffle the files of the library.
        let options = Kind::ALL.map(|kind| {
            let mut options: Vec<_> = OptionId::all().filter(|id| is_kept(kind, *id)).collect();
            options.sort_by_key(|id| id.orca_name());
            options
        });
        let defaults = Kind::ALL.map(|kind| {
            let defaults = kind.defaults();
            let ids = options[kind as usize].iter();
            ids.map(|id| cells(*id, defaults.value(*id).unwrap_or(id.default_value()), &mut values)[0])
                .collect::<Vec<_>>()
        });
        let mut machines = Vec::new();
        let mut rows = [Vec::new(), Vec::new(), Vec::new()];
        for kind in Kind::ALL {
            for preset in library.presets(kind) {
                let mut config = preset.resolve()?;
                for (id, was, _) in correct_misprints(&mut config) {
                    report.note(Deviation::Misprint, format!("{}: {id} = {was}", preset.name()));
                }
                if kind == Kind::Printer {
                    machines.push(Machine::new(preset, &config));
                }
                rows[kind as usize].push(Row::new(preset, &config, &options[kind as usize], &mut values));
            }
        }

        let positions = |kind: Kind| -> BTreeMap<&str, usize> {
            rows[kind as usize].iter().enumerate().map(|(i, row)| (row.preset.name(), i)).collect()
        };
        let (filaments, processes) = (positions(Kind::Filament), positions(Kind::Process));
        for machine in &mut machines {
            let fit = Fit::new(library, machine.preset)?;
            let places = |entries: Vec<SystemPreset>, known: &BTreeMap<&str, usize>| {
                entries.iter().map(|entry| known[entry.name()]).collect::<Vec<_>>()
            };
            machine.filaments = places(fit.filaments(), &filaments);
            machine.processes = places(fit.processes(), &processes);
        }
        Ok(Self { values, machines, rows, options, defaults, unstated })
    }

    pub fn rows(&self, kind: Kind) -> &[Row] {
        &self.rows[kind as usize]
    }

    /// What Orca offers for a machine.
    pub fn offered<'a>(&self, machine: &'a Machine, kind: Kind) -> &'a [usize] {
        match kind {
            Kind::Printer => &[],
            Kind::Filament => &machine.filaments,
            Kind::Process => &machine.processes,
        }
    }
}

/// The names in a list of a printer preset.
pub fn names_in(config: &DynamicConfig, key: rslicer_config::Key<List<std::sync::Arc<str>>>) -> Vec<String> {
    config.get(key).unwrap_or_default().iter().map(|name| name.to_string()).collect()
}
