//! What a project says about its presets: which ones it uses, what was changed about them, and copies of those that another
//! computer may not have. `docs/PRESETS.md` describes the files.
//!
//! ```text
//! Document ──► Carried::of ──► files in the project ──► Carried ──► Carried::open ──► Opened
//!  setup and                                            as the        with the libraries   a setup and a
//!  libraries                                            author had it of this computer     library for it
//! ```
//!
//! This says nothing about archives, and nothing about the presets of OrcaSlicer. [`threemf`](crate::threemf) stores it.

mod open;
mod rewrite;
mod setup;
pub(crate) mod table;

use std::collections::{BTreeMap, BTreeSet};

use rslicer_config::LoadReport;
use rslicer_config::names::clean_name;
use rslicer_model::Document;
use rslicer_presets::trust::Place;
use rslicer_presets::{
    Kind, Libraries, LibraryId, MANIFEST, PresetFile, PresetId, PresetKey, ProblemKind, Reference, Setup,
    usual_path,
};
use sha2::{Digest, Sha256};

pub use open::{Difference, OpenError, Opened, Origin, Use};
use rewrite::{Names, rename};

/// More presets than a printer, a process and 64 filaments extend.
pub(crate) const MAX_FILES: usize = 2000;
/// Of one preset file, as in libraries from elsewhere: once read, it takes many times the memory.
pub(crate) const MAX_FILE: usize = 256 << 10;
/// Of all of them.
pub(crate) const MAX_FILES_TEXT: usize = 8 << 20;
/// `[[when]]` and `[[for]]` tables in all of them, and what this version does not know. Each filament asks each of them for each
/// nozzle, and what looks for harm does so again.
pub(crate) const MAX_TABLES: usize = 5000;
/// Of the file with the setup.
pub(crate) const MAX_SETUP: usize = 1 << 20;

/// The presets of a project as they are stored in it, in the words of its author.
#[derive(Clone, Debug, PartialEq)]
pub struct Carried {
    /// The keys are those of the author's libraries. [`open`](Self::open) finds out what they are here.
    pub setup: Setup,
    /// The schema of the file. A larger one than [`SCHEMA`](rslicer_config::SCHEMA) is from a newer version: it is used as far
    /// as it is understood, and what is not gets lost when the project is saved.
    pub schema: u32,
    /// What was known about the presets of the setup: printer, process, filaments.
    pub(crate) notes: Vec<Note>,
    /// The libraries that the presets are from.
    pub libraries: BTreeMap<LibraryId, Used>,
    /// Copies of the presets that are not from the official library.
    pub(crate) files: Vec<File>,
    /// What of the setup could not be used.
    pub report: LoadReport,
}

/// A library that a project was made with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Used {
    /// The version of its content; see [`compare_versions`](rslicer_presets::compare_versions).
    pub version: String,
    /// Where others can get it, if the author's program knew.
    pub source: Option<String>,
}

/// About a preset in use.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Note {
    /// For people, should the preset be missing.
    pub name: String,
    /// Of the files that it consists of; see [`hash_of`].
    pub hash: String,
}

/// A copy of a preset file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct File {
    pub library: LibraryId,
    pub kind: Kind,
    pub id: PresetId,
    pub formerly: Vec<PresetId>,
    pub extends: Option<PresetKey>,
    /// The printers and processes that it has conditions on.
    pub asks_for: BTreeSet<(Kind, PresetKey)>,
    /// Tables with conditions, and what is not understood.
    pub tables: usize,
    pub text: String,
}

impl File {
    /// Reads a file from a project, or tells what is wrong with it.
    pub fn new(library: LibraryId, text: String) -> Result<Self, String> {
        let file = PresetFile::parse(text, "").map_err(|error| error.reason.to_string())?;
        let preset = file.preset();
        let tables =
            preset.offered_for.iter().flatten().chain(preset.when.iter().map(|when| &when.conditions));
        let mut asks_for = BTreeSet::new();
        let count = tables.clone().count() + preset.problems.len();
        for conditions in tables {
            let key = |one: &Reference| one.within(&library);
            asks_for.extend(conditions.printer.iter().map(|one| (Kind::Printer, key(one))));
            asks_for.extend(conditions.process.iter().map(|one| (Kind::Process, key(one))));
        }
        Ok(Self {
            kind: preset.kind(),
            id: preset.id.clone(),
            formerly: preset.formerly.clone(),
            extends: preset.extends.as_ref().map(|parent| parent.within(&library)),
            asks_for,
            tables: count,
            text: file.text().to_owned(),
            library,
        })
    }

