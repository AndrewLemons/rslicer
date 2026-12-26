//! The user's own library: saving, renaming, deleting, importing and exporting presets, and taking all of that back.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::DynamicConfig;
use rslicer_config::names::clean_name;

use crate::edits::{self, SaveError};
use crate::facts::{Conditions, Facts};
use crate::file::{EditError, FileError, PresetFile};
use crate::index::{Entry, usual_path};
use crate::libraries::{ChainError, Libraries};
use crate::library::{Library, LibraryError, LoadError, files_below};
use crate::manifest::{MANIFEST, Manifest};
use crate::names::{IdError, Kind, LibraryId, PresetId, PresetKey, Reference, folder as kind_folder};
use crate::parse::ParseError;
use crate::preset::{Preset, ProblemKind, Section};
use crate::printers::InstallError;
use crate::rework::{Place, bring_to, change_references, merge, reference};
use crate::storage::{self, Change, FileChange, FolderLock, StorageError};

/// Why nothing was changed.
#[derive(Debug, thiserror::Error)]
pub enum OwnError {
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Library(#[from] LibraryError),
    #[error(transparent)]
    File(#[from] FileError),
    #[error(transparent)]
    Edit(#[from] EditError),
    #[error(transparent)]
    Save(#[from] SaveError),
    #[error(transparent)]
    Chain(#[from] ChainError),
    #[error(transparent)]
    Load(#[from] Arc<LoadError>),
    #[error(transparent)]
    Install(#[from] InstallError),
    #[error("a preset needs a name")]
    EmptyName,
    #[error("you already have a {kind} named `{name}`")]
    NameTaken { kind: Kind, name: String, id: PresetId },
    #[error("`{id}` is or was the id of another {kind}")]
    IdTaken { kind: Kind, id: PresetId },
    #[error("you have no {kind} `{id}`")]
    Missing { kind: Kind, id: PresetId },
    #[error("`{0}` belongs to a library and cannot be changed; save a copy")]
    ReadOnly(PresetKey),
    #[error("`{name}` is used by {}", .by.iter().map(|one| format!("`{}`", one.name)).collect::<Vec<_>>().join(", "))]
    InUse { name: String, by: Vec<Dependent> },
    #[error("{} was changed in the meantime", .0.display())]
    Changed(PathBuf),
    #[error("{} has the library `{found}`, not your own presets", .folder.display())]
    OtherLibrary { folder: PathBuf, found: LibraryId },
}

/// One of the user's presets that needs another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependent {
    pub kind: Kind,
    pub id: PresetId,
    pub name: String,
    pub needs: Need,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// It extends the other one.
    Extends,
    /// Its `[for]` offers it for nothing else.
    MadeFor,
}

/// What to do with presets that need one that is deleted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dependents {
    /// Delete nothing if there are any.
    #[default]
    Refuse,
    /// They go on without it: those that extend it take over what it says, and those made for it are offered for what it
    /// extends.
    Keep,
    /// Those made for it are deleted too. Those that extend it take over what it says.
    Delete,
}

/// What a preset is saved from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CopyAs<'a> {
    /// The copy of a library's preset extends it, and so follows its updates. That of the user's own is one like it.
    Linked,
    /// The copy extends nothing and holds everywhere what the original does now.
    Standalone,
    /// The same with nothing but the values for one printer.
    StandaloneFor(&'a Facts),
}

/// What was saved.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub key: PresetKey,
    pub change: Change,
    /// Copies of files with more in them than this version understands, made before they were changed or deleted.
    pub backups: Vec<PathBuf>,
}

/// The library `my`: a folder in the same format as any other library.
///
/// Every operation reads the folder, changes it under a lock, and replaces the library in the [`Libraries`] given. So
/// changes by other programs count. What it returns can be given to [`undo`](Self::undo).
///
/// Presets of other libraries are read-only. To change one, [`save_as`](Self::save_as) makes a preset that extends it.
#[derive(Clone, Debug)]
pub struct OwnLibrary {
    folder: PathBuf,
    /// Where libraries come from, to be noted when the user's presets need them.
    pub sources: BTreeMap<LibraryId, String>,
}

impl OwnLibrary {
    /// Reads the user's presets, if there are any. The folder is created when something is saved.
    ///
    /// Files that cannot be read stay where they are and are listed in [`Library::problems`].
    pub fn open(folder: impl Into<PathBuf>, libraries: &mut Libraries) -> Result<Self, OwnError> {
        let own = Self { folder: folder.into(), sources: BTreeMap::new() };
        let is_there = |path: PathBuf| path.try_exists().map_err(storage::failed(&own.folder));
        if !is_there(own.folder.join(MANIFEST))? {
            let mut has_presets = false;
            for kind in Kind::ALL {
                has_presets |= !files_below(&own.folder, kind_folder(kind))?.is_empty();
            }
            if !has_presets {
                return Ok(own);
            }
            let _lock = FolderLock::take(&own.folder)?;
            own.create_manifest()?;
        }
        libraries.insert(own.read()?);
        Ok(own)
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The id of the library.
    pub fn id() -> LibraryId {
        LibraryId::new(LibraryId::OWN).expect("it is a valid id")
    }

    pub fn key(id: &PresetId) -> PresetKey {
        PresetKey { library: Self::id(), id: id.clone() }
    }

    fn create_manifest(&self) -> Result<(), OwnError> {
        let path = self.folder.join(MANIFEST);
        if storage::read(&path)?.is_none() {
            let schema = rslicer_config::SCHEMA;
            let text = format!("schema = {schema}\nid = \"{}\"\nname = \"My presets\"\n", LibraryId::OWN);
            storage::write_soon(&path, text.as_bytes())?;
        }
        Ok(())
    }

    fn read(&self) -> Result<Library, OwnError> {
        let library = Library::open_folder(&self.folder)?;
        if *library.id() != Self::id() {
            return Err(OwnError::OtherLibrary { folder: self.folder.clone(), found: library.id().clone() });
        }
        Ok(library)
    }

    /// Changes the folder as a whole or not at all.
    pub(crate) fn change(
        &self,
        libraries: &mut Libraries,
        edit: impl FnOnce(&mut Draft) -> Result<PresetId, OwnError>,
    ) -> Result<Saved, OwnError> {
        let _lock = FolderLock::take(&self.folder)?;
        self.create_manifest()?;
        // Someone else may have changed it.
        let mut current = libraries.clone();
        current.insert(self.read()?);
        let mut draft = Draft { folder: &self.folder, libraries: current, files: Vec::new() };
        let id = edit(&mut draft)?;
        let Draft { libraries: mut current, files, .. } = draft;
        let mut change = Change { files };
        change.files.retain(|file| file.before != file.after);
        self.note_dependencies(&current, &change)?;
        let backups = self.back_up(&change)?;
        change.write(&self.folder)?;
        current.insert(self.read()?);
        *libraries = current;
        Ok(Saved { key: Self::key(&id), change, backups })
    }

    /// Lists the libraries that presets need in the manifest, so that others who get this library know. This is not taken
    /// back with the change: it does no harm, and other presets may need them by then.
    fn note_dependencies(&self, libraries: &Libraries, change: &Change) -> Result<(), OwnError> {
        let Some(library) = libraries.get(&Self::id()) else { return Ok(()) };
        let mut needed = BTreeSet::new();
        for text in change.files.iter().filter_map(|file| file.after.as_deref()) {
            let Ok(file) = PresetFile::parse(String::from_utf8_lossy(text), "") else { continue };
            change_references(&mut file.preset().clone(), |_, _, one| {
                needed.extend(one.library.clone().filter(|id| !library.manifest().may_name(id)));
                Some(one.clone())
            });
        }
        if needed.is_empty() {
            return Ok(());
        }
        let path = self.folder.join(MANIFEST);
        let text = storage::read(&path)?.unwrap_or_default();
        let mut document: toml_edit::DocumentMut = String::from_utf8_lossy(&text).parse().unwrap_or_default();
        let table = document.entry("dependencies").or_insert(toml_edit::Item::Table(Default::default()));
        let Some(table) = table.as_table_like_mut() else { return Ok(()) };
        for id in needed {
            let mut dependency = toml_edit::InlineTable::new();
            if let Some(source) = self.sources.get(&id) {
                dependency.insert("source", source.as_str().into());
            }
            table.insert(id.as_str(), toml_edit::Item::Value(dependency.into()));
        }
        let text = document.to_string();
        // The library must open again whatever its manifest looked like.
        if Manifest::parse(&text, MANIFEST).is_ok() {
            storage::write_soon(&path, text.as_bytes())?;
        }
        Ok(())
    }

    fn back_up(&self, change: &Change) -> Result<Vec<PathBuf>, OwnError> {
        let is_plain = |content: &[u8]| {
            let file = std::str::from_utf8(content).ok().map(|text| PresetFile::parse(text, ""));
            file.is_some_and(|file| {
                file.is_ok_and(|file| {
                    file.preset().problems.is_empty() && file.preset().schema == rslicer_config::SCHEMA
                })
            })
        };
        let mut backups = Vec::new();
        for file in &change.files {
            if let Some(before) = file.before.as_deref().filter(|before| !is_plain(before)) {
                backups.push(storage::back_up(&self.folder, &file.path, before)?);
            }
        }
        Ok(backups)
    }

    /// Takes back what an operation did, down to the byte, and returns the change that does it again. The change of
    /// [`Saved`] can be taken back, and so can what this returns.
    ///
    /// Fails if one of the files has changed since, or if another preset extends one that would be gone.
    pub fn undo(&self, libraries: &mut Libraries, change: &Change) -> Result<Change, OwnError> {
        let _lock = FolderLock::take(&self.folder)?;
        self.create_manifest()?;
        let back = change.inverse();
        if let Some(path) = back.conflict(&self.folder)? {
            return Err(OwnError::Changed(path));
        }
        let library = self.read()?;
        let read = |content: &Option<Arc<[u8]>>| {
            let text = String::from_utf8_lossy(content.as_deref()?).into_owned();
            Some(PresetFile::parse(text, "").ok()?.preset().clone())
        };
        let ids = |preset: &Preset| -> Vec<(Kind, PresetId)> {
            let all = std::iter::once(&preset.id).chain(&preset.formerly);
            all.map(|id| (preset.kind(), id.clone())).collect()
        };
        let mut gone: BTreeSet<_> =
            back.files.iter().filter_map(|file| read(&file.before)).flat_map(|p| ids(&p)).collect();
        for preset in back.files.iter().filter_map(|file| read(&file.after)) {
            ids(&preset).iter().for_each(|id| _ = gone.remove(id));
        }
        for (kind, id) in &gone {
            let stays = |entry: &Entry| back.files.iter().all(|file| file.path != entry.path());
            let by: Vec<_> = library
                .of_kind(*kind)
                .iter()
                .filter(|entry| stays(entry))
                .filter(|entry| {
                    entry.extends.as_ref().is_some_and(|one| one.means(library.id(), &Self::key(id)))
                })
                .map(|entry| dependent(entry, Need::Extends))
                .collect();
            if !by.is_empty() {
                let name = library.find(*kind, id).map_or(id.as_str(), |entry| &entry.name).to_owned();
                return Err(OwnError::InUse { name, by });
            }
        }
        back.write(&self.folder)?;
        libraries.insert(self.read()?);
        Ok(back)
    }

    /// Whether [`save`](Self::save) can change a preset. Others can be copied with [`save_as`](Self::save_as).
    pub fn can_save(&self, libraries: &Libraries, kind: Kind, key: &PresetKey) -> bool {
        key.library == Self::id() && libraries.find(kind, key).is_some()
    }

    /// Saves changes to one of the user's presets. `facts` are those of the printer that they were made for, one for each slot
    /// of a list in `edits`: [`Part::facts`](crate::Part::facts) of the composition. Without any, the changes hold everywhere.
    ///
    /// A setting that the preset states in a `[[when]]` table for that printer is changed there, others hold everywhere. One
    /// that gets the value of the parent is not stated any more. Where the slots differ, the preset gets tables for them.
    /// Changes of the nozzle of a printer go to what is `[installed]`.
    pub fn save(
        &self,
        libraries: &mut Libraries,
        kind: Kind,
        key: &PresetKey,
        edits: &DynamicConfig,
        facts: &[Facts],
    ) -> Result<Saved, OwnError> {
        self.change(libraries, |draft| {
            let (path, mut file) = draft.own(kind, key)?;
            draft.put_edits(&mut file, edits, facts)?;
            let id = file.preset().id.clone();
            draft.put(path, Some(&file))?;
            Ok(id)
        })
    }

    /// Saves a preset with its changes under a new name.
    pub fn save_as(
        &self,
        libraries: &mut Libraries,
        kind: Kind,
        source: &PresetKey,
        name: &str,
        copy: CopyAs,
        edits: &DynamicConfig,
        facts: &[Facts],
    ) -> Result<Saved, OwnError> {
        self.create(libraries, kind, source, name, copy, |draft, file| draft.put_edits(file, edits, facts))
    }

    /// As [`save_as`](Self::save_as), for the printers and nozzles of [`offer_for`](Self::offer_for).
    #[expect(clippy::too_many_arguments, reason = "it is one operation")]
    pub fn save_as_for(
        &self,
        libraries: &mut Libraries,
        kind: Kind,
        source: &PresetKey,
        name: &str,
        copy: CopyAs,
        edits: &DynamicConfig,
        facts: &[Facts],
        offers: Option<&[Conditions]>,
    ) -> Result<Saved, OwnError> {
        self.create(libraries, kind, source, name, copy, |draft, file| {
            draft.put_edits(file, edits, facts)?;
            Ok(file.set_offered_for(offers)?)
        })
    }

    fn create(
        &self,
        libraries: &mut Libraries,
        kind: Kind,
        source: &PresetKey,
        name: &str,
        copy: CopyAs,
        finish: impl FnOnce(&mut Draft, &mut PresetFile) -> Result<(), OwnError>,
    ) -> Result<Saved, OwnError> {
        self.change(libraries, |draft| {
            let name = draft.new_name(kind, name, None)?;
            let id = draft.new_id(kind, &name)?;
            let mut file = draft.copy(kind, source, copy, id.clone(), name)?;
            finish(draft, &mut file)?;
            draft.put(usual_path(kind, &id), Some(&file))?;
            Ok(id)
        })
    }

    /// Copies a preset. That of a library extends the original.
    pub fn duplicate(
        &self,
        libraries: &mut Libraries,
        kind: Kind,
        source: &PresetKey,
        name: &str,
    ) -> Result<Saved, OwnError> {
        self.save_as(libraries, kind, source, name, CopyAs::Linked, &DynamicConfig::new(), &[])
    }

    /// Makes a preset independent of what it extends. With `facts`, it only keeps the values for that printer.
    ///
    /// A printer that extends no model gets none of the presets made for one.
    pub fn detach(
        &self,
        libraries: &mut Libraries,
        kind: Kind,
        key: &PresetKey,
        facts: Option<&Facts>,
    ) -> Result<Saved, OwnError> {
        self.change(libraries, |draft| {
            let (path, mut file) = draft.own(kind, key)?;
            let merged = draft.standalone(kind, key, facts)?;
            bring_to(&mut file, &merged)?;
            draft.put(path, Some(&file))?;
            Ok(merged.id)
        })
    }

    /// Gives a preset another name. Its id, and so all that refers to it, stays.
    pub fn rename(
        &self,
        libraries: &mut Libraries,
        kind: Kind,
        key: &PresetKey,
        name: &str,
    ) -> Result<Saved, OwnError> {
        self.change(libraries, |draft| {
            let (path, mut file) = draft.own(kind, key)?;
            let id = file.preset().id.clone();
            let name = draft.new_name(kind, name, Some(&id))?;
            file.set_name(&name)?;
            draft.put(path, Some(&file))?;
            Ok(id)
        })
    }

    /// Changes for which printers and nozzles a preset is offered: any of the tables is enough, and none at all offers it
    /// everywhere. `None` offers it where the preset that it extends is.
    pub fn offer_for(
        &self,
        libraries: &mut Libraries,
        kind: Kind,
        key: &PresetKey,
        offers: Option<&[Conditions]>,
    ) -> Result<Saved, OwnError> {
        self.change(libraries, |draft| {
            let (path, mut file) = draft.own(kind, key)?;
            file.set_offered_for(offers)?;
            let id = file.preset().id.clone();
            draft.put(path, Some(&file))?;
            Ok(id)
        })
    }

    /// Changes what a preset is known by to others, and with it where its file is. All presets of the user that refer to it
    /// follow. The old id still finds it.
    pub fn change_id(
        &self,
        libraries: &mut Libraries,
        kind: Kind,
        key: &PresetKey,
        new: &PresetId,
    ) -> Result<Saved, OwnError> {
        self.change(libraries, |draft| {
            let (path, mut file) = draft.own(kind, key)?;
            let old = file.preset().id.clone();
            if old == *new {
                return Ok(old);
            }
            let is_own = file.preset().formerly.contains(new);
            if !is_own && draft.is_taken(kind, new)? {
                return Err(OwnError::IdTaken { kind, id: new.clone() });
            }
            let old_key = Self::key(&old);
            let follow = |_, one_kind, one: &Reference| {
                let is_it = one_kind == kind && one.means(&Self::id(), &old_key);
                Some(if is_it { new.clone().into() } else { one.clone() })
            };
            file.set_id(new.clone())?;
            let mut preset = file.preset().clone();
            change_references(&mut preset, follow);
            bring_to(&mut file, &preset)?;
            draft.put(usual_path(kind, new), Some(&file))?;
            draft.change_all_references(follow)?;
            draft.put(path, None)?;
            Ok(new.clone())
        })
    }

    /// The presets of the user that need another one of them.
    pub fn dependents(
        &self,
        libraries: &Libraries,
        kind: Kind,
        key: &PresetKey,
    ) -> Result<Vec<Dependent>, OwnError> {
        let Some(library) = libraries.get(&Self::id()) else { return Ok(Vec::new()) };
        let Some(own) = libraries.find(kind, key).filter(|_| key.library == Self::id()) else {
            return Ok(Vec::new());
        };
        // References may use a former id.
        let is_it = |other: Kind, one: &Reference| {
            let found = libraries.find(other, &one.within(library.id()));
            other == kind && found.is_some_and(|found| found.is(own))
        };
        let mut found = Vec::new();
        for entry in library.entries() {
            if entry.kind() == kind && entry.extends.as_ref().is_some_and(|one| is_it(kind, one)) {
                found.push(dependent(entry, Need::Extends));
            }
            let is_only =
                |list: &[Reference], other| !list.is_empty() && list.iter().all(|one| is_it(other, one));
            let offers = entry.offered_for.as_deref().unwrap_or_default();
            let mut offers = offers.iter().map(|table| {
                is_only(&table.printer, Kind::Printer) || is_only(&table.process, Kind::Process)
            });
            if offers.len() > 0 && offers.all(|is_only| is_only) {
                found.push(dependent(entry, Need::MadeFor));
            }
        }
        Ok(found)
    }

    /// Deletes a preset. What else refers to it forgets it.
    pub fn delete(
        &self,
        libraries: &mut Libraries,
        kind: Kind,
        key: &PresetKey,
        dependents: Dependents,
    ) -> Result<Saved, OwnError> {
        self.change(libraries, |draft| {
            let (path, file) = draft.own(kind, key)?;
            let preset = file.preset().clone();
            let key = Self::key(&preset.id);
            let needed = self.dependents(&draft.libraries, kind, &key)?;
            if dependents == Dependents::Refuse && !needed.is_empty() {
                return Err(OwnError::InUse { name: preset.name, by: needed });
            }
            let is_deleted = |entry: &Entry| {
                (entry.kind(), &entry.id) == (kind, &preset.id)
                    || dependents == Dependents::Delete
                        && needed.iter().any(|one| {
                            (one.kind, &one.id, one.needs) == (entry.kind(), &entry.id, Need::MadeFor)
                        })
            };
            let own = draft.library();
            let (gone, kept): (Vec<_>, Vec<_>) = own.entries().iter().partition(|entry| is_deleted(entry));
            for entry in kept {
                let near = Self::key(&entry.id);
                draft.keep_without(entry.kind(), &near, &is_deleted)?;
            }
            for entry in gone {
                draft.put(entry.path(), None)?;
            }
            debug_assert!(draft.files.iter().any(|file| file.path == path && file.after.is_none()));
            Ok(preset.id)
        })
    }

    /// Rewrites a preset in the current schema. All other changes do this too.
    pub fn upgrade(&self, libraries: &mut Libraries, kind: Kind, key: &PresetKey) -> Result<Saved, OwnError> {
        self.change(libraries, |draft| {
            let (path, mut file) = draft.own(kind, key)?;
            file.upgrade()?;
            draft.put(path, Some(&file))?;
            Ok(file.preset().id.clone())
        })
    }

    /// Adds a preset that came as a file. It gets another id or name if there is one with the same; if it is the same preset
    /// altogether, nothing changes.
    ///
    /// Show what [`Libraries::file_risks`] finds first.
    pub fn import(&self, libraries: &mut Libraries, incoming: &Incoming) -> Result<Saved, OwnError> {
        self.change(libraries, |draft| {
            let mut file = incoming.file.clone();
            let mut preset = file.preset().clone();
            let kind = preset.kind();
            if let Some(own) = draft.library().find(kind, &preset.id) {
                let (_, own) = draft.own(kind, &Self::key(&own.id))?;
                if own.text() == file.text() {
                    return Ok(preset.id);
                }
            }
            let name = Some(clean_name(&preset.name)).filter(|name| !name.trim().is_empty());
            let name = name.unwrap_or_else(|| preset.id.to_string());
            preset.name = draft.free_name(kind, name.trim());
            if draft.is_taken(kind, &preset.id)? {
                preset.id = draft.new_id(kind, &preset.name)?;
            }
            bring_to(&mut file, &preset)?;
            draft.put(usual_path(kind, &preset.id), Some(&file))?;
            Ok(preset.id)
        })
    }
}

fn dependent(entry: &Entry, needs: Need) -> Dependent {
    Dependent { kind: entry.kind(), id: entry.id.clone(), name: entry.name.to_string(), needs }
}

/// Changes that are not in the folder yet.
pub(crate) struct Draft<'a> {
    folder: &'a Path,
    /// As the folder is, without these changes.
    pub libraries: Libraries,
    files: Vec<FileChange>,
}

impl Draft<'_> {
    pub fn library(&self) -> Arc<Library> {
        self.libraries.get(&OwnLibrary::id()).expect("it was read before the draft was made").clone()
    }

    /// One of the user's presets, with the path of its file.
    pub fn own(&self, kind: Kind, key: &PresetKey) -> Result<(String, PresetFile), OwnError> {
        if key.library != OwnLibrary::id() {
            return Err(OwnError::ReadOnly(key.clone()));
        }
        let library = self.library();
        let Some(entry) = library.find(kind, &key.id) else {
            return Err(OwnError::Missing { kind, id: key.id.clone() });
        };
        let path = entry.path();
        let pending = self.files.iter().rev().find(|file| file.path == path).map(|file| file.after.clone());
        let content = pending.map_or_else(|| storage::read(&self.folder.join(&path)), Ok)?;
        let content = content.ok_or_else(|| OwnError::Missing { kind, id: key.id.clone() })?;
        let name = self.folder.join(&path).to_string_lossy().into_owned();
        let text =
            String::from_utf8(content.to_vec()).map_err(|_| OwnError::Changed(self.folder.join(&path)))?;
        let file = PresetFile::parse(text, &name).map_err(FileError::from)?;
        Ok((path, file))
    }

    pub fn put(&mut self, path: String, file: Option<&PresetFile>) -> Result<(), OwnError> {
        let after = file.map(|file| file.text().as_bytes().into());
        match self.files.iter_mut().find(|file| file.path == path) {
            Some(file) => file.after = after,
            None => {
                let before = storage::read(&self.folder.join(&path))?;
                self.files.push(FileChange { path, before, after });
            }
        }
        Ok(())
    }

    /// Checks a name that a user typed. `own` is the preset that may have it already.
    pub fn new_name(&self, kind: Kind, name: &str, own: Option<&PresetId>) -> Result<String, OwnError> {
        let name = clean_name(name).trim().to_owned();
        if name.is_empty() {
            return Err(OwnError::EmptyName);
        }
        match self.named(kind, &name).filter(|id| Some(id) != own) {
            Some(id) => Err(OwnError::NameTaken { kind, name, id }),
            None => Ok(name),
        }
    }

    fn named(&self, kind: Kind, name: &str) -> Option<PresetId> {
        let lower = name.to_lowercase();
        let library = self.library();
        library.of_kind(kind).iter().find(|entry| entry.name.to_lowercase() == lower).map(|e| e.id.clone())
    }

    /// The name, with a number if there is a preset of that name.
    pub fn free_name(&self, kind: Kind, name: &str) -> String {
        let numbered = (2..).map(|number| format!("{name} ({number})"));
        let mut names = std::iter::once(name.to_owned()).chain(numbered);
        names.find(|name| self.named(kind, name).is_none()).unwrap_or_default()
    }

    /// Whether a preset has or had the id, or its file would replace one that cannot be read.
    pub fn is_taken(&self, kind: Kind, id: &PresetId) -> Result<bool, OwnError> {
        if self.library().find(kind, id).is_some() {
            return Ok(true);
        }
        let path = self.folder.join(usual_path(kind, id));
        Ok(path.try_exists().map_err(storage::failed(&path))?)
    }

    /// An id made of a name that no preset has or had.
    pub fn new_id(&self, kind: Kind, name: &str) -> Result<PresetId, OwnError> {
        let stem = id_from(name).unwrap_or_else(|| kind.to_string());
        for number in 1.. {
            let id = if number == 1 { stem.clone() } else { format!("{stem}-{number}") };
            let id = PresetId::new(&id).expect("it is made of allowed characters");
            if !self.is_taken(kind, &id)? {
                return Ok(id);
            }
        }
        unreachable!("the numbers never end")
    }

    fn copy(
        &self,
        kind: Kind,
        source: &PresetKey,
        copy: CopyAs,
        id: PresetId,
        name: String,
    ) -> Result<PresetFile, OwnError> {
        let facts = match copy {
            CopyAs::Linked if source.library != OwnLibrary::id() => {
                // This also finds out whether the whole line is there.
                self.libraries.chain(kind, source)?;
                let mut preset = Preset::new(kind, id, name);
                preset.extends = Some(source.clone().into());
                return Ok(PresetFile::new(&preset, "")?);
            }
            CopyAs::Linked => {
                let (_, mut file) = self.own(kind, source)?;
                let mut preset = file.preset().clone();
                (preset.id, preset.name, preset.formerly) = (id, name, Vec::new());
                bring_to(&mut file, &preset)?;
                return Ok(file);
            }
            CopyAs::Standalone => None,
            CopyAs::StandaloneFor(facts) => Some(facts),
        };
        let mut preset = self.standalone(kind, source, facts)?;
        (preset.id, preset.name, preset.formerly) = (id, name, Vec::new());
        Ok(PresetFile::new(&preset, "")?)
    }

    /// A preset that says all that another does with what it extends.
    fn standalone(&self, kind: Kind, key: &PresetKey, facts: Option<&Facts>) -> Result<Preset, OwnError> {
        standalone(&self.libraries, kind, key, facts)
    }

    /// Writes changes into a file that is not saved yet.
    pub fn put_edits(
        &self,
        file: &mut PresetFile,
        edits: &DynamicConfig,
        facts: &[Facts],
    ) -> Result<(), OwnError> {
        if edits.is_empty() {
            return Ok(());
        }
        let home = OwnLibrary::id();
        let parent = file.preset().extends.as_ref().map(|parent| parent.within(&home));
        let kind = file.preset().kind();
        let parent = parent.map(|parent| self.libraries.chain(kind, &parent)).transpose()?;
        if let Section::Printer(section) = &file.preset().section
            && let Some(installed) = edits::installed(&section.installed, edits, facts)?
        {
            let mut section = section.clone();
            section.installed = installed;
            // The model says what can be installed.
            let mut whole = (*section).clone();
            if let Some(parent) = file.preset().extends.as_ref().map(|parent| parent.within(&home))
                && let Some(found) = self.libraries.find(kind, &parent)
            {
                let model = self.libraries.printer(found, facts.first().unwrap_or(&Facts::default()))?;
                whole.tools = whole.tools.or(model.tools);
                if whole.nozzles.is_empty() {
                    whole.nozzles = model.nozzles;
                }
                if whole.nozzle_flows.is_empty() {
                    whole.nozzle_flows = model.nozzle_flows;
                }
            }
            crate::printers::can_install(&whole, &section.installed)?;
            file.set_section(&Section::Printer(section))?;
        }
        Ok(edits::put(file, &home, parent.as_ref(), edits, facts)?)
    }

    fn change_all_references(
        &mut self,
        mut change: impl FnMut(Place, Kind, &Reference) -> Option<Reference>,
    ) -> Result<(), OwnError> {
        for entry in self.library().entries() {
            let mut is_named = false;
            let look = |place, kind, one: &Reference| {
                let new = change(place, kind, one);
                is_named |= new.as_ref() != Some(one);
                new
            };
            let (path, mut file) = self.own(entry.kind(), &OwnLibrary::key(&entry.id))?;
            let mut preset = file.preset().clone();
            change_references(&mut preset, look);
            if is_named {
                bring_to(&mut file, &preset)?;
                self.put(path, Some(&file))?;
            }
        }
        Ok(())
    }

    /// Lets a preset go on when others are deleted.
    fn keep_without(
        &mut self,
        kind: Kind,
        key: &PresetKey,
        is_deleted: &dyn Fn(&Entry) -> bool,
    ) -> Result<(), OwnError> {
        let home = OwnLibrary::id();
        let libraries = self.libraries.clone();
        // What a reference to a deleted preset can mean instead: the nearest it extends that stays.
        let instead = |kind: Kind, one: &Reference| -> Option<Option<Reference>> {
            let found = libraries.find(kind, &one.within(&home))?;
            if found.library.id() != &home || !is_deleted(found.entry()) {
                return None;
            }
            let line = libraries.ancestry(found).unwrap_or_default();
            let stays = line.into_iter().find(|one| one.library.id() != &home || !is_deleted(one.entry()));
            Some(stays.map(|one| reference(one.key(), &home)))
        };
        let (path, mut file) = self.own(kind, key)?;
        let mut preset = file.preset().clone();
        if preset.extends.as_ref().is_some_and(|parent| instead(kind, parent).is_some()) {
            let chain = libraries.chain(kind, key)?;
            let line: Vec<_> = chain.presets().collect();
            let is_gone = |key: &PresetKey| {
                libraries.find(kind, key).is_some_and(|f| *f.library.id() == home && is_deleted(f.entry()))
            };
            // The preset itself, and those before it that go.
            let start =
                line[..line.len() - 1].iter().rposition(|(key, _)| !is_gone(key)).map_or(0, |i| i + 1);
            preset = merge(&line[start..], &home, None);
        }
        // Where a table names others too, those are enough.
        for table in preset.offered_for.iter_mut().flatten() {
            for (list, kind) in [(&mut table.printer, Kind::Printer), (&mut table.process, Kind::Process)] {
                if list.iter().any(|one| instead(kind, one).is_none()) {
                    list.retain(|one| instead(kind, one).is_none());
                }
            }
        }
        change_references(&mut preset, |place, kind, one| match instead(kind, one) {
            None => Some(one.clone()),
            // Offered for the model instead of one printer of it.
            Some(other) if place == Place::For => other,
            // What was said about one printer does not hold for others.
            Some(_) => None,
        });
        if preset != *file.preset() {
            bring_to(&mut file, &preset)?;
            self.put(path, Some(&file))?;
        }
        Ok(())
    }
}

/// A preset that says all that another does with what it extends.
fn standalone(
    libraries: &Libraries,
    kind: Kind,
    key: &PresetKey,
    facts: Option<&Facts>,
) -> Result<Preset, OwnError> {
    let chain = libraries.chain(kind, key)?;
    let line: Vec<_> = chain.presets().collect();
    let mut preset = merge(&line, &OwnLibrary::id(), facts);
    // The pictures are in the library that it no longer needs.
    if line.iter().any(|(key, _)| key.library != OwnLibrary::id()) {
        forget_assets(&mut preset);
    }
    Ok(preset)
}

fn forget_assets(preset: &mut Preset) {
    let sections = preset.when.iter_mut().filter_map(|when| when.printer.as_deref_mut());
    let own = match &mut preset.section {
        Section::Printer(section) => Some(&mut **section),
        _ => None,
    };
    for section in sections.chain(own) {
        section.image = None;
        section.bed = Default::default();
        section.hotend_model = None;
    }
}

/// Names that Windows keeps for devices, whatever comes after a dot.
const RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];

/// An id for a name; `None` if nothing of it can be used.
fn id_from(name: &str) -> Option<String> {
    let mut id = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        // Accents that are characters of their own just vanish.
        let part = match c {
            'a'..='z' | '0'..='9' => {
                id.push(c);
                continue;
            }
            '.' if id.ends_with(|c: char| c.is_ascii_digit()) => ".",
            'ä' | 'æ' => "ae",
            'à'..='å' => "a",
            'ç' => "c",
            'è'..='ë' => "e",
            'ì'..='ï' => "i",
            'ñ' => "n",
            'ò'..='õ' => "o",
            'ö' | 'ø' | 'œ' => "oe",
            'ù'..='û' => "u",
            'ü' => "ue",
            'ß' => "ss",
            '+' => "-plus",
            _ => "-",
        };
        if !(part == "-" && (id.is_empty() || id.ends_with('-'))) {
            id.push_str(part);
        }
    }
    // Room for a number, and for file systems that allow less than others.
    id.truncate(80);
    let id = id.trim_matches(['-', '.']).replace(".-", "-");
    let stem = id.split('.').next().unwrap_or_default();
    let is_port = ["com", "lpt"].iter().any(|port| {
        stem.strip_prefix(port).is_some_and(|rest| rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit())
    });
    let id = if RESERVED.contains(&stem) || is_port { format!("my-{id}") } else { id };
    (!id.is_empty()).then_some(id)
}

/// A preset from a file that somebody gave the user.
#[derive(Clone, Debug)]
pub struct Incoming {
    /// With references that name their libraries, and without what only its author's computer has.
    pub(crate) file: PresetFile,
    dropped: Vec<String>,
}

/// Why a file cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error(transparent)]
    File(#[from] FileError),
    #[error(transparent)]
    Edit(#[from] EditError),
    #[error("`{name}` needs the library `{library}`, which is not here: it extends `{parent}` in it")]
    NeedsLibrary { name: String, library: LibraryId, parent: PresetId },
    #[error(
        "`{name}` extends `{parent}`, which is not in the library `{library}` here; it may need an update"
    )]
    NeedsPreset { name: String, library: LibraryId, parent: PresetId },
    #[error(
        "`{name}` extends `{parent}`, which none of the libraries here has, and does not say which one does"
    )]
    NeedsUnknown { name: String, parent: PresetId },
    #[error("`{name}` extends `{parent}`, a preset that its author did not send with it")]
    NeedsAuthor { name: String, parent: PresetId },
    #[error(transparent)]
    Chain(ChainError),
    #[error(transparent)]
    Library(#[from] LibraryError),
    #[error("`{name}` cannot be used under its id: {error}")]
    Name { name: String, error: IdError },
}

