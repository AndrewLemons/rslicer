//! Presets for printers, filaments and processes: those of vendors, the user, bundles and projects.
//!
//! - [`Library`] holds what vendors provide, and [`Assets`] the pictures and beds that go with it. Both come with the
//!   program as compact files; see `docs/PROFILES.md`.
//! - [`Catalog`] adds the presets of the user, imported bundles and the project. It stores changes, imports and exports,
//!   and knows through [`Catalog::fit`] what goes with a printer.
//! - [`Selection`] is what a project prints with: presets, unsaved changes to them, and options of the project. It
//!   results in the [full config](Selection::full_config) and can [tell](Selection::trace) where each value is from.
//! - [`load_file`] reads single files as given on the command line.
//!
//! ```
//! use rslicer_config::keys;
//! use rslicer_orca::{Catalog, Kind, Library};
//!
//! let catalog = Catalog::new(Library::embedded());
//! let printer = catalog.find(Kind::Printer, "Voron 2.4 350 0.4 nozzle").unwrap();
//! let mut selection = catalog.start(printer.preset()?)?;
//! selection.process.set(keys::WALL_LOOPS.id, 4.into()).unwrap();
//! let config = selection.full_config();
//! # Ok::<(), rslicer_orca::PackError>(())
//! ```

mod assets;
pub mod bambu;
mod bundle;
mod catalog;
mod compose;
mod conf;
#[cfg(feature = "convert")]
pub mod convert;
pub mod describe;
mod filament_ids;
mod fit;
mod flush;
pub mod import;
mod inherit;
pub mod interop;
mod kind;
mod library;
mod load;
mod make;
mod names;
pub mod open;
mod orca;
mod pack;
mod preset;
mod project;
mod risks;
mod selection;
mod sheet;
mod store;
mod vendor;
mod version;

pub use assets::{AssetId, Assets, Format};
pub use bundle::{Bundle, BundleError, BundleMetadata, Imported, drop_bed_files};
pub use catalog::{Catalog, Enabled, EnabledPrinter, Entry, Issue, SaveAs, Warning};
pub use filament_ids::{bambu_filament_id, preset_filament_id, printer_filament_id};
pub use fit::{Fit, Replaced, Slot};
pub use flush::flush_matrix;
pub use kind::Kind;
pub use library::{Library, Model, SystemId, SystemPreset, Vendor, VendorId};
pub use load::{LoadError, Loaded, Parents, load_file};
pub use names::{alias, bare_name};
pub use orca::{LastUsed, OrcaSettings};
pub use pack::PackError;
#[cfg(feature = "pack")]
pub use pack::{
    source::SourceError,
    unpack::{UnpackError, unpack},
    write::{Packed, pack},
};
pub use preset::{Origin, Preset};
pub use project::{ProjectError, check_counts, missing_presets};
pub use risks::{
    ForeignPrinter, Owner, Risk, Risks, Stranger, combined_risks, follow_undeclared, is_beyond, loose_risks,
    risks, squeezed, trusted, trusted_config,
};
pub use selection::{
    Change, Choice, DEFAULT_COLOR, Layer, Overrides, Selection, Traced, apply_overrides, is_project_option,
    settle,
};
pub use store::{StoreError, Stored, back_up, write_atomically};
pub use version::Version;
