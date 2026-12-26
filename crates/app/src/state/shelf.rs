//! The presets on this computer: the built-in library, those that were added, and the user's own.
//!
//! What is on show is a copy in memory. Everything about libraries of others happens on workers with [`Task::run`], which
//! hands back all of it as it is then. The user's own presets are a few small files, which are written at once.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use rslicer_presets::check::FindingKind;
use rslicer_presets::sources::{
    ContentHash, DiskState, Fetch, FetchError, Https, NewLibrary, Opened, Pending, Release, Source,
    SourceError, Sources, Staged, Update,
};
use rslicer_presets::trust::Risk;
use rslicer_presets::{
    Approvals, Favorites, ImportError, Incoming, Kind, Libraries, Library, LibraryId, Manifest, OwnError,
    OwnLibrary, PresetKey, Saved, compare_versions,
};
use tempfile::TempDir;

use super::models::Models;
use super::workspace::risks::of_file;
use super::workspace::{file_name, sentence};

/// What is wrong with a file, for those who do not know how it is made.
pub fn finding_text(kind: &FindingKind) -> String {
    let text = match kind {
        FindingKind::Dangling { to, .. } => format!("It builds on “{to}”, which does not exist"),
        FindingKind::DuplicateId { id, other } => {
            format!("It has the same id as {other}, “{id}”. Only that one is used")
        }
        FindingKind::EmptyName => "It has no name".into(),
        FindingKind::Cycle(_) => "It builds on itself by way of others".into(),
        FindingKind::Undeclared { library, .. } => {
            format!("It uses the library “{library}”, which your presets do not list")
        }
        other => other.to_string(),
    };
    let mut quotes = 0;
    let quoted: String = text
        .chars()
        .map(|c| match c {
            '`' => {
                quotes += 1;
                if quotes % 2 == 1 { '“' } else { '”' }
            }
            c => c,
        })
        .collect();
    sentence(quoted)
}

/// `Kim's filaments` is known as `kim-s-filaments`.
pub fn library_id(name: &str) -> Option<LibraryId> {
    let mut id = String::new();
    for c in name.trim().to_lowercase().chars() {
        match c {
            'a'..='z' | '0'..='9' => id.push(c),
            _ if !id.is_empty() && !id.ends_with('-') => id.push('-'),
            _ => {}
        }
    }
    id.trim_end_matches('-').parse::<LibraryId>().ok().filter(|id| !id.is_reserved())
}

/// The part of an address or path that tells one from another. All of it is a hover away.
pub fn place_of(source: &Source) -> String {
    match source {
        Source::Address(address) => {
            format!("{}{}", address.host_str().unwrap_or_default(), address.path().trim_end_matches('/'))
        }
        Source::Folder(folder) => format!("Folder “{}”", file_name(folder)),
    }
}

/// The network, which is only prepared when something is fetched.
pub struct Web;

impl Fetch for Web {
    fn get(&self, address: &url::Url, limit: u64) -> Result<Vec<u8>, FetchError> {
        Https::new()?.get(address, limit)
    }
}

/// A library that can be used, or could be.
#[derive(Clone, Debug)]
pub struct Listed {
    pub id: LibraryId,
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: Vec<String>,
    /// How many presets it offers.
    pub presets: usize,
    /// Where it is from; `None` for the one in the program and that of the user.
    pub source: Option<Source>,
    pub is_enabled: bool,
    /// Looks for updates without being asked.
    pub is_automatic: bool,
    pub pin: Option<String>,
    /// The version that can be gone back to.
    pub previous: Option<String>,
    /// Why it is not in use.
    pub problem: Option<String>,
}

/// Something that waits for the user to agree.
#[derive(Clone, Debug)]
pub struct Review {
    pub pending: Pending,
    pub manifest: Manifest,
    /// The version in use, if there is one.
    pub current: Option<String>,
    /// What could do harm, the worst first.
    pub risks: Vec<Risk>,
    /// Names of the presets that come, go, and are changed.
    pub new: Vec<String>,
    pub gone: Vec<String>,
    pub changed: Vec<String>,
}

/// All that is known about the presets at one moment.
pub struct Reading {
    libraries: Libraries,
    own: Result<OwnLibrary, OwnError>,
    pub list: Vec<Listed>,
    pub reviews: Vec<Review>,
    pub problems: Vec<String>,
    addresses: BTreeMap<LibraryId, String>,
    disk: DiskState,
}