impl From<ParseError> for ImportError {
    fn from(error: ParseError) -> Self {
        Self::File(error.into())
    }
}

impl Incoming {
    pub fn read(path: &Path, libraries: &Libraries) -> Result<Self, ImportError> {
        Self::new(PresetFile::read(path)?, libraries)
    }

    /// `file` is what messages call the text.
    pub fn parse(text: &str, file: &str, libraries: &Libraries) -> Result<Self, ImportError> {
        Self::new(PresetFile::parse(text, file)?, libraries)
    }

    fn new(mut file: PresetFile, libraries: &Libraries) -> Result<Self, ImportError> {
        let mut preset = file.preset().clone();
        let kind = preset.kind();
        let name = clean_name(&preset.name);
        // Without the name of a library, a file means its own, which nobody knows.
        change_references(&mut preset, |_, kind, one| Some(find_home(libraries, kind, one)));
        if let Some(parent) = &preset.extends {
            let id = parent.id.clone();
            let Some(library) = &parent.library else {
                return Err(ImportError::NeedsUnknown { name, parent: id });
            };
            let key = PresetKey { library: library.clone(), id: id.clone() };
            match libraries.chain(kind, &key) {
                Ok(_) => {}
                Err(_) if key.library == OwnLibrary::id() && libraries.find(kind, &key).is_none() => {
                    return Err(ImportError::NeedsAuthor { name, parent: id });
                }
                Err(ChainError::MissingLibrary { by: None, library, .. }) => {
                    return Err(ImportError::NeedsLibrary { name, library, parent: id });
                }
                Err(_) if libraries.get(&key.library).is_none() => {
                    return Err(ImportError::NeedsLibrary { name, library: key.library, parent: id });
                }
                Err(ChainError::Missing { by: None, .. }) => {
                    return Err(ImportError::NeedsPreset { name, library: key.library, parent: id });
                }
                Err(error) => return Err(ImportError::Chain(error)),
            }
        }
        let home = OwnLibrary::id();
        change_references(&mut preset, |_, _, one| {
            Some(if one.library.as_ref() == Some(&home) { one.id.clone().into() } else { one.clone() })
        });
        let mut dropped = Vec::new();
        if let Section::Printer(section) = &preset.section {
            let paths = [&section.image, &section.bed.model, &section.bed.texture, &section.hotend_model];
            dropped.extend(paths.into_iter().flatten().cloned());
        }
        forget_assets(&mut preset);
        // Nothing here knows its former ids, and they could take the place of others.
        preset.formerly.clear();
        if has_connection(&preset) {
            preset.problems.clear();
            file = PresetFile::new(&preset, file.file())?;
        }
        bring_to(&mut file, &preset)?;
        Ok(Self { file, dropped })
    }

