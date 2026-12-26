//! What an installed OrcaSlicer or Bambu Studio has chosen. Its files are only read.

use std::path::Path;
use std::sync::Arc;
use std::{fs, io};

use rslicer_config::enums::BedType;
use rslicer_config::{ConfigEnum, DynamicConfig, List, keys};
use serde_json::Value as Json;

/// What an installation has chosen: `OrcaSlicer.conf` or `BambuStudio.conf`.
#[derive(Clone, Debug, Default)]
pub(crate) struct OrcaSettings {
    pub printers: Vec<Enabled>,
    /// Names of filament presets that lists show.
    pub filaments: Vec<String>,
    /// The printer used last.
    pub printer: String,
    /// What was last used with each printer.
    pub last_used: Vec<LastUsed>,
    /// The folder of the account that was signed in.
    pub account: String,
}

/// A printer that the user picked from all there are.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Enabled {
    pub model: String,
    /// Sizes, some with words: `0.4 HF`.
    pub nozzle: String,
}

/// The presets last used with a printer, by name.
#[derive(Clone, Debug, Default)]
pub(crate) struct LastUsed {
    pub printer: String,
    pub process: String,
    pub filaments: Vec<String>,
    /// Colours, flush volumes and other options of the project.
    pub project: DynamicConfig,
}

impl OrcaSettings {
    /// Reads the settings from the folder that holds them.
    pub fn read(folder: &Path) -> io::Result<Self> {
        let missing = || io::Error::new(io::ErrorKind::NotFound, "no OrcaSlicer.conf or BambuStudio.conf");
        let files = ["OrcaSlicer.conf", "BambuStudio.conf"].map(|name| folder.join(name));
        let path = files.iter().find(|path| path.is_file()).ok_or_else(missing)?;
        Self::parse(&fs::read_to_string(path)?)
    }

    /// Orca: AppConfig.cpp::AppConfig::load
    pub fn parse(text: &str) -> io::Result<Self> {
        // A checksum follows the JSON.
        let end = text.rfind('}').map_or(text.len(), |i| i + 1);
        let json: Json = serde_json::from_str(&text[..end])?;
        let mut printers = Vec::new();
        for entry in list(&json["models"]) {
            let nozzles = str(&entry["nozzle_diameter"]);
            printers.extend(nozzles.split(';').filter(|n| !n.is_empty()).map(|nozzle| Enabled {
                model: str(&entry["model"]).into(),
                nozzle: nozzle.trim_matches('"').into(),
            }));
        }
        Ok(Self {
            printers,
            filaments: list(&json["filaments"]).iter().map(|name| str(name).to_owned()).collect(),
            printer: str(&json["presets"]["machine"]).into(),
            last_used: list(&json["orca_presets"]).iter().map(LastUsed::parse).collect(),
            account: str(&json["app"]["preset_folder"]).into(),
        })
    }
}

impl LastUsed {
    /// Orca: PresetBundle.cpp::load_selections
    fn parse(json: &Json) -> Self {
        let field = |key: &str| str(&json[key]);
        let more = (1..).map(|i| field(&format!("filament_{i:02}"))).take_while(|name| !name.is_empty());
        let filaments: Vec<_> =
            Some(field("filament")).filter(|name| !name.is_empty()).into_iter().chain(more).collect();
        let mut project = DynamicConfig::new();
        let strings = |key| field(key).split(',').map(Arc::from).collect::<List<Arc<str>>>();
        let numbers = |key| field(key).split('|').map_while(|n| n.parse().ok()).collect::<List<f64>>();
        for (key, source) in [
            (keys::PROJECT_FILAMENT_COLORS, "filament_colors"),
            (keys::PROJECT_FILAMENT_MULTI_COLORS, "filament_multi_colors"),
            (keys::PROJECT_FILAMENT_COLOR_TYPES, "filament_color_types"),
        ] {
            project.set(key, strings(source));
        }
        for (key, source) in [
            (keys::PROJECT_FLUSH_VOLUMES, "flush_volumes_matrix"),
            (keys::PROJECT_FLUSH_LOAD_UNLOAD_VOLUMES, "flush_volumes_vector"),
            (keys::PROJECT_FLUSH_MULTIPLIER, "flush_multiplier"),
        ] {
            project.set(key, numbers(source));
        }
        // The first entry stands for the usual plate.
        // The first of the enum stands for no choice. Plates of newer versions keep the default.
        let bed = field("curr_bed_type").parse().ok().and_then(BedType::from_index);
        if let Some(bed) = bed.filter(|bed| *bed != BedType::Default) {
            project.set(keys::BED_TYPE, bed);
        }
        Self {
            printer: field("machine").into(),
            process: field("process").into(),
            filaments: filaments.into_iter().map(Into::into).collect(),
            project,
        }
    }
}

fn str(json: &Json) -> &str {
    json.as_str().unwrap_or_default()
}

fn list(json: &Json) -> &[Json] {
    json.as_array().map_or(&[], Vec::as_slice)
}
