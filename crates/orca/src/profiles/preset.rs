//! A preset with all its settings.

use std::sync::Arc;

use rslicer_config::{DynamicConfig, Lookup, OptionId, keys};

use super::library::SystemPreset;
use super::pack::PackError;
use crate::kind::Kind;

/// A preset as saved, with the settings of its parents merged in.
#[derive(Clone, Debug)]
pub struct Preset {
    pub kind: Kind,
    pub name: Arc<str>,
    /// The preset this one follows. Those of vendors are complete in themselves and have none; see [`SystemPreset::parent`]
    /// for how vendors share settings between them.
    pub parent: Option<Arc<Preset>>,
    /// For filaments: the id by which printers know them.
    pub filament_id: Arc<str>,
    /// Every setting of the kind.
    pub config: DynamicConfig,
}

impl Preset {
    pub fn new(preset: SystemPreset) -> Result<Self, PackError> {
        Ok(Self {
            kind: preset.kind(),
            name: preset.name().into(),
            parent: None,
            filament_id: preset.filament_id().into(),
            config: preset.resolve()?,
        })
    }
}

/// The settings that differ between presets, leaving out those that say what a preset is rather than what it does.
pub(super) fn changes(config: &impl Lookup, base: &DynamicConfig) -> Vec<OptionId> {
    /// Orca: PresetBundle.cpp::ignore_settings_list
    const IDENTITY: [OptionId; 4] = [
        keys::BOOKKEEPING_INHERITS.id,
        keys::BOOKKEEPING_PROCESS_PRESET.id,
        keys::BOOKKEEPING_FILAMENT_PRESETS.id,
        keys::BOOKKEEPING_PRINTER_PRESET.id,
    ];
    base.iter()
        .filter(|(id, value)| !IDENTITY.contains(id) && config.value(*id).is_some_and(|own| own != *value))
        .map(|(id, _)| id)
        .collect()
}
