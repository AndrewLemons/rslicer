//! Settings that differ between nozzle variants.
//!
//! A printer, process or filament can hold one value per *variant*: an extruder type with a nozzle type, such as
//! `Direct Drive High Flow`. Three pairs of options say what each slot of such a list belongs to ([`Table`]), and
//! [`OptionDef::per`](crate::OptionDef::per) says which table a list follows.
//!
//! Presets carry every variant they support. Before slicing, [`expand_to_extruders`] and [`select_filament_variants`]
//! pick the variants of the nozzles that are mounted, after which slot `i` of a list belongs to extruder or filament
//! `i`. Only printers that mix nozzle types within an extruder have more slots than that.

use std::collections::BTreeMap;
use std::sync::Arc;

use rslicer_compat::parse_i64_prefix;

use crate::dynamic::{DynamicConfig, Lookup};
use crate::enums::{ExtruderType, NozzleFlow};
use crate::keys;
use crate::option::{Key, OptionId, Per, Presets};
use crate::value::{ConfigEnum, List, Source, Value};

/// The name of a variant. Nozzles of mixed types have none.
///
/// Orca: PrintConfig.cpp::get_extruder_variant_string
pub fn variant_name(extruder: ExtruderType, nozzle: NozzleFlow) -> Option<String> {
    (nozzle != NozzleFlow::Hybrid).then(|| format!("{} {}", extruder.orca_name(), nozzle.orca_name()))
}

/// The nozzle type in the name of a variant.
///
/// Orca: PrintConfig.cpp::convert_to_nvt_type
pub fn nozzle_type_of(variant: &str) -> Option<NozzleFlow> {
    let variant = variant.trim();
    ExtruderType::ALL
        .iter()
        .filter_map(|extruder| variant.strip_prefix(extruder.orca_name()))
        .find_map(|rest| NozzleFlow::from_orca_name(rest.trim()))
        .filter(|nozzle| *nozzle != NozzleFlow::Hybrid)
}

/// A pair of options that describe the slots of other options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    Printer,
    Process,
    Filament,
}

impl Table {
    /// The options that hold the ids and the variants of the slots.
    pub fn keys(self) -> (Key<List<i32>>, Key<List<Arc<str>>>) {
        match self {
            Self::Printer => {
                (keys::BOOKKEEPING_PRINTER_VARIANT_EXTRUDERS, keys::BOOKKEEPING_PRINTER_VARIANTS)
            }
            Self::Process => {
                (keys::BOOKKEEPING_PROCESS_VARIANT_EXTRUDERS, keys::BOOKKEEPING_PROCESS_VARIANTS)
            }
            Self::Filament => (keys::BOOKKEEPING_FILAMENT_INDICES, keys::BOOKKEEPING_FILAMENT_VARIANTS),
        }
    }

    /// The table an option's list follows, and how many elements the list has for each slot of the table.
    pub fn of(id: OptionId) -> Option<(Self, usize)> {
        match id.def().per? {
            Per::ExtruderVariant => Some((Self::Printer, 1)),
            Per::MachineMode => Some((Self::Printer, 2)),
            Per::ProcessVariant => Some((Self::Process, 1)),
            Per::FilamentVariant => Some((Self::Filament, 1)),
            Per::Extruder | Per::Filament => None,
        }
    }

    /// The options of a config that follow this table, except the table itself.
    fn options(self, config: &DynamicConfig) -> Vec<(OptionId, usize)> {
        let (ids, names) = self.keys();
        config
            .ids()
            .filter(|id| *id != ids.id && *id != names.id)
            .filter_map(|id| {
                Table::of(id).filter(|(table, _)| *table == self).map(|(_, stride)| (id, stride))
            })
            .collect()
    }
}

/// The slots of a [`Table`]: which extruder or filament, counted from one, and which variant.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Columns {
    pub ids: List<i32>,
    pub names: List<Arc<str>>,
}

impl Columns {
    pub fn of(config: &impl Lookup, table: Table) -> Self {
        let (ids, names) = table.keys();
        Self { ids: config.get(ids).unwrap_or_default(), names: config.get(names).unwrap_or_default() }
    }

    /// One slot for each variant that each extruder supports.
    fn from_extruders(variants: &[Arc<str>]) -> Self {
        let slots =
            variants.iter().zip(1..).flat_map(|(list, id)| split_variants(list).map(move |name| (id, name)));
        let (ids, names): (Vec<_>, Vec<_>) = slots.map(|(id, name)| (id, Arc::from(name))).unzip();
        Self { ids: ids.into(), names: names.into() }
    }

    /// The columns of a printer or process. Those made for one extruder and used with several are widened: only the
    /// presets of a few vendors list every extruder.
    ///
    /// Orca: PrintConfig.cpp::ensure_process_variant_columns, DynamicPrintConfig::get_index_for_extruder
    fn for_printer(config: &impl Lookup, table: Table, printer: &impl Lookup) -> Self {
        let own = Self::of(config, table);
        if own.names.len() > 1 && own.ids.len() >= own.names.len() {
            return own;
        }
        let supported =
            Self::from_extruders(&printer.get(keys::BOOKKEEPING_EXTRUDER_VARIANTS).unwrap_or_default());
        match own.names.len() {
            0 | 1 if supported.len() > 1 => supported,
            0 | 1 => own,
            n => Self {
                ids: (0..n).map(|i| supported.ids.get(i).copied().unwrap_or(0)).collect(),
                names: own.names,
            },
        }
    }

