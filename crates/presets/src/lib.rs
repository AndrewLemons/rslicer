//! Presets for printers, filaments and processes.

mod assets;
mod compose;
mod flush;
mod inherit;
mod kind;
mod library;
mod load;
mod names;
mod pack;
mod preset;
mod selection;

pub use assets::{AssetId, Assets, Format};
pub use flush::flush_matrix;
pub use kind::Kind;
pub use library::{Library, Model, SystemId, SystemPreset, Vendor, VendorId};
pub use load::{LoadError, Loaded, Parents, load_file};
pub use names::alias;
pub use pack::PackError;
#[cfg(feature = "pack")]
pub use pack::{
    source::SourceError,
    unpack::{UnpackError, unpack},
    write::{Packed, pack},
};
pub use preset::{Origin, Preset};
pub use selection::{
    Change, Choice, DEFAULT_COLOR, Layer, Overrides, Selection, Traced, apply_overrides, is_project_option,
    settle,
};