/// Something about libraries that takes time.
#[derive(Clone, Debug)]
pub enum Task {
    /// Look at the folders again.
    Look,
    Add(String),
    Update(LibraryId),
    /// With `true`, only those that may be updated without being asked for.
    UpdateAll(bool),
    Agree(LibraryId, ContentHash),
    Refuse(LibraryId),
    Remove(LibraryId),
    Enable(LibraryId, bool),
    Automatic(LibraryId, bool),
    Pin(LibraryId, Option<String>),
    RollBack(LibraryId),
    /// Makes a folder for a library to share, and adds it.
    Create(PathBuf, NewLibrary),
    /// Takes over a preset of ours, or those of OrcaSlicer or Bambu Studio: a file, or all that is in their data folder.
    Import {
        path: PathBuf,
        is_installation: bool,
    },
    /// Packs a library into a folder for others. The id is what it is called there.
    Publish {
        folder: PathBuf,
        out: PathBuf,
        id: Option<LibraryId>,
    },
}

/// What came of a task.
#[derive(Debug, Default)]
pub struct Told {
    pub text: Option<String>,
    /// Files or folders to look at.
    pub reveal: Option<PathBuf>,
    /// What did not work out, without being a reason to stop.
    pub failures: Vec<String>,
    /// Servers that could not be reached, which is no fault of the libraries here.
    pub offline: Vec<String>,
    pub imported: Option<Imported>,
}

/// What was taken over from a file or another program.
#[derive(Debug, Default)]
pub struct Imported {
    pub from: String,
    /// The one of ours, which can be taken back.
    pub single: Option<(Kind, Saved)>,
    pub count: usize,
    /// What could not be taken over, and why.
    pub left_out: Vec<String>,
    /// By name of the preset: what is not as it was.
    pub notes: Vec<(String, Vec<String>)>,
    /// By name of the preset: what could do harm. An installation is the user's own.
    pub unusual: Vec<(String, Vec<String>)>,
    pub favorites: Vec<(Kind, PresetKey)>,
}

