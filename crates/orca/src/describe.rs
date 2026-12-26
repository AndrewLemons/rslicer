//! What OrcaSlicer and Bambu Studio want to know about the presets of a project, so that they open it with the right ones.

use rslicer_config::DynamicConfig;
use rslicer_presets::{ChainError, Composition, Facts, Kind, Libraries, PresetKey, Setup};

/// For `threemf::Foreign`.
#[derive(Clone, Debug, Default)]
pub struct Described {
    /// The names of the presets, what they inherit, what differs, and for what printers they are. Together with the settings of
    /// the composition this is a complete configuration of Orca, also for the head of G-code.
    pub options: DynamicConfig,
    /// The presets that Orca does not have, as JSON.
    pub presets: Vec<(Kind, String)>,
}

/// Describes a setup. `composition` is that of the setup with the same libraries, those of the document included.
pub fn describe(
    _libraries: &Libraries,
    _setup: &Setup,
    _composition: &Composition,
) -> Result<Described, ChainError> {
    todo!("write for Orca")
}

/// One preset as a JSON file for OrcaSlicer or Bambu Studio, with the values that it has where the facts hold. `facts` has one
/// for each slot, as from [`Part::facts`](rslicer_presets::Part::facts).
pub fn preset_json(
    _libraries: &Libraries,
    _kind: Kind,
    _key: &PresetKey,
    _facts: &[Facts],
) -> Result<String, ChainError> {
    todo!("write for Orca")
}
