//! Where libraries come from: the one in the program, those that others publish, folders, and your own.
//!
//! [`Sources`] works on a data folder:
//!
//! ```text
//! libraries.toml               what was added, see [`Added`]
//! presets/                     your own library
//! libraries/<id>/              what was fetched and agreed to
//! libraries/.new/<id>/         what was fetched and waits for an agreement
//! libraries/.previous/<id>/    what was in use before the last update
//! libraries/.packs/<id>        what is in use in one file, which opens faster; made again when it does not fit
//! ```
//!
//! Nothing that comes from elsewhere is used before the user agrees to exactly that content. [`Sources::add`] and
//! [`Sources::update`] fetch, unpack within limits, check, and leave the result for [`Sources::agree`] or
//! [`Sources::refuse`]. Only an agreement changes what is in use, and then the library is replaced as a whole.
//!
//! Before that, [`Sources::risks`] says what of it could do harm. No library is exempt, also not updates of the official
//! one.
//!
//! Folders are read in place. The user agrees to them once; after that, changes in them show at once, the next time that
//! the libraries are opened. [`Sources::disk_state`] says cheaply whether that is worth it, for them and for your own.
//!
//! [`Sources::libraries`] opens everything in this order: the built-in library or a newer release of it, then what was added in
//! the order of `libraries.toml`, then your own.

mod address;
mod archive;
mod author;
mod cache;
mod content;
mod data;
mod fetch;
#[cfg(feature = "https")]
mod https;
mod list;
mod releases;
mod review;
mod watch;

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tempfile::TempDir;
use url::Url;

pub use address::{AddressError, Source};
pub use archive::{ArchiveError, MAX_ARCHIVE, MAX_ASSET, MAX_ENTRIES, MAX_PRESET, MAX_TEXT, MAX_UNPACKED};
pub use author::{AuthorError, NewLibrary, Published, create, publish};
pub use content::{ContentHash, HashError};
pub use data::{DataFolderError, data_folder};
pub use fetch::{Fetch, FetchError, Offline};
#[cfg(feature = "https")]
pub use https::Https;
pub use list::{Added, Content};
pub use releases::{IndexError, Release};
pub use review::{MAX_DEPTH, MAX_PROBLEMS, MAX_TABLES, ReviewError};
pub use watch::DiskState;

use crate::Libraries;
use crate::check::Finding;
use crate::libraries::ChainError;
use crate::library::{Library, LibraryError};
use crate::manifest::{MANIFEST, Manifest, compare_versions};
use crate::names::LibraryId;
use crate::trust::Risk;
use releases::Index;

/// Where newer releases of the official library are: every release of the program has the library and its index beside it.
/// A `source` under `[library.rslicer]` in `libraries.toml` counts instead.
pub const OFFICIAL_ADDRESS: &str =
    concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest/download/index.toml");

/// The file that lists what was added.
pub const LIST: &str = "libraries.toml";
/// The folder of your own library.
pub const OWN_FOLDER: &str = "presets";
const FOLDER: &str = "libraries";
const NEW: &str = ".new";
const PREVIOUS: &str = ".previous";
const WORK: &str = ".work-";
const MAX_INDEX: u64 = 1 << 20;

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error(transparent)]
    Address(#[from] AddressError),
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error(transparent)]
    Index(#[from] IndexError),
    #[error("{address}: {error}")]
    Archive { address: Url, error: ArchiveError },
    #[error("{0} was changed on the way: it is not what the list of releases says")]
    WrongHash(Url),
    #[error(transparent)]
    Review(#[from] ReviewError),
    #[error(transparent)]
    Chain(#[from] ChainError),
    #[error("there is no library at {0}")]
    Nothing(Source),
    #[error(
        "the library calls itself `{0}`, an id that is kept for the presets of the program and your own; its author has to choose another"
    )]
    Reserved(LibraryId),
    #[error("there is a library `{id}` already, from {from}; remove it first")]
    Taken { id: LibraryId, from: Source },
    #[error("this is the library `{found}` now, not `{expected}`")]
    OtherId { expected: LibraryId, found: LibraryId },
    #[error("no library `{0}` was added")]
    Unknown(LibraryId),
    #[error("nothing of `{0}` waits for an agreement")]
    NothingStaged(LibraryId),
    #[error("`{0}` has changed since it was shown")]
    Changed(LibraryId),
    #[error("there is no earlier version of `{0}` to go back to")]
    NoPrevious(LibraryId),
    #[error("`{0}` is a folder, which is always as it is")]
    IsFolder(LibraryId),
    #[error("it is not known where newer versions of this library are")]
    NoAddress,
    #[error("{0}")]
    List(String),
    #[error("{}: {error}", .path.display())]
    File { path: PathBuf, error: std::io::Error },
}

