//! All presets there are to choose from: those of vendors, the user, bundles and the current project.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::{ConfigFile, List, LoadReport, Lookup, keys};
use serde::{Deserialize, Serialize};

use crate::bundle::{self, Bundle};
use crate::fit::Fit;
use crate::kind::Kind;
use crate::library::{Library, SystemId, SystemPreset};
use crate::load::{LoadError, Loaded, Parents, load_file, read};
use crate::names::{alias, bare_name};
use crate::pack::PackError;
use crate::preset::{Origin, Preset};
use crate::selection::{Choice, Selection};
use crate::store::{
    FolderLock, Info, StoreError, Stored, back_up, is_valid_name, remove, set_settings_id, stated,
    write_atomically,
};

/// Something about a preset file that users should know. Loading goes on without what is broken.
#[derive(Debug)]
pub struct Warning {
    /// The file, or an entry of an archive.
    pub file: PathBuf,
    pub issue: Issue,
}

#[derive(Debug, thiserror::Error)]
pub enum Issue {
    #[error(transparent)]
    Load(#[from] LoadError),
    #[error("the parent preset `{0}` cannot be found")]
    NoParent(String),
    #[error("there already is a preset named `{0}`")]
    Exists(String),
    #[error("`{0}` cannot be the name of a preset")]
    InvalidName(String),
    /// The preset was loaded, but some of its settings were not usable as written.
    #[error("some settings could not be taken over")]
    Settings(LoadReport),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// The printers and filaments that the user picked from the thousands there are.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Enabled {
    pub printers: BTreeSet<EnabledPrinter>,
    /// Names of filament presets. If there are none, all are offered.
    pub filaments: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EnabledPrinter {
    pub vendor: String,
    pub model: String,
    /// One of [`Model::variants`](crate::Model::variants).
    pub nozzle: String,
}

impl EnabledPrinter {
    fn of(preset: SystemPreset) -> Option<Self> {
        Some(Self {
            vendor: preset.vendor().id().into(),
            model: preset.model()?.name().into(),
            nozzle: preset.variant().into(),
        })
    }
}

/// A preset to choose. Its settings are only read when asked for.
#[derive(Clone, Copy, Debug)]
pub enum Entry<'a> {
    System(SystemPreset<'a>),
    /// Of the user, a bundle or the project.
    Own(&'a Stored),
}

impl<'a> Entry<'a> {
    pub fn kind(self) -> Kind {
        match self {
            Self::System(preset) => preset.kind(),
            Self::Own(stored) => stored.preset.kind,
        }
    }

    pub fn name(self) -> &'a str {
        match self {
            Self::System(preset) => preset.name(),
            Self::Own(stored) => &stored.preset.name,
        }
    }

    pub fn origin(self) -> Origin {
        match self {
            Self::System(preset) => Origin::System(preset.id),
            Self::Own(stored) => stored.preset.origin.clone(),
        }
    }

    /// The part of the name that presets for different printers have in common.
    ///
    /// Orca: Preset.cpp::PresetCollection::set_custom_preset_alias
    pub fn alias(self) -> &'a str {
        match self {
            Self::System(preset) => preset.alias(),
            Self::Own(stored) => {
                let name = bare_name(&stored.preset.name);
                let is_root = stored.preset.kind == Kind::Filament && stored.preset.parent.is_none();
                Some(alias(name)).filter(|alias| is_root && !alias.is_empty()).unwrap_or(name)
            }
        }
    }

    /// For filaments: what they are made of, such as `PLA`.
    pub fn material(self) -> Arc<str> {
        match self {
            Self::System(preset) => preset.material().into(),
            Self::Own(stored) => stored.preset.config.get_or_default(keys::FILAMENT_TYPE).at(0),
        }
    }

    /// For filaments: the id by which printers know them.
    pub fn filament_id(self) -> &'a str {
        match self {
            Self::System(preset) => preset.filament_id(),
            Self::Own(stored) => &stored.preset.filament_id,
        }
    }

    /// For processes, in millimetres.
    pub fn layer_height(self) -> Option<f64> {
        match self {
            Self::System(preset) => preset.layer_height(),
            Self::Own(stored) => stored.preset.config.get(keys::LAYER_HEIGHT),
        }
    }

