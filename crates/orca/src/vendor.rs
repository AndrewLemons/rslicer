//! Presets of vendors as files: they find what they inherit in the tree of profiles that they lie in.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use rslicer_config::{ConfigFile, DynamicConfig, FileError, LoadReport, Lookup, keys};
use serde_json::Value as Json;

use crate::inherit;
use crate::kind::Kind;

/// The vendor whose filaments are for all printers.
pub(crate) const FILAMENT_LIBRARY: &str = "OrcaFilamentLibrary";

/// Deeper chains of parents are loops.
const MAX_DEPTH: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum VendorError {
    #[error("{}: {source}", path.display())]
    File { path: PathBuf, source: FileError },
    #[error("the {kind} preset `{name}` needs `{parent}`, which cannot be found")]
    NoParent { kind: Kind, name: String, parent: String },
    #[error("the {kind} preset `{0}` inherits from itself", kind = .1)]
    Loop(String, Kind),
}

pub(crate) fn read(path: &Path) -> Result<(ConfigFile, LoadReport), VendorError> {
    let failed = |source| VendorError::File { path: path.to_owned(), source };
    let text = fs::read_to_string(path).map_err(|error| failed(error.into()))?;
    ConfigFile::from_json(&text).map_err(failed)
}

/// The settings of a vendor's preset with all that it inherits in the tree of profiles that its file lies in. `None` if it lies
/// in none.
pub(crate) fn resolve(
    path: &Path,
    kind: Kind,
    file: &ConfigFile,
) -> Option<Result<DynamicConfig, VendorError>> {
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
    ) -> Result<(DynamicConfig, DynamicConfig), VendorError> {
        if depth > MAX_DEPTH {
            return Err(VendorError::Loop(file.meta.name.clone(), self.kind));
        }
        let mut find = |name: &str| {
            let path = self.files.iter().find_map(|files| files.get(name)).cloned();
            let path = path.ok_or_else(|| VendorError::NoParent {
                kind: self.kind,
                name: file.meta.name.clone(),
                parent: name.to_owned(),
            })?;
            self.resolve(&read(&path)?.0, depth + 1)
        };
        let parent = match file.config.get(keys::BOOKKEEPING_INHERITS).filter(|name| !name.is_empty()) {
            Some(name) => Some(find(&name)?.0),
            None => None,
        };
        let includes = file.meta.include.iter().map(|name| Ok(find(name)?.1));
        let includes = includes.collect::<Result<Vec<_>, VendorError>>()?;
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
