//! Presets of OrcaSlicer and Bambu Studio for the user's own library: single files, bundles, and what an installation has.
//!
//! ```text
//! read, read_installation ──► Import ──► ask about the risks of each `incoming` ──► Import::save
//! ```
//!
//! Nothing is written before [`Import::save`]. A preset that inherits from one of a vendor extends the new preset for that, with
//! what is really different. How to reach a printer, and paths of files, are left out.

use std::io;
use std::path::{Path, PathBuf};

use rslicer_config::OptionId;
use rslicer_presets::{
    ImportError, Incoming, Installed, Kind, Libraries, OwnError, OwnLibrary, PresetKey, Saved, Setup,
};

/// What was found, ready to be added.
#[derive(Clone, Debug, Default)]
pub struct Import {
    /// Printers first, because others can be made for them.
    pub presets: Vec<Converted>,
    pub left_out: Vec<LeftOut>,
    /// Models that were set up in an installation, to be added with [`OwnLibrary::add_printer`].
    pub printers: Vec<(PresetKey, Installed)>,
    /// Presets of libraries that were marked for use in an installation.
    pub favorites: Vec<(Kind, PresetKey)>,
    /// What was in use last in an installation, as far as it is of the official library.
    pub last: Option<Setup>,
}

/// A preset in our words.
#[derive(Clone, Debug)]
pub struct Converted {
    /// Where it was: a file, or a path in an archive.
    pub file: PathBuf,
    /// What it was called.
    pub name: String,
    /// From a stranger: ask [`Libraries::file_risks`] about it, and use [`Incoming::make_safe`] on it if the user wants that.
    pub incoming: Incoming,
    pub notes: Vec<Note>,
}

/// Something that is not as it was.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Note {
    /// It inherited from a preset that is not known here, but has enough settings of its own.
    #[error("it was based on “{0}”, which is not known here")]
    UnknownParent(String),
    /// It inherited from a preset that is not known here, and builds on something similar.
    #[error("it was based on “{name}”, which is not known here, and builds on “{instead}” now")]
    SimilarParent { name: String, instead: PresetKey },
    #[error("it was made for the printer “{0}”, which is not known here")]
    UnknownPrinter(String),
    #[error("it was made for the process “{0}”, which is not known here")]
    UnknownProcess(String),
    /// Conditions are formulas in Orca, which files of ours do not have.
    #[error("the condition `{0}` was left out")]
    Condition(String),
    #[error("`{0}` is the path of a file and was left out")]
    File(&'static str),
    #[error("`{0}` tells how to reach a printer and was left out")]
    Connection(&'static str),
    #[error("`{0}` is no setting that is known here")]
    UnknownSetting(String),
    #[error("`{id}` cannot be `{value}`")]
    BadValue { id: OptionId, value: String },
    /// Lists for several nozzles of which some belong to none.
    #[error("the values of `{0}` do not go with the nozzles that the preset is for; the first one is used")]
    Slots(OptionId),
}

/// A file or preset that was not taken over.
#[derive(Debug, Clone)]
pub struct LeftOut {
    pub file: PathBuf,
    pub why: Why,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Why {
    #[error("it cannot be read: {0}")]
    Unreadable(String),
    #[error("it is not a printer, filament or process preset")]
    UnknownKind,
    #[error("it is based on “{0}”, which is not known here, and says too little to be used without")]
    UnknownParent(String),
    #[error("it is based on itself")]
    Loop,
    /// The presets of vendors are in the official library.
    #[error("it is “{0}”, which is here already")]
    Known(PresetKey),
    #[error("it is not usable: {0}")]
    Unusable(String),
}

/// Nothing could be read at all.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("not a readable archive: {0}")]
    Archive(#[from] zip::result::ZipError),
    #[error("neither a preset nor an archive of presets: {}", .0.display())]
    UnknownFormat(PathBuf),
    #[error("the archive is too large")]
    TooLarge,
    #[error("no installation of OrcaSlicer or Bambu Studio: {}", .0.display())]
    NoInstallation(PathBuf),
}

/// A preset could not be added. Those before it were.
#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error(transparent)]
    Own(#[from] OwnError),
    #[error(transparent)]
    Import(#[from] ImportError),
}

/// Reads a preset (`.json`) or an archive of presets (`.orca_printer`, `.orca_filament`, `.orca_bundle`, `.bbscfg`,
/// `.bbsflmt`, `.zip`).
pub fn read(_path: &Path, _libraries: &Libraries) -> Result<Import, ReadError> {
    todo!("import")
}

/// Reads what an installed OrcaSlicer or Bambu Studio has in its data folder: the presets of the user, and which printers and
/// filaments were in use.
pub fn read_installation(_folder: &Path, _libraries: &Libraries) -> Result<Import, ReadError> {
    todo!("import")
}

impl Import {
    /// Adds the presets to the user's own library. Each result can be [undone](OwnLibrary::undo), the last one first.
    ///
    /// Add [`printers`](Self::printers) and [`favorites`](Self::favorites) apart from this: they are choices, not presets.
    pub fn save(&self, _own: &OwnLibrary, _libraries: &mut Libraries) -> Vec<Result<Saved, SaveError>> {
        todo!("import")
    }
}