    /// Reads all settings.
    pub fn preset(self) -> Result<Arc<Preset>, PackError> {
        match self {
            Self::System(preset) => Preset::from_system(preset).map(Arc::new),
            Self::Own(stored) => Ok(stored.preset.clone()),
        }
    }
}

/// How to store a preset under a new name.
#[derive(Clone, Copy, Debug, Default)]
pub struct SaveAs<'a> {
    pub name: &'a str,
    /// Keep the preset in the project instead of the user's folder.
    pub in_project: bool,
    /// Write all settings instead of the changes to a parent, so that updates to it have no effect.
    pub detach: bool,
    /// Replace a preset that has the name.
    pub replace: bool,
}

/// By name, for each kind.
pub(crate) type Own = [BTreeMap<Arc<str>, Stored>; 3];

/// The presets of vendors, the user, bundles and the current project.
#[derive(Debug)]
pub struct Catalog {
    pub(crate) library: &'static Library,
    /// Where user presets are stored.
    folder: Option<PathBuf>,
    own: Own,
    pub(crate) bundles: Vec<Bundle>,
    backups: Vec<PathBuf>,
    /// Restricts which presets of vendors are offered. `None` offers all.
    pub enabled: Option<Enabled>,
}

impl Catalog {
    /// Presets of vendors only.
    pub fn new(library: &'static Library) -> Self {
        Self {
            library,
            folder: None,
            own: Default::default(),
            bundles: Vec::new(),
            backups: Vec::new(),
            enabled: None,
        }
    }

    /// Reads the presets and bundles in `folder`, which is created when something is saved. Its layout is that of
    /// `user/default` in Orca's data folder.
    ///
    /// Files that cannot be used stay where they are and are reported. Before something else takes the place of a file that
    /// was not understood completely, it is copied; see [`take_backups`](Self::take_backups).
    ///
    /// Orca: PresetBundle.cpp::load_user_presets
    pub fn open(library: &'static Library, folder: impl Into<PathBuf>) -> (Self, Vec<Warning>) {
        let folder = folder.into();
        let mut this = Self::new(library);
        let mut files = Files::default();
        files.read_folder(&folder, &Origin::User, true);
        for (id, metadata) in bundle::list(&folder) {
            let id: Arc<str> = id.into();
            files.read_folder(&folder.join(&*id), &Origin::Bundle(id.clone()), true);
            this.bundles.push(Bundle { id, metadata });
        }
        let warnings = this.add_files(files);
        this.folder = Some(folder);
        (this, warnings)
    }

