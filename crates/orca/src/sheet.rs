//! The settings of Orca's presets, read for one nozzle at a time.
//!
//! Orca keeps lists by position. What an element is for is in other lists of the same preset, or in those of its printer. Our
//! presets have one value and tables for where it differs, and changes of a setup have the slots of
//! [`Part::places`](rslicer_presets::Part::places). This goes from Orca's lists to both.

use std::sync::Arc;

use rslicer_config::enums::{ExtruderType, NozzleVolumeType};
use rslicer_config::file_value::{Holds, decode_value, encode};
use rslicer_config::variants::{Table, is_filament_override, nozzle_type_of, variant_name};
use rslicer_config::{ConfigEnum, DynamicConfig, EnumValue, List, Lookup, OptionId, Per, Value, keys};
use rslicer_presets::{Chain, Conditions, Facts, Kind, Part, Stated, When};

/// Settings that say what is installed in a printer. Files of ours do not state them.
pub(crate) const INSTALLED: [OptionId; 3] =
    [keys::NOZZLE_DIAMETER.id, keys::NOZZLE_VOLUME_TYPE.id, keys::NOZZLE_TYPE.id];

/// A nozzle in a tool: what an element of a list can be for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spot {
    /// Counted from 1.
    pub tool: u32,
    pub extruder: ExtruderType,
    pub flow: NozzleVolumeType,
}

impl Spot {
    const USUAL: Self =
        Self { tool: 1, extruder: ExtruderType::DirectDrive, flow: NozzleVolumeType::Standard };

    pub fn of(facts: &Facts) -> Self {
        Self {
            tool: facts.tool.unwrap_or(1).max(1),
            extruder: facts.extruder.as_deref().and_then(word).unwrap_or(ExtruderType::DirectDrive),
            flow: facts.nozzle_flow.as_deref().and_then(word).unwrap_or(NozzleVolumeType::Standard),
        }
    }

    /// `Direct Drive High Flow`
    fn parse(variant: &str, tool: u32) -> Option<Self> {
        let flow = nozzle_type_of(variant)?;
        let is_bowden = variant.trim().starts_with(ExtruderType::Bowden.name());
        let extruder = if is_bowden { ExtruderType::Bowden } else { ExtruderType::DirectDrive };
        Some(Self { tool, extruder, flow })
    }

    fn has_nozzle_of(&self, other: &Self) -> bool {
        (self.extruder, self.flow) == (other.extruder, other.flow)
    }

    /// What is known of it, for asking a preset that is not looked at for a certain printer.
    fn facts(&self) -> Facts {
        Facts::default()
            .with_tool(self.tool)
            .with_extruder(canonical(self.extruder))
            .with_nozzle_flow(canonical(self.flow))
    }
}

pub(crate) fn word<E: ConfigEnum>(word: &str) -> Option<E> {
    EnumValue::from_canonical(E::INFO, word)?.get()
}

pub(crate) fn canonical<E: ConfigEnum>(value: E) -> &'static str {
    EnumValue::new(value).canonical()
}

/// A config of Orca with what the elements of its lists are for.
#[derive(Clone, Debug)]
struct Layer {
    config: DynamicConfig,
    /// What the slots of the lists by nozzle are for. A single one, or none at all, is for everything.
    slots: Vec<Spot>,
}

/// A preset of Orca, with those of the same origin that it inherits from. Settings that none of them states are those of
/// whatever they build on.
#[derive(Clone, Debug)]
pub(crate) struct Sheet {
    pub kind: Kind,
    /// The preset itself first.
    layers: Vec<Layer>,
    /// Whether it says all there is to say, so that nothing is left to what it builds on.
    is_whole: bool,
    /// Whether a single slot is for all tools.
    is_even: bool,
}

/// Whether a setting has one element for each of something, instead of being a value or a list as a whole.
fn is_by_slot(id: OptionId) -> bool {
    id.def().is_list && id.def().holds() != Holds::List
}

/// What a setting is if no preset says anything, for one slot.
fn default_value(kind: Kind, id: OptionId) -> Value {
    let default = id.default_value();
    if kind == Kind::Filament && is_filament_override(id) {
        default.select([0]).with_nil(|_| true)
    } else if is_by_slot(id) {
        default.select([0])
    } else {
        default.clone()
    }
}

