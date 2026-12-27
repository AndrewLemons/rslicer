//! A library in one file, for programs to carry.
//!
//! ```text
//! magic                 8 bytes, the last is the version of this format
//! method                1 byte, how the rest is compressed: see [`Quality`]
//! sizes of the index    2 x 4 bytes, compressed and not
//! index                 manifest and entries: all that lists and searches need
//! block 1 .. n          the files of some presets after each other, read when one of them is used
//! ```
//!
//! The files are in it as they are, with their comments. That is small once compressed, and presets from a pack are
//! the same as those from a folder in every way, down to the lines that messages name. Pictures and bed models are in a
//! second file, so that programs without a window need not carry them.
//!
//! The format is private to this version of the crate: programs pack the library when they are built, and pack what they
//! download anew if a pack is not theirs.

use std::io::{Read, Write as _};
use std::ops::Range;
use std::sync::OnceLock;

use rayon::prelude::*;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::index::Entry;
use crate::library::{Library, LibraryError};
use crate::manifest::Manifest;

const PRESETS: [u8; 8] = *b"RSLPRE\0\x06";
const ASSETS: [u8; 8] = *b"RSLAST\0\x03";
/// The most that is unpacked at once, so that a damaged file cannot fill the memory.
const MAX_SIZE: u32 = 256 << 20;

/// Presets of a brand are used together and resemble each other; more than this at once takes long to unpack.
const BLOCK_SIZE: usize = 64 << 10;

/// How much time packing may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// Deflate, in an instant: for what is packed where it is used.
    Fast,
    /// The best that Brotli can do, which takes a hundred times longer: for what is packed once and carried by many.
    #[cfg(feature = "pack")]
    Small,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Deflate = 1,
    Brotli = 2,
}

/// The file is damaged, or was written by another version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PackError {
    #[error("not a preset library of this version")]
    Foreign,
    #[error("the preset library is damaged")]
    Corrupt,
}

#[derive(Serialize, Deserialize)]
struct Index {
    manifest: Manifest,
    /// Sorted by kind and id.
    entries: Vec<Entry>,
    /// The block and the size of the file of each entry. Files of a block are in the order of the entries.
    places: Vec<(u32, u32)>,
    /// Sizes of the blocks, compressed and not.
    blocks: Vec<(u32, u32)>,
}

/// Where the files of a packed library are.
#[derive(Debug)]
pub(crate) struct Texts {
    method: Method,
    /// The block and the range in it, by entry.
    places: Vec<(u32, Range<u32>)>,
    blocks: Vec<Block>,
}

#[derive(Debug)]
struct Block {
    packed: Range<usize>,
    size: u32,
    text: OnceLock<Result<Box<str>, PackError>>,
}

impl Texts {
    pub fn get(&self, pack: &[u8], entry: usize) -> Result<&str, PackError> {
        let (block, range) = &self.places[entry];
        let block = &self.blocks[*block as usize];
        let text = block.text.get_or_init(|| {
            let raw = decompress(self.method, &pack[block.packed.clone()], block.size)?;
            Ok(String::from_utf8(raw).map_err(|_| PackError::Corrupt)?.into())
        });
        let text = text.as_deref().map_err(|error| *error)?;
        text.get(range.start as usize..range.end as usize).ok_or(PackError::Corrupt)
    }
}

pub(crate) fn open(pack: &[u8]) -> Result<(Manifest, Vec<Entry>, Texts), PackError> {
    let (method, index, start): (_, Index, _) = read_index(pack, PRESETS)?;
    let mut end = start;
    let mut blocks = Vec::with_capacity(index.blocks.len());
    for (packed, size) in index.blocks {
        let range = end..end.checked_add(packed as usize).ok_or(PackError::Corrupt)?;
        end = range.end;
        blocks.push(Block { packed: range, size, text: OnceLock::new() });
    }
    let mut ends = vec![0u32; blocks.len()];
    let mut places = Vec::with_capacity(index.places.len());
    for (block, len) in index.places {
        let start = ends.get_mut(block as usize).ok_or(PackError::Corrupt)?;
        let range = *start..start.checked_add(len).ok_or(PackError::Corrupt)?;
        *start = range.end;
        places.push((block, range));
    }
    let is_sorted = index.entries.is_sorted_by(|a, b| (a.kind(), &a.id) < (b.kind(), &b.id));
    if end != pack.len() || places.len() != index.entries.len() || !is_sorted {
        return Err(PackError::Corrupt);
    }
    Ok((index.manifest, index.entries, Texts { method, places, blocks }))
}

