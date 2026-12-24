//! User presets on disk, in the layout and format of Orca.
//!
//! `<folder>/<kind>/<name>.json` holds what a preset changes about its parent; presets without one lie in
//! `<folder>/<kind>/base/`. Beside each preset, `<name>.info` holds what Orca needs for its cloud.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::variants::unset_inherited;
use rslicer_config::{ConfigFile, DynamicConfig, List, Lookup, Metadata, Value, keys};

use crate::inherit::{derive_user, inherits_nil};
use crate::kind::Kind;
use crate::names::bare_name;
use crate::preset::{Origin, Preset};

/// The version of Orca whose format we write. Orca ignores presets without one.
const VERSION: &str = "2.5.4.0";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("`{0}` cannot be the name of a preset")]
    InvalidName(String),
    #[error("there already is a preset named `{0}`")]
    Exists(String),
    #[error("there is no preset named `{0}` to change")]
    NotFound(String),
    #[error("`{0}` cannot be changed; save a copy under another name")]
    ReadOnly(String),
    #[error("other presets are based on `{name}`: {}", by.join(", "))]
    InUse { name: String, by: Vec<Arc<str>> },
    #[error("the preset `{0}` was changed in the meantime")]
    Changed(String),
    #[error("there is no folder for user presets")]
    NoFolder,
}

impl StoreError {
    pub(crate) fn io(path: &Path) -> impl FnOnce(io::Error) -> Self {
        let path = path.to_owned();
        |source| Self::Io { path, source }
    }
}

/// A preset that is not a vendor's, with what its file says beyond the settings.
#[derive(Clone, Debug)]
pub struct Stored {
    pub preset: Arc<Preset>,
    pub description: String,
    /// Whether to offer the preset. Others only serve as parents.
    pub is_visible: bool,
    pub(crate) version: String,
    pub(crate) info: Info,
    /// Where the preset was read from, if it has a file.
    pub(crate) path: Option<PathBuf>,
}

impl Stored {
    pub(crate) fn new(preset: Arc<Preset>) -> Self {
        Self {
            preset,
            description: String::new(),
            is_visible: true,
            version: VERSION.into(),
            info: Info::default(),
            path: None,
        }
    }

    /// Applies a file to the parent it names.
    ///
    /// Orca: Preset.cpp::PresetCollection::resolve_user_preset
    pub(crate) fn from_file(
        kind: Kind,
        name: Arc<str>,
        origin: Origin,
        file: ConfigFile,
        parent: Option<Arc<Preset>>,
    ) -> Self {
        let ConfigFile { meta, config: own } = file;
        let mut config = derive_user(kind, parent.as_ref().map(|p| &p.config), &own);
        // The parent may have been found under another name than the file has.
        config.set(keys::INHERITS, parent.as_ref().map_or("".into(), |p| p.name.clone()));
        set_settings_id(&mut config, kind, bare_name(&name));
        if kind == Kind::Filament
            && parent.is_none()
            && config.get_or_default(keys::COMPATIBLE_PRINTERS).is_empty()
            && let Some((_, printer)) = bare_name(&name).split_once('@').filter(|(_, rest)| !rest.is_empty())
        {
            config.set(keys::COMPATIBLE_PRINTERS, List::from_iter([printer.into()]));
        }
        let inherited = parent.as_ref().map(|p| p.filament_id.clone()).filter(|id| !id.is_empty());
        let filament_id = inherited.unwrap_or_else(|| meta.filament_id.unwrap_or_default().into());
        Self {
            preset: Arc::new(Preset { kind, name, origin, parent, filament_id, config }),
            description: meta.description.unwrap_or_default(),
            is_visible: meta.instantiation != Some(false),
            version: Some(meta.version).filter(|v| !v.is_empty()).unwrap_or_else(|| VERSION.into()),
            info: Info::default(),
            path: None,
        }
    }