impl SourceError {
    pub(crate) fn file(path: &Path, error: std::io::Error) -> Self {
        Self::File { path: path.to_owned(), error }
    }
}

impl From<LibraryError> for SourceError {
    fn from(error: LibraryError) -> Self {
        Self::Review(error.into())
    }
}

/// A library, or a new version of one, that the user has not agreed to yet. Compare the folders to say what would change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub id: LibraryId,
    pub source: Option<Source>,
    /// What an agreement is about.
    pub content: Content,
    /// Where the content is.
    pub folder: PathBuf,
    /// What is in use now; `None` for a library that is new here. The first update of the official library replaces the
    /// one in the program.
    pub current: Option<PathBuf>,
}

/// What was fetched, checked, and waits for an agreement.
#[derive(Clone, Debug)]
pub struct Staged {
    pub pending: Pending,
    pub manifest: Manifest,
    /// Mistakes that do not break it, and hints.
    pub findings: Vec<Finding>,
    /// Libraries that it needs and that are not here.
    pub missing: Vec<Missing>,
    /// How many files of the archive are none that libraries have.
    pub skipped: usize,
    /// A newer release that only later versions of the program can read.
    pub beyond: Option<Release>,
}

/// A library that another one needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    pub id: LibraryId,
    pub needed_by: LibraryId,
    /// Where to get it, as the author of the other library says.
    pub source: Option<String>,
}

/// What came of looking for an update.
#[derive(Debug)]
pub enum Update {
    /// There is nothing newer that this program can read.
    UpToDate {
        beyond: Option<Release>,
    },
    Staged(Box<Staged>),
}

/// An update that was found but not fetched for good.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Available {
    /// `None` if there is nothing newer that this program can read.
    pub version: Option<String>,
    /// A newer release that only later versions of the program can read.
    pub beyond: Option<Release>,
}

/// All libraries that are in use.
#[derive(Debug, Default)]
pub struct Opened {
    pub libraries: Libraries,
    pub problems: Vec<OpenProblem>,
}

#[derive(Debug, thiserror::Error)]
pub enum OpenProblem {
    #[error("{0}")]
    Entry(String),
    #[error("the library `{id}` cannot be used: {error}")]
    Unusable { id: LibraryId, error: LibraryError },
    #[error("the folder of the library `{expected}` has the library `{found}` now")]
    OtherId { expected: LibraryId, found: LibraryId },
    #[error("the library `{0}` is not used until you agree to it")]
    NotAgreed(LibraryId),
    #[error("the library `{0}` was not fetched yet")]
    NotFetched(LibraryId),
    #[error("the library `{}` needs `{}`{}", .0.needed_by, .0.id, .0.source.as_ref().map(|s| format!(", which is at {s}")).unwrap_or_default())]
    Missing(Missing),
}

/// The libraries of a data folder. See the [module](self).
#[derive(Debug)]
pub struct Sources {
    data: PathBuf,
    built_in: Option<Arc<Library>>,
    added: Vec<Added>,
    problems: Vec<String>,
}

/// What an address has for us.
struct Located {
    /// The archive, or a release whose archive is not fetched yet.
    place: Place,
    beyond: Option<Release>,
}

enum Place {
    Archive { address: Url, data: Vec<u8> },
    Release { address: Url, release: Release },
}

/// An unpacked archive.
struct Received {
    folder: TempDir,
    manifest: Manifest,
    content: Content,
    skipped: usize,
}

impl Sources {
    /// Reads what was added. The data folder need not exist. `built_in` is the library that the program carries.
    pub fn open(data: &Path, built_in: Option<Arc<Library>>) -> Result<Self, SourceError> {
        let mut sources = Self { data: data.to_owned(), built_in, added: Vec::new(), problems: Vec::new() };
        sources.reload()?;
        let is_whole = |one: &Added| {
            one.folder().is_some()
                || ((one.installed.is_none() || sources.current(&one.id).is_dir())
                    && (one.staged.is_none() || sources.staged(&one.id).is_dir()))
        };
        if !sources.added.iter().all(is_whole) {
            drop(sources.lock()?);
        }
        Ok(sources)
    }

    /// Everything in `libraries.toml`, in its order.
    pub fn added(&self) -> &[Added] {
        &self.added
    }

