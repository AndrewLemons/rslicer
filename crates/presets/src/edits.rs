//! Writing unsaved changes, which have a value for each tool or nozzle variant in use, into a preset file, which has one
//! value and tables for what differs.

use rslicer_config::file_value::Holds;
use rslicer_config::{DynamicConfig, Lookup, OptionId, Per, Value};

use crate::facts::{Conditions, Facts, NORMAL};
use crate::file::{EditError, PresetFile};
use crate::names::LibraryId;
use crate::preset::{Preset, Scope};
use crate::resolve::Chain;

/// Why changes cannot be saved.
#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("`{id}` has {found} values, but the printer has {known} tools or nozzle variants")]
    Count { id: OptionId, found: usize, known: usize },
    #[error("`{0}` has different values for tools between which a preset cannot tell")]
    Alike(OptionId),
    #[error(transparent)]
    Edit(#[from] EditError),
}

/// Changes a file such that its preset resolves to `edits` where the `facts` hold: one for each slot of a list.
///
/// A setting that the preset states in a `[[when]]` table for such a printer is changed there, others hold everywhere. One
/// that gets the value of the parent is not stated any more. Where the slots differ, there will be tables for them.
/// `parent` is what the preset extends.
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
    let resolve = |slots: &[Facts]| parent.map_or(Vec::new(), |parent| parent.resolve_each(slots));
    let inherited = [resolve(facts), resolve(&modes)];
    for (id, value) in edits.iter() {
        let has_modes = id.def().per == Some(Per::MachineMode);
        let slots = if has_modes { &modes } else { facts };
        let inherited = &inherited[usize::from(has_modes)];
        let inherited = (0..slots.len()).map(|slot| inherited.get(slot)?.value(id)).collect();
        let mut edit = Edit { file, home, id, slots, inherited };
        let wanted = edit.wanted(value, facts.len())?;
        edit.write(&wanted)?;
    }
    Ok(())
}

struct Edit<'a> {
    file: &'a mut PresetFile,
    home: &'a LibraryId,
    id: OptionId,
    slots: &'a [Facts],
    /// What the parent has for each slot.
    inherited: Vec<Option<&'a Value>>,
}

impl Edit<'_> {
    /// The value of a slot as the file is now.
    fn current(&self, slot: usize) -> Option<&Value> {
        own_value(self.file.preset(), &self.slots[slot], self.home, self.id).or(self.inherited[slot])
    }

    /// What the preset is to say for each slot; `None` where that does not matter.
    fn wanted(&self, edit: &Value, tools: usize) -> Result<Vec<Option<Value>>, SaveError> {
        let count = self.slots.len();
        let all = 0..count;
        // What an edit leaves out stays as it was.
        let kept = |slot: usize| self.current(slot).cloned();
        let one = |slot: usize, index: usize| {
            if edit.is_nil_at(index) { kept(slot) } else { Some(edit.select([index])) }
        };
        let Some(len) = edit.list_len() else { return Ok(vec![Some(edit.clone()); count]) };
        if self.id.def().holds() != Holds::One {
            let base = (0..len).map(|index| {
                let slot = index.min(count - 1);
                let before = self.current(slot).unwrap_or_else(|| self.id.default_value());
                edit.or_from(before).select([index])
            });
            let base: Vec<_> = base.collect();
            let whole = Value::concat(&base).unwrap_or_else(|| edit.clone());
            return Ok(vec![Some(whole); count]);
        }
        Ok(match len {
            1 => all.map(|slot| one(slot, 0)).collect(),
            _ if len == count => all.map(|slot| one(slot, slot)).collect(),
            // The same for both modes.
            _ if len == tools => all.map(|slot| one(slot, slot * tools / count)).collect(),
            _ => return Err(SaveError::Count { id: self.id, found: len, known: tools }),
        })
    }

    fn is_done(&self, slot: usize, wanted: &[Option<Value>]) -> bool {
        wanted[slot].is_none() || self.current(slot) == wanted[slot].as_ref()
    }

    fn write(&mut self, wanted: &[Option<Value>]) -> Result<(), SaveError> {
        // The first slot comes last, so that what it has holds everywhere.
        for slot in (0..wanted.len()).rev() {
            if let Some(value) = wanted[slot].as_ref().filter(|_| !self.is_done(slot, wanted)) {
                self.put_one(slot, value)?;
            }
        }
        for slot in 0..wanted.len() {
            let Some(value) = wanted[slot].as_ref().filter(|_| !self.is_done(slot, wanted)) else { continue };
            let conditions = self.tell_apart(slot, wanted).ok_or(SaveError::Alike(self.id))?;
            let last = self.file.preset().when.last();
            let index = match last {
                Some(when) if when.conditions == conditions => self.file.preset().when.len() - 1,
                _ => self.file.add_when(&conditions)?,
            };
            self.file.set(Scope::When(index), self.id, value)?;
        }
        Ok(())
    }

    /// Changes the setting where the preset states it for a slot.
    fn put_one(&mut self, slot: usize, value: &Value) -> Result<(), EditError> {
        let states = |index: &usize| {
            let when = &self.file.preset().when[*index];
            when.conditions.hold(&self.slots[slot], self.home)
                && when.settings.iter().any(|one| one.id == self.id)
        };
        let count = self.file.preset().when.len();
        let scope = (0..count).rev().find(states).map_or(Scope::Always, Scope::When);
        if self.inherited[slot] == Some(value) {
            let stated = self.file.clone();
            self.file.unset(scope, self.id)?;
            if self.current(slot) == Some(value) {
                return Ok(());
            }
            *self.file = stated;
        }
        self.file.set(scope, self.id, value)
    }

    /// Conditions that hold for a slot, and for no other that has another value.
    fn tell_apart(&self, slot: usize, wanted: &[Option<Value>]) -> Option<Conditions> {
        let facts = &self.slots[slot];
        let none = Conditions::default;
        let text = |text: &Option<String>| text.iter().cloned().collect::<Vec<_>>();
        let each = [
            Conditions { mode: text(&facts.mode), ..none() },
            Conditions { nozzle: facts.nozzle.into_iter().collect(), ..none() },
            Conditions { nozzle_flow: text(&facts.nozzle_flow), ..none() },
            Conditions { nozzle_material: text(&facts.nozzle_material), ..none() },
            Conditions { extruder: text(&facts.extruder), ..none() },
            Conditions { tool: facts.tool.into_iter().collect(), ..none() },
        ];
        let is_apart = |conditions: &Conditions| {
            *conditions != none()
                && (0..self.slots.len()).all(|other| {
                    wanted[other] == wanted[slot] || !conditions.hold(&self.slots[other], self.home)
                })
        };
        // The two modes of one of several tools.
        let both = Conditions { mode: each[0].mode.clone(), tool: each[5].tool.clone(), ..none() };
        each.into_iter().chain([both]).find(is_apart)
    }
}

/// What a preset itself says about a setting on a printer.
fn own_value<'a>(preset: &'a Preset, facts: &Facts, home: &LibraryId, id: OptionId) -> Option<&'a Value> {
    let when = preset.when.iter().filter(|when| when.conditions.hold(facts, home));
    let mut all = preset.settings.iter().chain(when.flat_map(|when| &when.settings));
    all.rfind(|one| one.id == id).map(|one| &one.value)
}
