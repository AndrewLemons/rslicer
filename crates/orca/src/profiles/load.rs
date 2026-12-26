//! Presets from files that are given by path, as on the command line of Orca.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::variants::{apply_child, fit_to_tables, set_extruder_count};
use rslicer_config::{ConfigFile, DynamicConfig, Lookup, keys};

use super::library::Library;
use super::pack::PackError;
use super::preset::Preset;
use crate::inherit::normalize;
use crate::kind::Kind;
use crate::vendor::{self, VendorError};

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("{}: not a printer, filament or process preset", .0.display())]
    UnknownKind(PathBuf),
    #[error(transparent)]
    Vendor(#[from] VendorError),
    #[error(transparent)]
    Library(#[from] PackError),
}

/// Reads a preset file with everything it inherits. Files of vendors find their parents in the tree of profiles they lie in,
/// all others in the library.
///
/// Orca: OrcaSlicer.cpp::CLI::run, PresetBundle.cpp::resolve_preset_config
pub fn load_file(path: &Path, library: &Library) -> Result<Preset, LoadError> {
    let (file, _) = vendor::read(path)?;
    let kind = kind_of(&file).ok_or_else(|| LoadError::UnknownKind(path.to_owned()))?;
    let name: Arc<str> = file.meta.name.as_str().into();
    let filament_id: Arc<str> = file.meta.filament_id.clone().unwrap_or_default().into();
    if file.meta.from == "system"
        && let Some(config) = vendor::resolve(path, kind, &file)
    {
        return Ok(Preset { kind, name, parent: None, filament_id, config: config? });
    }
    let parent = match file.config.get(keys::BOOKKEEPING_INHERITS).filter(|name| !name.is_empty()) {
        Some(parent) => {
            let missing =
                || VendorError::NoParent { kind, name: name.to_string(), parent: parent.to_string() };
            Some(Arc::new(Preset::new(library.find_or_generic(kind, &parent).ok_or_else(missing)?)?))
        }
        None => None,
    };
    let config = derive_user(kind, parent.as_ref().map(|parent| &parent.config), &file.config);
    let filament_id = match &parent {
        Some(parent) if filament_id.is_empty() => parent.filament_id.clone(),
        _ => filament_id,
    };
    Ok(Preset { kind, name, parent, filament_id, config })
}

/// The kind a file states, or else the one whose name it holds.
///
/// Orca: PresetBundle.cpp::load_config_from_json
fn kind_of(file: &ConfigFile) -> Option<Kind> {
    match &file.meta.kind {
        Some(kind) if !kind.is_empty() => Kind::from_name(kind),
        _ => [Kind::Printer, Kind::Process, Kind::Filament]
            .into_iter()
            .find(|kind| file.config.contains(kind.settings_id())),
    }
}

/// Layers a user's preset over its parent, or over the defaults. Slots of lists that it leaves unset follow the parent.
///
/// Orca: Preset.cpp::PresetCollection::resolve_user_preset
fn derive_user(kind: Kind, parent: Option<&DynamicConfig>, own: &DynamicConfig) -> DynamicConfig {
    let mut own = own.clone();
    own.retain(|id, _| kind.has(id));
    let mut config;
    match parent {
        Some(parent) => {
            config = parent.clone();
            let nozzles =
                |config: &DynamicConfig| config.get(keys::NOZZLE_DIAMETER).map_or(0, |list| list.len());
            if kind == Kind::Printer && nozzles(&own) > nozzles(parent) {
                set_extruder_count(&mut config, nozzles(&own));
            }
            fit_to_tables(&mut own, false);
            apply_child(&mut config, &own, kind.table());
            if kind == Kind::Printer {
                fit_to_tables(&mut config, false);
            }
        }
        None => {
            config = kind.defaults().clone();
            config.apply(&own);
            fit_to_tables(&mut config, true);
        }
    }
    normalize(kind, &mut config);
    config
}