    /// The copies made since the last call of files that were not understood completely and then replaced or removed.
    pub fn take_backups(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.backups)
    }

    /// Copies a preset file that has more in it than we know. To be called before it is replaced or removed. `is_loaded`
    /// tells whether the preset in it was among those here.
    fn preserve(&mut self, path: &Path, is_loaded: bool) -> Result<(), StoreError> {
        let is_there = path.try_exists().map_err(StoreError::io(path))?;
        if is_there && !(is_loaded && read(path).is_ok_and(|(_, report)| report.is_clean())) {
            self.backups.push(back_up(path, "json.bak")?);
        }
        Ok(())
    }

    pub fn library(&self) -> &'static Library {
        self.library
    }

    pub fn bundles(&self) -> &[Bundle] {
        &self.bundles
    }

    pub(crate) fn folder(&self) -> Result<&Path, StoreError> {
        self.folder.as_deref().ok_or(StoreError::NoFolder)
    }

    /// The preset of this name, or the one that had it before.
    ///
    /// Orca: Preset.cpp::PresetCollection::find_preset
    pub fn find(&self, kind: Kind, name: &str) -> Option<Entry<'_>> {
        self.get(kind, name).or_else(|| self.library.find(kind, name).map(Entry::System))
    }

    /// The preset with exactly this name.
    pub fn get(&self, kind: Kind, name: &str) -> Option<Entry<'_>> {
        let system = self.library.get(kind, name).map(Entry::System);
        system.or_else(|| self.own[kind as usize].get(name).map(Entry::Own))
    }

    /// All presets of a kind, sorted by name, without those of vendors that are not [`enabled`](Self::enabled).
    pub fn presets(&self, kind: Kind) -> Vec<Entry<'_>> {
        let system = self.library.presets(kind).filter(|preset| self.is_enabled(*preset));
        let own = self.own(kind).filter(|stored| stored.is_visible);
        let mut all: Vec<_> = system.map(Entry::System).chain(own.map(Entry::Own)).collect();
        all.sort_by_key(|entry| entry.name());
        all
    }

    /// The presets of the user, bundles and the project, sorted by name, including those not to be offered.
    pub fn own(&self, kind: Kind) -> impl Iterator<Item = &Stored> {
        self.own[kind as usize].values()
    }

    fn all_own(&self) -> impl Iterator<Item = &Stored> {
        self.own.iter().flat_map(BTreeMap::values)
    }

    /// Orca: Preset.cpp::Preset::set_visible_from_appconfig
    fn is_enabled(&self, preset: SystemPreset) -> bool {
        let Some(enabled) = &self.enabled else { return true };
        match preset.kind() {
            Kind::Process => true,
            Kind::Printer => EnabledPrinter::of(preset).is_none_or(|p| enabled.printers.contains(&p)),
            Kind::Filament => {
                let has = |name: &str| enabled.filaments.contains(name);
                enabled.filaments.is_empty()
                    || has(preset.name())
                    || preset.old_names().iter().any(|name| has(name))
            }
        }
    }

    /// Adds a printer to those that are offered, and its usual filaments unless the one it comes with is offered already.
    ///
    /// Vendors name the usual filaments as they are for one of their printers. Others of them have their own under the same
    /// alias: Orca offers no Bambu PLA Basic for the P1S this way.
    ///
    /// Orca: PresetBundle.cpp::load_installed_filaments
    pub fn enable_printer(&mut self, printer: SystemPreset) -> Result<(), PackError> {
        let choice = Choice::from(Preset::from_system(printer)?);
        let fit = Fit::new(self, &choice);
        let mut enabled = self.enabled.clone().unwrap_or_default();
        let own = choice.get_or_default(keys::DEFAULT_FILAMENT_PROFILE);
        let own = own.first().and_then(|name| self.find(Kind::Filament, name)).filter(|f| fit.accepts(*f));
        let is_ready = match own {
            Some(own) => enabled.filaments.contains(own.name()),
            None => {
                let mut offered = enabled.filaments.iter().filter_map(|name| self.find(Kind::Filament, name));
                offered.any(|filament| fit.accepts(filament))
            }
        };
        if !is_ready && let Some(model) = printer.model() {
            let usual: Vec<_> = model.default_materials().collect();
            let is_usual = |f: &SystemPreset| usual.iter().any(|usual| usual.alias() == f.alias());
            let system = self.library.presets(Kind::Filament);
            let fitting = system.filter(|f| is_usual(f) && fit.accepts(Entry::System(*f)));
            let names: Vec<_> = usual.iter().map(|f| f.name()).chain(fitting.map(|f| f.name())).collect();
            enabled.filaments.extend(names.into_iter().chain(own.map(|f| f.name())).map(str::to_owned));
        }
        enabled.printers.extend(EnabledPrinter::of(printer));
        self.enabled = Some(enabled);
        Ok(())
    }

    pub(crate) fn snapshot(&self) -> Own {
        self.own.clone()
    }

    pub(crate) fn reset(&mut self, own: Own) {
        self.own = own;
    }

    pub(crate) fn names(&self, kind: Kind) -> BTreeSet<Arc<str>> {
        self.own[kind as usize].keys().cloned().collect()
    }

    /// Removes a preset here, but not its file.
    pub(crate) fn forget(&mut self, kind: Kind, name: &str) {
        self.own[kind as usize].remove(name);
    }

    /// Writes a preset that so far is only here.
    pub(crate) fn write(&mut self, kind: Kind, name: &str) -> Result<Arc<Preset>, StoreError> {
        let stored = self.own[kind as usize].get(name).cloned();
        self.commit(stored.ok_or_else(|| StoreError::NotFound(name.into()))?)
    }

    /// Reads a preset file as given on the command line, with parents from this catalog.
    pub fn load_file(&self, path: &Path) -> Result<Loaded, LoadError> {
        load_file(path, self)
    }

    /// The presets that belong to this one's bundle come first.
    fn find_for(&self, origin: &Origin, kind: Kind, name: &str) -> Option<Entry<'_>> {
        let sibling = canonical(origin, name);
        let sibling = self.own[kind as usize].get(&sibling).map(Entry::Own);
        let known = sibling.or_else(|| self.find(kind, name));
        known.or_else(|| self.library.find_or_generic(kind, name).map(Entry::System))
    }

    /// Joins presets with their parents, which can come in any order.
    ///
    /// Orca: Preset.cpp::PresetCollection::load_presets
    pub(crate) fn add_files(&mut self, files: Files) -> Vec<Warning> {
        let Files { mut pending, mut warnings } = files;
        // Printers come first, so that filaments and processes can refer to them.
        pending.sort_by(|a, b| (a.kind as u8, &a.name).cmp(&(b.kind as u8, &b.name)));
        let mut system: HashMap<SystemId, Arc<Preset>> = HashMap::new();
        while !pending.is_empty() {
            let before = pending.len();
            let waiting = pending.iter().map(|file| (file.kind, canonical(&file.origin, &file.name)));
            let waiting: BTreeSet<_> = waiting.collect();
            let mut later = Vec::new();
            for file in pending {
                let name = canonical(&file.origin, &file.name);
                let mut warn = |issue| warnings.push(Warning { file: file.path.clone(), issue });
                if !is_valid_name(&file.name) {
                    warn(Issue::InvalidName(file.name));
                    continue;
                }
                if self.get(file.kind, &name).is_some() {
                    warn(Issue::Exists(name.to_string()));
                    continue;
                }
                let inherits = file.file.config.get(keys::INHERITS).filter(|parent| !parent.is_empty());
                let parent = match &inherits {
                    None => None,
                    // It is in this folder, but not loaded yet.
                    Some(parent)
                        if [canonical(&file.origin, parent), parent.clone()].into_iter().any(|parent| {
                            self.get(file.kind, &parent).is_none() && waiting.contains(&(file.kind, parent))
                        }) =>
                    {
                        later.push(file);
                        continue;
                    }
                    Some(parent) => {
                        let found = match self.find_for(&file.origin, file.kind, parent) {
                            None => Err(Issue::NoParent(parent.to_string())),
                            Some(Entry::Own(stored)) => Ok(stored.preset.clone()),
                            Some(Entry::System(preset)) => match system.get(&preset.id) {
                                Some(preset) => Ok(preset.clone()),
                                None => Entry::System(preset)
                                    .preset()
                                    .inspect(|parent| drop(system.insert(preset.id, parent.clone())))
                                    .map_err(|error| LoadError::from(error).into()),
                            },
                        };
                        match found {
                            Ok(parent) => Some(parent),
                            Err(issue) => {
                                warn(issue);
                                continue;
                            }
                        }
                    }
                };
                if !file.report.is_clean() {
                    warn(Issue::Settings(file.report));
                }
                let stored = Stored::from_file(file.kind, name, file.origin, file.file, parent);
                self.insert(Stored { info: file.info, path: file.is_stored.then_some(file.path), ..stored });
            }
            if later.len() == before {
                // They inherit from each other.
                warnings.extend(later.into_iter().map(|file| {
                    let source = LoadError::Loop(file.name, file.kind);
                    Warning { file: file.path, issue: source.into() }
                }));
                break;
            }
            pending = later;
        }
        warnings
    }

    /// Puts a preset in place, with the names it refers to brought up to date.
    ///
    /// Orca: PresetBundle.cpp::normalize_compatible_presets
    pub(crate) fn insert(&mut self, mut stored: Stored) -> Arc<Preset> {
        let preset = Arc::make_mut(&mut stored.preset);
        for (key, kind) in
            [(keys::COMPATIBLE_PRINTERS, Kind::Printer), (keys::COMPATIBLE_PRINTS, Kind::Process)]
        {
            let Some(names) = preset.config.get(key).filter(|names| !names.is_empty()) else { continue };
            let current =
                names.iter().map(|name| self.find(kind, name).map_or(name.clone(), |e| e.name().into()));
            let current: List<_> = current.collect();
            if current != names {
                preset.config.set(key, current);
            }
        }
        let preset = stored.preset.clone();
        self.own[preset.kind as usize].insert(preset.name.clone(), stored);
        preset
    }

    pub(crate) fn drop_own(&mut self, keep: impl Fn(&Origin) -> bool) {
        for presets in &mut self.own {
            presets.retain(|_, stored| keep(&stored.preset.origin));
        }
    }

    /// Where the file of a user preset belongs.
    fn path_for(&self, preset: &Preset) -> Result<PathBuf, StoreError> {
        let mut path = self.folder()?.join(preset.kind.name());
        if preset.parent.is_none() {
            path.push("base");
        }
        path.push(format!("{}.json", preset.name));
        Ok(path)
    }

    /// Writes a user preset and replaces it here. Presets of projects are only replaced.
    fn commit(&mut self, mut stored: Stored) -> Result<Arc<Preset>, StoreError> {
        if stored.preset.origin == Origin::User {
            let _lock = FolderLock::take(self.folder()?)?;
            let path = self.path_for(&stored.preset)?;
            if !stored.info.setting_id.is_empty() && stored.info.sync.is_empty() {
                stored.info.sync = "update".into();
            }
            stored.info.base_id = self.setting_id_of_parent(&stored.preset);
            self.preserve(&path, stored.path.as_ref() == Some(&path))?;
            write_atomically(&path, stored.to_file().to_json().as_bytes())?;
            write_atomically(&path.with_extension("info"), stored.info.format().as_bytes())?;
            if let Some(old) = stored.path.replace(path.clone()).filter(|old| *old != path) {
                self.preserve(&old, true)?;
                remove(&old)?;
            }
        }
        if stored.preset.origin == Origin::Project
            && let Some(path) = stored.path.take()
        {
            // It was the user's until now.
            self.preserve(&path, true)?;
            remove(&path)?;
        }
        let preset = self.insert(stored);
        self.update_children(&preset);
        Ok(preset)
    }

    fn setting_id_of_parent(&self, preset: &Preset) -> String {
        let Some(parent) = &preset.parent else { return String::new() };
        match self.get(parent.kind, &parent.name) {
            Some(Entry::System(preset)) => preset.setting_id().unwrap_or_default(),
            Some(Entry::Own(stored)) => stored.info.setting_id.clone(),
            None => String::new(),
        }
    }

    /// Lets the presets based on this one follow its changes.
    pub(crate) fn update_children(&mut self, parent: &Arc<Preset>) {
        for name in self.children(parent.kind, &parent.name) {
            let presets = &mut self.own[parent.kind as usize];
            let Some(child) = presets.get_mut(&name) else { continue };
            let own = stated(&child.preset);
            let mut config = crate::inherit::derive_user(parent.kind, Some(&parent.config), &own);
            config.set(keys::INHERITS, parent.name.clone());
            let child = Arc::make_mut(&mut child.preset);
            child.config = config;
            child.parent = Some(parent.clone());
            let child = Arc::new(child.clone());
            self.update_children(&child);
        }
    }

    pub(crate) fn children(&self, kind: Kind, name: &str) -> Vec<Arc<str>> {
        let is_child = |stored: &&Stored| stored.preset.parent.as_ref().is_some_and(|p| *p.name == *name);
        self.own(kind).filter(is_child).map(|stored| stored.preset.name.clone()).collect()
    }

    /// A preset that the user may change.
    fn editable(&self, kind: Kind, name: &str) -> Result<&Stored, StoreError> {
        match self.get(kind, name) {
            None => Err(StoreError::NotFound(name.into())),
            Some(Entry::Own(stored)) if matches!(stored.preset.origin, Origin::User | Origin::Project) => {
                Ok(stored)
            }
            Some(_) => Err(StoreError::ReadOnly(name.into())),
        }
    }

    /// Whether [`save`](Self::save) can store changes to the preset, rather than only
    /// [`save_as`](Self::save_as).
    pub fn can_save(&self, preset: &Preset) -> bool {
        self.editable(preset.kind, &preset.name).is_ok()
    }

    /// Stores the changes made to a preset. Returns it without changes.
    pub fn save(&mut self, choice: &Choice) -> Result<Choice, StoreError> {
        let mut stored = self.editable(choice.preset.kind, &choice.preset.name)?.clone();
        let mut preset = Preset::clone(&stored.preset);
        preset.config.apply(&choice.edits);
        stored.preset = Arc::new(preset);
        self.commit(stored).map(Choice::from)
    }

    /// Stores a preset with its changes under a new name. The copy of a vendor's preset, or of one without a parent,
    /// is based on the original; others share its parent.
    ///
    /// Orca: Preset.cpp::PresetCollection::save_current_preset
    pub fn save_as(&mut self, choice: &Choice, options: SaveAs) -> Result<Choice, StoreError> {
        let SaveAs { name, in_project, detach, replace } = options;
        let source = &choice.preset;
        let kind = source.kind;
        if source.name.as_ref() == name && replace && self.can_save(source) && !detach {
            return self.save(choice);
        }
        self.check_new_name(kind, name, replace)?;
        let origin = if in_project { Origin::Project } else { Origin::User };
        // The user's presets must work without the project, and nothing can be based on defaults.
        let can_be_parent = |preset: &&Arc<Preset>| match preset.origin {
            Origin::Default | Origin::File => false,
            Origin::Project => in_project,
            _ => *preset.name != *name,
        };
        let parent = match &source.parent {
            Some(parent) => Some(parent),
            None => Some(source),
        };
        let chain = std::iter::successors(parent, |preset| preset.parent.as_ref());
        let parent = chain.into_iter().find(can_be_parent).filter(|_| !detach).cloned();
        let replaced = match self.get(kind, name) {
            Some(Entry::Own(stored)) => Some(stored),
            _ => None,
        };
        let children = replaced.map_or(Vec::new(), |_| self.children(kind, name));
        if parent.as_ref().is_some_and(|parent| self.builds_on(parent, name)) {
            return Err(StoreError::InUse { name: name.into(), by: children });
        }

        let mut config = choice.config();
        config.set(keys::INHERITS, parent.as_ref().map_or("".into(), |parent| parent.name.clone()));
        set_settings_id(&mut config, kind, name);
        let filament_id = parent.as_ref().map(|p| p.filament_id.clone()).filter(|id| !id.is_empty());
        let filament_id = filament_id.unwrap_or_else(|| match kind {
            Kind::Filament if source.filament_id.is_empty() => self.new_filament_id(alias(name)).into(),
            _ => source.filament_id.clone(),
        });
        let preset = Preset { kind, name: name.into(), origin, parent, filament_id, config };
        let mut stored = Stored::new(Arc::new(preset));
        // The replacement takes over the identity in Orca's cloud, and any file that is in the way.
        if let Some(replaced) = replaced {
            stored.info = replaced.info.clone();
            stored.path = replaced.path.clone();
        }
        self.commit(stored).map(Choice::from)
    }

    fn builds_on(&self, preset: &Arc<Preset>, name: &str) -> bool {
        let mut chain = std::iter::successors(Some(preset), |preset| preset.parent.as_ref());
        chain.any(|preset| *preset.name == *name)
    }

    fn check_new_name(&self, kind: Kind, name: &str, replace: bool) -> Result<(), StoreError> {
        let is_default = Kind::ALL.iter().any(|kind| *Preset::default(*kind).name == *name);
        if !is_valid_name(name) || is_default {
            return Err(StoreError::InvalidName(name.into()));
        }
        match self.get(kind, name) {
            None => {
                // Many file systems ignore case.
                let mut names = self.own(kind).map(|stored| &stored.preset.name);
                match names.find(|other| other.to_lowercase() == name.to_lowercase()) {
                    Some(other) => Err(StoreError::Exists(other.to_string())),
                    None => Ok(()),
                }
            }
            Some(_) if replace => self.editable(kind, name).map(drop),
            Some(_) => Err(StoreError::Exists(name.into())),
        }
    }

    /// Orca: CreatePresetsDialog.cpp::get_filament_id
    fn new_filament_id(&self, filament: &str) -> String {
        use md5::{Digest, Md5};
        let mut seed = filament.to_owned();
        loop {
            let hash = Md5::digest(seed.as_bytes());
            let mut id = String::from("P");
            for byte in &hash[..4] {
                id.push_str(&format!("{byte:02x}"));
            }
            id.truncate(8);
            let mut same = self.own(Kind::Filament).filter(|stored| *stored.preset.filament_id == *id);
            if same.all(|stored| alias(bare_name(&stored.preset.name)) == filament) {
                return id;
            }
            seed.push('+');
        }
    }

    /// Gives a preset another name. The presets that refer to it follow.
    pub fn rename(&mut self, kind: Kind, old: &str, new: &str) -> Result<Arc<Preset>, StoreError> {
        let mut stored = self.editable(kind, old)?.clone();
        if old == new {
            return Ok(stored.preset);
        }
        let only_case = old.to_lowercase() == new.to_lowercase();
        if only_case && is_valid_name(new) {
            // The file system may think that both names are the same file, which must not be removed after writing it.
            if stored.preset.origin == Origin::User
                && let Some(path) = &stored.path
            {
                let target = path.with_file_name(format!("{new}.json"));
                for (from, to) in [
                    (path.clone(), target.clone()),
                    (path.with_extension("info"), target.with_extension("info")),
                ] {
                    if from.exists() {
                        fs::rename(&from, &to).map_err(StoreError::io(&from))?;
                    }
                }
                stored.path = Some(target);
            }
        } else {
            self.check_new_name(kind, new, false)?;
        }
        let children = self.children(kind, old);
        let is_fixed = |name: &&Arc<str>| self.editable(kind, name).is_err();
        if let Some(child) = children.iter().find(is_fixed) {
            return Err(StoreError::InUse { name: old.into(), by: vec![child.clone()] });
        }
        let preset = Arc::make_mut(&mut stored.preset);
        preset.name = new.into();
        set_settings_id(&mut preset.config, kind, new);
        // The old file stays until the presets based on it have been written.
        let old_path = if only_case { None } else { stored.path.take() };
        let preset = self.commit(stored)?;
        for child in children {
            let Some(child) = self.own[kind as usize].get(&child) else { continue };
            let mut child = child.clone();
            let config = &mut Arc::make_mut(&mut child.preset).config;
            config.set(keys::INHERITS, preset.name.clone());
            Arc::make_mut(&mut child.preset).parent = Some(preset.clone());
            self.commit(child)?;
        }
        self.own[kind as usize].remove(old);
        if let Some(path) = old_path {
            self.preserve(&path, true)?;
            remove(&path)?;
        }
        self.replace_references(kind, old, new)?;
        Ok(preset)
    }

    /// Updates the lists of compatible presets.
    fn replace_references(&mut self, kind: Kind, old: &str, new: &str) -> Result<(), StoreError> {
        let key = match kind {
            Kind::Printer => keys::COMPATIBLE_PRINTERS,
            Kind::Process => keys::COMPATIBLE_PRINTS,
            Kind::Filament => return Ok(()),
        };
        let mentions = |stored: &&Stored| {
            matches!(stored.preset.origin, Origin::User | Origin::Project)
                && stored.preset.config.get_or_default(key).iter().any(|name| **name == *old)
        };
        let affected: Vec<_> = self.all_own().filter(mentions).cloned().collect();
        for mut stored in affected {
            let config = &mut Arc::make_mut(&mut stored.preset).config;
            let names = config.get_or_default(key);
            config.set(key, names.iter().map(|n| if **n == *old { new.into() } else { n.clone() }).collect());
            self.commit(stored)?;
        }
        Ok(())
    }

    /// Deletes a preset. Fails if others are based on it.
    ///
    /// Orca: Preset.cpp::PresetCollection::delete_preset
    pub fn delete(&mut self, kind: Kind, name: &str) -> Result<(), StoreError> {
        let stored = self.editable(kind, name)?;
        let by = self.children(kind, name);
        if !by.is_empty() {
            return Err(StoreError::InUse { name: name.into(), by });
        }
        if let Some(path) = stored.path.as_ref().filter(|_| stored.preset.origin == Origin::User) {
            let _lock = FolderLock::take(self.folder()?)?;
            remove(path)?;
        }
        self.own[kind as usize].remove(name);
        Ok(())
    }

    /// Makes a preset independent of its parent, with the settings it has now.
    pub fn detach(&mut self, kind: Kind, name: &str) -> Result<Arc<Preset>, StoreError> {
        let mut stored = self.editable(kind, name)?.clone();
        let preset = Arc::make_mut(&mut stored.preset);
        preset.parent = None;
        preset.config.set(keys::INHERITS, "".into());
        self.commit(stored)
    }

    /// Makes a selection use the presets as they are now, after some were saved, renamed, or deleted. Edits stay.
    /// Presets that are gone stay in use as they were.
    pub fn refresh(&self, selection: &mut Selection) {
        let choices = [&mut selection.printer, &mut selection.process].into_iter();
        for choice in choices.chain(&mut selection.filaments) {
            if let Some(Entry::Own(stored)) = self.get(choice.preset.kind, &choice.preset.name) {
                choice.replace_preset(stored.preset.clone());
            }
        }
    }

    /// The text of a preset's file. Vendors' presets are written as copies the user could have made. How to reach a
    /// printer is left out.
    pub fn export(&self, preset: &Arc<Preset>) -> String {
        self.file_of(preset).to_json()
    }

    pub(crate) fn file_of(&self, preset: &Arc<Preset>) -> ConfigFile {
        let stored = match self.get(preset.kind, &preset.name) {
            Some(Entry::Own(stored)) => stored.clone(),
            _ => Stored::new(preset.clone()),
        };
        stored.to_file()
    }
}