    pub fn get(&self, id: &LibraryId) -> Option<&Added> {
        self.added.iter().find(|one| one.id == *id)
    }

    /// Entries of `libraries.toml` that cannot be used, for people.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// Where each library comes from, for the manifest of a library that needs them. Folders mean nothing to others.
    pub fn addresses(&self) -> BTreeMap<LibraryId, String> {
        let addresses = self.added.iter().filter(|one| one.folder().is_none());
        addresses.filter_map(|one| Some((one.id.clone(), one.source.as_ref()?.to_string()))).collect()
    }

    /// Where your own library is, or will be.
    pub fn own_folder(&self) -> PathBuf {
        self.data.join(OWN_FOLDER)
    }

    /// Opens all libraries that are enabled and agreed to. One that cannot be read does not keep the others from use.
    pub fn libraries(&self) -> Opened {
        let mut opened = Opened::default();
        opened.problems.extend(self.problems.iter().cloned().map(OpenProblem::Entry));
        if let Some(library) = &self.built_in {
            opened.libraries.insert(library.clone());
        }
        // An update of the official library takes its place in the order.
        let (official, others): (Vec<_>, Vec<_>) =
            self.added.iter().partition(|one| one.id.as_str() == LibraryId::OFFICIAL);
        for one in official.into_iter().chain(others).filter(|one| one.enabled) {
            let is_official = one.id.as_str() == LibraryId::OFFICIAL;
            let folder = match (one.folder(), &one.installed) {
                (Some(folder), _) => folder.to_owned(),
                (None, Some(_)) => self.current(&one.id),
                // The built-in one does until then.
                (None, None) if is_official => continue,
                (None, None) if one.staged.is_none() => {
                    opened.problems.push(OpenProblem::NotFetched(one.id.clone()));
                    continue;
                }
                (None, None) => {
                    opened.problems.push(OpenProblem::NotAgreed(one.id.clone()));
                    continue;
                }
            };
            if !one.is_agreed() {
                opened.problems.push(OpenProblem::NotAgreed(one.id.clone()));
                continue;
            }
            let is_outdated = |built_in: &Arc<Library>| {
                let version = one.installed.as_ref().map(|content| content.version.as_str());
                let built_in = &built_in.manifest().version;
                version.is_some_and(|version| compare_versions(version, built_in).is_le())
            };
            if is_official && self.built_in.as_ref().is_some_and(is_outdated) {
                tracing::debug!("the program has caught up with the fetched official library");
                continue;
            }
            let library = match (&one.installed, one.folder()) {
                (Some(content), None) => self.open_fetched(&one.id, content.hash, &folder),
                _ => Library::open_folder(&folder),
            };
            opened.insert(&one.id, library);
        }
        let own = self.own_folder();
        if own.join(MANIFEST).exists() {
            let id = LibraryId::new(LibraryId::OWN).expect("the id is valid");
            opened.insert(&id, Library::open_folder(&own));
        }
        let missing: Vec<_> = opened
            .libraries
            .iter()
            .flat_map(|library| missing(library.manifest(), &opened.libraries))
            .map(OpenProblem::Missing)
            .collect();
        opened.problems.extend(missing);
        opened
    }

    /// Everything that waits for an agreement.
    pub fn pending(&self) -> Result<Vec<Pending>, SourceError> {
        self.added.iter().filter_map(|one| self.pending_of(one).transpose()).collect()
    }

    fn pending_of(&self, one: &Added) -> Result<Option<Pending>, SourceError> {
        let current = || (one.installed.is_some() && one.is_agreed()).then(|| self.current(&one.id));
        let (content, folder, current) = match (&one.source, &one.staged, &one.installed) {
            (Some(Source::Folder(folder)), ..) if one.agreed.is_none() => {
                let manifest = review::manifest(folder)?;
                (content_of(folder, &manifest)?, folder.clone(), None)
            }
            (Some(Source::Folder(_)), ..) => return Ok(None),
            (_, Some(staged), _) => (staged.clone(), self.staged(&one.id), current()),
            // Somebody took the agreement out of the file.
            (_, None, Some(installed)) if !one.is_agreed() => {
                (installed.clone(), self.current(&one.id), None)
            }
            _ => return Ok(None),
        };
        Ok(Some(Pending { id: one.id.clone(), source: one.source.clone(), content, folder, current }))
    }