    pub fn len(&self) -> usize {
        if self.names.is_empty() { self.ids.len() } else { self.names.len() }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether ids and names describe the same slots.
    fn is_consistent(&self) -> bool {
        self.ids.is_empty() || self.names.is_empty() || self.ids.len() == self.names.len()
    }

    fn has_id(&self, index: usize, id: Option<i32>) -> bool {
        id.is_none_or(|id| self.ids.is_empty() || self.ids.get(index) == Some(&id))
    }

    /// The slot of exactly this variant. Without an `id`, or when the table has no ids, any extruder will do.
    pub fn exact(&self, id: Option<i32>, name: &str) -> Option<usize> {
        (0..self.names.len()).find(|i| *self.names[*i] == *name && self.has_id(*i, id))
    }

    /// The slot of this variant, or else the first one with the same `id`, which is usually the standard nozzle.
    ///
    /// Orca: PrintConfig.cpp::find_variant_index
    pub fn find(&self, id: Option<i32>, name: &str) -> Option<usize> {
        self.exact(id, name).or_else(|| (0..self.len()).find(|i| self.has_id(*i, id)))
    }

    /// For each slot, the one of `source` that suits it best. A table without slots has a single, anonymous one.
    ///
    /// Orca: PrintConfig.cpp::map_variant_indices
    pub fn map_from(&self, source: &Columns) -> Vec<Option<usize>> {
        (0..self.len())
            .map(|i| {
                if source.is_empty() {
                    return Some(0);
                }
                let name = self.names.get(i).map_or("", |name| name);
                match self.ids.get(i) {
                    None if !self.ids.is_empty() => None,
                    id => source.find(id.copied(), name),
                }
            })
            .collect()
    }

    /// As [`map_from`](Self::map_from) for presets that inherit from each other. Damaged tables match nowhere, and the
    /// value of a preset without a table belongs to the first extruder only.
    fn map_relative(&self, source: &Columns) -> Vec<Option<usize>> {
        if source.names.is_empty() {
            let first = self.ids.first();
            (0..self.len()).map(|i| (self.ids.get(i) == first).then_some(0)).collect()
        } else if self.is_consistent() && source.is_consistent() {
            self.map_from(source)
        } else {
            tracing::warn!("ignoring tables of extruder variants whose ids and names have different lengths");
            vec![None; self.len()]
        }
    }

    fn select(&self, slots: &[usize]) -> Self {
        fn pick<T: Clone>(list: &List<T>, slots: &[usize]) -> List<T> {
            slots.iter().filter_map(|i| list.get(*i).or_else(|| list.first()).cloned()).collect()
        }
        Self { ids: pick(&self.ids, slots), names: pick(&self.names, slots) }
    }

    fn store(self, config: &mut DynamicConfig, table: Table) {
        let (ids, names) = table.keys();
        if config.contains(ids) {
            config.set(ids, self.ids);
        }
        if config.contains(names) {
            config.set(names, self.names);
        }
    }
}

fn split_variants(list: &str) -> impl Iterator<Item = &str> {
    list.split(',').map(str::trim).filter(|v| !v.is_empty())
}

/// The slots of a list that belong to the given slots of its table.
fn spread(slots: &[usize], stride: usize) -> impl Iterator<Item = usize> {
    slots.iter().flat_map(move |slot| (0..stride).map(move |i| slot * stride + i))
}

/// Replaces the lists that follow `table` by the given slots of them.
fn select(config: &mut DynamicConfig, table: Table, slots: &[usize]) {
    for (id, stride) in table.options(config) {
        let Some(value) = config.value(id) else { continue };
        let selected = if value.list_len() == Some(0) {
            value.resized(slots.len() * stride, id.default_value())
        } else {
            value.select(spread(slots, stride))
        };
        config.insert(id, selected);
    }
}

/// A nozzle, or the nozzles of one type, in an extruder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Slot {
    /// Counted from zero.
    pub extruder: usize,
    pub extruder_type: ExtruderType,
    pub nozzle: NozzleFlow,
}

impl Slot {
    fn id(self) -> i32 {
        self.extruder as i32 + 1
    }

    /// Presets know no mixed nozzles; the standard one stands in.
    fn variant(self) -> String {
        variant_name(self.extruder_type, self.nozzle)
            .or_else(|| variant_name(self.extruder_type, NozzleFlow::Standard))
            .expect("the standard nozzle has a name")
    }
}

/// The extruders of a printer and the nozzles in them.
#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    extruders: Vec<Slot>,
    stats: Vec<BTreeMap<NozzleFlow, i32>>,
    variants: List<Arc<str>>,
}

