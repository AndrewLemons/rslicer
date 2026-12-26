//! Changes that are not saved yet have a value for each tool, slot or mode. Files have one value and tables for what differs.
//! This goes from one to the other, and from the slots of one printer to those of another.

use rslicer_config::file_value::Holds;
use rslicer_config::{DynamicConfig, Lookup, OptionId, Per, Value};

use crate::compose::{default_value, element_for, is_by_slot, is_left_out};
use crate::facts::{Conditions, Facts, NORMAL};
use crate::file::{EditError, PresetFile};
use crate::names::{Kind, LibraryId};
use crate::options::DERIVED;
use crate::preset::{Installed, Preset, Scope};
use crate::resolve::Chain;

/// Why changes cannot be saved.
#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error(
        "`{id}` has {found} values, which do not go with the {known} tools or nozzle variants of the printer"
    )]
    Count { id: OptionId, found: usize, known: usize },
    #[error("`{0}` has different values for tools between which a preset cannot tell")]
    Alike(OptionId),
    #[error(transparent)]
    Edit(#[from] EditError),
}

/// What the elements of lists in changes are for, as for [`Libraries::compose`](crate::Libraries::compose).
#[derive(Clone, Debug)]
pub(crate) struct Slots {
    facts: Vec<Facts>,
    /// The tool or filament of each slot, counted from 0. Some lists have one element for each of these.
    groups: Vec<usize>,
    /// Whether there is only one of what [`Per::Filament`] and [`Per::Extruder`] mean: these are the slots of one filament.
    is_filament: bool,
}

impl Slots {
    /// `facts` are those of [`Part::places`](crate::Part::places).
    pub fn new(kind: Kind, facts: Vec<Facts>) -> Self {
        let tool = |facts: &Facts| facts.tool.unwrap_or(1).max(1);
        let first = facts.iter().map(tool).min().unwrap_or(1);
        let is_one = facts.iter().all(|facts| tool(facts) == first);
        let groups = facts.iter().map(|facts| if is_one { 0 } else { tool(facts) as usize - 1 }).collect();
        Self { facts, groups, is_filament: kind == Kind::Filament }
    }

    /// The slots of all filaments of a project.
    pub fn of_filaments(filaments: &[Vec<Facts>]) -> Self {
        let groups = filaments.iter().enumerate().flat_map(|(index, facts)| vec![index; facts.len()]);
        Self { facts: filaments.concat(), groups: groups.collect(), is_filament: false }
    }

    fn units(&self) -> usize {
        if self.is_filament { 1 } else { self.groups.iter().max().map_or(1, |last| last + 1) }
    }

    fn unit(&self, slot: usize) -> usize {
        if self.is_filament { 0 } else { self.groups[slot] }
    }

    /// The element of a list with `len` of them that is for a slot.
    fn element(&self, id: OptionId, len: usize, slot: usize, is_quiet: bool) -> Option<usize> {
        let count = self.facts.len();
        match id.def().per {
            Some(Per::Extruder | Per::Filament) => {
                let units: Vec<_> = (0..self.units()).collect();
                element_for(len, self.unit(slot), units.len(), &units)
            }
            Some(Per::MachineMode) => {
                element_for(len, 2 * slot + usize::from(is_quiet), 2 * count, &self.groups)
            }
            _ => element_for(len, slot, count, &self.groups),
        }
    }