impl Parents for Catalog {
    fn find_parent(&self, kind: Kind, name: &str) -> Result<Option<Arc<Preset>>, PackError> {
        self.find_for(&Origin::User, kind, name).map(Entry::preset).transpose()
    }
}

/// The full name of a preset that a bundle calls `name`.
fn canonical(origin: &Origin, name: &str) -> Arc<str> {
    match origin {
        Origin::Bundle(id) if !name.starts_with(&**id) => format!("{id}/{name}").into(),
        _ => name.into(),
    }
}

/// Preset files that have been read but not yet joined with their parents.
#[derive(Default)]
pub(crate) struct Files {
    pending: Vec<Pending>,
    pub warnings: Vec<Warning>,
}

pub(crate) struct Pending {
    pub kind: Kind,
    pub name: String,
    pub origin: Origin,
    pub path: PathBuf,
    pub file: ConfigFile,
    pub report: LoadReport,
    pub info: Info,
    /// Whether the file lies in the folder of user presets.
    pub is_stored: bool,
}

impl Files {
    pub fn add(&mut self, file: Pending) {
        self.pending.push(file);
    }

    pub fn for_each(&self, mut look: impl FnMut(Kind, &str)) {
        self.pending.iter().for_each(|file| look(file.kind, &file.name));
    }