    /// What of a pending library could do harm, compared with what the user has agreed to before.
    pub fn risks(&self, pending: &Pending) -> Result<Vec<Risk>, SourceError> {
        let library = Library::open_folder(&pending.folder)?;
        let current = pending.current.as_ref().map(|folder| Library::open_folder(folder)).transpose()?;
        // A newer official library is an update of the one in the program.
        let built_in = self.built_in.as_deref().filter(|library| *library.id() == pending.id);
        Ok(self.without(&pending.id).library_risks(&library, current.as_ref().or(built_in))?)
    }

    /// Adds a library, which is used once the user agrees. Asking again for one that was not agreed to fetches it anew.
    pub fn add(&mut self, source: &Source, fetch: &dyn Fetch) -> Result<Staged, SourceError> {
        let received = match source {
            Source::Folder(folder) => return self.add_folder(folder),
            Source::Address(_) => {
                let located = locate(source, None, fetch)?;
                let beyond = located.beyond.clone();
                (self.receive(located, fetch)?, beyond)
            }
        };
        let (received, beyond) = received;
        let id = received.manifest.id.clone();
        self.is_free(&id, source)?;
        let findings = review::review(received.folder.path(), &self.without(&id))?;
        let _lock = self.lock()?;
        self.is_free(&id, source)?;
        let one = self.get(&id).cloned().unwrap_or_else(|| Added::new(id, Some(source.clone())));
        self.stage(one, received, findings, beyond)
    }

    fn add_folder(&mut self, folder: &Path) -> Result<Staged, SourceError> {
        let source = Source::Folder(folder.to_owned());
        let manifest = review::manifest(folder)?;
        self.is_free(&manifest.id, &source)?;
        let others = self.without(&manifest.id);
        // Mistakes in a folder that somebody works on are no reason to refuse it.
        let findings = match review::review(folder, &others) {
            Err(ReviewError::Broken(findings)) => findings,
            // Nor are presets that are still to be written.
            Err(ReviewError::Empty) => Vec::new(),
            other => other?,
        };
        let one = Added::new(manifest.id.clone(), Some(source));
        let _lock = self.lock()?;
        self.is_free(&one.id, one.source.as_ref().expect("it was just set"))?;
        self.put(one.clone())?;
        let content = content_of(folder, &manifest)?;
        let pending =
            Pending { id: one.id, source: one.source, content, folder: folder.into(), current: None };
        let missing = missing(&manifest, &others);
        Ok(Staged { pending, manifest, findings, missing, skipped: 0, beyond: None })
    }

    /// Whether a library may take this id.
    fn is_free(&self, id: &LibraryId, source: &Source) -> Result<(), SourceError> {
        if id.is_reserved() {
            return Err(SourceError::Reserved(id.clone()));
        }
        match self.get(id) {
            Some(one) if one.is_agreed() || one.source.as_ref() != Some(source) => {
                let from = one.source.clone().unwrap_or_else(|| source.clone());
                Err(SourceError::Taken { id: id.clone(), from })
            }
            _ => Ok(()),
        }
    }

    /// Looks for an update without keeping anything of it.
    pub fn check(&self, id: &LibraryId, fetch: &dyn Fetch) -> Result<Available, SourceError> {
        let (one, source) = self.at_address(id)?;
        if is_held(&one) {
            return Ok(Available { version: None, beyond: None });
        }
        let located = locate(&source, one.pin.as_deref(), fetch)?;
        let beyond = located.beyond.clone();
        if let Place::Release { release, .. } = &located.place {
            let version = self.is_update(&one, &release.version, None).then(|| release.version.clone());
            return Ok(Available { version, beyond });
        }
        let found = self.receive(located, fetch)?.content;
        is_wanted(&one, &found)?;
        let is_update = self.is_update(&one, &found.version, Some(found.hash));
        Ok(Available { version: is_update.then_some(found.version), beyond })
    }

    /// Looks for an update of a library, fetches it and leaves it for an agreement. If anything is wrong with it, all stays
    /// as it is.
    ///
    /// The one for a pinned version may be older than what is in use.
    pub fn update(&mut self, id: &LibraryId, fetch: &dyn Fetch) -> Result<Update, SourceError> {
        let (one, source) = self.at_address(id)?;
        if is_held(&one) {
            return Ok(Update::UpToDate { beyond: None });
        }
        let located = locate(&source, one.pin.as_deref(), fetch)?;
        let beyond = located.beyond.clone();
        if let Place::Release { release, .. } = &located.place
            && !self.is_update(&one, &release.version, None)
        {
            return Ok(Update::UpToDate { beyond });
        }
        let received = self.receive(located, fetch)?;
        if received.manifest.id != *id {
            return Err(SourceError::OtherId { expected: id.clone(), found: received.manifest.id });
        }
        is_wanted(&one, &received.content)?;
        if !self.is_update(&one, &received.content.version, Some(received.content.hash)) {
            return Ok(Update::UpToDate { beyond });
        }
        let findings = review::review(received.folder.path(), &self.without(id))?;
        let _lock = self.lock()?;
        let one = self.get(id).cloned().ok_or_else(|| SourceError::Unknown(id.clone()));
        // The official library needs no entry before its first update.
        let one = if id.as_str() == LibraryId::OFFICIAL {
            one.unwrap_or(Added::new(id.clone(), None))
        } else {
            one?
        };
        self.stage(one, received, findings, beyond).map(|staged| Update::Staged(Box::new(staged)))
    }