impl Machine {
    pub fn new(config: &impl Lookup) -> Self {
        let types = config.get_or_default(keys::EXTRUDER_TYPE);
        let nozzles = config.get_or_default(keys::NOZZLE_FLOW);
        let count = config.get(keys::NOZZLE_DIAMETER).map_or(types.len(), |d| d.len()).max(1);
        let extruders = (0..count)
            .map(|extruder| Slot {
                extruder,
                extruder_type: types.at(extruder),
                nozzle: nozzles.at(extruder),
            })
            .collect();
        let stats = config.get(keys::NOZZLE_INVENTORY).filter(|s| s.len() == count);
        Self {
            extruders,
            stats: stats.map_or_else(|| vec![BTreeMap::new(); count], |s| parse_nozzle_stats(&s)),
            variants: config.get(keys::BOOKKEEPING_EXTRUDER_VARIANTS).unwrap_or_default(),
        }
    }

    pub fn extruder_count(&self) -> usize {
        self.extruders.len()
    }

    /// Whether some extruder holds nozzles of several types.
    fn mixes_nozzles(&self) -> bool {
        self.stats.iter().map(BTreeMap::len).sum::<usize>() > self.extruders.len()
    }

    /// The slots that settings have for this printer: one per extruder, or one per nozzle type of each extruder.
    pub fn slots(&self) -> Vec<Slot> {
        let mixed = self.mixes_nozzles();
        let mut slots = Vec::with_capacity(self.extruders.len());
        for (slot, stats) in self.extruders.iter().zip(&self.stats) {
            // An extruder without details keeps its slot; otherwise the slots of all later ones would shift.
            if (mixed || slot.nozzle == NozzleFlow::Hybrid) && !stats.is_empty() {
                slots.extend(stats.keys().map(|nozzle| Slot { nozzle: *nozzle, ..*slot }));
            } else {
                slots.push(*slot);
            }
        }
        slots
    }

    /// Whether the printer supports more than one variant, over all its extruders.
    ///
    /// Orca: DynamicPrintConfig::support_different_extruders
    pub fn has_different_variants(&self) -> bool {
        let extruders = (0..self.extruders.len()).filter(|_| !self.variants.is_empty());
        let names: Vec<_> = extruders.map(|i| self.variants.at(i)).collect();
        let mut names = names.iter().flat_map(|list| split_variants(list));
        let first = names.next();
        names.any(|name| Some(name) != first)
    }

    /// Whether the extruders that are mounted differ.
    ///
    /// Orca: DynamicPrintConfig::is_using_different_extruders
    pub fn is_using_different_extruders(&self) -> bool {
        let kind = |slot: &Slot| (slot.extruder_type, slot.nozzle);
        self.extruders.iter().any(|slot| kind(slot) != kind(&self.extruders[0]))
    }

    /// The nozzle types an extruder can be fitted with; `None` if the printer does not say.
    ///
    /// Orca: PrintConfig.cpp::get_extruder_supported_nozzle_volume_types
    pub fn supported_nozzles(&self, extruder: usize) -> Option<Vec<NozzleFlow>> {
        let list = self.variants.get(extruder)?;
        let kind = self.extruders.get(extruder)?.extruder_type;
        let supports = |nozzle| {
            variant_name(kind, nozzle)
                .is_some_and(|name| split_variants(list).any(|supported| supported == name))
        };
        Some(NozzleFlow::ALL.iter().copied().filter(|nozzle| supports(*nozzle)).collect())
    }

    /// The nozzle that a filament prints with: `project.filament_to_extruder` holds the extruder, counted from one, and
    /// `project.filament_to_nozzle_flow` the nozzle type if the extruder has several.
    fn filament_slot(&self, extruder: i32, nozzle: Option<NozzleFlow>) -> Slot {
        let index = usize::try_from(extruder - 1).unwrap_or(0);
        let slot = self.extruders.get(index).copied().unwrap_or(self.extruders[0]);
        match nozzle {
            Some(nozzle) if self.mixes_nozzles() || slot.nozzle == NozzleFlow::Hybrid => {
                Slot { nozzle, ..slot }
            }
            _ => slot,
        }
    }
}

/// Reads `nozzle.inventory`: for each extruder, `Standard#1|High Flow#2`. Malformed parts are skipped.
///
/// Orca: PrintConfig.cpp::get_extruder_nozzle_stats
pub fn parse_nozzle_stats(list: &[Arc<str>]) -> Vec<BTreeMap<NozzleFlow, i32>> {
    let part = |part: &str| {
        let (name, count) = part.split_once('#')?;
        Some((NozzleFlow::from_orca_name(name)?, parse_i64_prefix(count).map_or(0, |(n, _)| n as i32)))
    };
    list.iter().map(|text| text.split('|').filter_map(part).collect()).collect()
}

pub fn format_nozzle_stats(stats: &[BTreeMap<NozzleFlow, i32>]) -> List<Arc<str>> {
    stats.iter().map(|s| join_counts(s.iter().map(|(nozzle, n)| (nozzle.orca_name(), n)))).collect()
}

/// Reads `extruder.ams_count`: for each extruder, `1#2|4#1` for two AMS with one slot and one with four.
///
/// Orca: PrintConfig.cpp::get_extruder_ams_count
pub fn parse_ams_count(list: &[Arc<str>]) -> Vec<BTreeMap<i32, i32>> {
    let part = |part: &str| {
        let (slots, count) = part.split_once('#')?;
        Some((slots.trim().parse().ok()?, count.trim().parse().ok()?))
    };
    list.iter().map(|text| text.split('|').filter_map(part).collect()).collect()
}

