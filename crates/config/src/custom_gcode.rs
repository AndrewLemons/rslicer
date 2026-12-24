//! What a user inserts at a height with the layer slider: colour changes, pauses, tool changes and own G-code.

use serde::Deserialize;

/// The insertions of a plate.
///
/// Orca: CustomGCode.hpp::Info
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct CustomGcode {
    #[serde(default, deserialize_with = "or_default")]
    pub mode: Option<ToolMode>,
    /// Sorted by height.
    #[serde(rename = "gcodes")]
    pub items: Vec<CustomGcodeItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct CustomGcodeItem {
    /// The top of the layer that it precedes.
    pub print_z: f64,
    #[serde(rename = "type", deserialize_with = "or_default")]
    pub kind: CustomGcodeKind,
    /// The filament, counted from one, of a colour or tool change.
    pub extruder: i32,
    pub color: String,
    /// The G-code of [`CustomGcodeKind::Custom`], or the message of a pause.
    #[serde(default)]
    pub extra: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
pub enum CustomGcodeKind {
    ColorChange,
    #[serde(rename = "PausePrint")]
    Pause,
    ToolChange,
    /// The printer's `template_custom_gcode`.
    Template,
    Custom,
    #[default]
    Unknown,
}

/// How the printer was used when the items were made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
pub enum ToolMode {
    /// A printer with one extruder.
    SingleExtruder,
    /// Several extruders, with all objects assigned to the same one.
    MultiAsSingle,
    MultiExtruder,
}

/// Names from other versions read as the default.
fn or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    let name = serde_json::Value::deserialize(deserializer)?;
    Ok(T::deserialize(name).unwrap_or_default())
}

impl CustomGcode {
    /// Reads the format of the command line's `--load-custom-gcodes`.
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// The mode, or for old files without one, the mode the items suggest.
    ///
    /// Orca: CustomGCode.cpp::check_mode_for_custom_gcode_per_print_z
    pub fn effective_mode(&self) -> ToolMode {
        let has = |test: fn(&CustomGcodeItem) -> bool| self.items.iter().any(test);
        match self.mode {
            Some(mode) => mode,
            None if has(|i| i.kind == CustomGcodeKind::ToolChange) => ToolMode::MultiAsSingle,
            None if has(|i| i.kind == CustomGcodeKind::ColorChange && i.extruder > 1) => {
                ToolMode::MultiExtruder
            }
            None => ToolMode::SingleExtruder,
        }
    }

    /// The tool changes: the height of the first layer of each new filament, and the filament counted from zero.
    /// Filaments that the printer no longer has become the first one.
    ///
    /// Orca: CustomGCode.cpp::custom_tool_changes
    pub fn tool_changes(&self, filaments: usize) -> impl Iterator<Item = (f64, usize)> {
        self.items.iter().filter(|i| i.kind == CustomGcodeKind::ToolChange).map(move |i| {
            let filament = usize::try_from(i.extruder - 1).ok().filter(|f| *f < filaments);
            (i.print_z, filament.unwrap_or(0))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_orca_files() {
        let text = r##"{"mode": "MultiAsSingle", "gcodes": [
            {"type": "ToolChange", "print_z": 1.2, "color": "#FF0000", "extruder": 2},
            {"type": "ToolChange", "print_z": 2.4, "color": "", "extruder": 9},
            {"type": "PausePrint", "print_z": 3, "color": "", "extruder": 1, "extra": "add nuts"},
            {"type": "FromTheFuture", "print_z": 4, "color": "", "extruder": 1}]}"##;
        let info = CustomGcode::from_json(text).unwrap();
        assert_eq!(info.mode, Some(ToolMode::MultiAsSingle));
        assert_eq!(info.items[2].extra, "add nuts");
        assert_eq!(info.items[3].kind, CustomGcodeKind::Unknown);
        assert_eq!(info.tool_changes(4).collect::<Vec<_>>(), [(1.2, 1), (2.4, 0)]);
        assert!(CustomGcode::from_json("{}").is_err());
    }

    #[test]
    fn mode_of_old_files() {
        let item = |kind, extruder| CustomGcodeItem { kind, extruder, ..Default::default() };
        let mode = |items: &[_]| CustomGcode { mode: None, items: items.to_vec() }.effective_mode();
        use CustomGcodeKind::{ColorChange, ToolChange};
        assert_eq!(mode(&[]), ToolMode::SingleExtruder);
        assert_eq!(mode(&[item(ColorChange, 1)]), ToolMode::SingleExtruder);
        assert_eq!(mode(&[item(ColorChange, 2)]), ToolMode::MultiExtruder);
        assert_eq!(mode(&[item(ColorChange, 2), item(ToolChange, 1)]), ToolMode::MultiAsSingle);
    }
}
