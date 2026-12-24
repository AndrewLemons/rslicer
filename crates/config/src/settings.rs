//! What the generated typed configs have in common.

use crate::dynamic::{DynamicConfig, Lookup};
use crate::enums::BrimType;
use crate::option::OptionId;
use crate::steps::{Step, Steps};
use crate::value::{Fingerprint, Setting, Value};
use crate::{ObjectConfig, PrintConfig, RegionConfig};

/// A field of a typed config, seen without its type.
pub trait Field {
    fn value(&self) -> Value;
    /// Takes over a value; returns whether it had the right type.
    fn set(&mut self, id: OptionId, value: &Value) -> bool;
}

impl<T: Setting> Field for T {
    fn value(&self) -> Value {
        self.to_value()
    }

    fn set(&mut self, id: OptionId, value: &Value) -> bool {
        let read = if T::NULLABLE || !value.has_nil() {
            T::from_value(value)
        } else {
            T::from_value(&value.or_from(id.default_value()))
        };
        read.map(|v| *self = v).is_some()
    }
}

/// The options of one topic; one struct per file in `options/`.
pub trait Group {
    fn ids(&self) -> &'static [OptionId];
    fn field(&self, index: usize) -> &dyn Field;
    fn field_mut(&mut self, index: usize) -> &mut dyn Field;
}

/// A typed config as a sequence of groups.
pub trait Groups {
    fn groups(&self) -> impl Iterator<Item = &dyn Group>;
    fn groups_mut(&mut self) -> impl Iterator<Item = &mut dyn Group>;
}

/// Facts computed from several options, or from less than an option's full value, that a step depends on without
/// reading the options themselves.
///
/// This keeps common edits cheap: moving the infill density from 15 % to 20 % does not touch the walls, but reaching
/// 0 % or 100 % does.
///
/// Orca: PrintObject.cpp::invalidate_state_by_config_options
pub trait Derived {
    fn derived(&self, _step: Step) -> u64 {
        0
    }
}

impl Derived for PrintConfig {}

impl Derived for RegionConfig {
    fn derived(&self, step: Step) -> u64 {
        if step != Step::Walls {
            return 0;
        }
        let density = self.infill.sparse_infill_density.0;
        let facts = [
            density <= 0.0,
            density >= 100.0,
            self.shells.top_surface_density.0 <= 0.0,
            self.shells.top_surface_expansion <= 0.0,
            // Without a speed for it, there is no gap fill.
            self.speed.gap_infill_speed.iter().any(|v| *v <= 0.0),
        ];
        facts.iter().fold(0, |bits, fact| bits << 1 | *fact as u64)
    }
}

impl Derived for ObjectConfig {
    fn derived(&self, step: Step) -> u64 {
        match step {
            // Supports without a gap carry the overhangs, which are then not treated as bridges.
            Step::Slice => (self.support.enable_support && self.support.support_top_z_distance == 0.0) as u64,
            Step::Walls => self.brim_needs_outer_walls_first() as u64,
            _ => 0,
        }
    }
}

impl ObjectConfig {
    /// Whether the first layer prints its outer walls first so that they bond with the brim.
    ///
    /// Orca: PerimeterGenerator.cpp::brim_puts_outer_walls_first
    pub fn brim_needs_outer_walls_first(&self) -> bool {
        self.brim.brim_width > 0.0
            && matches!(
                self.brim.brim_type,
                BrimType::Outer | BrimType::OuterAndInner | BrimType::LeadingEdge
            )
    }
}

/// Operations every typed config supports.
pub trait Settings: Groups + Derived + Default + Clone + PartialEq {
    /// Overwrites the options present in `source`. Values of the wrong type are ignored with a warning; they cannot
    /// occur in configs built through [`DynamicConfig`].
    fn apply(&mut self, source: &(impl Lookup + ?Sized)) {
        for group in self.groups_mut() {
            for (i, id) in group.ids().iter().enumerate() {
                if let Some(value) = source.value(*id)
                    && !group.field_mut(i).set(*id, value)
                {
                    tracing::warn!(option = id.key(), ?value, "ignoring a value of the wrong type");
                }
            }
        }
    }

    fn from_lookup(source: &(impl Lookup + ?Sized)) -> Self {
        let mut config = Self::default();
        config.apply(source);
        config
    }

    /// The options in which two configs differ.
    fn diff(&self, other: &Self) -> Vec<OptionId> {
        let mut out = Vec::new();
        for (a, b) in self.groups().zip(other.groups()) {
            let changed = |(i, _): &(usize, &OptionId)| a.field(*i).value() != b.field(*i).value();
            out.extend(a.ids().iter().enumerate().filter(changed).map(|(_, id)| *id));
        }
        out
    }

    /// The steps that read something that differs from `old`. Those that consume their results are in
    /// [`steps_to_run`](Self::steps_to_run).
    fn changed_steps(&self, old: &Self) -> Steps {
        let direct = self.diff(old).iter().fold(Steps::NONE, |steps, id| steps | id.def().steps);
        direct | Step::ALL.into_iter().filter(|s| self.derived(*s) != old.derived(*s)).collect()
    }

    /// The steps that have to run again when `self` replaces `old`.
    ///
    /// This is less than [`Steps::affected`] of [`changed_steps`](Self::changed_steps): options that only shape the
    /// [inside](crate::OptionDef::internal) of objects leave support alone.
    fn steps_to_run(&self, old: &Self) -> Steps {
        let mut steps = Steps::NONE;
        for def in self.diff(old).iter().map(|id| id.def()) {
            let affected = def.steps.affected();
            let keeps_support = def.internal && !def.steps.contains(Step::Support);
            steps |= if keeps_support { affected.without(Steps::of(&[Step::Support])) } else { affected };
        }
        let derived: Steps = Step::ALL.into_iter().filter(|s| self.derived(*s) != old.derived(*s)).collect();
        steps | derived.affected()
    }

    /// A stable hash of everything `step` reads directly. Together with the fingerprints of the step's inputs it
    /// identifies the step's result.
    fn fingerprint(&self, step: Step) -> u64 {
        let mut h = Fingerprint::new(step as u64);
        for group in self.groups() {
            for (i, id) in group.ids().iter().enumerate() {
                if id.def().steps.contains(step) {
                    group.field(i).value().hash_into(&mut h);
                }
            }
        }
        h.u64(self.derived(step));
        h.finish()
    }

    fn to_dynamic(&self) -> DynamicConfig {
        self.groups()
            .flat_map(|g| {
                g.ids().iter().enumerate().map(|(i, id)| (*id, g.field(i).value())).collect::<Vec<_>>()
            })
            .collect()
    }
}

impl Settings for RegionConfig {}
impl Settings for ObjectConfig {}
impl Settings for PrintConfig {}