/// The value for a tool out of what presets resolve to.
fn value_at(config: Option<&DynamicConfig>, kind: Kind, id: OptionId, tool: u32) -> Value {
    let value = config
        .and_then(|config| config.value(id))
        .filter(|value| value.list_len() != Some(0) || !is_by_slot(id));
    match value {
        Some(value) if id.def().holds() == Holds::PerTool => value.select([tool as usize - 1]),
        Some(value) => value.clone(),
        None => default_value(kind, id),
    }
}

/// All settings of a preset as Orca has them: lists with an element for each of the slots that `facts` are for.
pub(crate) fn lists(chain: &Chain, kind: Kind, facts: &[Facts]) -> DynamicConfig {
    let quiet: Vec<Facts> = facts.iter().map(|facts| facts.clone().with_mode("quiet")).collect();
    let (normal, quiet) = (chain.resolve_each(facts), chain.resolve_each(&quiet));
    let mut tools: Vec<usize> = Vec::new();
    for (index, spot) in facts.iter().map(Spot::of).enumerate() {
        if !tools.iter().any(|known| Spot::of(&facts[*known]).tool == spot.tool) {
            tools.push(index);
        }
    }
    let at = |configs: &[Arc<DynamicConfig>], id: OptionId, slot: usize| {
        value_at(configs.get(slot).map(|config| &**config), kind, id, Spot::of(&facts[slot]).tool)
    };
    let mut out = DynamicConfig::new();
    for id in kind.settings() {
        let all: Vec<Value> = match id.def().per {
            _ if facts.is_empty() => vec![default_value(kind, id)],
            _ if !is_by_slot(id) => vec![at(&normal, id, 0)],
            Some(Per::Filament) | None => vec![at(&normal, id, 0)],
            Some(Per::Extruder) => tools.iter().map(|slot| at(&normal, id, *slot)).collect(),
            Some(Per::MachineMode) => {
                (0..facts.len()).flat_map(|slot| [at(&normal, id, slot), at(&quiet, id, slot)]).collect()
            }
            Some(_) => (0..facts.len()).map(|slot| at(&normal, id, slot)).collect(),
        };
        let value = if is_by_slot(id) { Value::concat(&all) } else { all.into_iter().next() };
        if let Some(value) = value {
            _ = out.set_value(id, value);
        }
    }
    let (ids, names) = table(kind).keys();
    let spots = || facts.iter().map(Spot::of);
    if kind != Kind::Filament {
        out.set(ids, spots().map(|spot| spot.tool as i32).collect());
    }
    let name = |spot: Spot| variant_name(spot.extruder, spot.flow).unwrap_or_default().into();
    out.set(names, spots().map(name).collect());
    out
}

/// The value as a file of ours gives it back: some texts hold numbers, which have several spellings.
pub(crate) fn tidied(id: OptionId, value: Value) -> Value {
    let Ok(written) = encode(id, &value) else { return value };
    decode_value(id, &written).unwrap_or_else(|error| {
        tracing::error!(%error, "a value cannot be written to files");
        value
    })
}

pub(crate) fn table(kind: Kind) -> Table {
    match kind {
        Kind::Printer => Table::Printer,
        Kind::Filament => Table::Filament,
        Kind::Process => Table::Process,
    }
}

impl Layer {
    /// `usual` are the nozzles of the printer, for lists that do not say themselves what they are for.
    fn new(kind: Kind, config: DynamicConfig, usual: &[Spot]) -> Self {
        let (ids, names) = table(kind).keys();
        let ids: List<i32> = config.get(ids).unwrap_or_default();
        let names: List<Arc<str>> = config.get(names).unwrap_or_default();
        let slots = if names.is_empty() {
            usual.to_vec()
        } else {
            let tool = |index: usize| match kind {
                // The numbers are those of the filaments in a project.
                Kind::Filament => 1,
                // Presets that do not list every tool are read by the position in the printer's own table.
                _ if ids.len() >= names.len() && names.len() > 1 => ids[index].max(1) as u32,
                _ => usual.get(index).map_or(1, |spot| spot.tool),
            };
            let spot = |(index, name): (usize, &Arc<str>)| {
                Spot::parse(name, tool(index)).unwrap_or(Spot { tool: tool(index), ..Spot::USUAL })
            };
            names.iter().enumerate().map(spot).collect()
        };
        Self { config, slots }
    }