    /// Changes `value` from these slots to others: each gets what the most similar one has. `sources` are the filaments that those
    /// of `new` come from. `None` if the value does not go with these slots.
    pub fn carry(&self, id: OptionId, value: &Value, new: &Self, sources: &[usize]) -> Option<Value> {
        let len = value.list_len().filter(|len| *len > 1 && is_by_slot(id));
        let Some(len) = len else { return Some(value.clone()) };
        let source = |slot: usize| {
            let group = new.groups[slot];
            let group = sources.get(group).copied().unwrap_or(group);
            let facts = &new.facts[slot];
            let likeness = |old: &usize| {
                let has_group = self.groups[*old] == group;
                let other = &self.facts[*old];
                let has_flow = other.nozzle_flow == facts.nozzle_flow;
                let is_alike = has_flow && other.extruder == facts.extruder;
                // A filament can go to any tool, but tools stay what they are.
                let order = if self.is_filament {
                    [is_alike, has_group, has_flow]
                } else {
                    [has_group, has_flow, is_alike]
                };
                (order, std::cmp::Reverse(*old))
            };
            (0..self.facts.len()).max_by_key(likeness)
        };
        let elements: Option<Vec<usize>> = match id.def().per {
            Some(Per::Extruder | Per::Filament) => (0..new.units())
                .map(|unit| {
                    let slot = (0..new.facts.len()).find(|slot| new.unit(*slot) == unit).unwrap_or(0);
                    self.element(id, len, source(slot)?, false)
                })
                .collect(),
            Some(Per::MachineMode) => (0..2 * new.facts.len())
                .map(|index| self.element(id, len, source(index / 2)?, index % 2 == 1))
                .collect(),
            _ => (0..new.facts.len()).map(|slot| self.element(id, len, source(slot)?, false)).collect(),
        };
        Some(value.select(elements?))
    }
}

/// What is installed after changes, if they are about that. Such settings are no lines of a file.
pub(crate) fn installed(
    before: &Installed,
    edits: &DynamicConfig,
    facts: &[Facts],
) -> Result<Option<Installed>, SaveError> {
    let unknown = [Facts::default()];
    let slots = Slots::new(Kind::Printer, if facts.is_empty() { &unknown } else { facts }.to_vec());
    // For each tool, what a change says, or what the facts do.
    let each = |id: OptionId,
                known: &dyn Fn(&Facts) -> Option<Value>|
     -> Result<Option<Vec<Value>>, SaveError> {
        let Some(edit) = edits.value(id) else { return Ok(None) };
        let len = edit.list_len().unwrap_or(1);
        let tools = (0..slots.units()).filter_map(|tool| slots.groups.iter().position(|one| *one == tool));
        let values = tools.map(|slot| {
            let wrong = SaveError::Count { id, found: len, known: slots.units() };
            let index = slots.element(id, len, slot, false).ok_or(wrong)?;
            Ok(if edit.is_nil_at(index) { known(&slots.facts[slot]) } else { Some(edit.select([index])) })
        });
        let mut values = values.collect::<Result<Option<Vec<_>>, SaveError>>()?.unwrap_or_default();
        if values.iter().all(|one| *one == values[0]) {
            values.truncate(1);
        }
        Ok(Some(values))
    };
    let words = |values: Vec<Value>| -> Vec<String> {
        let word = |value: Value| match value {
            Value::Enums(list) => list.first()?.as_ref().map(|one| one.canonical().to_owned()),
            _ => None,
        };
        values.into_iter().filter_map(word).collect()
    };
    let [diameter, flow, material] = DERIVED;
    let mut installed = before.clone();
    if let Some(values) = each(diameter, &|facts| Some(vec![facts.nozzle?].into()))? {
        let number = |value| if let Value::Floats(list) = value { *list.first()? } else { None };
        installed.nozzle = values.into_iter().filter_map(number).collect();
    }
    if let Some(values) = each(flow, &|_| None)? {
        installed.nozzle_flow = words(values);
    }
    if let Some(values) = each(material, &|_| None)? {
        installed.nozzle_material = words(values);
    }
    Ok((installed != *before).then_some(installed))
}