    /// The file that [`from_file`](Self::from_file) reads.
    ///
    /// Orca: Preset.cpp::Preset::save
    pub(crate) fn to_file(&self) -> ConfigFile {
        let preset = &self.preset;
        let from = match preset.origin {
            Origin::Project => "Project",
            Origin::Bundle(_) => "Bundle",
            Origin::System(_) => "System",
            _ => "User",
        };
        let meta = Metadata {
            name: bare_name(&preset.name).into(),
            version: self.version.clone(),
            from: from.into(),
            filament_id: (preset.parent.is_none() && !preset.filament_id.is_empty())
                .then(|| preset.filament_id.to_string()),
            description: Some(self.description.clone()).filter(|text| !text.is_empty()),
            instantiation: (!self.is_visible).then_some(false),
            ..Metadata::default()
        };
        ConfigFile { meta, config: stated(preset) }
    }
}

/// Presets say their name in their settings as well, which tells other programs what kind they are.
pub(crate) fn set_settings_id(config: &mut DynamicConfig, kind: Kind, name: &str) {
    match kind {
        Kind::Printer => config.set(keys::PRINTER_SETTINGS_ID, name.into()),
        Kind::Process => config.set(keys::PRINT_SETTINGS_ID, name.into()),
        Kind::Filament => config.set(keys::FILAMENT_SETTINGS_ID, List::from_iter([name.into()])),
    }
}

/// What a preset says itself. Slots of lists that agree with the parent are left unset, so that they follow it.
pub(crate) fn stated(preset: &Preset) -> DynamicConfig {
    let config = &preset.config;
    let Some(parent) = &preset.parent else { return config.clone() };
    let parent = &parent.config;
    let (slot_ids, slot_names) = preset.kind.table().keys();
    let mut own = DynamicConfig::new();
    own.apply_only(config, config.diff(parent));
    own.apply_only(config, [slot_ids.id, slot_names.id, keys::INHERITS.id, preset.kind.settings_id()]);
    let sparse = |(id, value): (_, &Value)| {
        let theirs = parent.value(id)?;
        let is_sparse = inherits_nil(id) && id.def().nullable && value.list_len() > Some(1);
        is_sparse.then(|| (id, unset_inherited(id, value, theirs)))
    };
    let full = own.clone();
    for (id, value) in full.iter().filter_map(sparse) {
        own.set_value(id, value).expect("the type stays the same");
    }
    // Slots are compared by position but read by variant. Where the two disagree, the whole list is stored.
    let read = derive_user(preset.kind, Some(parent), &own);
    let lost: Vec<_> = full.ids().filter(|id| read.value(*id) != config.value(*id)).collect();
    own.apply_only(&full, lost);
    own
}

/// What Orca notes about a preset for its cloud. We only keep it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Info {
    pub sync: String,
    pub user_id: String,
    pub setting_id: String,
    /// The setting id of the parent.
    pub base_id: String,
    pub updated_time: i64,
}

impl Info {
    /// Orca: Preset.cpp::Preset::load_info
    pub fn parse(text: &str) -> Self {
        let mut info = Self::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let value = value.trim();
            let id = || if value == "null" { String::new() } else { value.to_owned() };
            match key.trim() {
                "sync_info" => info.sync = value.into(),
                "user_id" => info.user_id = value.into(),
                "setting_id" => info.setting_id = id(),
                "base_id" => info.base_id = id(),
                "updated_time" => info.updated_time = value.parse().unwrap_or(0),
                _ => {}
            }
        }
        info
    }

    pub fn format(&self) -> String {
        let Self { sync, user_id, setting_id, base_id, updated_time } = self;
        format!(
            "sync_info = {sync}\nuser_id = {user_id}\nsetting_id = {setting_id}\nbase_id = {base_id}\n\
             updated_time = {updated_time}\n"
        )
    }
}

/// Whether a file or bundle can have this name on every system, and stays inside its folder.
pub(crate) fn is_valid_name(name: &str) -> bool {
    let is_safe = |c: char| !c.is_control() && !"<>[]:/\\|?*\"".contains(c);
    !name.is_empty()
        && name.len() <= 200
        && name.trim() == name
        && !name.starts_with('.')
        && name.chars().all(is_safe)
}