    /// Updates every library that is enabled and has an address; with `only_automatic`, those that may be updated without
    /// being asked for. Nothing is used before an agreement.
    pub fn update_all(
        &mut self,
        only_automatic: bool,
        fetch: &dyn Fetch,
    ) -> Vec<(LibraryId, Result<Update, SourceError>)> {
        let is_due = |id: &&LibraryId| self.get(id).is_none_or(|one| one.updates || !only_automatic);
        let ids: Vec<_> = self.with_address().filter(is_due).cloned().collect();
        ids.into_iter()
            .map(|id| {
                let result = self.update(&id, fetch);
                (id, result)
            })
            .collect()
    }

    /// The libraries that can have updates: those that are enabled and have an address.
    pub fn with_address(&self) -> impl Iterator<Item = &LibraryId> {
        let official = LibraryId::OFFICIAL;
        let built_in = self.built_in.as_ref().map(|library| library.id());
        let built_in = built_in.filter(|id| id.as_str() == official && self.get(id).is_none());
        let has_address = move |one: &&Added| {
            one.enabled && one.folder().is_none() && (one.source.is_some() || one.id.as_str() == official)
        };
        built_in.into_iter().chain(self.added.iter().filter(has_address).map(|one| &one.id))
    }

    /// Whether a version should take the place of what is in use.
    fn is_update(&self, one: &Added, version: &str, hash: Option<ContentHash>) -> bool {
        let built_in = self.built_in.as_ref().filter(|library| *library.id() == one.id);
        let built_in = built_in.map(|library| library.manifest().version.as_str());
        let installed = one.installed.as_ref().filter(|_| one.is_agreed());
        let current = installed.map(|content| content.version.as_str());
        let newest = current.into_iter().chain(built_in).max_by(|a, b| compare_versions(a, b));
        let Some(newest) = newest else { return true };
        let order = compare_versions(version, newest);
        // Repositories change more often than their version. But an old index must not bring back what is old.
        let is_changed = || match (hash, installed) {
            (Some(hash), Some(installed)) => hash != installed.hash,
            _ => false,
        };
        order.is_gt() || (order.is_eq() && is_changed()) || (order.is_lt() && one.pin.is_some())
    }

    /// Uses what was staged. `hash` is that of the [`Pending`] that the user has seen, so that nothing else is agreed to.
    pub fn agree(&mut self, id: &LibraryId, hash: ContentHash) -> Result<(), SourceError> {
        let _lock = self.lock()?;
        let mut one = self.known(id)?.clone();
        let pending = self.pending_of(&one)?.ok_or_else(|| SourceError::NothingStaged(id.clone()))?;
        // The files count, not what the list says about them.
        if ContentHash::of_folder(&pending.folder)? != hash {
            return Err(SourceError::Changed(id.clone()));
        }
        one.agreed = Some(hash);
        if one.folder().is_none() {
            if one.staged.take().is_some() {
                self.swap_in(id, one.installed.is_some())?;
            }
            one.installed = Some(Content { hash, ..pending.content });
        }
        let is_fetched = one.folder().is_none();
        self.put(one)?;
        if is_fetched {
            self.pack(id, hash);
        }
        Ok(())
    }

    /// Puts the staged folder in the place of the current one, which becomes the previous one.
    fn swap_in(&self, id: &LibraryId, has_current: bool) -> Result<(), SourceError> {
        let (current, staged, previous) = (self.current(id), self.staged(id), self.previous_folder(id));
        if has_current && current.exists() {
            discard(&previous)?;
            rename(&current, &previous)?;
        } else {
            discard(&current)?;
        }
        rename(&staged, &current).inspect_err(|_| {
            if has_current {
                _ = std::fs::rename(&previous, &current);
            }
        })
    }