    pub fn edit(&mut self, mut change: impl FnMut(&Path, &mut ConfigFile)) {
        self.pending.iter_mut().for_each(|file| change(&file.path, &mut file.file));
    }

    /// Reads the presets in a folder of user presets. `is_ours` tells whether changes to them go to the same files.
    pub fn read_folder(&mut self, folder: &Path, origin: &Origin, is_ours: bool) {
        for kind in Kind::ALL {
            for path in preset_files(&folder.join(kind.name())) {
                self.read(kind, path, origin.clone(), is_ours);
            }
        }
    }

    fn read(&mut self, kind: Kind, path: PathBuf, origin: Origin, is_ours: bool) {
        let name = path.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        match read(&path) {
            Ok((file, report)) => {
                // The identity in Orca's cloud stays with Orca.
                let info = is_ours.then(|| fs::read_to_string(path.with_extension("info")).ok()).flatten();
                let info = info.map(|text| Info::parse(&text)).unwrap_or_default();
                self.add(Pending { kind, name, origin, path, file, report, info, is_stored: is_ours });
            }
            Err(error) => self.warnings.push(Warning { file: path, issue: LoadError::from(error).into() }),
        }
    }
}

/// The files of one kind of presets, those without a parent first.
pub(crate) fn preset_files(folder: &Path) -> Vec<PathBuf> {
    let mut files = json_files(&folder.join("base"));
    files.extend(json_files(folder));
    files
}

/// The preset files directly in a folder, sorted. Backups and the like have other extensions.
fn json_files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let paths = entries.filter_map(|entry| Some(entry.ok()?.path()));
    let is_hidden = |path: &Path| path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
    let mut files: Vec<_> =
        paths.filter(|p| p.extension() == Some(OsStr::new("json")) && !is_hidden(p) && p.is_file()).collect();
    files.sort();
    files
}
