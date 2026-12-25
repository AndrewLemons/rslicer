//! A preset with all its settings.

use std::sync::Arc;

use rslicer_config::{DynamicConfig, Lookup, OptionId, keys};

use crate::kind::Kind;
use crate::library::{Library, SystemId, SystemPreset};
use crate::pack::PackError;

/// Where a preset is from, and with that who may change it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    /// Defaults, for when nothing is chosen.
    Default,
    /// A vendor. Cannot be changed.
    System(SystemId),
    /// Made by the user.
    User,
    /// Part of a bundle that the user imported. Cannot be changed.
    Bundle(Arc<str>),
    /// Stored in the current project.
    Project,
    /// Read from a file given on the command line.
    File,
}

impl Origin {
    pub fn is_system(&self) -> bool {
        matches!(self, Self::System(_))
    }
}

/// A preset as saved, with the settings of its parents merged in.
#[derive(Clone, Debug)]
pub struct Preset {
    pub kind: Kind,
    pub name: Arc<str>,
    pub origin: Origin,
    /// The preset this one follows. System presets are complete in themselves and have none; see
    /// [`SystemPreset::parent`] for how vendors share settings between them.
    pub parent: Option<Arc<Preset>>,
    /// For filaments: the id by which printers know them.
    pub filament_id: Arc<str>,
    /// Every setting of the kind.
    pub config: DynamicConfig,
}

impl Preset {
    /// The defaults of the slicer.
    pub fn default(kind: Kind) -> Self {
        let name = match kind {
            Kind::Printer => "Default Printer",
            Kind::Filament => "Default Filament",
            Kind::Process => "Default Setting",
        };
        Self {
            kind,
            name: name.into(),
            origin: Origin::Default,
            parent: None,
            filament_id: "".into(),
            config: kind.defaults().clone(),
        }
    }

    pub fn from_system(preset: SystemPreset) -> Result<Self, PackError> {
        Ok(Self {
            kind: preset.kind(),
            name: preset.name().into(),
            origin: Origin::System(preset.id),
            parent: None,
            filament_id: preset.filament_id().into(),
            config: preset.resolve()?,
        })
    }

    /// The system preset that this one is, or builds on.
    pub fn system<'a>(&self, library: &'a Library) -> Option<SystemPreset<'a>> {
        match self.origin {
            Origin::System(id) => Some(library.preset(id)),
            _ => self.parent.as_ref()?.system(library),
        }
    }

    /// The settings that differ from the parent's.
    pub fn changes(&self) -> Vec<OptionId> {
        self.parent.as_ref().map_or_else(Vec::new, |parent| changes(&self.config, &parent.config))
    }
}

/// The settings that differ between presets, leaving out those that say what a preset is rather than what it does.
pub fn changes(config: &impl Lookup, base: &DynamicConfig) -> Vec<OptionId> {
    base.iter()
        .filter(|(id, value)| !is_identity(*id) && config.value(*id).is_some_and(|own| own != *value))
        .map(|(id, _)| id)
        .collect()
}

/// Orca: PresetBundle.cpp::ignore_settings_list
pub(crate) fn is_identity(id: OptionId) -> bool {
    [
        keys::INHERITS.id,
        keys::PRINT_SETTINGS_ID.id,
        keys::FILAMENT_SETTINGS_ID.id,
        keys::PRINTER_SETTINGS_ID.id,
    ]
    .contains(&id)
}