/// Changes a file such that its preset resolves to `edits` where the `facts` hold: one for each slot of a list.
///
/// A setting that the preset states in a `[[when]]` table for such a printer is changed there, others hold everywhere. One
/// that gets the value of the parent is not stated any more. Where the slots differ, there will be tables for them.
/// `parent` is what the preset extends. What is installed is up to [`installed`].
pub(crate) fn put(
    file: &mut PresetFile,
    home: &LibraryId,
    parent: Option<&Chain>,
    edits: &DynamicConfig,
    facts: &[Facts],
) -> Result<(), SaveError> {
    let unknown = [Facts::default()];
    let facts = if facts.is_empty() { &unknown } else { facts };
    let modes = facts.iter().flat_map(|one| [one.clone().with_mode(NORMAL), one.clone().with_mode("quiet")]);
    let modes: Vec<_> = modes.collect();
    let layout = Slots::new(file.preset().kind(), facts.to_vec());
    let resolve = |slots: &[Facts]| parent.map_or(Vec::new(), |parent| parent.resolve_each(slots));
    let inherited = [resolve(facts), resolve(&modes)];
    for (id, value) in edits.iter().filter(|(id, _)| !DERIVED.contains(id)) {
        let has_modes = id.def().per == Some(Per::MachineMode);
        let slots = if has_modes { &modes } else { facts };
        let inherited = &inherited[usize::from(has_modes)];
        let inherited = (0..slots.len()).map(|slot| inherited.get(slot)?.value(id)).collect();
        let mut edit = Edit { file, home, id, slots, layout: &layout, has_modes, inherited };
        let wanted = edit.wanted(value)?;
        edit.write(&wanted)?;
    }
    Ok(())
}

struct Edit<'a> {
    file: &'a mut PresetFile,
    home: &'a LibraryId,
    id: OptionId,
    /// Two for each of `layout` if there are modes.
    slots: &'a [Facts],
    layout: &'a Slots,
    has_modes: bool,
    /// What the parent has for each slot.
    inherited: Vec<Option<&'a Value>>,
}