    pub fn preset(&self) -> &Preset {
        self.file.preset()
    }

    /// A library with nothing but this preset, for using it without importing it. It has to be named among the strangers of
    /// [`trust`](crate::trust), whose `number` tells it apart from others.
    pub fn to_library(&self, number: usize) -> Result<(Library, PresetKey), ImportError> {
        let library = LibraryId::new(&format!("{}file-{number}", LibraryId::PROJECT)).expect("it is valid");
        let mut preset = self.preset().clone();
        let own = OwnLibrary::id();
        change_references(&mut preset, |_, _, one| Some(one.within(&own).into()));
        // It counts as made by a user, so that it does not pass for a model of printers.
        preset.id = PresetId::new(&format!("{own}/{}", preset.id))
            .map_err(|error| ImportError::Name { name: clean_name(&preset.name), error })?;
        let file = PresetFile::new(&preset, self.file.file())?;
        let manifest = format!(
            "schema = {}\nid = \"{library}\"\nname = \"File\"\nversion = \"1\"\n",
            rslicer_config::SCHEMA
        );
        let path = usual_path(preset.kind(), &preset.id);
        let files = [(MANIFEST.to_owned(), manifest), (path, file.text().to_owned())];
        let key = PresetKey { library, id: preset.id };
        Ok((Library::from_files(files.map(|(path, text)| (path, text.into_bytes())))?, key))
    }

