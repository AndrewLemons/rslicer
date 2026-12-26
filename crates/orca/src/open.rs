//! Projects of OrcaSlicer, Bambu Studio and older versions of this program: one configuration for everything, which names the
//! presets, what those inherit from, and the settings that differ.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::{DynamicConfig, OptionId};
use rslicer_presets::trust::Place;
use rslicer_presets::{
    ComposeError, Installed, Kind, Libraries, Library, LibraryError, LibraryId, PresetKey, Setup,
};

use crate::import::{LeftOut, Note};

/// What a project file says about its presets.
#[derive(Clone, Copy, Debug)]
pub struct Saved<'a> {
    /// All settings, as in `Document::profiles.project` after reading.
    pub config: &'a DynamicConfig,
    /// The presets in the project, as JSON.
    pub presets: &'a [(Kind, &'a str)],
}

/// The presets of a project, ready to be used here.
#[derive(Clone, Debug)]
pub struct Opened {
    /// Settings of the project that differ from the presets are edits in it.
    pub setup: Setup,
    /// The presets that are not from here: a library of a stranger, for `Document::library`.
    pub library: Option<Arc<Library>>,
    /// Printer, process, then the filaments.
    pub presets: Vec<Use>,
    /// Settings that the project does not declare as changed but that are not what they are here now. The project may just be
    /// older than the presets, so those here count. Only for what could do harm; other values are kept as edits.
    pub followed: Vec<Followed>,
}

/// A preset of a project, and what became of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub place: Place,
    /// The name in the project; empty if it has none.
    pub name: String,
    pub origin: Origin,
    pub notes: Vec<Note>,
}

/// Where a preset is from now.
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// A preset that is here.
    Known(PresetKey),
    /// The project had it, or it was made from the settings of the project.
    Project(PresetKey),
    /// The project says nothing about it, so that of the user is kept.
    Kept,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Followed {
    pub place: Place,
    pub id: OptionId,
    pub saved: rslicer_config::Value,
    pub here: rslicer_config::Value,
}

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("the settings do not say which {} they are for", list(missing))]
    Incomplete { missing: Vec<Kind> },
    #[error("the settings of {found} nozzle variants do not fit {filaments} filaments")]
    Variants { filaments: usize, found: usize },
    #[error("{found} {what} are more than can be used")]
    TooMany { what: &'static str, found: usize },
    #[error("the presets of the project cannot be used: {0}")]
    Compose(#[from] ComposeError),
    #[error("the presets of the project cannot be used: {0}")]
    Library(#[from] LibraryError),
    #[error("the presets of the project cannot be unpacked: {0}")]
    Io(#[from] std::io::Error),
}

fn list(kinds: &[Kind]) -> String {
    kinds.iter().map(ToString::to_string).collect::<Vec<_>>().join(" and ")
}

/// Finds the presets of a project that has none of ours. `base` stands in for what the project says nothing about, for example
/// because somebody cleaned it up to share just the models; without it, that is an error.
///
/// The result is the work of a stranger: ask [`Libraries::setup_risks`] before it is used.
pub fn open(_libraries: &Libraries, _saved: Saved, _base: Option<&Setup>) -> Result<Opened, OpenError> {
    todo!("open projects of others")
}

/// Which presets a configuration says nothing about.
pub fn missing(_config: &DynamicConfig) -> Vec<Kind> {
    todo!("open projects of others")
}

impl Opened {
    /// The ids of the libraries that are not to be trusted, as [`trust`](rslicer_presets::trust) wants them.
    pub fn strangers(&self) -> Vec<LibraryId> {
        self.library.iter().map(|library| library.id().clone()).collect()
    }
}

/// Presets from JSON files on the command line.
#[derive(Clone, Debug, Default)]
pub struct Files {
    /// To be added to the libraries. `None` if the files are all presets that are here already.
    pub library: Option<Arc<Library>>,
    /// One for each path, in the same order.
    pub presets: Vec<FromFile>,
}

#[derive(Clone, Debug)]
pub struct FromFile {
    pub path: PathBuf,
    pub kind: Kind,
    pub name: String,
    pub key: PresetKey,
    /// For printers: the nozzle that the file is for.
    pub installed: Installed,
    pub notes: Vec<Note>,
}

#[derive(Debug, thiserror::Error)]
pub enum FilesError {
    #[error("{}: {}", .0.file.display(), .0.why)]
    LeftOut(LeftOut),
    #[error(transparent)]
    Library(#[from] LibraryError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Reads preset files of OrcaSlicer or Bambu Studio that are given by path. Those in a tree of vendor profiles, whose `from` is
/// `system`, are resolved with the files around them, exactly as those programs do it.
pub fn load_files(_libraries: &Libraries, _paths: &[&Path]) -> Result<Files, FilesError> {
    todo!("open preset files")
}