pub fn format_ams_count(counts: &[BTreeMap<i32, i32>]) -> List<Arc<str>> {
    counts.iter().map(|c| join_counts(c.iter())).collect()
}

fn join_counts(counts: impl Iterator<Item = (impl ToString, impl ToString)>) -> Arc<str> {
    let parts: Vec<_> = counts.map(|(key, n)| format!("{}#{}", key.to_string(), n.to_string())).collect();
    parts.join("|").into()
}

/// Picks the values of the mounted nozzles from all printer and process lists of a full config.
///
/// Returns the slot of the process preset that each new slot came from. Overrides of objects and regions still follow
/// the preset's table and have to be read through it, see [`apply_override`].
///
/// Orca: DynamicPrintConfig::update_values_to_printer_extruders, as called from Print::apply
pub fn expand_to_extruders(config: &mut DynamicConfig) -> Vec<usize> {
    let machine = Machine::new(config);
    if machine.extruder_count() == 1 && !machine.has_different_variants() {
        return vec![0];
    }
    let slots = machine.slots();
    let mut process_slots = Vec::new();
    for table in [Table::Printer, Table::Process] {
        let columns = Columns::for_printer(config, table, config);
        let picked: Vec<usize> =
            slots.iter().map(|slot| columns.exact(Some(slot.id()), &slot.variant()).unwrap_or(0)).collect();
        select(config, table, &picked);
        columns.select(&picked).store(config, table);
        if table == Table::Process {
            process_slots = picked;
        }
    }
    process_slots
}

/// The nozzles each filament prints with, when the slicer moves filaments between nozzles.
pub type FilamentUses = [Vec<Slot>];

/// Picks from the filament lists of a full config the values for the nozzle each filament prints with, according to
/// `project.filament_to_extruder` and `project.filament_to_nozzle_flow`. Filaments with several entries in `uses` get
/// a slot for each.
///
/// Returns the slot in the expanded printer and process lists that each new filament slot prints with.
///
/// Orca: DynamicPrintConfig::update_values_to_printer_extruders_for_multiple_filaments,
/// update_filament_config_values_for_multiple_extruders
pub fn select_filament_variants(config: &mut DynamicConfig, uses: &FilamentUses) -> Vec<usize> {
    let machine = Machine::new(config);
    let columns = Columns::of(config, Table::Filament);
    let map = config.get_or_default(keys::PROJECT_FILAMENT_TO_EXTRUDER);
    // A file can have any number here.
    let last = columns.ids.iter().copied().max().unwrap_or(0).clamp(0, crate::MAX_FILAMENTS as i32);
    let count = map.len().max(last as usize);
    // Maps of another length are left over from other filaments.
    let nozzles = config.get(keys::PROJECT_FILAMENT_TO_NOZZLE_FLOW).filter(|m| m.len() == count);

    let mut picked = Vec::with_capacity(count);
    let mut slots = Vec::with_capacity(count);
    for filament in 0..count {
        let single;
        let used = match uses.get(filament) {
            Some(used) if !used.is_empty() => used.as_slice(),
            _ => {
                let nozzle = nozzles.as_ref().and_then(|m| NozzleFlow::from_wire_id(m[filament]));
                // Filaments the map does not reach use the first extruder.
                single = [machine.filament_slot(map.get(filament).copied().unwrap_or(1), nozzle)];
                &single
            }
        };
        for slot in used {
            // Filaments need not have every variant, for instance on Bowden printers.
            picked.push(columns.find(Some(filament as i32 + 1), &slot.variant()).unwrap_or(0));
            slots.push(*slot);
        }
    }

    if machine.extruder_count() > 1
        || machine.has_different_variants()
        || columns.len() > count
        || picked.len() > count
    {
        select(config, Table::Filament, &picked);
        columns.select(&picked).store(config, Table::Filament);
    }
    let printer_slots = machine.slots();
    let position = |slot: &Slot| printer_slots.iter().position(|s| s == slot);
    let same_extruder = |slot: &Slot| printer_slots.iter().position(|s| s.extruder == slot.extruder);
    slots.iter().map(|slot| position(slot).or_else(|| same_extruder(slot)).unwrap_or(0)).collect()
}

/// Reduces a filament preset to the variant for one extruder, counted from zero. `nozzle` decides if the extruder has
/// nozzles of several types.
///
/// Orca: DynamicPrintConfig::update_values_to_printer_extruders with an extruder_id
pub fn select_variant(filament: &mut DynamicConfig, machine: &Machine, extruder: usize, nozzle: NozzleFlow) {
    let Some(slot) = machine.extruders.get(extruder) else { return };
    let slot = if slot.nozzle == NozzleFlow::Hybrid { Slot { nozzle, ..*slot } } else { *slot };
    let columns = Columns::of(filament, Table::Filament);
    let picked = [columns.exact(None, &slot.variant()).unwrap_or(0)];
    select(filament, Table::Filament, &picked);
    columns.select(&picked).store(filament, Table::Filament);
}

