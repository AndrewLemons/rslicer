//! Presets of printers, filaments and processes. `docs/PRESETS.md` describes files, libraries and rules.
//!
//! | | |
//! |-|-|
//! | [`Preset`], [`PresetFile`] | what one file says, and changing it without harm to the rest of the file |
//! | [`Library`] | a folder of presets, or the packed one that a program carries |
//! | [`Libraries`] | all libraries together: finding, listing and searching presets |
//! | [`Facts`], [`Conditions`] | what is known about the printer in use, and what files ask for |
//! | [`Chain`] | a preset with all it extends: its settings for a printer, and where each comes from |
//! | [`sources`] | where libraries come from: adding, updating and publishing them |
//! | [`Setup`], [`Composition`] | what is chosen for a print, and the configuration that follows for the slicer |
//! | [`OwnLibrary`], [`MyPrinter`] | the user's own presets and printers: saving, undo, import and export |
//! | [`Offers`] | what goes with a printer, and what is closest on another one |
//! | [`Favorites`], [`Approvals`] | presets the user marked or used last, and commands that may run |
//! | [`trust`] | what presets of strangers could do to a printer |
//! | [`check`](mod@check) | what is wrong with a file or a library |
//!
//! ```no_run
//! use rslicer_presets::{Kind, Libraries, Library};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut libraries = Libraries::new();
//! libraries.insert(Library::open_folder("library".as_ref())?);
//! let official = libraries.iter().next().expect("it was just added").id().clone();
//! let printer = "bambu/p1s".parse::<rslicer_presets::Reference>()?.within(&official);
//! let facts = libraries.facts(&printer, None)?.with_nozzle(0.2);
//! for filament in libraries.offered(Kind::Filament, &facts) {
//!     let settings = libraries.chain(Kind::Filament, &filament.key())?.resolve(&facts);
//!     println!("{}: {} settings", filament.entry().name, settings.len());
//! }
//! # Ok(())
//! # }
//! ```

mod approvals;
pub mod check;
mod compose;
mod edits;
mod facts;
mod favorites;
mod file;
mod flush;
mod index;
mod libraries;
mod library;
mod lists;
mod manifest;
mod names;
mod offers;
mod options;
mod own;
pub mod pack;
mod parse;
mod preset;
mod printers;
mod resolve;
mod rework;
mod setup;
pub mod sources;
mod storage;
pub mod trust;
mod write;

pub use approvals::{Approvals, ScriptSource};
pub use compose::{ComposeError, Composition, DEFAULT_COLOR, Layer, Part, Place, Source, Trace};
pub use edits::SaveError;
pub use facts::{Conditions, Facts};
pub use favorites::Favorites;
pub use file::{EditError, FileError, PresetFile};
pub use flush::flush_matrix;
pub use index::{Entry, Shown, usual_path};
pub use libraries::{ChainError, Found, Libraries, Summary};
pub use library::{AssetError, FileProblem, Library, LibraryError, LoadError, path_in};
pub use lists::ListError;
pub use manifest::{Dependency, MANIFEST, Manifest, compare_versions};
pub use names::{IdError, Kind, LibraryId, PresetId, PresetKey, Reference};
pub use offers::{
    Adapted, Brand, DroppedEdit, FilamentOffer, Likeness, Material, OfferError, Offers, ProcessOffer,
    Replaced, Slot,
};
pub use options::HOST_TYPES;
pub use own::{
    CopyAs, Dependent, Dependents, Export, ImportError, Incoming, Need, OwnError, OwnLibrary, Saved, export,
};
pub use parse::{ParseError, ParseReason};
pub use preset::{
    Bed, FilamentSection, Installed, Preset, PrinterSection, Problem, ProblemKind, Scope, Section, Selection,
    Stated, When,
};
pub use printers::{InstallError, MyPrinter, PrinterDetails, can_install};
pub use resolve::{Chain, Origin, Traced};
pub use setup::{Choice, PrinterInUse, Setup};
pub use storage::{Change, StorageError};