    /// Drops what waits for an agreement: a new library is forgotten, and one in use stays as it is.
    pub fn refuse(&mut self, id: &LibraryId) -> Result<(), SourceError> {
        let _lock = self.lock()?;
        let mut one = self.known(id)?.clone();
        if self.pending_of(&one).is_ok_and(|pending| pending.is_none()) {
            return Err(SourceError::NothingStaged(id.clone()));
        }
        if !one.is_agreed() && id.as_str() != LibraryId::OFFICIAL {
            return self.forget(id);
        }
        one.staged = None;
        self.put(one)?;
        discard(&self.staged(id))
    }

    /// Forgets a library and deletes what was fetched, but never a folder that it is read from. Returns the libraries that
    /// need it. Removing the official one goes back to that of the program.
    pub fn remove(&mut self, id: &LibraryId) -> Result<Vec<LibraryId>, SourceError> {
        let _lock = self.lock()?;
        self.known(id)?;
        self.forget(id)?;
        let opened = self.libraries().libraries;
        let needs = |library: &&Arc<Library>| {
            opened.get(id).is_none() && library.manifest().dependencies.contains_key(id)
        };
        Ok(opened.iter().filter(needs).map(|library| library.id().clone()).collect())
    }

    fn forget(&mut self, id: &LibraryId) -> Result<(), SourceError> {
        let mut list = self.list()?;
        list.remove(id);
        list.save()?;
        self.reload()?;
        for folder in [self.staged(id), self.previous_folder(id), self.current(id)] {
            discard(&folder)?;
        }
        self.discard_pack(id)
    }

    /// Whether to use a library.
    pub fn set_enabled(&mut self, id: &LibraryId, is_enabled: bool) -> Result<(), SourceError> {
        self.change(id, |one| one.enabled = is_enabled)
    }

    /// Whether to look for updates without being asked.
    pub fn set_updates(&mut self, id: &LibraryId, is_automatic: bool) -> Result<(), SourceError> {
        self.change(id, |one| one.updates = is_automatic)
    }

    /// Stays at a version from now on, which the next update fetches; `None` follows the newest again.
    pub fn pin(&mut self, id: &LibraryId, version: Option<&str>) -> Result<(), SourceError> {
        if self.known(id)?.folder().is_some() {
            return Err(SourceError::IsFolder(id.clone()));
        }
        self.change(id, |one| one.pin = version.map(Into::into))
    }

    fn change(&mut self, id: &LibraryId, change: impl FnOnce(&mut Added)) -> Result<(), SourceError> {
        let _lock = self.lock()?;
        let mut one = self.known(id)?.clone();
        change(&mut one);
        self.put(one)
    }

    /// The version that [`roll_back`](Self::roll_back) goes back to.
    pub fn previous(&self, id: &LibraryId) -> Option<Manifest> {
        review::manifest(&self.previous_folder(id)).ok()
    }

    /// Goes back to what was in use before the last update, and stays there until the pin is removed. Doing it again goes
    /// forward again.
    pub fn roll_back(&mut self, id: &LibraryId) -> Result<Content, SourceError> {
        let _lock = self.lock()?;
        let mut one = self.known(id)?.clone();
        let (current, previous) = (self.current(id), self.previous_folder(id));
        let manifest = self.previous(id).ok_or_else(|| SourceError::NoPrevious(id.clone()))?;
        // Only what the user has agreed to ever gets there.
        let content = content_of(&previous, &manifest)?;
        let aside = self.work()?;
        let aside = aside.path().join("current");
        rename(&current, &aside)?;
        rename(&previous, &current).inspect_err(|_| _ = std::fs::rename(&aside, &current))?;
        rename(&aside, &previous)?;
        one.pin = Some(content.version.clone());
        one.agreed = Some(content.hash);
        one.installed = Some(content.clone());
        self.put(one)?;
        Ok(content)
    }

    // What follows works on files. Only `lock` and those that hold its result change anything.

    fn known(&self, id: &LibraryId) -> Result<&Added, SourceError> {
        self.get(id).ok_or_else(|| SourceError::Unknown(id.clone()))
    }

    fn at_address(&self, id: &LibraryId) -> Result<(Added, Source), SourceError> {
        let one = match self.known(id) {
            Err(_) if id.as_str() == LibraryId::OFFICIAL => Added::new(id.clone(), None),
            other => other?.clone(),
        };
        let source = match &one.source {
            Some(Source::Folder(_)) => return Err(SourceError::IsFolder(id.clone())),
            Some(source) => source.clone(),
            None if id.as_str() == LibraryId::OFFICIAL => Source::parse(OFFICIAL_ADDRESS)?,
            None => return Err(SourceError::NoAddress),
        };
        Ok((one, source))
    }

