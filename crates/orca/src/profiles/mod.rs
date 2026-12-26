//! The vendor profiles of OrcaSlicer 2.5.4, as they were before they became the library of presets, and what Orca makes of
//! them. Only the conversion and tests need this: they compare the new presets with it.
//!
//! - [`Library`] holds all presets and printer models, and [`Assets`] the pictures and beds that go with them. See
//!   `docs/PROFILES.md`.
//! - [`Library::start`] chooses presets for a printer as Orca does, and [`Selection::full_config`] is what it slices with.

mod assets;
mod compose;
mod fit;
mod library;
mod load;
mod names;
mod pack;
mod preset;
mod selection;

pub use assets::{AssetId, Assets, Format};
pub(crate) use fit::Fit;
pub use library::{Library, Model, SystemId, SystemPreset, Vendor, VendorId};
pub use load::{LoadError, load_file};
pub use names::alias;
pub(crate) use names::generate_setting_id;
pub use pack::{
    PackError,
    source::SourceError,
    unpack::{UnpackError, unpack},
    write::{Packed, pack},
};
pub use preset::Preset;
pub use selection::{Choice, Selection};