#[derive(Debug, thiserror::Error)]
pub enum TaskError {
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error(transparent)]
    Address(#[from] rslicer_presets::sources::AddressError),
    #[error(transparent)]
    Author(#[from] rslicer_presets::sources::AuthorError),
    #[error(transparent)]
    Import(#[from] rslicer_orca::import::ReadError),
    #[error(transparent)]
    File(#[from] ImportError),
    #[error(transparent)]
    Save(#[from] OwnError),
    #[error("your own presets cannot be used: {0}")]
    Own(String),
}

/// Where the presets are, for workers.
#[derive(Clone)]
pub struct Place {
    data: PathBuf,
    built_in: Arc<Library>,
    fetch: Arc<dyn Fetch + Send + Sync>,
}

pub struct Shelf {
    place: Place,
    /// Of the user, and of those they agreed to.
    pub libraries: Libraries,
    own: Option<OwnLibrary>,
    pub list: Vec<Listed>,
    pub reviews: Vec<Review>,
    /// What is wrong with libraries and files, for people.
    pub problems: Vec<String>,
    /// Why the user's presets cannot be saved.
    broken: Option<String>,
    pub favorites: Option<Favorites>,
    pub approvals: Option<Approvals>,
    pub addresses: BTreeMap<LibraryId, String>,
    disk: DiskState,
    version: u64,
    models: OnceLock<Arc<Models>>,
    /// Goes away with the presets that are only for a test or a measurement.
    _temporary: Option<TempDir>,
}

impl Shelf {
    /// Opens the presets of a data folder. Whatever is wrong with it, those of the program are there.
    pub fn open(data: &Path, built_in: Arc<Library>, fetch: Arc<dyn Fetch + Send + Sync>) -> Self {
        let place = Place { data: data.to_owned(), built_in, fetch };
        let mut problems = Vec::new();
        let mut note = |error: rslicer_presets::ListError| problems.push(error.to_string());
        let favorites = Favorites::open(data).map_err(&mut note).ok();
        let approvals = Approvals::open(data).map_err(&mut note).ok();
        let mut shelf = Self {
            libraries: Libraries::new(),
            own: None,
            list: Vec::new(),
            reviews: Vec::new(),
            problems: Vec::new(),
            broken: None,
            favorites,
            approvals,
            addresses: BTreeMap::new(),
            disk: DiskState::default(),
            version: 0,
            models: OnceLock::new(),
            _temporary: None,
            place,
        };
        let reading = shelf.place.read();
        shelf.take(reading);
        shelf.problems.extend(problems);
        shelf
    }

    /// Presets that are gone when this is.
    pub fn temporary(built_in: Arc<Library>) -> std::io::Result<Self> {
        let folder = tempfile::Builder::new().prefix("rslicer-").tempdir()?;
        let shelf = Self::open(folder.path(), built_in, Arc::new(rslicer_presets::sources::Offline));
        Ok(Self { _temporary: Some(folder), ..shelf })
    }

    /// Changes whenever something about the libraries does.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The printers that can be added.
    pub fn models(&self) -> &Arc<Models> {
        self.models.get_or_init(|| Arc::new(Models::of(&self.libraries)))
    }

    pub fn place(&self) -> Place {
        self.place.clone()
    }

    pub fn data(&self) -> &Path {
        &self.place.data
    }

    pub fn own_folder(&self) -> PathBuf {
        self.place.own_folder()
    }

    /// Takes over what a worker has read.
    pub fn take(&mut self, reading: Reading) {
        let Reading { libraries, own, list, reviews, problems, addresses, disk } = reading;
        self.libraries = libraries;
        (self.list, self.reviews, self.problems, self.addresses) = (list, reviews, problems, addresses);
        self.disk = disk;
        self.models = OnceLock::new();
        self.broken = None;
        match own {
            Ok(own) => self.own = Some(own),
            Err(error) => {
                self.own = None;
                self.broken = Some(format!("Your own presets cannot be used: {error}"));
                self.problems.extend(self.broken.clone());
            }
        }
        self.version += 1;
    }

    /// Reads the user's own presets again, because some were saved while a worker was reading.
    pub fn look_at_own(&mut self) {
        match OwnLibrary::open(self.own_folder(), &mut self.libraries) {
            Ok(own) => self.own = Some(own),
            Err(error) => tracing::warn!(%error, "could not read the user's presets again"),
        }
        self.version += 1;
    }

    /// Changes the user's own presets.
    pub fn change<R>(
        &mut self,
        change: impl FnOnce(&OwnLibrary, &mut Libraries) -> Result<R, OwnError>,
    ) -> Result<R, String> {
        let Some(own) = &mut self.own else { return Err(self.broken.clone().unwrap_or_default()) };
        own.sources.clone_from(&self.addresses);
        let result = change(own, &mut self.libraries);
        self.version += 1;
        result.map_err(|error| error.to_string())
    }

    /// The user's own presets. `None` if they cannot be used.
    pub fn own(&self) -> Option<&OwnLibrary> {
        self.own.as_ref()
    }

    /// Whether somebody else changed files that are read in place. Reads the times of all of them.
    pub fn is_outdated(place: &Place, known: &DiskState) -> bool {
        place.sources().is_ok_and(|sources| sources.disk_state().changed(known).next().is_some())
    }

    pub fn disk(&self) -> &DiskState {
        &self.disk
    }
}

impl Place {
    fn own_folder(&self) -> PathBuf {
        self.data.join(rslicer_presets::sources::OWN_FOLDER)
    }

    fn sources(&self) -> Result<Sources, SourceError> {
        Sources::open(&self.data, Some(self.built_in.clone()))
    }

    /// Reads everything as it is now.
    pub fn read(&self) -> Reading {
        match self.sources() {
            Ok(sources) => self.read_from(&sources),
            Err(error) => {
                // The list of libraries is damaged. The user's own are not in it.
                let mut libraries = Libraries::new();
                libraries.insert(self.built_in.clone());
                let own = OwnLibrary::open(self.own_folder(), &mut libraries);
                let list = vec![listed(&self.built_in)];
                Reading {
                    libraries,
                    own,
                    list,
                    reviews: Vec::new(),
                    problems: vec![error.to_string()],
                    addresses: BTreeMap::new(),
                    disk: DiskState::default(),
                }
            }
        }
    }

    fn read_from(&self, sources: &Sources) -> Reading {
        // First, so that nothing is missed that changes in between.
        let disk = sources.disk_state();
        let Opened { mut libraries, problems } = sources.libraries();
        let mut problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
        let own = OwnLibrary::open(sources.own_folder(), &mut libraries);
        let addresses = sources.addresses();
        let mut list = Vec::new();
        for library in libraries.iter() {
            list.push(listed(library));
        }
        for one in sources.added() {
            let at = list.iter().position(|known| known.id == one.id);
            // One that waits for the first agreement is only among the reviews.
            if at.is_none() && one.installed.is_none() && one.agreed.is_none() {
                continue;
            }
            let at = at.unwrap_or_else(|| {
                let version =
                    one.installed.as_ref().map(|content| content.version.clone()).unwrap_or_default();
                let end =
                    list.iter().position(|known| known.id.as_str() == LibraryId::OWN).unwrap_or(list.len());
                list.insert(
                    end,
                    Listed {
                        id: one.id.clone(),
                        name: one.id.to_string(),
                        version,
                        description: String::new(),
                        authors: Vec::new(),
                        presets: 0,
                        source: None,
                        is_enabled: one.enabled,
                        is_automatic: false,
                        pin: None,
                        previous: None,
                        problem: one.enabled.then(|| "It cannot be used now".into()),
                    },
                );
                end
            });
            let entry = &mut list[at];
            entry.source.clone_from(&one.source);
            (entry.is_enabled, entry.is_automatic) = (one.enabled, one.updates);
            entry.pin.clone_from(&one.pin);
            entry.previous = sources.previous(&one.id).map(|manifest| manifest.version);
        }
        let reviews = match sources.pending() {
            Ok(pending) => {
                let review = |one: Pending| {
                    review(sources, &one, &self.built_in)
                        .map_err(|error| {
                            problems.push(format!("“{}” cannot be looked through: {error}", one.id))
                        })
                        .ok()
                };
                pending.into_iter().filter_map(review).collect()
            }
            Err(error) => {
                problems.push(error.to_string());
                Vec::new()
            }
        };
        Reading { libraries, own, list, reviews, problems, addresses, disk }
    }
}

fn listed(library: &Library) -> Listed {
    let manifest = library.manifest();
    let offered = library.entries().iter().filter(|entry| !entry.is_abstract).count();
    Listed {
        id: library.id().clone(),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        description: manifest.description.clone(),
        authors: manifest.authors.clone(),
        presets: offered,
        source: None,
        is_enabled: true,
        is_automatic: false,
        pin: None,
        previous: None,
        problem: None,
    }
}

/// Compares what was fetched with what is in use.
fn review(sources: &Sources, pending: &Pending, built_in: &Arc<Library>) -> Result<Review, SourceError> {
    let library = Library::open_folder(&pending.folder)?;
    let current = match &pending.current {
        Some(folder) => Some(Arc::new(Library::open_folder(folder)?)),
        None => Some(built_in.clone()).filter(|library| *library.id() == pending.id),
    };
    let (mut new, mut gone, mut changed) = (Vec::new(), Vec::new(), Vec::new());
    for kind in Kind::ALL {
        for entry in library.of_kind(kind).iter().filter(|entry| !entry.is_abstract) {
            match current.as_ref().map(|current| (current, current.find(kind, &entry.id))) {
                Some((current, Some(old))) => {
                    let text =
                        |library: &Library, id| library.text(kind, id).and_then(Result::ok).map(String::from);
                    if text(&library, &entry.id) != text(current, &old.id) {
                        changed.push(entry.name.to_string());
                    }
                }
                _ => new.push(entry.name.to_string()),
            }
        }
        for old in current.iter().flat_map(|current| current.of_kind(kind)).filter(|old| !old.is_abstract) {
            if library.find(kind, &old.id).is_none() {
                gone.push(old.name.to_string());
            }
        }
    }
    Ok(Review {
        risks: sources.risks(pending)?,
        manifest: library.manifest().clone(),
        current: current.map(|library| library.manifest().version.clone()),
        pending: pending.clone(),
        new,
        gone,
        changed,
    })
}

impl Reading {
    /// Passwords of printers are not read.
    fn import(&mut self, path: &Path, is_installation: bool) -> Result<Imported, TaskError> {
        use rslicer_orca::import;
        let own = self.own.as_mut().map_err(|error| TaskError::Own(error.to_string()))?;
        own.sources.clone_from(&self.addresses);
        if path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("toml")) {
            let incoming = Incoming::read(path, &self.libraries)?;
            let unusual = of_file(&self.libraries, &incoming);
            let saved = own.import(&mut self.libraries, &incoming)?;
            let single = Some((incoming.preset().kind(), saved));
            return Ok(Imported { from: file_name(path), count: 1, single, unusual, ..Imported::default() });
        }
        let read = if is_installation { import::read_installation } else { import::read };
        let found = read(path, &self.libraries)?;
        let mut unusual = Vec::new();
        if !is_installation {
            unusual = found.presets.iter().flat_map(|one| of_file(&self.libraries, &one.incoming)).collect();
        }
        let results = found.save(own, &mut self.libraries);
        for (model, installed) in &found.printers {
            if let Err(error) = own.add_printer(&mut self.libraries, model, None, installed) {
                tracing::warn!(%error, %model, "a printer of the installation is left out");
            }
        }
        let count = results.iter().filter(|result| result.is_ok()).count();
        let failed = results.into_iter().filter_map(Result::err).map(|error| sentence(error.to_string()));
        let left_out = found.left_out.iter().map(|one| format!("{}: {}", file_name(&one.file), one.why));
        let told = found.presets.iter().filter(|one| !one.notes.is_empty());
        let notes = told.map(|one| {
            (one.name.clone(), one.notes.iter().map(|note| sentence(note.to_string())).collect::<Vec<_>>())
        });
        Ok(Imported {
            from: file_name(path),
            single: None,
            count,
            left_out: left_out.chain(failed).collect(),
            notes: notes.collect(),
            unusual,
            favorites: found.favorites,
        })
    }
}

impl Review {
    /// Whether it is an older version, such as one that the user wants to stay at.
    pub fn is_older(&self) -> bool {
        self.current.as_ref().is_some_and(|old| compare_versions(&self.manifest.version, old).is_lt())
    }
}

impl Task {
    /// What the user sees while it goes on.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Look => "Reading presets",
            Self::Add(_) => "Fetching a library",
            Self::Update(_) | Self::UpdateAll(_) | Self::Pin(..) => "Looking for updates",
            Self::Create(..) => "Making a library",
            Self::Publish { .. } => "Packing the library",
            Self::Import { .. } => "Taking over presets",
            _ => "Changing libraries",
        }
    }

    /// For workers: does it, and reads everything again.
    pub fn run(&self, place: &Place) -> (Result<Told, TaskError>, Reading) {
        let mut sources = match place.sources() {
            Ok(sources) => sources,
            Err(error) => return (Err(error.into()), place.read()),
        };
        if let Self::Import { path, is_installation } = self {
            let mut reading = place.read_from(&sources);
            let result = reading.import(path, *is_installation);
            let told = result.map(|imported| Told { imported: Some(imported), ..Told::default() });
            return (told, reading);
        }
        let result = self.change(&mut sources, &*place.fetch);
        (result, place.read_from(&sources))
    }

    fn change(&self, sources: &mut Sources, fetch: &dyn Fetch) -> Result<Told, TaskError> {
        let said = |text: String| Ok(Told { text: Some(text), ..Told::default() });
        match self {
            Self::Look | Self::Import { .. } => {}
            Self::Add(text) => {
                let staged = sources.add(&Source::parse(text)?, fetch)?;
                return Ok(of_staged(&staged));
            }
            Self::Update(id) => return Ok(of_update(id, sources.update(id, fetch)?)),
            Self::UpdateAll(only_automatic) => {
                let mut told = Told::default();
                let results = sources.update_all(*only_automatic, fetch);
                let mut is_new = false;
                for (id, result) in results {
                    match result {
                        Ok(Update::Staged(_)) => is_new = true,
                        Ok(Update::UpToDate { .. }) => {}
                        // Not being online is a normal state, about which nobody asked.
                        Err(error) if *only_automatic => {
                            tracing::info!(%id, %error, "could not look for an update");
                        }
                        Err(SourceError::Fetch(
                            FetchError::Failed { host, .. } | FetchError::Timeout(host),
                        )) => {
                            told.offline.push(host);
                        }
                        Err(error) => told.failures.push(format!("{id}: {error}")),
                    }
                }
                if !only_automatic && !is_new && told.failures.is_empty() && told.offline.is_empty() {
                    told.text = Some("All libraries are up to date".into());
                }
                return Ok(told);
            }
            Self::Agree(id, hash) => sources.agree(id, *hash)?,
            Self::Refuse(id) => sources.refuse(id)?,
            Self::Remove(id) => {
                let needed_by = sources.remove(id)?;
                if !needed_by.is_empty() {
                    let names: Vec<_> = needed_by.iter().map(LibraryId::as_str).collect();
                    return said(format!("Removed “{id}”, which is needed by {}", names.join(", ")));
                }
                return said(format!("Removed the library “{id}”"));
            }
            Self::Enable(id, is_on) => sources.set_enabled(id, *is_on)?,
            Self::Automatic(id, is_on) => sources.set_updates(id, *is_on)?,
            Self::Pin(id, version) => {
                sources.pin(id, version.as_deref())?;
                let is_there = |version: &String| {
                    sources
                        .get(id)
                        .and_then(|one| one.installed.as_ref())
                        .is_some_and(|at| at.version == *version)
                };
                if !version.as_ref().is_some_and(is_there) {
                    return Ok(of_update(id, sources.update(id, fetch)?));
                }
            }
            Self::RollBack(id) => {
                let content = sources.roll_back(id)?;
                return said(format!("“{id}” is at version {} again and stays there", content.version));
            }
            Self::Create(folder, new) => {
                rslicer_presets::sources::create(folder, new)?;
                let source = Source::Folder(folder.clone());
                sources.add(&source, fetch)?;
                // It has nothing in it but what this program just wrote.
                if let Some(pending) = sources.pending()?.into_iter().find(|one| one.id == new.id) {
                    sources.agree(&new.id, pending.content.hash)?;
                }
                let text = Some(format!("Made the library “{}”", new.name));
                return Ok(Told { text, reveal: Some(folder.clone()), ..Told::default() });
            }
            Self::Publish { folder, out, id } => {
                let others = sources.libraries().libraries;
                let done = rslicer_presets::sources::publish(folder, out, None, id.as_ref(), &others)?;
                let text = format!("Packed version {} with {} files", done.release.version, done.files);
                return Ok(Told { text: Some(text), reveal: Some(done.archive), ..Told::default() });
            }
        }
        Ok(Told::default())
    }
}

fn of_staged(staged: &Staged) -> Told {
    let need = staged.missing.iter().map(|missing| {
        let at = missing.source.as_ref().map(|at| format!(", which is at {at}")).unwrap_or_default();
        format!("It needs the library “{}”{at}", missing.id)
    });
    Told { failures: need.collect(), ..Told::default() }
}

fn of_update(id: &LibraryId, update: Update) -> Told {
    let beyond = |release: &Release| {
        format!("“{id}” has a newer version, {}, which needs a newer version of rslicer", release.version)
    };
    match update {
        Update::UpToDate { beyond: Some(release) } => {
            Told { text: Some(beyond(&release)), ..Told::default() }
        }
        Update::UpToDate { beyond: None } => {
            Told { text: Some(format!("“{id}” is up to date")), ..Told::default() }
        }
        Update::Staged(staged) => of_staged(&staged),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn findings_are_told_without_the_words_of_the_format() {
        let kind = FindingKind::Dangling {
            field: "extends",
            kind: Kind::Filament,
            to: PresetKey { library: "rslicer".parse().unwrap(), id: "nobody/pla".parse().unwrap() },
        };
        assert_eq!(finding_text(&kind), "It builds on “rslicer:nobody/pla”, which does not exist");
        let kind = FindingKind::Misplaced { expected: "filaments/pla.toml".into() };
        assert_eq!(finding_text(&kind), "This file belongs at “filaments/pla.toml”");
    }

    #[test]
    fn names_of_libraries_become_ids() {
        assert_eq!(library_id("  Kim's Filaments! ").unwrap().as_str(), "kim-s-filaments");
        assert!(library_id("rslicer").is_none(), "that is the one in the program");
        assert!(library_id("my").is_none() && library_id("¿?").is_none());
    }
}