    fn fetched(&self) -> PathBuf {
        self.data.join(FOLDER)
    }

    fn current(&self, id: &LibraryId) -> PathBuf {
        self.fetched().join(id.as_str())
    }

    fn staged(&self, id: &LibraryId) -> PathBuf {
        self.fetched().join(NEW).join(id.as_str())
    }

    fn previous_folder(&self, id: &LibraryId) -> PathBuf {
        self.fetched().join(PREVIOUS).join(id.as_str())
    }

    /// All libraries in use but one, for checks of a new version of it.
    fn without(&self, id: &LibraryId) -> Libraries {
        let mut libraries = self.libraries().libraries;
        libraries.remove(id);
        libraries
    }

    fn list(&self) -> Result<list::List, SourceError> {
        list::List::read(self.data.join(LIST))
    }

    fn reload(&mut self) -> Result<(), SourceError> {
        (self.added, self.problems) = self.list()?.entries();
        Ok(())
    }

    fn put(&mut self, one: Added) -> Result<(), SourceError> {
        let mut list = self.list()?;
        list.put(&one)?;
        list.save()?;
        self.reload()
    }

    /// Keeps other programs from changing the data folder, reads what they changed, and finishes what a crash has
    /// interrupted.
    fn lock(&mut self) -> Result<File, SourceError> {
        let folder = self.fetched();
        std::fs::create_dir_all(&folder).map_err(|error| SourceError::file(&folder, error))?;
        let path = folder.join(".lock");
        let failed = |error| SourceError::file(&path, error);
        let file = File::options().create(true).write(true).truncate(false).open(&path).map_err(failed)?;
        file.lock().map_err(failed)?;
        self.reload()?;
        self.repair()?;
        Ok(file)
    }

    fn repair(&mut self) -> Result<(), SourceError> {
        for mut one in self.added.clone() {
            if one.folder().is_some() {
                continue;
            }
            let before = one.clone();
            let (current, previous) = (self.current(&one.id), self.previous_folder(&one.id));
            if one.installed.is_some() && !current.is_dir() {
                one.installed = None;
                if previous.is_dir() {
                    rename(&previous, &current)?;
                    let content = content_of(&current, &review::manifest(&current)?)?;
                    one.agreed = Some(content.hash);
                    one.installed = Some(content);
                }
            }
            if let Some(staged) = one.staged.take_if(|_| !self.staged(&one.id).is_dir())
                && current.is_dir()
                && ContentHash::of_folder(&current)? == staged.hash
            {
                // Only an agreement moves it there.
                one.agreed = Some(staged.hash);
                one.installed = Some(staged);
            }
            if one != before {
                tracing::warn!(library = %one.id, "an interrupted change of the library was repaired");
                self.put(one)?;
            }
        }
        // Another program may be filling a fresh one.
        const OLD: Duration = Duration::from_secs(24 * 60 * 60);
        for entry in std::fs::read_dir(self.fetched()).into_iter().flatten().flatten() {
            let is_old = || entry.metadata().ok()?.modified().ok()?.elapsed().ok().map(|age| age > OLD);
            if entry.file_name().to_string_lossy().starts_with(WORK) && is_old() == Some(true) {
                discard(&entry.path())?;
            }
        }
        Ok(())
    }

    /// A folder beside the libraries, so that its content can be moved there at once.
    fn work(&self) -> Result<TempDir, SourceError> {
        let folder = self.fetched();
        std::fs::create_dir_all(&folder).map_err(|error| SourceError::file(&folder, error))?;
        tempfile::Builder::new()
            .prefix(WORK)
            .tempdir_in(&folder)
            .map_err(|error| SourceError::file(&folder, error))
    }

    /// Fetches what is not here yet, and unpacks it.
    fn receive(&self, located: Located, fetch: &dyn Fetch) -> Result<Received, SourceError> {
        let (address, data, release) = match located.place {
            Place::Archive { address, data } => (address, data, None),
            Place::Release { address, release } => {
                let data = fetch.get(&address, MAX_ARCHIVE)?;
                if content::hex(&Sha256::digest(&data)) != release.sha256 {
                    return Err(SourceError::WrongHash(address));
                }
                (address, data, Some(release))
            }
        };
        let folder = self.work()?;
        let skipped = archive::unpack(&data, folder.path())
            .map_err(|error| SourceError::Archive { address: address.clone(), error })?;
        drop(data);
        let manifest = review::manifest(folder.path())?;
        let content = content_of(folder.path(), &manifest)?;
        if let Some(release) = release
            && compare_versions(&release.version, &manifest.version).is_ne()
        {
            // Such a library would be fetched again and again.
            let (version, found) = (release.version, manifest.version);
            let error = ArchiveError::Damaged(format!("it has version {found}, but is listed as {version}"));
            return Err(SourceError::Archive { address, error });
        }
        Ok(Received { folder, manifest, content, skipped })
    }

