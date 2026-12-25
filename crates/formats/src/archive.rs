//! ZIP archives, for formats that are packages of files.

use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use flate2::bufread::DeflateDecoder;
use zip::{CompressionMethod, ZipArchive};

use crate::error::{FormatError, Result};

/// How many times larger than the archive its contents may be. Meshes and G-code shrink to a tenth, not to a thousandth.
const MAX_RATIO: u64 = 60;
/// What a file may contain that becomes a tree of values, which take many times the memory of the text.
const MAX_TEXT: u64 = 32 << 20;
/// Values in a file with JSON.
const MAX_VALUES: usize = 1 << 21;
/// What any archive may contain.
const SMALL: u64 = 128 << 20;

struct Entry {
    /// With `/` between folders, and none at the start.
    name: String,
    start: usize,
    packed: usize,
    size: u64,
    is_packed: bool,
    checksum: u32,
}

/// An open archive. Any number of threads can read from it at the same time.
#[derive(Clone)]
pub(crate) struct Archive(Arc<Contents>);

enum Data {
    Memory(Vec<u8>),
    /// Threads take turns, because each has its own place in it.
    File(Mutex<File>),
}

struct Contents {
    data: Data,
    len: u64,
    entries: Vec<Entry>,
    has_duplicates: bool,
    /// How much may still be unpacked.
    budget: Arc<AtomicU64>,
}

/// The error of an [`Unpacker`] whose archive unpacks to far more than is reasonable.
#[derive(Debug, thiserror::Error)]
#[error("the archive contains too much")]
pub(crate) struct TooMuch;

fn budget_of(len: u64) -> u64 {
    len.saturating_mul(MAX_RATIO).max(SMALL)
}

impl Archive {
    pub fn new(data: Vec<u8>) -> Result<Self> {
        let len = data.len() as u64;
        let (entries, has_duplicates) = Self::list(Cursor::new(&data), len)?;
        Ok(Self::with(Data::Memory(data), len, entries, has_duplicates))
    }

    /// Reads from the disk whenever something is needed. Only for files that nobody else changes meanwhile.
    pub fn on_disk(file: File) -> Result<Self> {
        let len = file.metadata()?.len();
        let (entries, has_duplicates) = Self::list(BufReader::new(&file), len)?;
        Ok(Self::with(Data::File(Mutex::new(file)), len, entries, has_duplicates))
    }

    fn with(data: Data, len: u64, entries: Vec<Entry>, has_duplicates: bool) -> Self {
        let budget = Arc::new(AtomicU64::new(budget_of(len)));
        Self(Arc::new(Contents { data, len, entries, has_duplicates, budget }))
    }

    /// What is in it, and whether several files have the same name.
    fn list(source: impl Read + Seek, len: u64) -> Result<(Vec<Entry>, bool)> {
        let mut archive = ZipArchive::new(source)?;
        let mut entries = Vec::with_capacity(archive.len());
        for index in 0..archive.len() {
            let file = archive.by_index_raw(index)?;
            let is_packed = match file.compression() {
                CompressionMethod::Stored => false,
                CompressionMethod::Deflated => true,
                _ if file.is_dir() => continue,
                method => return Err(FormatError::Unsupported(format!("compression with {method}"))),
            };
            if file.is_dir() || file.encrypted() {
                continue;
            }
            let name = file.name()?.replace('\\', "/");
            // Names are only looked up, and never used as paths. Still, what looks like an attack is not passed on.
            if name.split('/').any(|part| part == "..") {
                tracing::warn!(name, "leaving out a file that points out of its archive");
                continue;
            }
            let start = file.data_start().ok_or_else(|| FormatError::damaged(&name, "it has no data"))?;
            let (start, packed) = (start as usize, file.compressed_size() as usize);
            if start.checked_add(packed).is_none_or(|end| end as u64 > len) {
                return Err(FormatError::damaged(name, "it is cut off"));
            }
            entries.push(Entry {
                name: name.trim_start_matches('/').to_owned(),
                start,
                packed,
                size: file.size(),
                is_packed,
                checksum: file.crc32(),
            });
        }
        let names: std::collections::HashSet<_> =
            entries.iter().map(|e| e.name.to_ascii_lowercase()).collect();
        let has_duplicates = archive.has_duplicate_names() || names.len() < entries.len();
        Ok((entries, has_duplicates))
    }

    fn find(&self, name: &str) -> Option<usize> {
        let name = name.trim_start_matches('/');
        let entries = &self.0.entries;
        let exact = entries.iter().position(|e| e.name == name);
        exact.or_else(|| entries.iter().position(|e| e.name.eq_ignore_ascii_case(name)))
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.entries.iter().map(|e| e.name.as_str())
    }