    fn is(&self, kind: Kind, key: &PresetKey) -> bool {
        self.kind == kind && self.library == key.library && self.id == key.id
    }

    fn was(&self, kind: Kind, key: &PresetKey) -> bool {
        self.kind == kind && self.library == key.library && self.formerly.contains(&key.id)
    }
}

/// The places of a setup with their presets, in the order of [`Carried::notes`].
fn choices(setup: &Setup) -> impl Iterator<Item = (Place, Kind, &PresetKey)> {
    let filaments = setup.filaments.iter().enumerate();
    [
        (Place::Printer, Kind::Printer, &setup.printer.preset),
        (Place::Process, Kind::Process, &setup.process.preset),
    ]
    .into_iter()
    .chain(filaments.map(|(slot, one)| (Place::Filament(slot), Kind::Filament, &one.preset)))
}

fn official() -> LibraryId {
    LibraryId::new(LibraryId::OFFICIAL).expect("it is a valid id")
}

/// Hashes a preset and all it extends, itself first.
fn hash_of(libraries: &Libraries, kind: Kind, key: &PresetKey) -> Option<String> {
    let mut hash = Sha256::new();
    for one in libraries.ancestry(libraries.find(kind, key)?).ok()? {
        let text = one.library.text(kind, &one.entry().id)?.ok()?;
        hash.update(format!("{}\n{}\n", one.key(), text.len()));
        hash.update(text.as_bytes());
    }
    Some(hex(&hash.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The text of a preset without how to reach a printer, passwords above all.
fn without_connections(text: String) -> String {
    let Ok(file) = PresetFile::parse(&*text, "") else { return text };
    let is_private = |kind: &ProblemKind| matches!(kind, ProblemKind::Connection(_));
    if !file.preset().problems.iter().any(|problem| is_private(&problem.kind)) {
        return text;
    }
    // Writing it anew leaves out all that is no setting of a preset.
    file.preset().to_toml().unwrap_or_default()
}

impl Carried {
    /// Collects what a project has to carry. `None` if it has no [`setup`](Document::setup).
    ///
    /// `libraries` are those of the user; the one of the document is added. `addresses` tells where libraries can be had, as
    /// from [`Sources::addresses`](rslicer_presets::sources::Sources::addresses). A preset that is missing is only named.
    pub fn of(
        document: &Document,
        libraries: &Libraries,
        addresses: &BTreeMap<LibraryId, String>,
    ) -> Option<Self> {
        let setup = document.setup.as_ref()?;
        let libraries = &document.libraries(libraries);
        let guest = document.library.as_ref().map(|library| library.id().clone());
        // Every preset that is needed, with those it extends.
        let mut needed = BTreeSet::new();
        for (_, kind, key) in choices(setup) {
            let line = libraries.find(kind, key).map(|found| libraries.ancestry(found));
            match line {
                Some(Ok(line)) => needed.extend(line.iter().map(|one| (kind, one.key()))),
                Some(Err(error)) => tracing::warn!("`{key}` cannot be stored in the project: {error}"),
                None => tracing::warn!("`{key}` is not here and cannot be stored in the project"),
            }
        }
        let homes = Homes::new(guest, needed.iter().map(|(_, key)| key));

        let mut files = Vec::new();
        for (kind, key) in &needed {
            let Some(library) = libraries.get(&key.library) else { continue };
            if key.library.as_str() == LibraryId::OFFICIAL {
                continue;
            }
            let Some(Ok(text)) = library.text(*kind, &key.id) else { continue };
            let text = homes.outward_text(*kind, &key.library, without_connections(text.into_owned()));
            files.extend(File::new(homes.outward(key).library, text).ok());
        }
        let mut outward = Setup::clone(setup);
        homes.change(&mut outward);
        let mut used = BTreeMap::new();
        for library in needed.iter().filter_map(|(_, key)| libraries.get(&key.library)) {
            let id = library.id();
            if homes.guest.as_ref() == Some(id) {
                let from = library.manifest().dependencies.iter().filter(|(id, _)| !homes.taken.contains(id));
                let from = from.map(|(id, from)| (id.clone(), from.source.clone()));
                used.extend(from.map(|(id, source)| (id, Used { source, ..Used::default() })));
                continue;
            }
            let source = addresses.get(id).filter(|address| address.starts_with("https://")).cloned();
            used.insert(id.clone(), Used { version: library.manifest().version.clone(), source });
        }
        let notes = choices(setup).map(|(_, kind, key)| {
            let found = libraries.find(kind, key);
            Note {
                name: found.map(|found| found.entry().name.to_string()).unwrap_or_default(),
                hash: hash_of(libraries, kind, key).unwrap_or_default(),
            }
        });
        Some(Self {
            notes: notes.collect(),
            setup: outward,
            schema: rslicer_config::SCHEMA,
            libraries: used,
            files,
            report: LoadReport::default(),
        })
    }

    /// Whether a newer version wrote this, so that some of it may not have been understood.
    pub fn is_newer(&self) -> bool {
        self.schema > rslicer_config::SCHEMA
    }

    /// The presets that the project has copies of.
    pub fn copies(&self) -> impl Iterator<Item = (Kind, PresetKey)> {
        self.files
            .iter()
            .map(|file| (file.kind, PresetKey { library: file.library.clone(), id: file.id.clone() }))
    }

    /// The copies as files, by their place among the presets of the project.
    pub(crate) fn texts(&self) -> impl Iterator<Item = (String, String)> {
        let libraries: BTreeSet<&LibraryId> = self.files.iter().map(|file| &file.library).collect();
        let manifests = libraries.into_iter().map(|id| {
            let used = self.libraries.get(id).cloned().unwrap_or_default();
            (format!("{id}/{MANIFEST}"), setup::manifest(id, &used))
        });
        let files = self
            .files
            .iter()
            .map(|file| (format!("{}/{}", file.library, usual_path(file.kind, &file.id)), file.text.clone()));
        manifests.chain(files)
    }

    /// The text of the file with the setup.
    pub(crate) fn to_toml(&self) -> String {
        setup::write(self)
    }

    /// Reads what [`to_toml`](Self::to_toml) wrote. The copies are read apart. The error is for people.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        setup::read(text)
    }
}

/// What the libraries of presets are called in the project that is written.
///
/// Presets that came with a project get back the names that they had for their author, so that they are found there again. If
/// this computer has other presets under the same names in the same project, the copies are said to be of a library `my-2`.
struct Homes {
    guest: Option<LibraryId>,
    /// Libraries whose own presets are used.
    taken: BTreeSet<LibraryId>,
}

impl Homes {
    fn new<'a>(guest: Option<LibraryId>, needed: impl Iterator<Item = &'a PresetKey>) -> Self {
        let own = needed.map(|key| &key.library).filter(|library| Some(*library) != guest.as_ref());
        // Nobody else is believed to have an official preset.
        let taken = own.cloned().chain([official()]).collect();
        Self { guest, taken }
    }

    fn outward(&self, key: &PresetKey) -> PresetKey {
        if self.guest.as_ref() != Some(&key.library) {
            return key.clone();
        }
        // Copies are kept under `library/id`; see `open`.
        let split = key.id.as_str().split_once('/');
        let split =
            split.and_then(|(library, id)| Some((library.parse::<LibraryId>().ok()?, id.parse().ok()?)));
        let Some((library, id)) = split else { return key.clone() };
        let others = (2..).map_while(|i| format!("{library}-{i}").parse::<LibraryId>().ok());
        let free = [library.clone()].into_iter().chain(others).find(|one| !self.taken.contains(one));
        PresetKey { library: free.unwrap_or(library), id }
    }

    fn outward_text(&self, kind: Kind, home: &LibraryId, text: String) -> String {
        if self.guest.as_ref() != Some(home) {
            return text;
        }
        let id = |id: &PresetId| self.outward(&PresetKey { library: home.clone(), id: id.clone() }).id;
        let new_home = |text: &str| {
            let file = PresetFile::parse(text, "").ok()?;
            Some(self.outward(&PresetKey { library: home.clone(), id: file.preset().id.clone() }).library)
        };
        let Some(new_home) = new_home(&text) else { return text };
        let reference = |_: Kind, one: &Reference| {
            let key = self.outward(&one.within(home));
            if key.library == new_home { key.id.into() } else { key.into() }
        };
        rename(&text, kind, &Names { id: &id, reference: &reference }, false).unwrap_or(text)
    }

    fn change(&self, setup: &mut Setup) {
        setup.printer.preset = self.outward(&setup.printer.preset);
        setup.process.preset = self.outward(&setup.process.preset);
        for filament in &mut setup.filaments {
            filament.preset = self.outward(&filament.preset);
        }
    }
}

/// What a name from a project is shown as.
fn shown(name: &str, key: &PresetKey) -> String {
    let name = clean_name(name);
    if name.trim().is_empty() { key.id.to_string() } else { name }
}
