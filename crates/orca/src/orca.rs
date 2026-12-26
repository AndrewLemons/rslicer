//! Taking over the presets and choices from an installed OrcaSlicer or Bambu Studio. Its files are only read.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::{DynamicConfig, List, Lookup, Value, keys};
use serde_json::Value as Json;

use crate::bundle::{self, BundleError, Contents, Imported};
use crate::catalog::{Catalog, Enabled, EnabledPrinter, Entry, Files};
use crate::kind::Kind;
use crate::pack::PackError;
use crate::preset::Origin;
use crate::selection::{Choice, Selection};

/// What an installation has chosen: `OrcaSlicer.conf` or `BambuStudio.conf`.
#[derive(Clone, Debug, Default)]
pub struct OrcaSettings {
    pub enabled: Enabled,
    /// The printer used last.
    pub printer: String,
    /// What was last used with each printer.
    pub last_used: Vec<LastUsed>,
    /// The folder of the account that was signed in.
    account: String,
}

/// The presets last used with a printer, by name.
#[derive(Clone, Debug, Default)]
pub struct LastUsed {
    pub printer: String,
    pub process: String,
    pub filaments: Vec<String>,
    /// Colours, flush volumes and other options of the project.
    pub project: DynamicConfig,
}

impl OrcaSettings {
    pub(crate) fn account(&self) -> &str {
        &self.account
    }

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
        let mut enabled = Enabled::default();
        for entry in list(&json["models"]) {
            let nozzles = str(&entry["nozzle_diameter"]);
            enabled.printers.extend(nozzles.split(';').filter(|n| !n.is_empty()).map(|nozzle| {
                EnabledPrinter {
                    vendor: str(&entry["vendor"]).into(),
                    model: str(&entry["model"]).into(),
                    nozzle: nozzle.trim_matches('"').into(),
                }
            }));
        }
        enabled.filaments.extend(list(&json["filaments"]).iter().map(|name| str(name).to_owned()));
        Ok(Self {
            enabled,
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
            (keys::FILAMENT_COLOUR, "filament_colors"),
            (keys::FILAMENT_MULTI_COLOUR, "filament_multi_colors"),
            (keys::FILAMENT_COLOUR_TYPE, "filament_color_types"),
        ] {
            project.set(key, strings(source));
        }
        for (key, source) in [
            (keys::FLUSH_VOLUMES_MATRIX, "flush_volumes_matrix"),
            (keys::FLUSH_VOLUMES_VECTOR, "flush_volumes_vector"),
            (keys::FLUSH_MULTIPLIER, "flush_multiplier"),
        ] {
            project.set(key, numbers(source));
        }
        // The first entry stands for the usual plate.
        let choices = keys::CURR_BED_TYPE.id.def().choices;
        if let Some(bed) =
            field("curr_bed_type").parse().ok().and_then(|i: usize| choices.get(i.checked_sub(1)?))
        {
            // Plates of newer versions keep the default.
            let _ = project.set_text(keys::CURR_BED_TYPE.id, bed.value);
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

impl Catalog {
    /// Copies the user presets and bundles of an installed Orca or Bambu Studio. `folder` is its data folder, or the
    /// folder of one account in it. Presets whose name is taken are skipped and reported.
    pub fn import_installation(&mut self, folder: &Path) -> Result<Imported, BundleError> {
        self.folder()?;
        let mut imported = Imported::default();
        for account in accounts(folder) {
            // Bundles come first, since presets can be based on them.
            for (id, metadata) in bundle::list(&account) {
                if self.bundles().iter().any(|bundle| bundle.metadata.id == metadata.id) {
                    continue;
                }
                let name = id.rsplit('/').next().unwrap_or(&id);
                let contents = Contents::from_folder(&account.join(&id));
                let mut structure = serde_json::to_value(&metadata).expect("plain fields");
                if metadata.id.is_empty() {
                    structure["id"] = name.into();
                }
                let more = self.import_contents(&contents, &structure, name)?;
                imported.presets.extend(more.presets);
                imported.warnings.extend(more.warnings);
            }
            let mut files = Files::default();
            files.read_folder(&account, &Origin::User, false);
            let more = self.import_files(files, |_, _| false)?;
            imported.presets.extend(more.presets);
            imported.warnings.extend(more.warnings);
        }
        Ok(imported)
    }

    /// The project that Orca would start with for one of the printers in its settings. Presets that are not here are
    /// replaced by suitable ones. `None` if the printer is not here.
    pub fn restore(&self, last: &LastUsed) -> Result<Option<Selection>, PackError> {
        let Some(printer) = self.find(Kind::Printer, &last.printer) else { return Ok(None) };
        let mut selection = self.start(printer.preset()?)?;
        if let Some(process) = self.find(Kind::Process, &last.process) {
            selection.process = process.preset()?.into();
        }
        let colors = last.project.get_or_default(keys::FILAMENT_COLOUR);
        let fallback = selection.filaments.first().cloned();
        let mut selection = Selection::new(selection.printer, selection.process, Vec::<Choice>::new());
        for (i, name) in last.filaments.iter().enumerate() {
            let known = self.find(Kind::Filament, name).map(Entry::preset).transpose()?.map(Choice::from);
            let Some(filament) = known.or_else(|| fallback.clone()) else { continue };
            let color = colors.get(i).filter(|color| !color.is_empty());
            selection.add_filament_with_color(filament, color.map_or(crate::selection::DEFAULT_COLOR, |c| c));
        }
        for (id, value) in last.project.iter() {
            let has_length = |value: Option<&Value>| value.and_then(Value::list_len);
            if id != keys::FILAMENT_COLOUR.id && value.list_len() == has_length(selection.project.value(id)) {
                selection.project.set_value(id, value.clone()).expect("both are values of the option");
            }
        }
        self.adapt(&mut selection)?;
        Ok(Some(selection))
    }
}

/// The folders with user presets, the one in use first.
fn accounts(folder: &Path) -> Vec<PathBuf> {
    let has_presets = |folder: &Path| Kind::ALL.iter().any(|kind| folder.join(kind.name()).is_dir());
    if has_presets(folder) {
        return vec![folder.to_owned()];
    }
    let Ok(entries) = fs::read_dir(folder.join("user")) else { return Vec::new() };
    let mut accounts: Vec<_> =
        entries.filter_map(|entry| Some(entry.ok()?.path())).filter(|path| has_presets(path)).collect();
    let current = OrcaSettings::read(folder).map(|settings| settings.account).unwrap_or_default();
    let current = if current.is_empty() { "default" } else { &current };
    accounts.sort_by_key(|path| (path.file_name() != Some(current.as_ref()), path.clone()));
    accounts
}