/// Whether a filament of a full config has values for several nozzle variants.
///
/// Orca: DynamicPrintConfig::has_multi_variant_filament
pub fn has_multi_variant_filament(config: &impl Lookup) -> bool {
    match (config.get(keys::BOOKKEEPING_FILAMENT_VARIANTS), config.get(keys::MATERIAL_DIAMETER)) {
        (Some(variants), Some(diameters)) => variants.len() > diameters.len(),
        _ => false,
    }
}

/// The index in an option's list that holds the value for a nozzle. Options that do not depend on the nozzle have it
/// at 0.
///
/// Orca: ParameterUtils.cpp::get_index_for_extruder_parameter
pub fn index_for_slot(config: &impl Lookup, id: OptionId, slot: Slot) -> usize {
    let Some((table, stride)) = Table::of(id) else { return 0 };
    let index = match table {
        Table::Filament => Columns::of(config, table).exact(None, &slot.variant()),
        _ => Columns::of(config, table).exact(Some(slot.id()), &slot.variant()),
    };
    index.unwrap_or(0) * stride
}

/// Combines a value with an override from an object, volume or height range. `process_slots` comes from
/// [`expand_to_extruders`]. A single value applies to all nozzles; slots without a value leave the original.
///
/// Orca: PrintConfig.cpp::set_variant_override, ConfigOptionVector::set_to_index
pub fn apply_override(id: OptionId, value: &Value, over: &Value, process_slots: &[usize]) -> Value {
    if !matches!(Table::of(id), Some((Table::Process, 1))) || process_slots.is_empty() {
        return over.clone();
    }
    let len = over.list_len().unwrap_or(0);
    if len == 1 && !over.is_nil() {
        return over.select(process_slots.iter().map(|_| 0));
    }
    let own_len = value.list_len().unwrap_or(0);
    let pick = process_slots.iter().enumerate().map(|(i, slot)| {
        let usable = *slot < len && !over.is_nil_at(*slot);
        if usable || i >= own_len { Source::Other(if usable { *slot } else { 0 }) } else { Source::This(i) }
    });
    value.assemble(over, pick).unwrap_or_else(|| over.clone())
}

/// The retraction settings of each filament slot: the filament's own where it has some, else those of the extruder.
/// `printer_slots` comes from [`select_filament_variants`].
///
/// The result has the extruder options, with one element per filament slot instead of one per extruder.
///
/// Orca: PrintConfig.cpp::compute_filament_override_value
pub fn resolve_filament_overrides(config: &DynamicConfig, printer_slots: &[usize]) -> DynamicConfig {
    /// `capabilities.long_retraction_when_cut`: filaments decide.
    const FILAMENT_DECIDES: i32 = 2;
    let cut_retraction =
        config.get_or_default(keys::CAPABILITIES_LONG_RETRACTION_WHEN_CUT) == FILAMENT_DECIDES;
    let mut resolved = DynamicConfig::new();
    for (id, filament) in config.iter() {
        // Whoever irons reads the overrides of a process itself, as they go with the filament and not with the extruder.
        let of_printer = id.def().overrides.filter(|id| id.def().presets.contains(Presets::PRINTER));
        let Some((id, extruder)) = of_printer.and_then(|id| Some((id, config.value(id)?))) else { continue };
        let ignored = !cut_retraction
            && (id == keys::RETRACTION_CUT_ENABLED.id || id == keys::RETRACTION_CUT_LENGTH.id);
        let value = override_extruder(extruder, filament, printer_slots, ignored);
        resolved.insert(id, value.unwrap_or_else(|| extruder.clone()));
    }
    resolved
}

/// Orca: ConfigOptionVector::apply_override
fn override_extruder(extruder: &Value, filament: &Value, slots: &[usize], ignored: bool) -> Option<Value> {
    let (count, extruders) = (filament.list_len()?, extruder.list_len()?);
    let pick = (0..count).map(|i| {
        if !ignored && !filament.is_nil_at(i) {
            return Source::Other(i);
        }
        let known = slots.get(i).copied().filter(|slot| *slot < extruders);
        Source::This(known.unwrap_or(i.min(extruders.saturating_sub(1))))
    });
    extruder.assemble(filament, pick)
}

/// Gives every filament variant a value where a file has one value per filament, or a single one.
///
/// Orca: PrintConfig.cpp::normalize_filament_values_to_variants
pub(crate) fn normalize_filament_values_to_variants(config: &mut DynamicConfig) {
    let Some(ids) = config.get(keys::BOOKKEEPING_FILAMENT_INDICES) else { return };
    let filaments = ids.iter().copied().max().unwrap_or(0);
    if filaments <= 0 || filaments as usize >= ids.len() {
        return;
    }
    let filaments = filaments as usize;
    for (id, _) in Table::Filament.options(config) {
        let Some(value) = config.value(id) else { continue };
        let spread = match value.list_len() {
            Some(1) => value.select(ids.iter().map(|_| 0)),
            Some(n) if n == filaments => {
                value.select(ids.iter().map(|id| usize::try_from(id - 1).unwrap_or(0)))
            }
            _ => continue,
        };
        config.insert(id, spread);
    }
}

