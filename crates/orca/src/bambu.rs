//! The ids by which printers of Bambu Lab know filaments and themselves. They are in the presets: `codes.bambu`.

use rslicer_presets::{Facts, Kind, Libraries, PresetKey};

const MAKER: &str = "bambu";

/// What the printer calls a filament or itself: `GFA00`, `C12`. `None` if it does not know it.
pub fn code(_libraries: &Libraries, _kind: Kind, _key: &PresetKey) -> Option<String> {
    _ = MAKER;
    todo!("codes of presets")
}

/// The presets with a code, the most general ones first. Those of the user have the code of what they extend.
pub fn with_code(_libraries: &Libraries, _kind: Kind, _code: &str) -> Vec<PresetKey> {
    todo!("codes of presets")
}

/// The id of a preset in the cloud of Bambu Lab for a printer, which printers want together with that of the filament. Presets
/// of users have none, and the printer does without.
pub fn setting_id(_libraries: &Libraries, _kind: Kind, _key: &PresetKey, _facts: &Facts) -> Option<String> {
    todo!("codes of presets")
}
