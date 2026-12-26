//! Presets from files that are given by path, as on the command line.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use rslicer_config::{ConfigFile, DynamicConfig, FileError, LoadReport, Lookup, keys};
use serde_json::Value as Json;

use crate::inherit;
use crate::kind::Kind;
use crate::library::Library;
use crate::pack::PackError;
use crate::preset::{Origin, Preset};

/// The vendor whose filaments are for all printers.
pub(crate) const FILAMENT_LIBRARY: &str = "OrcaFilamentLibrary";

/// Deeper chains of parents are loops.
const MAX_DEPTH: usize = 64;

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
    if is_system && let Some(mut tree) = Tree::around(path, kind) {
        preset.config = tree.resolve(&file, 0)?.0;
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

pub(crate) fn read(path: &Path) -> Result<(ConfigFile, LoadReport), LoadError> {
    let failed = |source| LoadError::File { path: path.to_owned(), source };
    let text = fs::read_to_string(path).map_err(|error| failed(error.into()))?;
    ConfigFile::from_json(&text).map_err(failed)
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

/// The settings of a vendor's preset with all that it inherits in the tree of profiles that its file lies in. `None` if it lies
/// in none.
pub(crate) fn resolve_vendor(
    path: &Path,
    kind: Kind,
    file: &ConfigFile,
) -> Option<Result<DynamicConfig, LoadError>> {
    let mut tree = Tree::around(path, kind)?;
    Some(tree.resolve(file, 0).map(|(config, _)| config))
}

/// The profiles of a vendor, as files.
struct Tree {
    kind: Kind,
    /// The files of the vendor and of the filament library, by the names of their presets.
    files: [HashMap<String, PathBuf>; 2],
}

impl Tree {
    /// The tree that a file belongs to: a directory above it has a manifest beside it that lists the file.
    ///
    /// Orca: PresetBundle.cpp::resolve_preset_config
    fn around(path: &Path, kind: Kind) -> Option<Self> {
        let path = std::path::absolute(path).ok()?;
        path.ancestors().skip(1).find_map(|folder| {
            let own = manifest(folder, kind)?;
            own.values().any(|file| *file == path).then(|| {
                let library = manifest(&folder.with_file_name(FILAMENT_LIBRARY), kind).unwrap_or_default();
                Self { kind, files: [own, library] }
            })
        })
    }

    /// Reads the presets that a file builds on. Returns its settings, and what it hands to those that include it.
    fn resolve(
        &mut self,
        file: &ConfigFile,
        depth: usize,
    ) -> Result<(DynamicConfig, DynamicConfig), LoadError> {
        if depth > MAX_DEPTH {
            return Err(LoadError::Loop(file.meta.name.clone(), self.kind));
        }
        let mut find = |name: &str| {
            let path = self.files.iter().find_map(|files| files.get(name)).cloned();
            let path = path.ok_or_else(|| LoadError::NoParent {
                kind: self.kind,
                name: file.meta.name.clone(),
                parent: name.to_owned(),
            })?;
            self.resolve(&read(&path)?.0, depth + 1)
        };
        let parent = match file.config.get(keys::INHERITS).filter(|name| !name.is_empty()) {
            Some(name) => Some(find(&name)?.0),
            None => None,
        };
        let includes = file.meta.include.iter().map(|name| Ok(find(name)?.1));
        let includes = includes.collect::<Result<Vec<_>, LoadError>>()?;
        let parent = parent.as_ref().unwrap_or(self.kind.defaults());
        let mut config = inherit::derive(self.kind, parent, &includes, &file.config);
        let stated = inherit::stated(self.kind, &config);
        inherit::complete(self.kind, &mut config, file.meta.instantiation == Some(true));
        Ok((config, stated))
    }
}

/// The files that the manifest beside a vendor's folder lists.
fn manifest(folder: &Path, kind: Kind) -> Option<HashMap<String, PathBuf>> {
    let mut path = folder.as_os_str().to_owned();
    path.push(".json");
    let text = fs::read_to_string(path).ok()?;
    let manifest: Json = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let entries = manifest.get(format!("{kind}_list"))?.as_array()?;
    let entries = entries.iter().filter_map(|entry| {
        let field = |key| entry.get(key).and_then(Json::as_str);
        let path = Path::new(field("sub_path")?);
        // Vendors come from strangers too, and have no business outside their folder.
        let is_inside =
            path.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
        Some((field("name")?.to_owned(), is_inside.then(|| folder.join(path))?))
    });
    Some(entries.collect())
}