    /// Whether there are several files under one name, of which only one is found here.
    pub fn has_duplicates(&self) -> bool {
        self.0.has_duplicates
    }

    pub fn contains(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    /// The name as the archive has it.
    pub fn name_of(&self, name: &str) -> Option<&str> {
        self.find(name).map(|index| self.0.entries[index].name.as_str())
    }

    /// Size of a file as the archive states it, for estimates.
    pub fn stated_size(&self, name: &str) -> u64 {
        self.find(name).map_or(0, |index| self.0.entries[index].size)
    }

    /// Unpacks a file bit by bit. The name need not match in upper and lower case.
    pub fn open(&self, name: &str) -> Option<Unpacker> {
        let index = self.find(name)?;
        let entry = &self.0.entries[index];
        let slice = Slice { archive: self.0.clone(), at: entry.start, end: entry.start + entry.packed };
        let source = match entry.is_packed {
            true => Source::Deflated(DeflateDecoder::new(BufReader::with_capacity(1 << 16, slice))),
            false => Source::Stored(slice),
        };
        Some(Unpacker {
            source,
            archive: self.0.clone(),
            budget: self.0.budget.clone(),
            index,
            count: 0,
            checksum: crc32fast::Hasher::new(),
        })
    }

    /// As [`open`](Self::open), for files that are not kept in memory and may be read many times.
    pub fn stream(&self, name: &str) -> Option<Unpacker> {
        let budget = Arc::new(AtomicU64::new(budget_of(self.0.len)));
        self.open(name).map(|file| Unpacker { budget, ..file })
    }

    /// Unpacks a file with settings or the like.
    pub fn read_text(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let Some(file) = self.open(name) else { return Ok(None) };
        let limit = MAX_TEXT.max(self.0.len / 4);
        let mut data = Vec::new();
        file.take(limit + 1).read_to_end(&mut data).map_err(|error| FormatError::from(error).at(name))?;
        if data.len() as u64 > limit {
            return Err(FormatError::TooLarge(name.to_owned()));
        }
        Ok(Some(data))
    }

    /// Unpacks a file with JSON that is a reasonable tree. Each value takes far more memory than its text.
    pub fn read_json(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let data = self.read_text(name)?;
        let weight = |c: &u8| match c {
            b',' | b'[' => 1,
            b'{' => 16,
            _ => 0,
        };
        match data.as_ref().is_some_and(|data| data.iter().map(weight).sum::<usize>() > MAX_VALUES) {
            true => Err(FormatError::TooLarge(name.to_owned())),
            false => Ok(data),
        }
    }

    /// Unpacks a whole file.
    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let Some(mut file) = self.open(name) else { return Ok(None) };
        // The stated size may be a lie, so that it must not be trusted with more than a little memory.
        let mut data = Vec::with_capacity(self.stated_size(name).min(1 << 20) as usize);
        file.read_to_end(&mut data).map_err(|error| FormatError::from(error).at(name))?;
        Ok(Some(data))
    }
}

struct Slice {
    archive: Arc<Contents>,
    at: usize,
    end: usize,
}

impl Read for Slice {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let count = match &self.archive.data {
            Data::Memory(data) => (&data[self.at..self.end]).read(out)?,
            Data::File(file) => {
                let most = out.len().min(self.end - self.at);
                let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
                file.seek(SeekFrom::Start(self.at as u64))?;
                file.read(&mut out[..most])?
            }
        };
        self.at += count;
        Ok(count)
    }
}

enum Source {
    Stored(Slice),
    Deflated(DeflateDecoder<BufReader<Slice>>),
}

/// Reads a file of an archive.
pub struct Unpacker {
    source: Source,
    archive: Arc<Contents>,
    budget: Arc<AtomicU64>,
    index: usize,
    count: u64,
    checksum: crc32fast::Hasher,
}

impl Read for Unpacker {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let count = match &mut self.source {
            Source::Stored(source) => source.read(out)?,
            Source::Deflated(source) => source.read(out)?,
        };
        let entry = &self.archive.entries[self.index];
        if count == 0 {
            if self.count != entry.size || self.checksum.clone().finalize() != entry.checksum {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the contents do not match their checksum",
                ));
            }
            return Ok(0);
        }
        let take = |budget: u64| budget.checked_sub(count as u64);
        if self.budget.try_update(Ordering::Relaxed, Ordering::Relaxed, take).is_err() {
            return Err(io::Error::other(TooMuch));
        }
        self.count += count as u64;
        self.checksum.update(&out[..count]);
        Ok(count)
    }
}