    fn stage(
        &mut self,
        mut one: Added,
        received: Received,
        findings: Vec<Finding>,
        beyond: Option<Release>,
    ) -> Result<Staged, SourceError> {
        let Received { folder, manifest, content, skipped } = received;
        let staged = self.staged(&one.id);
        discard(&staged)?;
        rename(folder.path(), &staged)?;
        one.staged = Some(content);
        self.put(one.clone())?;
        let missing = missing(&manifest, &self.without(&one.id));
        let pending = self.pending_of(&one)?.expect("it was just staged");
        Ok(Staged { pending, manifest, findings, missing, skipped, beyond })
    }
}

impl Opened {
    fn insert(&mut self, expected: &LibraryId, library: Result<Library, LibraryError>) {
        match library {
            Ok(library) if library.id() == expected => _ = self.libraries.insert(library),
            Ok(library) => {
                let found = library.id().clone();
                self.problems.push(OpenProblem::OtherId { expected: expected.clone(), found });
            }
            Err(error) => self.problems.push(OpenProblem::Unusable { id: expected.clone(), error }),
        }
    }
}

/// Whether a library has the version that it is to stay at.
fn is_held(one: &Added) -> bool {
    let installed = one.installed.as_ref().filter(|_| one.is_agreed());
    match (&one.pin, installed) {
        (Some(pin), Some(content)) => compare_versions(pin, &content.version).is_eq(),
        _ => false,
    }
}

/// Without a list of releases there is only one version to have, which may not be the one to stay at.
fn is_wanted(one: &Added, found: &Content) -> Result<(), SourceError> {
    match &one.pin {
        Some(pin) if compare_versions(pin, &found.version).is_ne() => {
            Err(IndexError::NoSuchVersion { version: pin.clone(), has: vec![found.version.clone()] }.into())
        }
        _ => Ok(()),
    }
}

fn missing(manifest: &Manifest, here: &Libraries) -> Vec<Missing> {
    let absent = manifest.dependencies.iter().filter(|(id, _)| here.get(id).is_none() && **id != manifest.id);
    absent
        .map(|(id, dependency)| Missing {
            id: id.clone(),
            needed_by: manifest.id.clone(),
            source: dependency.source.clone(),
        })
        .collect()
}

fn content_of(folder: &Path, manifest: &Manifest) -> Result<Content, SourceError> {
    let hash = ContentHash::of_folder(folder)?;
    Ok(Content { version: manifest.version.clone(), schema: manifest.schema, hash })
}

/// Finds the library of an address: in the first list of releases that exists, or else in the first archive.
fn locate(source: &Source, pin: Option<&str>, fetch: &dyn Fetch) -> Result<Located, SourceError> {
    let places = source.places();
    let is_named = places.archives.is_empty();
    for address in places.indexes {
        let data = match fetch.get(&address, MAX_INDEX) {
            Err(FetchError::NotFound(_)) => continue,
            other => other?,
        };
        // Some servers have a page for everything.
        if data.trim_ascii_start().starts_with(b"<") && !is_named {
            continue;
        }
        let text = String::from_utf8_lossy(&data);
        let offer = Index::parse(&text)?.choose(rslicer_config::SCHEMA, pin)?;
        let address = offer.release.address(&address)?;
        return Ok(Located {
            place: Place::Release { address, release: offer.release },
            beyond: offer.beyond,
        });
    }
    for address in places.archives {
        match fetch.get(&address, MAX_ARCHIVE) {
            Err(FetchError::NotFound(_)) => {}
            other => return Ok(Located { place: Place::Archive { data: other?, address }, beyond: None }),
        }
    }
    Err(SourceError::Nothing(source.clone()))
}

fn rename(from: &Path, to: &Path) -> Result<(), SourceError> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|error| SourceError::file(parent, error))?;
    }
    std::fs::rename(from, to).map_err(|error| SourceError::file(to, error))
}

/// Deletes a folder if it exists.
fn discard(folder: &Path) -> Result<(), SourceError> {
    match std::fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(SourceError::file(folder, error)),
        _ => Ok(()),
    }
}
