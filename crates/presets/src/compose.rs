//! From a [`Setup`] to the configuration that is sliced.
//!
//! The slicer wants one flat configuration, in which most settings are lists. What an element of a list is for depends on
//! the setting ([`Per`]): a tool, a filament, or a **slot**. The slots of printer and process are the nozzles that
//! can be in each tool, and those of a filament the kinds of nozzles that can print it. Pairs of options such as
//! `bookkeeping.printer_variant_extruders` and `bookkeeping.printer_variants` describe the slots, and the slicer
//! picks those of the nozzles that are installed. All of them are filled in, so that projects can be opened with
//! another nozzle.
//!
//! Presets know nothing of this. Each is resolved once for every place that its values can be for, and the lists are put
//! together from that.

use std::collections::BTreeSet;
use std::sync::Arc;

use rslicer_config::enums::{ExtruderType, NozzleFlow, NozzleMaterial};
use rslicer_config::file_value::Holds;
use rslicer_config::variants::{Table, collect_drying_options, is_filament_override, variant_name};
use rslicer_config::{
    ConfigEnum, DynamicConfig, EnumValue, Key, List, Lookup, MAX_FILAMENTS, OptionId, Per, Percent, SetError,
    Source as Slot, Value, format_thumbnails, keys, parse_thumbnails,
};

use crate::facts::Facts;
use crate::flush::flush_matrix;
use crate::libraries::{ChainError, Found, Libraries, extruder_type};
use crate::names::{Kind, PresetKey};
use crate::options::DERIVED;
use crate::preset::{Installed, PrinterSection, Section};
use crate::resolve::{Chain, Origin};
use crate::setup::{PrinterInUse, Setup};

/// The color of filaments that nobody chose one for.
pub const DEFAULT_COLOR: &str = "#26A69A";

