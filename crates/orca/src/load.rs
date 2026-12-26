//! Presets from files that are given by path, as on the command line.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::{ConfigFile, DynamicConfig, FileError, LoadReport, Lookup, keys};

use crate::inherit;
use crate::kind::Kind;
use crate::library::Library;
use crate::pack::PackError;
use crate::preset::{Origin, Preset};
use crate::vendor::{self, VendorError};
pub(crate) use crate::vendor::{FILAMENT_LIBRARY, read};

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("{}: {source}", path.display())]
    File { path: PathBuf, source: FileError },
    #[error("{}: not a printer, filament or process preset", .0.display())]
    UnknownKind(PathBuf),
    #[error("the {kind} preset `{name}` needs `{parent}`, which cannot be found")]
    NoParent { kind: Kind, name: String, parent: String },
    #[error("the {kind} preset `{0}` inherits from itself", kind = .1)]
    Loop(String, Kind),
    #[error(transparent)]
    Vendor(#[from] VendorError),
    #[error(transparent)]
    Library(#[from] PackError),
}

/// A preset from a file, and what was wrong with it.
#[derive(Debug)]
pub struct Loaded {
    pub preset: Preset,
    pub report: LoadReport,
}

/// Finds the parents of presets that are not part of a tree of vendor profiles.
pub trait Parents {
    fn find_parent(&self, kind: Kind, name: &str) -> Result<Option<Arc<Preset>>, PackError>;
}

impl Parents for Library {
    fn find_parent(&self, kind: Kind, name: &str) -> Result<Option<Arc<Preset>>, PackError> {
        self.find_or_generic(kind, name).map(|preset| Preset::from_system(preset).map(Arc::new)).transpose()
    }
}

/// Reads a preset file with everything it inherits.
///
/// Files of vendors, whose `from` is `system`, find their parents in the tree of profiles they lie in, if it has a
/// manifest. All others get theirs from `parents`.
///
/// Orca: OrcaSlicer.cpp::CLI::run, PresetBundle.cpp::resolve_preset_config
pub fn load_file(path: &Path, parents: &impl Parents) -> Result<Loaded, LoadError> {
    let (file, report) = read(path)?;
    let kind = kind_of(&file).ok_or_else(|| LoadError::UnknownKind(path.to_owned()))?;
    let preset = resolve(path, kind, file, parents)?;
    Ok(Loaded { preset, report })
}

fn resolve(path: &Path, kind: Kind, file: ConfigFile, parents: &impl Parents) -> Result<Preset, LoadError> {
    let name: Arc<str> = file.meta.name.as_str().into();
    let filament_id = file.meta.filament_id.clone().unwrap_or_default();
    let inherits = file.config.get(keys::INHERITS).filter(|name| !name.is_empty());
    let is_system = file.meta.from == "system";
    let mut preset = Preset {
        kind,
        name,
        origin: Origin::File,
        parent: None,
        filament_id: filament_id.into(),
        config: DynamicConfig::new(),
    };
    if is_system && let Some(config) = vendor::resolve(path, kind, &file) {
        preset.config = config?;
        return Ok(preset);
    }
    let parent = match &inherits {
        Some(parent) => {
            let missing =
                || LoadError::NoParent { kind, name: preset.name.to_string(), parent: parent.to_string() };
            Some(parents.find_parent(kind, parent)?.ok_or_else(missing)?)
        }
        None => None,
    };
    if is_system {
        // Vendors' presets are complete in themselves, wherever their parents come from.
        let base = parent.as_ref().map_or(kind.defaults(), |parent| &parent.config);
        preset.config = inherit::derive(kind, base, &[], &file.config);
        inherit::complete(kind, &mut preset.config, true);
    } else {
        preset.config = inherit::derive_user(kind, parent.as_ref().map(|p| &p.config), &file.config);
        if preset.filament_id.is_empty()
            && let Some(parent) = &parent
        {
            preset.filament_id = parent.filament_id.clone();
        }
        preset.parent = parent;
    }
    Ok(preset)
}

/// The kind a file states, or else the one whose name it holds.
///
/// Orca: PresetBundle.cpp::load_config_from_json
pub(crate) fn kind_of(file: &ConfigFile) -> Option<Kind> {
    match &file.meta.kind {
        Some(kind) if !kind.is_empty() => Kind::from_name(kind),
        _ => [Kind::Printer, Kind::Process, Kind::Filament]
            .into_iter()
            .find(|kind| file.config.contains(kind.settings_id())),
    }
}