    /// The slot that a nozzle reads. `None` if the preset leaves it to what it inherits from, which is not possible for one that
    /// `is_whole`.
    ///
    // Orca: PrintConfig.cpp::find_variant_index, DynamicPrintConfig::update_diff_values_to_child_config
    fn slot(&self, kind: Kind, spot: Spot, is_whole: bool) -> Option<usize> {
        if kind == Kind::Filament {
            return Some(self.slots.iter().position(|one| one.has_nozzle_of(&spot)).unwrap_or(0));
        }
        if self.slots.is_empty() {
            // Lists that do not say what they are for are from before there were printers with several nozzles.
            return (is_whole || spot.tool == 1).then_some(0);
        }
        let of_tool = |one: &Spot| one.tool == spot.tool;
        let exact = self.slots.iter().position(|one| of_tool(one) && one.has_nozzle_of(&spot));
        let slot = exact.or_else(|| self.slots.iter().position(of_tool));
        if is_whole { slot.or(Some(0)) } else { slot }
    }

    fn value(&self, kind: Kind, id: OptionId, spot: Spot, is_quiet: bool, is_whole: bool) -> Option<Value> {
        let value = self.config.value(id)?;
        if !is_by_slot(id) {
            return Some(value.clone());
        }
        let len = value.list_len().filter(|len| *len > 0)?;
        let (index, group) = match id.def().per {
            Some(Per::Filament) | None => (0, 1),
            Some(Per::Extruder) => (spot.tool as usize - 1, 1),
            Some(Per::MachineMode) => (self.slot(kind, spot, is_whole)? * 2 + usize::from(is_quiet), 2),
            Some(_) => (self.slot(kind, spot, is_whole)?, 1),
        };
        let index = if index < len { index } else { index % group };
        // `nil` stands for what it inherits, except where filaments leave a setting to the printer again.
        let is_stated = is_filament_override(id) || !value.is_nil_at(index);
        is_stated.then(|| value.select([index]))
    }
}

/// What a preset builds on: a preset of ours, or nothing, for the nozzles that it is for.
pub(crate) struct Base<'a> {
    pub chain: Option<&'a Chain>,
    /// Empty if it is for all printers, or for none that is known.
    pub places: Vec<Facts>,
}

impl Sheet {
    /// `configs` are those of the preset itself and of others that it inherits from. `places` are the nozzles that it is for.
    pub fn new(kind: Kind, configs: impl IntoIterator<Item = DynamicConfig>, places: &[Facts]) -> Self {
        let layers = configs.into_iter().map(|config| Layer::new(kind, config, &[])).collect();
        // Processes tell tools apart only for printers whose tools have different nozzles. For others Orca widens their lists.
        //
        // Orca: PrintConfig.cpp::ensure_process_variant_columns
        let mut spots = places.iter().map(Spot::of);
        let first = spots.next();
        let is_even =
            kind == Kind::Process && spots.all(|spot| first.is_some_and(|first| first.has_nozzle_of(&spot)));
        Self { kind, layers, is_whole: false, is_even }
    }

    /// One that inherits nothing, or has it all. `usual` are the nozzles of the printer, for lists that do not say themselves
    /// what they are for.
    pub fn whole(kind: Kind, configs: impl IntoIterator<Item = DynamicConfig>, usual: &[Spot]) -> Self {
        Self {
            kind,
            is_whole: true,
            is_even: true,
            layers: configs.into_iter().map(|config| Layer::new(kind, config, usual)).collect(),
        }
    }

    /// The value for a nozzle, with one element if the setting is a list with one for each of something. `None` if nothing is
    /// stated.
    pub fn value(&self, id: OptionId, spot: Spot, is_quiet: bool) -> Option<Value> {
        let find = |is_whole| {
            let is_all = |layer: &Layer| is_whole || self.is_even && layer.slots.len() <= 1;
            self.layers.iter().find_map(|layer| layer.value(self.kind, id, spot, is_quiet, is_all(layer)))
        };
        let value = find(false).or_else(|| find(true).filter(|_| self.is_whole))?;
        Some(tidied(id, value))
    }

    /// The nozzles that the lists tell apart, and those that the preset is for.
    fn spots(&self, places: &[Facts]) -> Vec<Spot> {
        let mut spots: Vec<Spot> = Vec::new();
        let tool = |spot: Spot| if self.kind == Kind::Filament { Spot { tool: 1, ..spot } } else { spot };
        let places = places.iter().map(|facts| tool(Spot::of(facts)));
        for spot in self.layers.iter().flat_map(|layer| layer.slots.iter().copied()).chain(places) {
            if !spots.contains(&spot) {
                spots.push(spot);
            }
        }
        if spots.is_empty() {
            spots.push(Spot::USUAL);
        }
        spots
    }

