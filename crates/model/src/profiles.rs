//! The older way in which a project knows its settings: whole configurations under the names of Orca's presets.
//!
//! What a project uses is [`Document::setup`](crate::Document::setup). This is what files without it are read into, and what
//! the application works with until it has moved to presets of `rslicer-presets`. It goes away then.

use std::sync::Arc;

use rslicer_config::{DynamicConfig, Lookup, OptionId, Value};

use crate::Shared;
use crate::setup::{self, Color};

/// A chosen preset and what the user changed since.
///
/// It holds the values of the preset, not just its name, so that a project means the same without the library it was made
/// with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    pub name: Arc<str>,
    /// The values of the preset.
    pub base: Shared<DynamicConfig>,
    /// Values that differ from the preset.
    pub changes: DynamicConfig,
}

impl Lookup for Profile {
    fn value(&self, id: OptionId) -> Option<&Value> {
        self.changes.value(id).or_else(|| self.base.value(id))
    }
}

impl Profile {
    pub fn new(name: impl Into<Arc<str>>, base: impl Into<Shared<DynamicConfig>>) -> Self {
        Self { name: name.into(), base: base.into(), changes: DynamicConfig::new() }
    }

    /// Changes a value. One that equals the preset's is not a change.
    pub fn set(&mut self, id: OptionId, value: Value) -> Result<(), rslicer_config::SetError> {
        if self.base.value(id) == Some(&value) {
            self.changes.remove(id);
            return Ok(());
        }
        self.changes.set_value(id, value)
    }

    /// All values, with the changes applied.
    pub fn resolved(&self) -> DynamicConfig {
        let mut all = (*self.base).clone();
        all.apply(&self.changes);
        all
    }

    /// Bases the same values on other ones, for example after the preset was found in the library. What the new preset does
    /// not mention counts as changed.
    pub fn rebase(&mut self, name: impl Into<Arc<str>>, base: impl Into<Shared<DynamicConfig>>) {
        let (all, base) = (self.resolved(), base.into());
        self.changes =
            all.iter().filter(|(id, v)| base.value(*id) != Some(v)).map(|(id, v)| (id, v.clone())).collect();
        (self.name, self.base) = (name.into(), base);
    }
}

/// Printer, process and filaments of a project.
#[derive(Clone, Debug, PartialEq)]
pub struct Profiles {
    pub printer: Profile,
    pub process: Profile,
    /// By slot. Mixed filaments are slots as well and come after the real ones; see [`mixed::MixedFilaments`].
    pub filaments: Vec<Profile>,
    /// Options of the project itself, such as colours, flush volumes, bed type and mixtures. Those about filaments have an
    /// element for each slot.
    pub project: DynamicConfig,
}

impl Default for Profiles {
    fn default() -> Self {
        Self {
            printer: Profile::default(),
            process: Profile::default(),
            filaments: vec![Profile::default()],
            project: DynamicConfig::new(),
        }
    }
}

impl Profiles {
    /// The colour of a filament slot.
    pub fn color(&self, slot: usize) -> Option<Color> {
        setup::color(&self.project, slot)
    }

    /// Gives a slot a single colour.
    pub fn set_color(&mut self, slot: usize, color: Color) {
        setup::set_color(&mut self.project, slot, self.filaments.len(), color);
    }

    pub(crate) fn add_filament(&mut self, profile: Profile, color: Color) -> usize {
        let slot = self.filaments.len();
        self.filaments.push(profile);
        setup::add_slot(&mut self.project, slot, color);
        slot
    }
}

#[cfg(test)]
mod tests {
    use rslicer_config::keys;

    use super::*;

    #[test]
    fn changes_are_relative_to_the_preset() {
        let mut base = DynamicConfig::new();
        base.set(keys::WALL_LOOPS, 2);
        base.set(keys::LAYER_HEIGHT, 0.2);
        let mut profile = Profile::new("Fine", base.clone());
        profile.set(keys::WALL_LOOPS.id, Value::Int(4)).unwrap();
        assert_eq!((profile.get(keys::WALL_LOOPS), profile.get(keys::LAYER_HEIGHT)), (Some(4), Some(0.2)));
        base.set(keys::WALL_LOOPS, 4);
        base.set(keys::LAYER_HEIGHT, 0.1);
        profile.rebase("Other", base);
        assert_eq!(profile.changes.ids().collect::<Vec<_>>(), [keys::LAYER_HEIGHT.id]);
        profile.set(keys::LAYER_HEIGHT.id, Value::Float(0.1)).unwrap();
        assert!(profile.changes.is_empty());
    }
}
