//! The file that holds the presets of all vendors.
//!
//! ```text
//! magic, version        8 bytes
//! index                 brotli; names, models, inheritance, compatibility: all that lists and searches need
//! vendor 1 .. n         brotli; the settings of the vendor's presets, read when one of them is used
//! ```
//!
//! A vendor's block starts with every distinct pair of key and value, and a preset is a list of indices into those.
//! Presets hold what their files state; [`crate::inherit`] combines them with their parents. Strings in the index
//! are stored once and the preset names, being sorted, only as differences.
//!
//! The format is private to this version of the crate: `cargo xtask pack-profiles` writes a new file whenever it
//! changes.

mod read;
#[cfg(feature = "pack")]
pub(crate) mod source;
#[cfg(feature = "pack")]
pub(crate) mod unpack;
mod wire;
#[cfg(feature = "pack")]
pub(crate) mod write;

pub(crate) use read::{Block, Index, Stated, decompress};

const MAGIC: [u8; 8] = *b"RSLPRE\0\x01";

/// The file is damaged, or was written by another version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PackError {
    #[error("not a preset library of this version")]
    Foreign,
    #[error("the preset library is damaged")]
    Corrupt,
}

/// Marks a string of the index. The first strings are the names of the presets, in the order of their ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Str(pub u32);

/// What the index says about a preset.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Record {
    pub vendor: u16,
    /// Position among the presets of its vendor.
    pub slot: u32,
    pub is_visible: bool,
    pub parent: Option<u32>,
    /// Lists of presets this one works with: `None` if there is no list.
    pub printers: Option<u32>,
    pub processes: Option<u32>,
    pub printers_condition: Str,
    pub processes_condition: Str,
    pub detail: Detail,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Detail {
    Printer { model: Option<u32>, variant: Str },
    Filament { material: Str, brand: Str, id: Str },
    Process { layer_height: f64 },
}

#[derive(Debug)]
pub(crate) struct VendorRecord {
    pub id: Str,
    pub name: Str,
    pub version: Str,
    pub url: Str,
    pub description: Str,
    pub models: std::ops::Range<u32>,
    pub block: std::ops::Range<usize>,
    pub block_size: usize,
}

#[derive(Debug)]
pub(crate) struct ModelRecord {
    pub name: Str,
    pub model_id: Str,
    pub family: Str,
    pub variants: Box<[Str]>,
    /// Filaments to start with.
    pub materials: Box<[u32]>,
    /// Cover, bed model, bed texture and hotend.
    pub assets: [Option<u32>; 4],
    /// Everything else in the model's file.
    pub fields: Box<[(Str, Str)]>,
}