/// Replaces a file such that a crash leaves either the old or the new contents.
pub fn write_atomically(path: &Path, contents: &[u8]) -> Result<(), StoreError> {
    let folder = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder).map_err(StoreError::io(folder))?;
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = folder.join(name);
    let write = || {
        let mut options = File::options();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            // Printer presets can hold passwords.
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        #[cfg(unix)]
        File::open(folder)?.sync_all()?;
        Ok(())
    };
    write().map_err(|error| {
        // Nothing is lost if this fails as well: files starting with a dot are not presets.
        let _ = fs::remove_file(&temporary);
        StoreError::io(path)(error)
    })
}

/// Copies a file that is about to be replaced without having been understood to `<name>.<date>.<extension>` beside it.
/// Returns where the copy is.
pub fn back_up(path: &Path, extension: &str) -> Result<PathBuf, StoreError> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let time = chrono::Local::now().format("%Y-%m-%d %H%M%S");
    let names = std::iter::once(String::new()).chain((2..).map(|n| format!(" {n}")));
    for again in names {
        let backup = path.with_file_name(format!("{stem} {time}{again}.{extension}"));
        match File::options().write(true).create_new(true).open(&backup) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(StoreError::io(&backup)(error)),
        }
        let copy = || {
            fs::copy(path, &backup)?;
            File::open(&backup)?.sync_all()
        };
        if let Err(error) = copy() {
            // What cannot be read can often still be moved.
            fs::rename(path, &backup).map_err(|_| {
                let _ = fs::remove_file(&backup);
                StoreError::io(path)(error)
            })?;
        }
        return Ok(backup);
    }
    unreachable!("the names never end")
}

/// Removes a preset's files.
pub(crate) fn remove(path: &Path) -> Result<(), StoreError> {
    remove_file(path)?;
    remove_file(&path.with_extension("info"))
}

/// Not being there is fine.
pub(crate) fn remove_file(path: &Path) -> Result<(), StoreError> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(StoreError::io(path)(error)),
        _ => Ok(()),
    }
}

/// Keeps other instances of the program from writing to the folder until dropped.
#[derive(Debug)]
pub(crate) struct FolderLock {
    _file: File,
}

impl FolderLock {
    pub fn take(folder: &Path) -> Result<Self, StoreError> {
        fs::create_dir_all(folder).map_err(StoreError::io(folder))?;
        let path = folder.join(".lock");
        let file = File::options().write(true).create(true).truncate(false).open(&path);
        let file = file.map_err(StoreError::io(&path))?;
        match file.lock() {
            Ok(()) => {}
            // Some network drives cannot lock. That must not keep anyone from saving.
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                tracing::warn!("cannot lock {}", path.display());
            }
            Err(error) => return Err(StoreError::io(&path)(error)),
        }
        Ok(Self { _file: file })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_survives() {
        let text = "sync_info = create\nuser_id = \nsetting_id = null\nbase_id = GFSL99\nupdated_time = 1762365113\n";
        let info = Info::parse(text);
        assert_eq!((&*info.sync, &*info.setting_id, &*info.base_id), ("create", "", "GFSL99"));
        assert_eq!(info.updated_time, 1762365113);
        assert_eq!(Info::parse(&info.format()), info);
    }

    #[test]
    fn names_stay_in_their_folder() {
        for name in ["PLA @X1", "0.2mm (fine)", "Ünï", "a..b"] {
            assert!(is_valid_name(name), "{name}");
        }
        for name in ["", ".", "..", "../a", "a/b", "a\\b", "C:x", " a", "a ", "a\nb", ".hidden"] {
            assert!(!is_valid_name(name), "{name}");
        }
    }

    #[test]
    fn backups_never_replace_each_other() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("PLA.json");
        let mut backups = std::collections::BTreeSet::new();
        for text in ["one", "two", "three"] {
            fs::write(&path, text).unwrap();
            let backup = back_up(&path, "json.bak").unwrap();
            assert_eq!(fs::read_to_string(&backup).unwrap(), text);
            assert!(path.exists() && backup.to_string_lossy().ends_with(".json.bak"));
            backups.insert(backup);
        }
        assert_eq!(backups.len(), 3);
    }

    #[test]
    fn writes_replace_files() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("deep/PLA.json");
        write_atomically(&path, b"one").unwrap();
        write_atomically(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
}