/// The size of what is before the index.
const HEAD: usize = 8 + 1 + 4 + 4;

/// Reads what is before the blocks, and returns where these begin.
fn read_index<T: DeserializeOwned>(pack: &[u8], magic: [u8; 8]) -> Result<(Method, T, usize), PackError> {
    let (found, rest) = pack.split_first_chunk::<8>().ok_or(PackError::Foreign)?;
    if *found != magic {
        return Err(PackError::Foreign);
    }
    let (method, rest) = rest.split_first().ok_or(PackError::Corrupt)?;
    let method = [Method::Deflate, Method::Brotli].into_iter().find(|one| *one as u8 == *method);
    let method = method.ok_or(PackError::Corrupt)?;
    let (packed, rest) = rest.split_first_chunk::<4>().ok_or(PackError::Corrupt)?;
    let (size, rest) = rest.split_first_chunk::<4>().ok_or(PackError::Corrupt)?;
    let packed = rest.get(..u32::from_le_bytes(*packed) as usize).ok_or(PackError::Corrupt)?;
    let raw = decompress(method, packed, u32::from_le_bytes(*size))?;
    let index = postcard::from_bytes(&raw).map_err(|_| PackError::Corrupt)?;
    Ok((method, index, HEAD + packed.len()))
}

fn decompress(method: Method, packed: &[u8], size: u32) -> Result<Vec<u8>, PackError> {
    if size > MAX_SIZE {
        return Err(PackError::Corrupt);
    }
    let mut raw = Vec::new();
    // One byte more shows whether there is more than there should be.
    let most = u64::from(size) + 1;
    let result = match method {
        Method::Deflate => flate2::read::DeflateDecoder::new(packed).take(most).read_to_end(&mut raw),
        Method::Brotli => {
            brotli_decompressor::Decompressor::new(packed, 4096).take(most).read_to_end(&mut raw)
        }
    };
    result.map_err(|_| PackError::Corrupt)?;
    if raw.len() == size as usize { Ok(raw) } else { Err(PackError::Corrupt) }
}

#[derive(Serialize, Deserialize)]
struct AssetRecord {
    path: Box<str>,
    packed: u32,
    /// `None` if the file is stored as it is, because it does not get smaller.
    size: Option<u32>,
}

/// Pictures and bed models of a packed library.
#[derive(Debug)]
pub(crate) struct Assets {
    method: Method,
    pack: std::borrow::Cow<'static, [u8]>,
    /// Sorted by path.
    files: Vec<(Box<str>, Range<usize>, Option<u32>)>,
}

impl Assets {
    pub fn open(pack: std::borrow::Cow<'static, [u8]>) -> Result<Self, PackError> {
        let (method, records, start): (_, Vec<AssetRecord>, _) = read_index(&pack, ASSETS)?;
        let mut end = start;
        let mut files = Vec::with_capacity(records.len());
        for record in records {
            let range = end..end.checked_add(record.packed as usize).ok_or(PackError::Corrupt)?;
            end = range.end;
            files.push((record.path, range, record.size));
        }
        if end != pack.len() || !files.is_sorted_by(|a, b| a.0 < b.0) {
            return Err(PackError::Corrupt);
        }
        Ok(Self { method, pack, files })
    }

    pub fn get(&self, path: &str) -> Option<Result<std::borrow::Cow<'_, [u8]>, PackError>> {
        let index = self.files.binary_search_by(|(name, ..)| (**name).cmp(path)).ok()?;
        let (_, range, size) = &self.files[index];
        let packed = &self.pack[range.clone()];
        Some(match size {
            None => Ok(packed.into()),
            Some(size) => decompress(self.method, packed, *size).map(Into::into),
        })
    }
}