    fn stated(&self) -> Vec<OptionId> {
        let is_stated = |id: &OptionId| self.layers.iter().any(|layer| layer.config.contains(*id));
        let is_kept = |id: &OptionId| self.kind != Kind::Printer || !INSTALLED.contains(id);
        self.kind.settings().filter(is_stated).filter(is_kept).collect()
    }

    /// Lists with more values than there are nozzles to tell them apart.
    pub fn misfits(&self) -> Vec<OptionId> {
        let mut ids = Vec::new();
        for layer in &self.layers {
            let slots = layer.slots.len().max(1);
            let is_misfit = |(id, value): &(OptionId, &Value)| {
                let group = match id.def().per {
                    Some(Per::MachineMode) => 2,
                    Some(Per::Extruder) | None => return false,
                    _ => 1,
                };
                let len = value.list_len().filter(|_| is_by_slot(*id) && id.is_in(self.kind)).unwrap_or(0);
                len > slots * group
                    && (group..len).any(|index| value.select([index]) != value.select([index % group]))
            };
            ids.extend(layer.config.iter().filter(is_misfit).map(|(id, _)| id));
        }
        ids
    }

    /// What a file has to state so that a preset does the same on top of its base: what holds everywhere, and tables for
    /// nozzles that differ. Settings of which `is_wanted` is false are left out.
    pub fn state(&self, base: &Base, is_wanted: impl Fn(OptionId) -> bool) -> (Vec<Stated>, Vec<When>) {
        let spots = self.spots(&base.places);
        let has_modes = |id: OptionId| id.def().per == Some(Per::MachineMode);
        let places = if base.places.is_empty() {
            spots.iter().map(Spot::facts).collect()
        } else {
            base.places.clone()
        };
        let quiet: Vec<Facts> = places.iter().map(|facts| facts.clone().with_mode("quiet")).collect();
        let resolve = |facts: &[Facts]| base.chain.map(|chain| chain.resolve_each(facts)).unwrap_or_default();
        let known = [resolve(&places), resolve(&quiet)];
        let has_tables = |id: OptionId| {
            let presets = base.chain.into_iter().flat_map(Chain::presets);
            presets
                .flat_map(|(_, preset)| &preset.when)
                .any(|when| when.settings.iter().any(|one| one.id == id))
        };
        let of_base = |id: OptionId, place: usize, is_quiet: bool| -> Value {
            let config = known[usize::from(is_quiet)].get(place);
            value_at(config.map(|config| &**config), self.kind, id, Spot::of(&places[place]).tool)
        };

        let mut settings = Vec::new();
        let mut when: Vec<When> = Vec::new();
        for id in self.stated().into_iter().filter(|id| is_wanted(*id)) {
            let modes: &[bool] = if has_modes(id) { &[false, true] } else { &[false] };
            // Without a printer to compare it on, it may matter on one where a table of the base holds.
            let matters = base.places.is_empty() && has_tables(id)
                || (0..places.len()).any(|place| {
                    let spot = Spot::of(&places[place]);
                    modes.iter().any(|is_quiet| {
                        let own = self.value(id, spot, *is_quiet);
                        own.is_some_and(|own| !own.is_close(&tidied(id, of_base(id, place, *is_quiet))))
                    })
                });
            if !matters {
                continue;
            }
            if id.def().holds() == Holds::PerTool {
                settings.extend(self.list(id).map(|value| Stated { id, value, line: 0 }));
                continue;
            }
            let cases: Vec<Case> = (spots.iter())
                .flat_map(|spot| modes.iter().map(|is_quiet| (*spot, *is_quiet)))
                .map(|(spot, is_quiet)| Case { spot, is_quiet, value: self.value(id, spot, is_quiet) })
                .collect();
            // Nozzles that no list knows read the first slot, so that is what holds everywhere, unless some are left to the
            // base.
            let general = cases[0].value.as_ref().filter(|_| cases.iter().all(|case| case.value.is_some()));
            if let Some(value) = general {
                settings.push(Stated { id, value: value.clone(), line: 0 });
            }
            let mut left: Vec<usize> = (0..cases.len())
                .filter(|index| cases[*index].value.is_some() && cases[*index].value.as_ref() != general)
                .collect();
            while let Some(index) = left.first().copied() {
                let (conditions, met) = tell_apart(self.kind, &cases, index);
                left.retain(|one| !met.contains(one));
                let value = cases[index].value.clone().expect("the others are left out");
                let stated = Stated { id, value, line: 0 };
                match when.iter_mut().find(|when| when.conditions == conditions) {
                    Some(when) => when.settings.push(stated),
                    None => when.push(When { conditions, settings: vec![stated], ..When::default() }),
                }
            }
        }
        (settings, when)
    }