/// Completes the names of a filament table that has one slot for each filament.
///
/// Orca: PrintConfig.cpp::ensure_filament_variant_columns
pub fn complete_filament_table(config: &mut DynamicConfig, filaments: usize) {
    let columns = Columns::of(config, Table::Filament);
    if columns.ids.len() == filaments && columns.ids.iter().zip(1..).all(|(id, i)| *id == i) {
        let standard = keys::BOOKKEEPING_FILAMENT_VARIANTS.default_value();
        if columns.names.len() < filaments {
            let names =
                (0..filaments).map(|i| columns.names.get(i).unwrap_or(&standard[0]).clone()).collect();
            config.set(keys::BOOKKEEPING_FILAMENT_VARIANTS, names);
        }
    }
}

/// Stretches a printer preset to more or fewer extruders. Added ones copy the first.
///
/// Orca: DynamicPrintConfig::set_num_extruders
pub fn set_extruder_count(printer: &mut DynamicConfig, count: usize) {
    /// Lists with a meaning of their own when they are shorter than the number of extruders.
    const KEPT: [OptionId; 4] = [
        keys::BOOKKEEPING_DEFAULT_FILAMENTS.id,
        keys::EXTRUDER_PHYSICAL_MAP.id,
        keys::NOZZLE_INVENTORY.id,
        keys::EXTRUDER_AMS_COUNT.id,
    ];
    let list = Value::Strs(printer.get_or_default(keys::BOOKKEEPING_EXTRUDER_VARIANTS));
    let list = list.resized(count, keys::BOOKKEEPING_EXTRUDER_VARIANTS.id.default_value());
    printer.insert(keys::BOOKKEEPING_EXTRUDER_VARIANTS.id, list);
    let columns = Columns::from_extruders(&printer.get_or_default(keys::BOOKKEEPING_EXTRUDER_VARIANTS));
    let slots = columns.len();
    printer.set(keys::BOOKKEEPING_PRINTER_VARIANT_EXTRUDERS, columns.ids);
    printer.set(keys::BOOKKEEPING_PRINTER_VARIANTS, columns.names);

    for id in printer.ids().collect::<Vec<_>>() {
        let def = id.def();
        let len = match def.per {
            Some(Per::ExtruderVariant) => slots,
            Some(Per::MachineMode) => slots * 2,
            Some(Per::Extruder) if def.presets.contains(Presets::PRINTER) && !KEPT.contains(&id) => count,
            _ => continue,
        };
        if let Some(value) = printer.value(id) {
            let resized = value.resized(len, id.default_value());
            printer.insert(id, resized);
        }
    }
}

/// Whether filaments may leave the option unset, so that something else decides. Everywhere else `nil` in a preset only
/// stands for the value of its parent.
///
/// Orca: PrintConfig.cpp::is_filament_extruder_override_key
pub fn is_filament_override(id: OptionId) -> bool {
    // A length of its own, but one that filaments need not have.
    id.def().overrides.is_some() || id == keys::RETRACTION_HOTEND_CHANGE_LENGTH.id
}

/// Gives every list as many elements as its table has slots, repeating the first. Lists that are entirely unset take
/// their default if `fill_unset`, except for the filament overrides, which may be unset.
///
/// Orca: Preset.cpp::extend_default_config_length
pub fn fit_to_tables(config: &mut DynamicConfig, fill_unset: bool) {
    let nozzles = config.get(keys::NOZZLE_DIAMETER).map_or(1, |d| d.len());
    for table in [Table::Printer, Table::Process, Table::Filament] {
        let slots = match (config.value(table.keys().1.id).and_then(Value::list_len), table) {
            (Some(slots), _) => slots,
            (None, Table::Printer) => nozzles,
            (None, _) => 1,
        };
        for (id, stride) in table.options(config) {
            let Some(value) = config.value(id) else { continue };
            let default = id.default_value();
            let fill = fill_unset && value.is_nil() && !is_filament_override(id);
            let fitted = if fill { default } else { value }.resized(slots * stride, default);
            config.insert(id, fitted);
        }
    }
}

/// Adds values for extruders that a printer gained to a process preset, copied from those of the first extruder.
/// Returns whether anything changed. A preset with a single slot shares it between all extruders and stays that way.
///
/// Orca: ParameterUtils.cpp::add_process_columns_for_new_tools
pub fn add_process_slots(process: &mut DynamicConfig, printer: &impl Lookup) -> bool {
    let old = Columns::of(process, Table::Process);
    let Some(supported) = printer.get(keys::BOOKKEEPING_EXTRUDER_VARIANTS) else { return false };
    if old.ids.len() < 2 || old.ids.len() != old.names.len() {
        return false;
    }
    let supported = Columns::from_extruders(&supported);
    let mut slots: Vec<usize> = (0..old.len()).collect();
    let (mut ids, mut names) = (old.ids.to_vec(), old.names.to_vec());
    for (id, name) in supported.ids.iter().zip(&supported.names).filter(|(id, _)| !old.ids.contains(id)) {
        slots.push(old.exact(Some(1), name).unwrap_or(0));
        ids.push(*id);
        names.push(name.clone());
    }
    if slots.len() == old.len() {
        return false;
    }
    for (id, _) in Table::Process.options(process) {
        let Some(value) = process.value(id).filter(|v| v.list_len() == Some(old.len())) else { continue };
        let extended = value.select(slots.iter().copied());
        process.insert(id, extended);
    }
    process.set(keys::BOOKKEEPING_PROCESS_VARIANT_EXTRUDERS, ids.into());
    process.set(keys::BOOKKEEPING_PROCESS_VARIANTS, names.into());
    true
}