/// Packs the presets of a library for [`Library::from_pack`]. The same library gives the same bytes.
///
/// It refuses libraries with files that cannot be read. Check the library first for everything else that can be wrong.
pub fn presets(library: &Library, quality: Quality) -> Result<Vec<u8>, LibraryError> {
    if let Some(problem) = library.problems().first() {
        return Err(LibraryError::Incomplete(problem.to_string()));
    }
    let method = quality.method();
    let mut places = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    for index in 0..library.entries().len() {
        let text = library.text_at(index)?;
        match texts.last_mut() {
            Some(block) if block.len() + text.len() <= BLOCK_SIZE => block.push_str(&text),
            _ => texts.push(text.clone().into_owned()),
        }
        places.push((texts.len() as u32 - 1, text.len() as u32));
    }
    let packed: Vec<_> = texts.par_iter().map(|text| method.compress(text.as_bytes())).collect();
    let sizes = packed.iter().zip(&texts).map(|(packed, text)| (packed.len() as u32, text.len() as u32));
    let blocks = sizes.collect();
    let (manifest, entries) = (library.manifest().clone(), library.entries().to_vec());
    let mut out = head(PRESETS, method, &Index { manifest, entries, places, blocks });
    out.extend(packed.into_iter().flatten());
    Ok(out)
}

fn head(magic: [u8; 8], method: Method, index: &impl Serialize) -> Vec<u8> {
    let raw = postcard::to_stdvec(index).expect("plain data can be written to memory");
    let packed = method.compress(&raw);
    let mut out = magic.to_vec();
    out.push(method as u8);
    out.extend((packed.len() as u32).to_le_bytes());
    out.extend((raw.len() as u32).to_le_bytes());
    out.extend(packed);
    out
}

impl Quality {
    fn method(self) -> Method {
        match self {
            Self::Fast => Method::Deflate,
            #[cfg(feature = "pack")]
            Self::Small => Method::Brotli,
        }
    }
}

impl Method {
    fn compress(self, raw: &[u8]) -> Vec<u8> {
        match self {
            Self::Deflate => {
                let mut out = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                out.write_all(raw).and_then(|()| out.finish()).expect("memory can be written to")
            }
            #[cfg(feature = "pack")]
            Self::Brotli => {
                let params =
                    brotli::enc::BrotliEncoderParams { quality: 11, lgwin: 22, ..Default::default() };
                let mut out = Vec::new();
                brotli::BrotliCompress(&mut &raw[..], &mut out, &params).expect("memory can be written to");
                out
            }
            #[cfg(not(feature = "pack"))]
            Self::Brotli => unreachable!("there is no quality for it"),
        }
    }
}

#[cfg(feature = "pack")]
mod write {
    use std::path::{Path, PathBuf};

    use rayon::prelude::*;

    use super::{ASSETS, AssetRecord, Quality, head, presets};
    use crate::library::{Library, LibraryError, files_below};

    /// The two files that a library is packed into.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Packed {
        /// For [`Library::from_pack`].
        pub presets: Vec<u8>,
        /// For [`Library::with_assets`].
        pub assets: Vec<u8>,
    }

    /// Packs a library folder with its pictures and models. The same folder gives the same bytes.
    ///
    /// It refuses folders with files that cannot be read. Check the library first for everything else that can be wrong.
    pub fn pack(folder: &Path, quality: Quality) -> Result<Packed, LibraryError> {
        let mut library = Library::open_folder(folder)?;
        if !library.problems().is_empty() {
            return Err(LibraryError::Files(std::mem::take(&mut library.problems)));
        }
        let presets = presets(&library, quality)?;
        let method = quality.method();
        let store = |(name, path): (String, PathBuf)| {
            let raw = std::fs::read(&path).map_err(|error| LibraryError::Folder { path, error })?;
            let size = raw.len() as u32;
            // Pictures are compressed already, and trying takes most of the time.
            let packed = (!name.ends_with(".png")).then(|| method.compress(&raw));
            let (stored, size) = match packed.filter(|packed| packed.len() < raw.len() / 10 * 9) {
                Some(packed) => (packed, Some(size)),
                None => (raw, None),
            };
            Ok((AssetRecord { path: name.into(), packed: stored.len() as u32, size }, stored))
        };
        let files = files_below(folder, "assets")?.into_par_iter().map(store);
        let (records, content): (Vec<_>, Vec<_>) =
            files.collect::<Result<Vec<_>, LibraryError>>()?.into_iter().unzip();
        let mut assets = head(ASSETS, method, &records);
        assets.extend(content.into_iter().flatten());
        Ok(Packed { presets, assets })
    }
}

#[cfg(feature = "pack")]
pub use write::{Packed, pack};
