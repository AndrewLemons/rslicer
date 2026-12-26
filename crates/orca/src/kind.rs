//! The three kinds of presets and the settings each of them stores.

use std::fmt;
use std::sync::OnceLock;

use rslicer_config::variants::{Table, is_filament_override};
use rslicer_config::{DynamicConfig, OptionId, Presets, keys};

/// What a preset describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Printer,
    Filament,
    Process,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Printer, Self::Filament, Self::Process];

    /// The name used in files and for directories.
    pub fn name(self) -> &'static str {
        match self {
            Self::Printer => "machine",
            Self::Filament => "filament",
            Self::Process => "process",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// The preset group in the option table.
    pub fn group(self) -> Presets {
        match self {
            Self::Printer => Presets::PRINTER,
            Self::Filament => Presets::FILAMENT,
            Self::Process => Presets::PROCESS,
        }
    }

    /// Whether presets of this kind store the option.
    pub fn has(self, id: OptionId) -> bool {
        id.def().presets.contains(self.group())
    }

    /// The table that this kind's lists of nozzle variants follow.
    pub fn table(self) -> Table {
        match self {
            Self::Printer => Table::Printer,
            Self::Filament => Table::Filament,
            Self::Process => Table::Process,
        }
    }

    /// The option that holds the name of the preset in a combined config.
    pub fn settings_id(self) -> OptionId {
        match self {
            Self::Printer => keys::BOOKKEEPING_PRINTER_PRESET.id,
            Self::Filament => keys::BOOKKEEPING_FILAMENT_PRESETS.id,
            Self::Process => keys::BOOKKEEPING_PROCESS_PRESET.id,
        }
    }

    /// Every option of this kind with its default: what presets without a parent build on. Filaments override no
    /// extruder settings by default.
    pub fn defaults(self) -> &'static DynamicConfig {
        static DEFAULTS: [OnceLock<DynamicConfig>; 3] = [const { OnceLock::new() }; 3];
        DEFAULTS[self as usize].get_or_init(|| {
            let ids = OptionId::all().filter(|id| self.has(*id));
            ids.map(|id| {
                let value = id.default_value();
                let is_override = self == Self::Filament && is_filament_override(id);
                (id, if is_override { value.with_nil(|_| true) } else { value.clone() })
            })
            .collect()
        })
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