    /// The value of a setting that has one for each tool: as few as say everything.
    fn list(&self, id: OptionId) -> Option<Value> {
        let value = self.layers.iter().find_map(|layer| layer.config.value(id))?;
        let len = value.list_len().filter(|len| *len > 0)?;
        let first = value.select([0]);
        let is_one = (1..len).all(|index| value.select([index]) == first);
        let value = if is_one { first } else { value.clone() };
        (!value.has_nil()).then(|| tidied(id, value))
    }

    /// The changes that make a part of a composition say the same: a value for each of its slots. Settings of which `is_wanted`
    /// is false are left out, and with `is_mounted_only` the slots of nozzles that are not mounted.
    pub fn edits(
        &self,
        part: &Part,
        is_mounted_only: bool,
        is_wanted: impl Fn(OptionId) -> bool,
    ) -> DynamicConfig {
        let mut edits = DynamicConfig::new();
        let spot = |place: usize| Spot::of(&part.places[place].facts);
        for id in self.stated().into_iter().filter(|id| is_wanted(*id)) {
            let Some(here) = part.settings.value(id) else { continue };
            let count = here.list_len().filter(|_| is_by_slot(id)).unwrap_or(1);
            let element = |index: usize| {
                let (place, is_quiet) = match id.def().per {
                    _ if !is_by_slot(id) => (part.installed[0], false),
                    Some(Per::Extruder | Per::Filament) => (*part.installed.get(index)?, false),
                    Some(Per::MachineMode) => (index / 2, index % 2 == 1),
                    _ => (index, false),
                };
                if !is_mounted_only || part.installed.contains(&place) {
                    self.value(id, spot(place), is_quiet)
                } else {
                    None
                }
            };
            let own: Vec<Value> = (0..count)
                .map(|index| {
                    let here = || if is_by_slot(id) { here.select([index]) } else { here.clone() };
                    element(index).unwrap_or_else(here)
                })
                .collect();
            let value = if is_by_slot(id) { Value::concat(&own) } else { own.into_iter().next() };
            let Some(value) = value.filter(|value| !value.is_close(&tidied(id, here.clone()))) else {
                continue;
            };
            _ = edits.set_value(id, value);
        }
        edits
    }
}

/// What a preset says about a setting for one nozzle and mode.
struct Case {
    spot: Spot,
    is_quiet: bool,
    value: Option<Value>,
}