    /// The pictures and models that the file names. They did not come with it.
    pub fn dropped(&self) -> &[String] {
        &self.dropped
    }
}

/// Whether the text of a file tells how to reach a printer.
fn has_connection(preset: &Preset) -> bool {
    preset.problems.iter().any(|problem| matches!(problem.kind, ProblemKind::Connection(_)))
}

/// Finds the library that a reference without one means: the user's own, the official one, or another that has it.
fn find_home(libraries: &Libraries, kind: Kind, one: &Reference) -> Reference {
    if one.library.is_some() {
        return one.clone();
    }
    let rank = |library: &&Arc<Library>| match library.id().as_str() {
        LibraryId::OWN => 0,
        LibraryId::OFFICIAL => 1,
        _ => 2,
    };
    let has = |library: &&Arc<Library>| library.find(kind, &one.id).is_some();
    let library = libraries.iter().filter(has).min_by_key(rank);
    Reference { library: library.map(|library| library.id().clone()), id: one.id.clone() }
}

/// How to write a preset for somebody else.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Export<'a> {
    /// It extends the preset of a library that the other person needs too. What it has from other presets of the user is
    /// written into it.
    Linked,
    /// It needs nothing else.
    Standalone,
    /// The same with nothing but the values for one printer.
    StandaloneFor(&'a Facts),
}

