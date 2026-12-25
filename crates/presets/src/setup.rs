//! What is chosen for a print. Plain data: [`Libraries`](crate::Libraries) knows what the ids stand for.

use rslicer_config::DynamicConfig;

use crate::names::PresetKey;
use crate::preset::Installed;

/// A printer, a process and filaments, with what was changed since they were saved.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub printer: PrinterInUse,
    pub process: Choice,
    /// By slot: the first is filament 1 of the project.
    pub filaments: Vec<Choice>,
    /// What the project sets for itself. It goes before all presets and their edits.
    pub project: DynamicConfig,
}

/// A chosen preset.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub preset: PresetKey,
    /// Changes that are not saved in the preset; they replace what the preset resolves to.
    ///
    /// Most settings are lists with a slot for each tool or nozzle variant. A change with one slot is for all of them. One
    /// with more is slot by slot, and leaves out with `nil` what it does not change.
    pub edits: DynamicConfig,
}

/// The chosen printer.
#[derive(Clone, Debug, PartialEq)]
pub struct PrinterInUse {
    /// One of the user's printers, or a model.
    pub preset: PresetKey,
    /// What is installed. Fields that are empty are those of the preset's `[installed]`, or what the model comes with.
    pub installed: Installed,
    /// As [`Choice::edits`].
    pub edits: DynamicConfig,
}

impl From<PresetKey> for Choice {
    fn from(preset: PresetKey) -> Self {
        Self { preset, edits: DynamicConfig::new() }
    }
}

impl From<PresetKey> for PrinterInUse {
    fn from(preset: PresetKey) -> Self {
        Self { preset, installed: Installed::default(), edits: DynamicConfig::new() }
    }
}

impl Setup {
    /// The presets as they are saved.
    pub fn new(
        printer: PresetKey,
        process: PresetKey,
        filaments: impl IntoIterator<Item = PresetKey>,
    ) -> Self {
        Self {
            printer: printer.into(),
            process: process.into(),
            filaments: filaments.into_iter().map(Into::into).collect(),
            project: DynamicConfig::new(),
        }
    }
}