/// Applies the settings of a preset to those of its parent.
///
/// Lists are combined slot by slot, since parent and child can know different variants. Slots the child leaves unset
/// keep the parent's value, except in filament overrides, where unset is a value: it turns the override off.
///
/// Orca: DynamicPrintConfig::update_diff_values_to_child_config
pub fn apply_child(parent: &mut DynamicConfig, child: &DynamicConfig, table: Table) {
    let (ids, names) = table.keys();
    let own = Columns::of(parent, table);
    let map = if own.is_empty() { vec![Some(0)] } else { own.map_relative(&Columns::of(child, table)) };
    for (id, theirs) in child.iter().filter(|(id, _)| *id != ids.id && *id != names.id) {
        // Settings the parent lacks do not belong to this kind of preset.
        let Some(ours) = parent.value(id) else { continue };
        let value = match Table::of(id) {
            Some((t, stride)) if t == table && ours.list_len() == Some(map.len() * stride) => {
                let keep_nil = is_filament_override(id);
                let pick = (0..map.len() * stride).map(|i| match map[i / stride] {
                    Some(slot) if keep_nil || !theirs.is_nil_at(slot * stride) => {
                        Source::Other(slot * stride + i % stride)
                    }
                    _ => Source::This(i),
                });
                ours.assemble(theirs, pick).unwrap_or_else(|| theirs.clone())
            }
            // Without a shared layout the child, which is complete for its own extruders, decides.
            _ => theirs.clone(),
        };
        parent.insert(id, value);
    }
}

/// Brings a complete config that was saved earlier up to date with the preset it was based on: options not named in
/// `changed` take the preset’s value, and the others are carried over to the preset's variants.
///
/// Orca: DynamicPrintConfig::update_non_diff_values_to_base_config
pub fn refresh_from_base(
    config: &mut DynamicConfig,
    base: &DynamicConfig,
    options: impl IntoIterator<Item = OptionId>,
    changed: impl Fn(OptionId) -> bool,
    table: Table,
) {
    let (ids, names) = table.keys();
    let (own, target) = (Columns::of(config, table), Columns::of(base, table));
    let map = target.map_relative(&own);
    let keeps_more = own.names.len() > target.names.len();
    for id in options {
        let (Some(ours), Some(theirs)) = (config.value(id), base.value(id)) else { continue };
        if ours == theirs {
            continue;
        }
        let value = match Table::of(id) {
            _ if !changed(id) => theirs.clone(),
            // A config with more extruders than its base knows its values best.
            Some((t, stride)) if t == table && !keeps_more => {
                if id == ids.id || id == names.id {
                    theirs.clone()
                } else {
                    let len = map.len() * stride;
                    let (ours, theirs) = (repeat_group(ours, len, stride), repeat_group(theirs, len, stride));
                    let pick = (0..len).map(|i| match map[i / stride] {
                        Some(slot) => Source::This(slot * stride + i % stride),
                        None => Source::Other(i),
                    });
                    ours.assemble(&theirs, pick).unwrap_or(ours)
                }
            }
            _ => continue,
        };
        config.insert(id, value);
    }
}

/// Cuts a list or repeats its first `stride` elements up to `len`.
///
/// Orca: PrintConfig.cpp::normalize_stride2_floats
fn repeat_group(value: &Value, len: usize, stride: usize) -> Value {
    let have = value.list_len().unwrap_or(0);
    value.select((0..len).map(|i| if i < have { i } else { i % stride }))
}

/// The settings to store for a preset that differs from its parent: slots with the parent's value become unset, so
/// that they follow it.
///
/// Orca: ConfigOptionVector::set_with_nil
pub fn unset_inherited(id: OptionId, value: &Value, parent: &Value) -> Value {
    let Some((_, stride)) = Table::of(id) else { return value.clone() };
    let len = value.list_len().unwrap_or(0);
    let overlap = len.min(parent.list_len().unwrap_or(0));
    let slot = |v: &Value, i: usize| v.select([i]);
    let inherited = |i: usize| {
        let start = i / stride * stride;
        i < overlap && (start..(start + stride).min(overlap)).all(|j| slot(value, j) == slot(parent, j))
    };
    value.with_nil(inherited)
}