impl Edit<'_> {
    fn is_per_tool(&self) -> bool {
        self.id.def().holds() == Holds::PerTool
    }

    fn tool(&self, slot: usize) -> usize {
        self.slots[slot].tool.map_or(0, |tool| tool.saturating_sub(1) as usize)
    }

    /// The value of a slot as the file is now.
    fn current(&self, slot: usize) -> Value {
        let own = own_value(self.file.preset(), &self.slots[slot], self.home, self.id);
        own.or(self.inherited[slot]).map_or_else(|| self.nothing(), |value| self.for_tool(value, slot))
    }

    /// What the setting is if nobody states it.
    fn nothing(&self) -> Value {
        default_value(self.file.preset().kind(), self.id)
    }

    /// What a value in a file means for a slot.
    fn for_tool(&self, value: &Value, slot: usize) -> Value {
        // Files can have one value for each tool.
        if self.is_per_tool() { value.select([self.tool(slot)]) } else { value.clone() }
    }

    /// What the preset is to say for each slot.
    fn wanted(&self, edit: &Value) -> Result<Vec<Value>, SaveError> {
        let slots = 0..self.slots.len();
        let Some(len) = edit.list_len().filter(|len| *len > 0 && self.id.def().holds() != Holds::List) else {
            return Ok(slots.map(|slot| edit.or_from(&self.current(slot))).collect());
        };
        slots
            .map(|slot| {
                let (place, is_quiet) =
                    if self.has_modes { (slot / 2, slot % 2 == 1) } else { (slot, false) };
                let known = self.layout.facts.len();
                let wrong = SaveError::Count { id: self.id, found: len, known };
                let index = self.layout.element(self.id, len, place, is_quiet).ok_or(wrong)?;
                // What an edit leaves out stays as it was, but for a filament `nil` is a value.
                Ok(if is_left_out(self.id, edit, index) { self.current(slot) } else { edit.select([index]) })
            })
            .collect()
    }

    fn is_done(&self, slot: usize, wanted: &[Value]) -> bool {
        self.current(slot) == wanted[slot]
    }

    fn is_all_done(&self, wanted: &[Value]) -> bool {
        (0..wanted.len()).all(|slot| self.is_done(slot, wanted))
    }

    /// The slot whose value holds everywhere: the most frequent one, so that there are few tables. The quiet mode is always
    /// the exception.
    fn usual(&self, wanted: &[Value]) -> usize {
        let step = if self.has_modes { 2 } else { 1 };
        let count =
            |slot: usize| (0..wanted.len()).step_by(step).filter(|o| wanted[*o] == wanted[slot]).count();
        let slots = (0..wanted.len()).step_by(step);
        slots.max_by_key(|slot| (count(*slot), std::cmp::Reverse(*slot))).unwrap_or(0)
    }

    fn write(&mut self, wanted: &[Value]) -> Result<(), SaveError> {
        if self.is_all_done(wanted) {
            return Ok(());
        }
        if self.is_per_tool() {
            self.put_list(wanted)?;
        } else {
            // The usual value comes last, so that it is what holds everywhere.
            let usual = self.usual(wanted);
            let (last, first): (Vec<_>, Vec<_>) =
                (0..wanted.len()).rev().partition(|slot| wanted[*slot] == wanted[usual]);
            for slot in first.into_iter().chain(last) {
                if !self.is_done(slot, wanted) {
                    self.put_one(slot, &wanted[slot])?;
                }
            }
        }
        for slot in 0..wanted.len() {
            if self.is_done(slot, wanted) {
                continue;
            }
            let conditions = self.tell_apart(slot, wanted).ok_or(SaveError::Alike(self.id))?;
            let index = match self.table(&conditions) {
                Some(index) => index,
                None => self.file.add_when(&conditions)?,
            };
            self.file.set(Scope::When(index), self.id, &wanted[slot])?;
        }
        self.tidy(wanted)
    }

    /// Sets a list with an element for each tool, or one value if they are the same.
    fn put_list(&mut self, wanted: &[Value]) -> Result<(), SaveError> {
        let tools = (0..self.slots.len()).map(|slot| self.tool(slot)).max().unwrap_or(0) + 1;
        let of_tool = |tool: usize| {
            let slot = (0..self.slots.len()).find(|slot| self.tool(*slot) == tool);
            slot.map(|slot| wanted[slot].clone()).unwrap_or_else(|| {
                // Nothing was said about this tool.
                let own = own_value(self.file.preset(), &self.slots[0], self.home, self.id);
                own.or(self.inherited[0]).map_or_else(|| self.nothing(), |value| value.select([tool]))
            })
        };
        let mut values: Vec<_> = (0..tools).map(of_tool).collect();
        if values.iter().all(|one| *one == values[0]) {
            values.truncate(1);
        }
        let Some(value) = Value::concat(&values) else { return Ok(()) };
        let mut scopes = vec![Scope::Always];
        scopes.extend(self.stating().into_iter().map(Scope::When));
        let before = self.file.clone();
        for scope in &scopes {
            self.file.unset(*scope, self.id)?;
        }
        if !self.is_all_done(wanted) {
            *self.file = before;
            for scope in scopes {
                self.file.set(scope, self.id, &value)?;
            }
        }
        Ok(())
    }

    fn states(&self, index: usize) -> bool {
        self.file.preset().when[index].settings.iter().any(|one| one.id == self.id)
    }

    /// The tables that state the setting for one of the slots.
    fn stating(&self) -> Vec<usize> {
        let when = &self.file.preset().when;
        let holds =
            |index: &usize| self.slots.iter().any(|facts| when[*index].conditions.hold(facts, self.home));
        (0..when.len()).filter(|index| self.states(*index)).filter(holds).collect()
    }

    /// A table with exactly these conditions, unless a later one also states the setting.
    fn table(&self, conditions: &Conditions) -> Option<usize> {
        let when = &self.file.preset().when;
        let index = when.iter().rposition(|when| when.conditions == *conditions)?;
        (index + 1..when.len()).all(|later| !self.states(later)).then_some(index)
    }

    /// Takes the setting out of tables that say nothing new, and removes those that are empty then.
    fn tidy(&mut self, wanted: &[Value]) -> Result<(), SaveError> {
        // A table can be there only because of an earlier one that goes too.
        while self.drop_one(wanted)? {}
        Ok(())
    }

    fn drop_one(&mut self, wanted: &[Value]) -> Result<bool, SaveError> {
        for index in self.stating().into_iter().rev() {
            let before = self.file.clone();
            self.file.unset(Scope::When(index), self.id)?;
            if !self.is_all_done(wanted) {
                *self.file = before;
                continue;
            }
            let when = &self.file.preset().when[index];
            if when.settings.is_empty() && when.printer.is_none() {
                self.file.remove_when(index)?;
            }
            return Ok(true);
        }
        Ok(false)
    }

    /// Changes the setting where the preset states it for a slot.
    fn put_one(&mut self, slot: usize, value: &Value) -> Result<(), EditError> {
        let holds = |index: &usize| {
            let when = &self.file.preset().when[*index];
            when.conditions.hold(&self.slots[slot], self.home) && self.states(*index)
        };
        let count = self.file.preset().when.len();
        let scope = (0..count).rev().find(holds).map_or(Scope::Always, Scope::When);
        if self.inherited[slot].cloned().unwrap_or_else(|| self.nothing()) == *value {
            let stated = self.file.clone();
            self.file.unset(scope, self.id)?;
            if self.current(slot) == *value {
                return Ok(());
            }
            *self.file = stated;
        }
        self.file.set(scope, self.id, value)
    }

    /// The fewest conditions that hold for a slot, and for no other that has another value.
    fn tell_apart(&self, slot: usize, wanted: &[Value]) -> Option<Conditions> {
        type Copy = fn(&Facts, &mut Conditions);
        const MODE: Copy = |facts, to| to.mode = facts.mode.iter().cloned().collect();
        const TOOL: Copy = |facts, to| to.tool = facts.tool.into_iter().collect();
        const NOZZLE: Copy = |facts, to| to.nozzle = facts.nozzle.into_iter().collect();
        const FLOW: Copy = |facts, to| to.nozzle_flow = facts.nozzle_flow.iter().cloned().collect();
        const MATERIAL: Copy =
            |facts, to| to.nozzle_material = facts.nozzle_material.iter().cloned().collect();
        const EXTRUDER: Copy = |facts, to| to.extruder = facts.extruder.iter().cloned().collect();
        // The tools of a printer stay what they are when their nozzles are changed. Elsewhere it is the nozzle that matters.
        let parts: &[Copy] = match self.file.preset().kind() {
            Kind::Printer => &[MODE, TOOL, FLOW, NOZZLE, MATERIAL],
            _ => &[MODE, NOZZLE, FLOW, MATERIAL, EXTRUDER, TOOL],
        };
        let mut sets: Vec<u32> = (1..1 << parts.len()).collect();
        sets.sort_by_key(|set| (set.count_ones(), set.reverse_bits().wrapping_neg()));
        let conditions = sets.into_iter().map(|set| {
            let mut conditions = Conditions::default();
            let chosen = parts.iter().enumerate().filter(|(index, _)| set & (1 << index) != 0);
            chosen.for_each(|(_, copy)| copy(&self.slots[slot], &mut conditions));
            (set.count_ones(), conditions)
        });
        let holds = |conditions: &Conditions, other: usize| conditions.hold(&self.slots[other], self.home);
        let mut best: Option<(u32, usize, Conditions)> = None;
        for (size, conditions) in conditions.filter(|(_, conditions)| *conditions != Conditions::default()) {
            if best.as_ref().is_some_and(|(least, ..)| size > *least) {
                break;
            }
            let met: Vec<_> = (0..self.slots.len()).filter(|other| holds(&conditions, *other)).collect();
            let is_apart = met.contains(&slot) && met.iter().all(|other| wanted[*other] == wanted[slot]);
            if is_apart && best.as_ref().is_none_or(|(_, most, _)| met.len() > *most) {
                best = Some((size, met.len(), conditions));
            }
        }
        best.map(|(.., conditions)| conditions)
    }
}

/// What a preset itself says about a setting on a printer.
fn own_value<'a>(preset: &'a Preset, facts: &Facts, home: &LibraryId, id: OptionId) -> Option<&'a Value> {
    let when = preset.when.iter().filter(|when| when.conditions.hold(facts, home));
    let mut all = preset.settings.iter().chain(when.flat_map(|when| &when.settings));
    all.rfind(|one| one.id == id).map(|one| &one.value)
}