/// A setup cannot be made into a configuration.
#[derive(Debug, thiserror::Error)]
pub enum ComposeError {
    #[error(transparent)]
    Chain(#[from] ChainError),
    #[error("there is no filament")]
    NoFilament,
    #[error("{found} {what} are more than the {MAX_FILAMENTS} that are possible")]
    TooMany { what: &'static str, found: usize },
    #[error("`{id}` was changed to {found} values, which do not go with the {known} of this printer")]
    Slots { id: OptionId, found: usize, known: usize },
    #[error(transparent)]
    Value(#[from] SetError),
}

/// What the values of a slot are for.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// Counted from 1.
    pub tool: u32,
    pub nozzle_flow: NozzleFlow,
    /// What presets are asked with.
    pub facts: Facts,
}

/// One of the presets of a composition, with what it contributes.
#[derive(Clone, Debug)]
pub struct Part {
    pub preset: PresetKey,
    pub chain: Chain,
    /// By slot.
    pub places: Vec<Place>,
    /// The slots of the nozzles that are installed: one for each tool, or for a filament that of the tool that prints it.
    pub installed: Vec<usize>,
    /// Every setting of the kind, with the unsaved edits.
    pub settings: DynamicConfig,
    edits: DynamicConfig,
}

/// A configuration, and what it was made from.
#[derive(Clone, Debug)]
pub struct Composition {
    /// Every option that is a setting, those that describe the slots of lists, and `bookkeeping.printer_model`.
    /// Orca's names of presets and other bookkeeping are not in it, nor is how to reach a printer.
    pub config: DynamicConfig,
    /// What the printer is, for the first tool.
    pub section: PrinterSection,
    pub printer: Part,
    pub process: Part,
    pub filaments: Vec<Part>,
    project: DynamicConfig,
}

/// How one value of a configuration came about.
#[derive(Clone, Debug, PartialEq)]
pub struct Trace<'a> {
    /// The preset whose setting this is; `None` for those of the project alone.
    pub preset: Option<&'a PresetKey>,
    /// What the value is for.
    pub place: Option<&'a Place>,
    /// From the most general to the one that counts. The first is always the default.
    pub layers: Vec<Layer<'a>>,
}

/// One of the values that a setting has in different places.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer<'a> {
    pub source: Source<'a>,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source<'a> {
    /// Nothing says anything.
    Default,
    /// A line of a preset file, or what is installed. The value of the origin may be a list for all tools.
    Preset(Origin<'a>),
    /// Changed, and not saved in the preset.
    Edit,
    Project,
    /// Follows from other settings.
    Computed,
}

/// The slots of a part.
#[derive(Clone)]
struct Layout {
    places: Vec<Place>,
    installed: Vec<usize>,
}

struct Tool {
    facts: Facts,
    extruder: ExtruderType,
    nozzle: NozzleFlow,
    flows: Vec<NozzleFlow>,
}

fn word<E: ConfigEnum>(word: &str) -> Option<E> {
    EnumValue::from_name(E::INFO, word)?.get()
}

fn texts<T: AsRef<str>>(list: impl IntoIterator<Item = T>) -> List<Arc<str>> {
    list.into_iter().map(|text| text.as_ref().into()).collect()
}

/// Whether an option has one element for each of something in a preset, instead of being a value or a list as a whole.
pub(crate) fn is_by_slot(id: OptionId) -> bool {
    id.def().is_list && id.def().holds() != Holds::List
}

/// The element of a change that is for element `index` of a setting with `count` of them: changes have one for all, one
/// for each group, one for each slot, or one for each element. Groups are tools or filaments, by slot.
pub(crate) fn element_for(len: usize, index: usize, count: usize, groups: &[usize]) -> Option<usize> {
    let slots = groups.len();
    let slot = index * slots / count.max(1);
    match len {
        1 => Some(0),
        _ if len == count => Some(index),
        _ if len == slots => Some(slot),
        _ if len > 0 && Some(len - 1) == groups.iter().copied().max() => groups.get(slot).copied(),
        _ => None,
    }
}

/// Whether an element of a change says nothing, so that what was there stays. In what a filament replaces, `nil` says
/// something: that it does not.
pub(crate) fn is_left_out(id: OptionId, change: &Value, element: usize) -> bool {
    change.is_nil_at(element) && !is_filament_override(id)
}

/// Puts changes on top of settings. Slots that a change leaves out stay.
fn change(
    config: &mut DynamicConfig,
    changes: impl Iterator<Item = (OptionId, Value)>,
    slots: &[usize],
) -> Result<(), ComposeError> {
    for (id, new) in changes {
        let Some(old) = config.value(id) else {
            tracing::warn!("ignoring a change of `{id}`, which this kind of preset does not have");
            continue;
        };
        let count = old.list_len().unwrap_or(0);
        let value = if is_by_slot(id) && count > 0 {
            let found = new.list_len().unwrap_or(0);
            let groups = groups(id, count, slots);
            let known = groups.len();
            let mut picks = Vec::with_capacity(count);
            for index in 0..count {
                let element = (found > 0).then(|| element_for(found, index, count, &groups)).flatten();
                let element = element.ok_or(ComposeError::Slots { id, found, known })?;
                picks.push(if is_left_out(id, &new, element) {
                    Slot::This(index)
                } else {
                    Slot::Other(element)
                });
            }
            old.assemble(&new, picks).unwrap_or(new)
        } else if new.has_nil() {
            new.or_from(old)
        } else {
            new
        };
        config.set_value(id, value)?;
    }
    Ok(())
}

/// What a setting is if no preset says anything, with one element if it has one for each of something. Filaments replace
/// no setting of the printer by themselves.
pub(crate) fn default_value(kind: Kind, id: OptionId) -> Value {
    let default = id.default_value();
    if id == keys::PROJECT_FILAMENT_COLORS.id {
        Value::Strs(texts([DEFAULT_COLOR]))
    } else if kind == Kind::Filament && is_filament_override(id) {
        default.select([0]).with_nil(|_| true)
    } else if is_by_slot(id) {
        default.select([0])
    } else {
        default.clone()
    }
}

/// The value of a setting for one place, as a list with one element if it is a list with one for each.
fn value_at(value: Option<&Value>, kind: Kind, id: OptionId, tool: u32) -> Value {
    let default = default_value(kind, id);
    let Some(value) = value.filter(|value| value.list_len() != Some(0) || !is_by_slot(id)) else {
        return default;
    };
    if !is_by_slot(id) {
        return value.clone();
    }
    let index = if id.def().holds() == Holds::PerTool { tool.saturating_sub(1) as usize } else { 0 };
    let value = value.select([index]);
    if value.is_nil() && !is_filament_override(id) { default } else { value }
}

/// Every setting of a kind of preset, resolved for each place.
fn assemble(chain: &Chain, kind: Kind, layout: &Layout) -> DynamicConfig {
    let normal = chain.resolve_each(layout.places.iter().map(|place| &place.facts));
    let quiet: Vec<_> = layout.places.iter().map(|place| place.facts.clone().with_mode("quiet")).collect();
    let quiet = if kind == Kind::Printer { chain.resolve_each(&quiet) } else { Vec::new() };
    let at = |list: &[Arc<DynamicConfig>], id: OptionId, slot: usize| {
        value_at(list[slot].value(id), kind, id, layout.places[slot].tool)
    };
    let slots = || 0..layout.places.len();
    let settings = kind.settings().filter(|id| !DERIVED.contains(id)).map(|id| {
        let parts: Vec<Value> = match id.def().per {
            _ if !is_by_slot(id) => return (id, at(&normal, id, layout.installed[0])),
            Some(Per::Extruder | Per::Filament) => {
                layout.installed.iter().map(|slot| at(&normal, id, *slot)).collect()
            }
            Some(Per::MachineMode) => {
                slots().flat_map(|slot| [at(&normal, id, slot), at(&quiet, id, slot)]).collect()
            }
            _ => slots().map(|slot| at(&normal, id, slot)).collect(),
        };
        (id, Value::concat(&parts).expect("lists of one option have one type"))
    });
    settings.collect()
}

impl Part {
    fn new(
        libraries: &Libraries,
        kind: Kind,
        preset: &PresetKey,
        edits: &DynamicConfig,
        layout: Layout,
    ) -> Result<Self, ComposeError> {
        let chain = libraries.chain(kind, preset)?;
        let settings = assemble(&chain, kind, &layout);
        let Layout { places, installed } = layout;
        let edits = edits.clone();
        let mut part = Self { preset: preset.clone(), chain, places, installed, settings, edits };
        let changes = part.edits.iter().filter(|(id, _)| !DERIVED.contains(id));
        change(&mut part.settings, changes.map(|(id, value)| (id, value.clone())), &tools_of(&part.places))?;
        Ok(part)
    }

    /// The settings that a preset of the chain has here, in the same form as [`settings`](Self::settings) and without
    /// the edits: the preset itself as it is saved, or one that it builds on. What is installed is not in it.
    pub fn settings_of(&self, preset: &PresetKey) -> Option<DynamicConfig> {
        let layout = Layout { places: self.places.clone(), installed: self.installed.clone() };
        let chain = self.chain.up_to(preset)?;
        Some(assemble(&chain, self.kind(), &layout))
    }

    /// The facts for each slot, for saving the edits with [`OwnLibrary::save`](crate::OwnLibrary::save).
    pub fn facts(&self) -> Vec<Facts> {
        self.places.iter().map(|place| place.facts.clone()).collect()
    }

    pub fn kind(&self) -> Kind {
        self.chain.presets().next_back().map_or(Kind::Printer, |(_, preset)| preset.kind())
    }
}

/// The tool of each slot, counted from 0.
fn tools_of(places: &[Place]) -> Vec<usize> {
    let first = places.iter().map(|place| place.tool).min().unwrap_or(1);
    let is_one = places.iter().all(|place| place.tool == first);
    places.iter().map(|place| if is_one { 0 } else { place.tool as usize - 1 }).collect()
}

/// What is installed, where a change of the nozzle counts as another one: presets then have to go with that.
pub(crate) fn installed(printer: &PrinterInUse, project: &DynamicConfig) -> Installed {
    fn words(value: Option<&Value>) -> Option<Vec<String>> {
        let Value::Enums(list) = value? else { return None };
        list.iter().map(|value| Some(value.as_ref()?.name().to_owned())).collect()
    }
    let mut installed = printer.installed.clone();
    let [diameter, flow, material] = DERIVED;
    for changes in [&printer.edits, project] {
        if let Some(Value::Floats(list)) = changes.value(diameter)
            && let Some(list) = list.iter().copied().collect()
        {
            installed.nozzle = list;
        }
        installed.nozzle_flow = words(changes.value(flow)).unwrap_or(installed.nozzle_flow);
        installed.nozzle_material = words(changes.value(material)).unwrap_or(installed.nozzle_material);
    }
    installed
}

impl Libraries {
    /// The configuration for a setup.
    ///
    /// `defaults < process < filaments < printer < changes of the project`; no setting is of two kinds of presets.
    ///
    // Orca: PresetBundle.cpp::PresetBundle::full_fff_config
    pub fn compose(&self, setup: &Setup) -> Result<Composition, ComposeError> {
        let count = setup.filaments.len();
        if count == 0 {
            return Err(ComposeError::NoFilament);
        }
        if count > MAX_FILAMENTS {
            return Err(ComposeError::TooMany { what: "filaments", found: count });
        }
        let found = self.expect(Kind::Printer, &setup.printer.preset, None)?;
        let tools = self.tools(setup)?;
        let section = self.printer(found, &tools[0].facts)?;
        let layout = printer_layout(&tools);
        let (printer, process) = (&setup.printer, &setup.process);
        let printer = Part::new(self, Kind::Printer, &printer.preset, &printer.edits, layout.clone())?;
        let process = Part::new(self, Kind::Process, &process.preset, &process.edits, layout)?;
        let model = self.model_name(found, &section)?;
        let map = filament_map(&model, setup, tools.len());
        let filaments = setup.filaments.iter().zip(&map).map(|(filament, tool)| {
            let layout = filament_layout(&tools, *tool as usize - 1);
            Part::new(self, Kind::Filament, &filament.preset, &filament.edits, layout)
        });
        let filaments = filaments.collect::<Result<Vec<_>, _>>()?;

        let mut config = process.settings.clone();
        config.apply(&join_filaments(&filaments));
        config.apply(&printer.settings);
        describe_slots(&mut config, &tools, &printer.places, &filaments);
        apply_project(&mut config, setup, tools.len(), &map)?;
        let owners = filaments.iter().zip(0..).flat_map(|(part, i)| vec![i; part.places.len()]);
        let owners: Vec<usize> = owners.collect();
        let of_tools = tools_of(&printer.places);
        for kind in Kind::ALL {
            let changes = setup.project.iter().filter(|(id, _)| id.is_in(kind) && !DERIVED.contains(id));
            let slots = if kind == Kind::Filament { &owners } else { &of_tools };
            change(&mut config, changes.map(|(id, value)| (id, value.clone())), slots)?;
        }
        complete(&mut config, setup, &section, &tools, count);
        config.set(keys::BOOKKEEPING_PRINTER_MODEL, model.as_str().into());
        Ok(Composition { config, section, printer, process, filaments, project: setup.project.clone() })
    }

    /// What G-code and templates call the model of a printer. Orca's convention is the maker with the name of the model, and
    /// the slicer knows Bambu Lab's printers by that.
    fn model_name(&self, found: Found, section: &PrinterSection) -> Result<String, ChainError> {
        if let Some(model) = &section.model {
            return Ok(model.clone());
        }
        let line = self.ancestry(found)?;
        // Users name their printers as they like; the model is what those build on.
        let is_model = |one: &&Found| !one.key().is_of_user() && !one.entry().is_abstract;
        let name = &line.iter().find(is_model).unwrap_or(&found).entry().name;
        Ok(match &section.maker {
            Some(maker) if !name.starts_with(&**maker) => format!("{maker} {name}"),
            _ => name.to_string(),
        })
    }

    /// What the slots of the printer and the process are for, and those of each filament.
    pub(crate) fn places(&self, setup: &Setup) -> Result<(Vec<Place>, Vec<Vec<Place>>), ComposeError> {
        let found = self.expect(Kind::Printer, &setup.printer.preset, None)?;
        let tools = self.tools(setup)?;
        let model = self.model_name(found, &self.printer(found, &tools[0].facts)?)?;
        let map = filament_map(&model, setup, tools.len());
        let filaments = map.iter().map(|tool| filament_layout(&tools, *tool as usize - 1).places);
        Ok((printer_layout(&tools).places, filaments.collect()))
    }

    /// The tools of the printer, with what is installed in them.
    fn tools(&self, setup: &Setup) -> Result<Vec<Tool>, ComposeError> {
        let key = &setup.printer.preset;
        let found = self.expect(Kind::Printer, key, None)?;
        let installed = installed(&setup.printer, &setup.project);
        let Section::Printer(section) = self.summary(found)?.section else {
            unreachable!("only printers were looked for")
        };
        let listed = [&installed, &section.installed]
            .map(|parts| parts.nozzle.len().max(parts.nozzle_flow.len()).max(parts.nozzle_material.len()));
        let count = listed.into_iter().fold(section.tools.unwrap_or(1).max(1) as usize, usize::max);
        if count > MAX_FILAMENTS {
            return Err(ComposeError::TooMany { what: "tools", found: count });
        }
        let tool = |index: usize| {
            // A printer with one tool is asked for its first, so that a file can have conditions on tools in what printers
            // with one and with several have in common.
            let mut facts = self.facts_with(key, &installed, Some(index as u32 + 1))?;
            for changes in [&setup.printer.edits, &setup.project] {
                if let Some(value) = changes.value(keys::EXTRUDER_TYPE.id) {
                    facts.extruder = extruder_type(Some(value), index).or(facts.extruder);
                }
            }
            let known = self.printer(found, &facts)?.nozzle_flows;
            let mut flows: Vec<NozzleFlow> = Vec::new();
            for flow in known.iter().filter_map(|flow| word(flow)) {
                if flow != NozzleFlow::Hybrid && !flows.contains(&flow) {
                    flows.push(flow);
                }
            }
            let mounted = facts.nozzle_flow.as_deref().and_then(word);
            let mounted = mounted.unwrap_or(NozzleFlow::Standard);
            if mounted == NozzleFlow::Hybrid {
                // Presets know no mixed nozzles; the usual one stands in.
                let usual = *flows.first().unwrap_or(&NozzleFlow::Standard);
                facts.nozzle_flow = Some(EnumValue::new(usual).name().to_owned());
            } else if !flows.contains(&mounted) {
                flows.push(mounted);
            }
            if flows.is_empty() {
                flows.push(NozzleFlow::Standard);
            }
            let extruder = facts.extruder.as_deref().and_then(word).unwrap_or(ExtruderType::DirectDrive);
            Ok(Tool { facts, extruder, nozzle: mounted, flows })
        };
        (0..count).map(tool).collect()
    }
}

impl Tool {
    fn place(&self, flow: NozzleFlow) -> Place {
        let facts = self.facts.clone().with_nozzle_flow(EnumValue::new(flow).name());
        Place { tool: self.facts.tool.unwrap_or(1), nozzle_flow: flow, facts }
    }

    /// The position in `flows` of the nozzle that is installed.
    fn mounted(&self) -> usize {
        self.flows.iter().position(|flow| *flow == self.nozzle).unwrap_or(0)
    }

    fn variant(&self, flow: NozzleFlow) -> String {
        variant_name(self.extruder, flow).expect("mixed nozzles are left out")
    }
}

/// A slot for every nozzle that can be in each tool.
fn printer_layout(tools: &[Tool]) -> Layout {
    let mut layout = Layout { places: Vec::new(), installed: Vec::new() };
    for tool in tools {
        layout.installed.push(layout.places.len() + tool.mounted());
        layout.places.extend(tool.flows.iter().map(|flow| tool.place(*flow)));
    }
    layout
}

/// A slot for every kind of nozzle that the printer can have, as the slicer may move a filament to another tool. Where
/// several tools can have it, the one that the filament is at counts.
fn filament_layout(tools: &[Tool], own: usize) -> Layout {
    let own = &tools[own];
    let mut known = BTreeSet::new();
    let mut places = Vec::new();
    for tool in std::iter::once(own).chain(tools) {
        for flow in &tool.flows {
            if known.insert(tool.variant(*flow)) {
                places.push(tool.place(*flow));
            }
        }
    }
    Layout { places, installed: vec![own.mounted()] }
}

/// The tool that each filament is printed with, counted from 1.
///
/// Only Bambu Lab's printers can print a filament with any tool. Elsewhere it is the tool of the same number, whatever a
/// project says: the slicer does not ask it either.
fn filament_map(model: &str, setup: &Setup, tools: usize) -> Vec<i32> {
    let is_mapped = model.starts_with("Bambu Lab");
    let stated = setup.project.get(keys::PROJECT_FILAMENT_TO_EXTRUDER).unwrap_or_default();
    let tools = tools as i32;
    let tool = |filament: usize| {
        let tool = if is_mapped { stated.get(filament).copied().unwrap_or(1) } else { filament as i32 + 1 };
        if (1..=tools).contains(&tool) { tool } else { 1 }
    };
    (0..setup.filaments.len()).map(tool).collect()
}

/// The settings of all filaments, one after the other in each list.
fn join_filaments(filaments: &[Part]) -> DynamicConfig {
    let Some(first) = filaments.first() else { return DynamicConfig::new() };
    let mut joined = first.settings.clone();
    for id in first.settings.ids().filter(|id| is_by_slot(*id)) {
        let values = filaments.iter().filter_map(|part| part.settings.value(id));
        if let Some(value) = Value::concat(values) {
            joined.set_value(id, value).expect("the values are of this option");
        }
    }
    let configs: Vec<_> = filaments.iter().map(|part| &part.settings).collect();
    collect_drying_options(&mut joined, &configs, |_| false);
    joined
}

/// Fills in the options that say what the slots are, and what is installed.
fn describe_slots(config: &mut DynamicConfig, tools: &[Tool], places: &[Place], filaments: &[Part]) {
    let variant = |place: &Place| tools[place.tool as usize - 1].variant(place.nozzle_flow);
    for table in [Table::Printer, Table::Process] {
        let (ids, names) = table.keys();
        config.set(ids, places.iter().map(|place| place.tool as i32).collect());
        config.set(names, texts(places.iter().map(variant)));
    }
    let (ids, names) = Table::Filament.keys();
    let slots = || filaments.iter().zip(1..).flat_map(|(part, i)| part.places.iter().map(move |p| (i, p)));
    config.set(ids, slots().map(|(filament, _)| filament).collect());
    config.set(names, texts(slots().map(|(_, place)| variant(place))));
    let lists = tools.iter().map(|tool| {
        let names = tool.flows.iter().map(|flow| tool.variant(*flow));
        names.collect::<Vec<_>>().join(",")
    });
    config.set(keys::BOOKKEEPING_EXTRUDER_VARIANTS, texts(lists));

    let diameter = |tool: &Tool| tool.facts.nozzle.unwrap_or(keys::NOZZLE_DIAMETER.default_value().at(0));
    config.set(keys::NOZZLE_DIAMETER, tools.iter().map(diameter).collect());
    config.set(keys::NOZZLE_FLOW, tools.iter().map(|tool| tool.nozzle).collect());
    let unknown = keys::NOZZLE_MATERIAL.default_value().at(0);
    let material = |place: &Place| place.facts.nozzle_material.as_deref().and_then(word::<NozzleMaterial>);
    config
        .set(keys::NOZZLE_MATERIAL, places.iter().map(|place| material(place).unwrap_or(unknown)).collect());
}

/// Fills in the settings that only projects have.
///
// Orca: PresetBundle.cpp::PresetBundle::update_num_filaments
fn apply_project(
    config: &mut DynamicConfig,
    setup: &Setup,
    tools: usize,
    map: &[i32],
) -> Result<(), ComposeError> {
    /// Lists that say nothing about a printer with another number of tools.
    const WHOLE: [OptionId; 2] = [keys::EXTRUDER_AMS_COUNT.id, keys::NOZZLE_INVENTORY.id];
    let count = setup.filaments.len();
    let is_of_project = |id: &OptionId| {
        id.is_setting() && !Kind::ALL.iter().any(|kind| id.is_in(*kind)) && !DERIVED.contains(id)
    };
    for id in OptionId::all().filter(is_of_project) {
        let default = id.default_value();
        let value = setup.project.value(id).unwrap_or(default);
        let len = match id.def().per {
            Some(Per::Filament) => count,
            Some(Per::Extruder) if !WHOLE.contains(&id) => tools,
            _ => {
                config.set_value(id, value.clone())?;
                continue;
            }
        };
        // What was not stated for a filament is not that of the first.
        let known = value.list_len().unwrap_or(0);
        let picks = (0..len).map(|i| if i < known { Slot::This(i) } else { Slot::Other(0) });
        config.set_value(id, value.assemble(default, picks).unwrap_or_else(|| value.clone()))?;
    }
    config.set(keys::PROJECT_FILAMENT_TO_EXTRUDER, map.iter().copied().collect());
    let nozzles = setup.project.get(keys::PROJECT_FILAMENT_TO_NOZZLE).unwrap_or_default();
    config.set(
        keys::PROJECT_FILAMENT_TO_NOZZLE,
        (0..count).map(|i| nozzles.get(i).copied().unwrap_or(0)).collect(),
    );
    // The usual factor makes up for flushing into the objects and is only for the first nozzle.
    let factors = setup.project.get(keys::PROJECT_FLUSH_MULTIPLIER);
    let factors = factors.unwrap_or_else(|| keys::PROJECT_FLUSH_MULTIPLIER.default_value());
    let factor = |tool: usize| factors.get(tool).copied().unwrap_or(1.0);
    config.set(keys::PROJECT_FLUSH_MULTIPLIER, (0..tools).map(factor).collect());
    Ok(())
}

/// Settles what depends on other settings, once those are known.
fn complete(
    config: &mut DynamicConfig,
    setup: &Setup,
    section: &PrinterSection,
    tools: &[Tool],
    count: usize,
) {
    if !setup.project.contains(keys::BED_TYPE) {
        choose_plate(config, section);
    }
    let colors = config.get_or_default(keys::PROJECT_FILAMENT_COLORS);
    let many = setup.project.get(keys::PROJECT_FILAMENT_MULTI_COLORS).unwrap_or_default();
    let many = (0..count).map(|i| many.get(i).filter(|list| !list.is_empty()).unwrap_or(&colors[i]).clone());
    config.set(keys::PROJECT_FILAMENT_MULTI_COLORS, many.collect());

    // Loading and unloading each filament.
    let volumes = config.get_or_default(keys::PROJECT_FLUSH_LOAD_UNLOAD_VOLUMES);
    config.set(keys::PROJECT_FLUSH_LOAD_UNLOAD_VOLUMES, (0..count * 2).map(|i| volumes.at(i)).collect());
    let matrix = setup.project.get(keys::PROJECT_FLUSH_VOLUMES);
    if matrix.is_none_or(|matrix| matrix.len() != tools.len() * count * count) {
        config.set(keys::PROJECT_FLUSH_VOLUMES, flush_matrix(config));
    }
    clamp_filaments(config, count);
    settle(config);
}

/// Chooses the plate that the printer comes with, or else a smooth PEI plate.
///
// Orca: Preset.cpp::Preset::get_default_bed_type
fn choose_plate(config: &mut DynamicConfig, section: &PrinterSection) {
    use rslicer_config::enums::BedType;
    let name = config.get_or_default(keys::BED_DEFAULT_TYPE);
    // Old presets have a number. The first of the enum stands for no choice.
    let number = name.parse().ok().and_then(|number: usize| BedType::ALL.get(number).copied());
    let chosen = BedType::from_orca_name(&name).or(number).filter(|plate| *plate != BedType::Default);
    let plate = chosen.unwrap_or(BedType::HighTemp);
    let is_unsupported = |plate: &BedType| {
        let list = section.unsupported_plates.as_deref().unwrap_or_default();
        list.iter().any(|other| *other == EnumValue::new(*plate).name())
    };
    let supported = [plate].iter().chain(&BedType::ALL[1..]).copied().find(|plate| !is_unsupported(plate));
    config.set(keys::BED_TYPE, supported.unwrap_or(plate));
}

/// Resets features that are to be printed with filaments that do not exist.
fn clamp_filaments(config: &mut DynamicConfig, count: usize) {
    let count = count as i32;
    for key in
        [keys::FILAMENT_FOR_SUPPORT, keys::FILAMENT_FOR_SUPPORT_INTERFACE, keys::FILAMENT_FOR_PRIME_TOWER]
    {
        let filament = config.get_or_default(key);
        config.set(key, filament.clamp(0, count));
    }
    const FEATURES: [Key<i32>; 6] = [
        keys::FILAMENT_FOR_OUTER_WALL,
        keys::FILAMENT_FOR_INNER_WALL,
        keys::FILAMENT_FOR_SPARSE_INFILL,
        keys::FILAMENT_FOR_INTERNAL_SOLID_INFILL,
        keys::FILAMENT_FOR_TOP_SURFACE,
        keys::FILAMENT_FOR_BOTTOM_SURFACE,
    ];
    for key in FEATURES {
        if !(0..=count).contains(&config.get_or_default(key)) {
            config.set(key, 0);
        }
    }
}

/// Switches off what contradicts a spiral vase, and brings values into their usual form.
///
// Orca: PrintConfig.cpp::DynamicPrintConfig::normalize_fdm_1
fn settle(config: &mut DynamicConfig) {
    if config.get_or_default(keys::SPIRAL_VASE_ENABLED) {
        for key in [keys::RETRACTION_ON_LAYER_CHANGE.id, keys::FILAMENT_RETRACTION_ON_LAYER_CHANGE.id] {
            let len = config.value(key).and_then(Value::list_len).unwrap_or(1);
            let off = Value::Bools((0..len).map(|_| Some(false)).collect::<List<_>>());
            config.set_value(key, off).expect("both are lists of switches");
        }
        config.set(keys::WALL_LOOPS, 1);
        config.set(keys::WALL_ALTERNATE_EXTRA, false);
        config.set(keys::TOP_SHELL_LAYERS, 0);
        config.set(keys::SPARSE_INFILL_DENSITY, Percent(0.0));
    }
    /// One micrometre.
    const FINEST: f64 = 0.001;
    let resolution = config.get_or_default(keys::SLICING_RESOLUTION);
    config.set(keys::SLICING_RESOLUTION, resolution.max(FINEST));
    let nozzles = config.get_or_default(keys::NOZZLE_DIAMETER).len();
    if nozzles > 1 && config.get_or_default(keys::EXTRUDER_AMS_COUNT).is_empty() {
        // One filament changer with four slots for each nozzle, until somebody says what is there.
        config.set(keys::EXTRUDER_AMS_COUNT, (0..nozzles).map(|_| "1#0|4#1".into()).collect());
    }
    let format = config.get_or_default(keys::OUTPUT_THUMBNAIL_FORMAT);
    if let Ok(thumbnails) = parse_thumbnails(&config.get_or_default(keys::OUTPUT_THUMBNAILS), format) {
        config.set(keys::OUTPUT_THUMBNAILS, format_thumbnails(&thumbnails).into());
    }
}

impl Composition {
    /// Where the value of a setting comes from. `index` is the element for lists that have one for each tool,
    /// filament or slot, the filament for lists that each filament has whole, and is ignored for others. `None` if
    /// there is no such element, or the option is not a setting.
    pub fn trace(&self, id: OptionId, index: usize) -> Option<Trace<'_>> {
        let current = self.config.value(id).filter(|_| id.is_setting())?;
        let kind = if DERIVED.contains(&id) {
            Some(Kind::Printer)
        } else {
            Kind::ALL.into_iter().find(|kind| id.is_in(*kind))
        };
        let is_by_slot = if kind.is_none() || DERIVED.contains(&id) {
            matches!(id.def().per, Some(Per::Extruder | Per::ExtruderVariant | Per::Filament))
        } else {
            is_by_slot(id)
        };
        let index = if is_by_slot || kind == Some(Kind::Filament) { index } else { 0 };
        let element = |value: &Value, index: usize| {
            if is_by_slot { value.select([index]) } else { value.clone() }
        };
        let count = current.list_len().unwrap_or(1);
        if is_by_slot && index >= count {
            return None;
        }
        let default = kind.map_or_else(|| id.default_value().clone(), |kind| default_value(kind, id));
        let mut layers = vec![Layer { source: Source::Default, value: element(&default, 0) }];
        // What a change has for an element, if it says anything.
        let changed = |change: &Value, index: usize, count: usize, groups: &[usize]| {
            if !is_by_slot {
                return Some(change.clone());
            }
            let at = element_for(change.list_len()?, index, count, groups)?;
            (!is_left_out(id, change, at)).then(|| change.select([at]))
        };
        let located = kind.and_then(|kind| self.locate(kind, id, index));
        if kind.is_some() && located.is_none() {
            return None;
        }
        if let Some((part, slot, own, is_quiet)) = &located {
            let place = &part.places[*slot];
            let mut facts = place.facts.clone();
            facts.mode = is_quiet.then(|| "quiet".into());
            let traced = part.chain.trace(&facts).into_iter().find(|traced| traced.id == id);
            for origin in traced.into_iter().flat_map(|traced| traced.origins) {
                let value = value_at(Some(&origin.value), part.kind(), id, place.tool);
                layers.push(Layer { source: Source::Preset(origin), value });
            }
            let count = match id.def().per {
                Some(Per::MachineMode) => part.places.len() * 2,
                Some(Per::Extruder | Per::Filament) => part.installed.len(),
                _ => part.places.len(),
            };
            let groups = groups(id, count, &tools_of(&part.places));
            let edit = part.edits.value(id).filter(|_| !DERIVED.contains(&id));
            if let Some(value) = edit.and_then(|edit| changed(edit, *own, count, &groups)) {
                layers.push(Layer { source: Source::Edit, value });
            }
        }
        if let Some(change) = self.project.value(id).filter(|_| !DERIVED.contains(&id)) {
            let owners = self.filaments.iter().zip(0..).flat_map(|(part, i)| vec![i; part.places.len()]);
            let slots =
                if kind == Some(Kind::Filament) { owners.collect() } else { tools_of(&self.printer.places) };
            let value = match kind {
                Some(_) => changed(change, index, count, &groups(id, count, &slots)),
                None if is_by_slot => (Some(index) < change.list_len()).then(|| element(change, index)),
                None => Some(change.clone()),
            };
            layers.extend(value.map(|value| Layer { source: Source::Project, value }));
        }
        let value = match &located {
            Some((part, ..)) if !is_by_slot => {
                part.settings.value(id).filter(|_| kind == Some(Kind::Filament))
            }
            _ => None,
        };
        let value = element(value.unwrap_or(current), index);
        if layers.last().is_some_and(|last| last.value != value) {
            layers.push(Layer { source: Source::Computed, value });
        }
        let located = located.as_ref();
        let place = located.filter(|_| is_by_slot).map(|(part, slot, ..)| &part.places[*slot]);
        Some(Trace { preset: located.map(|(part, ..)| &part.preset), place, layers })
    }

    /// The part that an element of a setting is from, its slot there, its position in the setting of the part, and whether
    /// it is for the quiet mode.
    fn locate(&self, kind: Kind, id: OptionId, index: usize) -> Option<(&Part, usize, usize, bool)> {
        let per = id.def().per.filter(|_| is_by_slot(id) || DERIVED.contains(&id));
        let part = match kind {
            Kind::Printer => &self.printer,
            Kind::Process => &self.process,
            Kind::Filament => {
                let mut index = index;
                if per != Some(Per::FilamentVariant) {
                    let part = self.filaments.get(index)?;
                    return Some((part, part.installed[0], 0, false));
                }
                for part in &self.filaments {
                    if index < part.places.len() {
                        return Some((part, index, index, false));
                    }
                    index -= part.places.len();
                }
                return None;
            }
        };
        let (slot, is_quiet) = match per {
            None => (part.installed[0], false),
            Some(Per::Extruder | Per::Filament) => (*part.installed.get(index)?, false),
            Some(Per::MachineMode) => (index / 2, index % 2 == 1),
            Some(_) => (index, false),
        };
        (slot < part.places.len()).then_some((part, slot, index, is_quiet))
    }
}

/// See [`element_for`].
fn groups(id: OptionId, count: usize, slots: &[usize]) -> Vec<usize> {
    match id.def().per {
        Some(Per::Extruder | Per::Filament) => (0..count).collect(),
        _ => slots.to_vec(),
    }
}