/// The text of a file with one preset, for somebody else. Nothing in it refers to other presets of the user.
pub fn export(libraries: &Libraries, kind: Kind, key: &PresetKey, how: Export) -> Result<String, OwnError> {
    let chain = libraries.chain(kind, key)?;
    let line: Vec<_> = chain.presets().collect();
    let home = OwnLibrary::id();
    let last = line.len() - 1;
    let (start, facts) = match how {
        Export::Linked => {
            let start = line[..last].iter().rposition(|(key, _)| key.library != home);
            (start.map_or(0, |index| index + 1), None)
        }
        Export::Standalone => (0, None),
        Export::StandaloneFor(facts) => (0, Some(facts)),
    };
    // References get the names of their libraries: the reader of the file does not know where it is from.
    let nowhere = LibraryId::new("exported").expect("it is a valid id");
    let mut preset = merge(&line[start..], &nowhere, facts);
    let public = |kind: Kind, one: &Reference| {
        let found = libraries.find(kind, &one.within(&nowhere))?;
        let line = libraries.ancestry(found).ok()?;
        Some(line.into_iter().find(|one| *one.library.id() != home)?.key().into())
    };
    change_references(&mut preset, |place, kind, one| {
        if one.library.as_ref() != Some(&home) {
            return Some(one.clone());
        }
        match place {
            // Others do not have this very printer, but may have the same model.
            Place::For | Place::Printer => public(kind, one),
            Place::Extends | Place::Replaces | Place::When => None,
        }
    });
    preset.formerly.clear();
    forget_assets(&mut preset);
    if start == last && facts.is_none() {
        // It is still the same file, so its comments go with it, but not what else is on this computer.
        let found =
            libraries.find(kind, key).ok_or_else(|| OwnError::Missing { kind, id: key.id.clone() })?;
        let text = found.library.text(kind, &found.entry().id);
        let text = text.transpose().map_err(Arc::new)?.unwrap_or_default();
        let mut file = PresetFile::parse(text, "").map_err(FileError::from)?;
        if !has_connection(file.preset()) {
            bring_to(&mut file, &preset)?;
            return Ok(file.text().to_owned());
        }
    }
    Ok(PresetFile::new(&preset, "")?.text().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_ids() {
        for (name, id) in [
            ("My PLA", "my-pla"),
            ("0.20 mm Standard (fine)", "0.20-mm-standard-fine"),
            ("  Großer Drucker  ", "grosser-drucker"),
            ("PLA+", "pla-plus"),
            ("a . b", "a-b"),
            ("x...", "x"),
            ("../../etc/passwd", "etc-passwd"),
            ("CON", "my-con"),
            ("com1", "my-com1"),
            ("nul.2", "nul-2"),
            ("1.", "1"),
        ] {
            assert_eq!(id_from(name).as_deref(), Some(id), "{name}");
            PresetId::new(id).unwrap();
        }
        assert_eq!(id_from("打印机"), None);
        let long = id_from(&"ab ".repeat(100)).unwrap();
        PresetId::new(&long).unwrap();
    }
}
