//! The rules of `docs/PRESETS.md` in their simplest form, to check the conversion against.

use std::collections::{BTreeMap, HashMap};

use rslicer_config::{OptionId, Value};

use super::model::{Extruder, Facts, Flow, Id, Mode, NewLibrary, NewPreset};
use crate::kind::Kind;

/// What is known about the printer being printed with.
#[derive(Clone, Debug)]
pub struct Context {
    /// The printer and the presets that it extends.
    pub printer: Vec<Id>,
    pub nozzle: u32,
    pub nozzle_flow: Flow,
    pub nozzle_material: Option<&'static str>,
    pub extruder: Extruder,
    /// Counted from one.
    pub tool: u8,
    pub mode: Mode,
}

/// Whether all facts hold. The process is left to the caller, since only filaments have one.
pub fn holds(facts: &Facts, context: &Context) -> bool {
    fn any<T: PartialEq>(list: &[T], value: &T) -> bool {
        list.is_empty() || list.contains(value)
    }
    (facts.printer.is_empty() || facts.printer.iter().any(|id| context.printer.contains(id)))
        && any(&facts.nozzle, &context.nozzle)
        && any(&facts.nozzle_flow, &context.nozzle_flow)
        && (facts.nozzle_material.is_empty()
            || context.nozzle_material.is_some_and(|material| facts.nozzle_material.contains(&material)))
        && any(&facts.extruder, &context.extruder)
        && any(&facts.tool, &context.tool)
        && any(&facts.mode, &context.mode)
}

pub fn is_offered(preset: &NewPreset, context: &Context) -> bool {
    preset.offered.is_empty() || preset.offered.iter().any(|facts| holds(facts, context))
}

pub struct Resolver<'a> {
    presets: HashMap<(Kind, &'a Id), &'a NewPreset>,
}

impl<'a> Resolver<'a> {
    pub fn new(library: &'a NewLibrary) -> Self {
        Self { presets: library.presets.iter().map(|preset| ((preset.kind, &preset.id), preset)).collect() }
    }

    pub fn get(&self, kind: Kind, id: &'a Id) -> Option<&'a NewPreset> {
        self.presets.get(&(kind, id)).copied()
    }

    /// A preset and those it extends, from the root down. `None` if one is missing or extends itself.
    pub fn chain(&self, kind: Kind, id: &'a Id) -> Option<Vec<&'a NewPreset>> {
        let mut chain = vec![self.get(kind, id)?];
        while let Some(parent) = &chain[chain.len() - 1].extends {
            if chain.len() > 16 {
                return None;
            }
            chain.push(self.get(kind, parent)?);
        }
        chain.reverse();
        Some(chain)
    }

    /// The settings that the presets of a chain state in a context.
    pub fn resolve(&self, chain: &[&'a NewPreset], context: &Context) -> BTreeMap<OptionId, &'a Value> {
        let mut settings = BTreeMap::new();
        for preset in chain {
            settings.extend(preset.settings.iter().map(|(id, value)| (*id, value)));
            for when in preset.when.iter().filter(|when| holds(&when.facts, context)) {
                settings.extend(when.settings.iter().map(|(id, value)| (*id, value)));
            }
        }
        settings
    }
}