/// Overrides that were made for a printer with the variants `from`, for one with the variants `to`. Speeds and the
/// like take the smallest matching value. Variants without a match take the value of the new process preset.
///
/// Orca: DynamicPrintConfig::update_values_from_multi_to_multi_2
pub fn move_overrides(config: &mut DynamicConfig, from: &[Arc<str>], to: &[Arc<str>], process: &impl Lookup) {
    if to.is_empty() {
        return;
    }
    for (id, _) in Table::Process.options(config) {
        let (Some(ours), Some(theirs)) = (config.value(id), process.value(id)) else { continue };
        let len = ours.list_len().unwrap_or(0);
        let number = |slot: usize| match ours {
            Value::Floats(v) => v[slot],
            Value::FloatsOrPercents(v) => v[slot].map(|v| v.number()),
            _ => None,
        };
        let theirs_len = theirs.list_len().unwrap_or(0);
        let sources: Vec<_> = to
            .iter()
            .enumerate()
            .map(|(i, variant)| {
                (0..len.min(from.len()))
                    .filter(|slot| from[*slot] == *variant && !ours.is_nil_at(*slot))
                    .min_by(|a, b| number(*a).unwrap_or(0.0).total_cmp(&number(*b).unwrap_or(0.0)))
                    .map_or(Source::Other(i), Source::This)
            })
            .collect();
        let Some(moved) = ours.assemble(theirs, sources.iter().copied()) else { continue };
        // Beyond the end of the preset's list there is nothing to take over; the slot follows the preset.
        let moved = moved.with_nil(|i| matches!(sources[i], Source::Other(j) if j >= theirs_len));
        config.insert(id, moved);
    }
}

/// The physical extruder of each logical one: the printer's list if it is complete, else one for one.
///
/// Orca: PrintConfig.cpp::effective_physical_extruder_map
pub fn physical_extruders(config: &impl Lookup, extruders: usize) -> List<i32> {
    config
        .get(keys::EXTRUDER_PHYSICAL_MAP)
        .filter(|map| map.len() == extruders)
        .unwrap_or_else(|| (0..extruders as i32).collect())
}

/// Collects the options for drying filaments in the printer, which have any number of values for each filament. With
/// several filaments, `bookkeeping.drying_value_count` records how many belong to each. `keep` names options to leave
/// alone.
///
/// Orca: PrintConfig.cpp::set_filament_dev_options
pub fn collect_drying_options(
    config: &mut DynamicConfig,
    filaments: &[&DynamicConfig],
    keep: impl Fn(OptionId) -> bool,
) {
    let mut counts = config.get(keys::BOOKKEEPING_DRYING_VALUE_COUNT).unwrap_or_default().to_vec();
    for id in OptionId::all().filter(|id| id.def().is_whole_list).filter(|id| !keep(*id)) {
        if !filaments.iter().any(|f| f.contains(id)) {
            continue;
        }
        let mut lengths = Vec::with_capacity(filaments.len());
        let mut all: Option<Value> = None;
        for filament in filaments {
            // An empty list would shift the values of the next filament into this one's place.
            let own = filament.value(id).filter(|v| v.list_len() != Some(0));
            let value = own.unwrap_or(id.default_value());
            let len = value.list_len().unwrap_or(0);
            lengths.push(len.to_string());
            all = Some(match all {
                None => value.clone(),
                Some(all) => {
                    let own = (0..all.list_len().unwrap_or(0)).map(Source::This);
                    all.assemble(value, own.chain((0..len).map(Source::Other))).unwrap_or(all)
                }
            });
        }
        let Some(all) = all else { continue };
        let Some(name) = id.orca_name() else { continue };
        let prefix = format!("{name}:");
        counts.retain(|entry| !entry.starts_with(&prefix));
        if filaments.len() > 1 && all.list_len() > Some(filaments.len()) {
            counts.push(format!("{prefix}{}", lengths.join(",")).into());
        }
        config.insert(id, all);
    }
    if counts.is_empty() {
        config.remove(keys::BOOKKEEPING_DRYING_VALUE_COUNT);
    } else {
        config.set(keys::BOOKKEEPING_DRYING_VALUE_COUNT, counts.into());
    }
}

/// Adapts the settings of mixed filaments to a new number of filaments. New ones are not mixed.
///
/// Orca: PrintConfig.cpp::resize_mixed_filament_metadata
pub fn resize_mixed_filaments(config: &mut DynamicConfig, old_count: usize, new_count: usize) {
    fn resize<T: Clone>(list: List<T>, empty: T, old: usize, new: usize) -> List<T> {
        (0..new).map(|i| list.get(i).filter(|_| i < old).unwrap_or(&empty).clone()).collect()
    }
    for key in [
        keys::MIXED_FILAMENT_ENABLED,
        keys::MIXED_FILAMENT_GRADIENT_ENABLED,
        keys::MIXED_FILAMENT_GRADIENT_PER_PART,
    ] {
        let list = config.get(key).unwrap_or_default();
        config.set(key, resize(list, false, old_count, new_count));
    }
    for key in [
        keys::MIXED_FILAMENT_COMPONENTS,
        keys::MIXED_FILAMENT_SUBLAYER_RATIOS,
        keys::MIXED_FILAMENT_GRADIENT_RANGE,
        keys::MIXED_FILAMENT_GRADIENT_CURVE,
    ] {
        let list = config.get(key).unwrap_or_default();
        config.set(key, resize(list, Arc::from(""), old_count, new_count));
    }
}