/// The fewest conditions that hold for a case, and for no other that has another value. Also returns for which they hold.
fn tell_apart(kind: Kind, cases: &[Case], index: usize) -> (Conditions, Vec<usize>) {
    const MODE: u8 = 0;
    const TOOL: u8 = 1;
    const FLOW: u8 = 2;
    const EXTRUDER: u8 = 3;
    // Filaments can go to any tool, and it is the nozzle that matters.
    let parts: &[u8] = match kind {
        Kind::Printer => &[MODE, TOOL, FLOW, EXTRUDER],
        Kind::Process => &[MODE, FLOW, EXTRUDER, TOOL],
        Kind::Filament => &[FLOW, EXTRUDER],
    };
    let own = &cases[index];
    let is_same = |part: u8, other: &Case| match part {
        MODE => own.is_quiet == other.is_quiet,
        TOOL => own.spot.tool == other.spot.tool,
        FLOW => own.spot.flow == other.spot.flow,
        _ => own.spot.extruder == other.spot.extruder,
    };
    let mut best: Option<(u32, Vec<usize>, u32)> = None;
    for set in 1u32..1 << parts.len() {
        let chosen =
            || parts.iter().enumerate().filter(|(bit, _)| set & (1 << bit) != 0).map(|(_, part)| *part);
        let met: Vec<usize> =
            (0..cases.len()).filter(|other| chosen().all(|part| is_same(part, &cases[*other]))).collect();
        let is_apart = met.iter().all(|other| cases[*other].value == own.value);
        let is_better = |(size, others, _): &(u32, Vec<usize>, u32)| {
            (set.count_ones(), std::cmp::Reverse(met.len())) < (*size, std::cmp::Reverse(others.len()))
        };
        if is_apart && best.as_ref().is_none_or(is_better) {
            best = Some((set.count_ones(), met, set));
        }
    }
    // Two slots for the same nozzle cannot be told apart, but the first one of them is always read.
    let (_, met, set) = best.unwrap_or((0, vec![index], (1 << parts.len()) - 1));
    let mut conditions = Conditions::default();
    for (_, part) in parts.iter().enumerate().filter(|(bit, _)| set & (1 << bit) != 0) {
        match *part {
            MODE => conditions.mode = vec![if own.is_quiet { "quiet" } else { "normal" }.into()],
            TOOL => conditions.tool = vec![own.spot.tool],
            FLOW => conditions.nozzle_flow = vec![canonical(own.spot.flow).into()],
            _ => conditions.extruder = vec![canonical(own.spot.extruder).into()],
        }
    }
    (conditions, met)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(settings: &[(&str, &str)]) -> DynamicConfig {
        let mut config = DynamicConfig::new();
        for (key, value) in settings {
            config.set_text(OptionId::from_key(key).unwrap(), value).unwrap();
        }
        config
    }

    fn say(kind: Kind, configs: &[&[(&str, &str)]]) -> (Vec<String>, Vec<(Conditions, Vec<String>)>) {
        let sheet = Sheet::new(kind, configs.iter().map(|one| config(one)), &[]);
        let (settings, when) = sheet.state(&Base { chain: None, places: Vec::new() }, |_| true);
        let text = |one: &Stated| format!("{} = {}", one.id.name(), encode(one.id, &one.value).unwrap());
        let list = |list: &[Stated]| list.iter().map(text).collect::<Vec<_>>();
        (list(&settings), when.iter().map(|when| (when.conditions.clone(), list(&when.settings))).collect())
    }

    #[test]
    fn lists_become_values_and_tables() {
        let two = ("filament_extruder_variant", "Direct Drive Standard;Direct Drive High Flow");
        let (settings, when) =
            say(Kind::Filament, &[&[two, ("nozzle_temperature", "215,230"), ("filament_density", "1.3")]]);
        assert_eq!(settings.len(), 2, "{settings:?}");
        assert!(settings.iter().any(|one| one.ends_with(" = 215")));
        let high = Conditions { nozzle_flow: vec!["high".into()], ..Conditions::default() };
        assert_eq!((when.len(), &when[0].0), (1, &high));
        assert!(when[0].1[0].ends_with(" = 230"));
        // The same everywhere, and like the default.
        let (settings, when) =
            say(Kind::Filament, &[&[two, ("nozzle_temperature", "215,215"), ("filament_density", "0")]]);
        assert_eq!((settings.len(), when.len()), (1, 0));
    }

    #[test]
    fn slots_without_a_value_are_left_to_the_base() {
        let two = [
            ("print_extruder_id", "1,1"),
            ("print_extruder_variant", "Direct Drive Standard;Direct Drive High Flow"),
            ("outer_wall_speed", "nil,230"),
        ];
        let (settings, when) = say(Kind::Process, &[&two]);
        assert_eq!((settings.len(), when.len()), (0, 1));
        // The parent from the same place has one for it.
        let (settings, when) = say(Kind::Process, &[&two, &[("outer_wall_speed", "210")]]);
        assert_eq!((settings.len(), when.len()), (1, 1));
        assert!(settings[0].ends_with(" = 210"));
    }

    #[test]
    fn printers_tell_modes_and_tools_apart() {
        let (settings, when) =
            say(Kind::Printer, &[&[("machine_max_speed_x", "500,200"), ("retraction_length", "0.7")]]);
        assert_eq!(settings.len(), 2);
        assert_eq!(when.len(), 1);
        assert_eq!(when[0].0.mode, ["quiet"]);
        let tools = [
            ("printer_extruder_id", "1,2"),
            ("printer_extruder_variant", "Direct Drive Standard;Direct Drive Standard"),
            ("retraction_length", "0.7,1.4"),
            ("extruder_offset", "0x0,20x0"),
        ];
        let (settings, when) = say(Kind::Printer, &[&tools]);
        assert_eq!(settings.len(), 2, "{settings:?}");
        assert_eq!((when.len(), &*when[0].0.tool), (1, &[2][..]));
    }
}
