//! Writing ZIP archives on all processors.
//!
//! Packing takes most of the time of saving a project. A packed stream may consist of parts that were packed separately, so
//! that even a single file can be packed in parallel.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Write};

use flate2::{Compress, Compression, FlushCompress};
use rayon::prelude::*;

use crate::error::{FormatError, Result};
use crate::names::is_plain;

const PIECE: usize = 1 << 20;
const LARGE: u64 = u32::MAX as u64;

/// 1 January 1980, the earliest date there is. The same project always gives the same file.
const DATE: [u8; 4] = [0, 0, 0x21, 0];
/// Names are in UTF-8.
const FLAGS: u16 = 1 << 11;

struct Entry {
    name: String,
    start: u64,
    size: u64,
    packed: u64,
    checksum: u32,
}

/// Writes an archive. Without [`finish`](Self::finish) it cannot be opened.
pub(crate) struct Packer<W> {
    out: W,
    at: u64,
    entries: Vec<Entry>,
    /// Of the entries, in small letters.
    names: HashSet<String>,
}

struct Piece {
    packed: Vec<u8>,
    size: u64,
    checksum: crc32fast::Hasher,
}

fn pack(data: &[u8], is_last: bool) -> Piece {
    let mut packer = Compress::new(Compression::new(5), false);
    let mut packed = Vec::with_capacity(data.len() / 3 + 128);
    let flush = if is_last { FlushCompress::Finish } else { FlushCompress::Sync };
    loop {
        let done = packer.total_in() as usize;
        // Only fails for streams that already ended.
        let _ = packer.compress_vec(&data[done..], &mut packed, flush);
        // With room left, everything has been written.
        if packed.len() < packed.capacity() && packer.total_in() as usize == data.len() {
            break;
        }
        packed.reserve(packed.capacity());
    }
    let mut checksum = crc32fast::Hasher::new();
    checksum.update(data);
    Piece { packed, size: data.len() as u64, checksum }
}

impl<W: Write + Seek> Packer<W> {
    pub fn new(mut out: W) -> Result<Self> {
        let at = out.stream_position()?;
        Ok(Self { out, at, entries: Vec::new(), names: HashSet::new() })
    }

    pub fn contains(&self, name: &str) -> bool {
        self.names.contains(&name.to_lowercase())
    }

    fn put(&mut self, data: &[u8]) -> Result<()> {
        self.out.write_all(data)?;
        self.at += data.len() as u64;
        Ok(())
    }

    /// Adds a file.
    pub fn add(&mut self, name: &str, data: &[u8]) -> Result<()> {
        let count = data.len().div_ceil(PIECE);
        self.add_pieces(name, count, |i| data[i * PIECE..data.len().min((i + 1) * PIECE)].to_vec())
    }

    /// Adds a file made of `count` pieces. They are made in parallel and should have about a megabyte each.
    pub fn add_pieces(
        &mut self,
        name: &str,
        count: usize,
        piece: impl Fn(usize) -> Vec<u8> + Sync,
    ) -> Result<()> {
        let mut from = 0;
        self.add_batches(name, |many| {
            let batch = from..count.min(from + many);
            from = batch.end;
            Ok(batch.into_par_iter().map(|i| pack(&piece(i), false)).collect())
        })
    }

    /// Adds a file of any size without holding it in memory.
    pub fn add_stream(&mut self, name: &str, mut data: impl Read) -> Result<()> {
        self.add_batches(name, |many| {
            let mut batch = Vec::new();
            while batch.len() < many {
                let mut piece = Vec::with_capacity(PIECE);
                data.by_ref().take(PIECE as u64).read_to_end(&mut piece)?;
                if piece.is_empty() {
                    break;
                }
                batch.push(piece);
            }
            Ok(batch.into_par_iter().map(|data| pack(&data, false)).collect())
        })
    }

    fn add_batches(&mut self, name: &str, mut next: impl FnMut(usize) -> Result<Vec<Piece>>) -> Result<()> {
        // Where names come from strangers, they are checked before. This is what holds if somebody forgets it: printers could take
        // another file than the one that was meant.
        if !is_plain(name) || !self.names.insert(name.to_lowercase()) {
            return Err(FormatError::damaged(
                name.escape_debug().to_string(),
                "this name cannot be in the file",
            ));
        }
        let start = self.at;
        let mut header = Vec::with_capacity(64 + name.len());
        header.extend(b"PK\x03\x04");
        header.extend(20u16.to_le_bytes());
        header.extend(FLAGS.to_le_bytes());
        header.extend(8u16.to_le_bytes());
        header.extend(DATE);
        header.extend([0; 12]);
        header.extend((name.len() as u16).to_le_bytes());
        // Room for sizes that need 64 bits, marked as padding until they do.
        header.extend(20u16.to_le_bytes());
        header.extend(name.as_bytes());
        header.extend(0xd935u16.to_le_bytes());
        header.extend(16u16.to_le_bytes());
        header.extend([0; 16]);
        self.put(&header)?;

        let mut entry = Entry { name: name.to_owned(), start, size: 0, packed: 0, checksum: 0 };
        let mut checksum = crc32fast::Hasher::new();
        let first = self.at;
        loop {
            let batch = next(rayon::current_num_threads().clamp(1, 16) * 2)?;
            if batch.is_empty() {
                break;
            }
            for piece in batch {
                checksum.combine(&piece.checksum);
                entry.size += piece.size;
                self.put(&piece.packed)?;
            }
        }
        self.put(&pack(&[], true).packed)?;
        entry.packed = self.at - first;
        entry.checksum = checksum.finalize();

        // The header comes first, but only now it is known what goes in it.
        let is_large = entry.size.max(entry.packed) >= LARGE;
        self.out.seek(SeekFrom::Start(start + 14))?;
        self.out.write_all(&entry.checksum.to_le_bytes())?;
        for size in [entry.packed, entry.size] {
            self.out.write_all(&(if is_large { u32::MAX } else { size as u32 }).to_le_bytes())?;
        }
        if is_large {
            self.out.seek(SeekFrom::Start(start + 4))?;
            self.out.write_all(&45u16.to_le_bytes())?;
            self.out.seek(SeekFrom::Start(start + 30 + name.len() as u64))?;
            self.out.write_all(&1u16.to_le_bytes())?;
            self.out.write_all(&16u16.to_le_bytes())?;
            self.out.write_all(&entry.size.to_le_bytes())?;
            self.out.write_all(&entry.packed.to_le_bytes())?;
        }
        self.out.seek(SeekFrom::Start(self.at))?;
        self.entries.push(entry);
        Ok(())
    }

    /// Writes the directory and returns the file.
    pub fn finish(mut self) -> Result<W> {
        let start = self.at;
        let mut directory = Vec::new();
        for entry in &self.entries {
            let large: Vec<u8> = [entry.size, entry.packed, entry.start]
                .into_iter()
                .filter(|n| *n >= LARGE)
                .flat_map(u64::to_le_bytes)
                .collect();
            let short = |n: u64| (n.min(LARGE) as u32).to_le_bytes();
            directory.extend(b"PK\x01\x02");
            let version = if large.is_empty() { 20u16 } else { 45 };
            directory.extend(version.to_le_bytes());
            directory.extend(version.to_le_bytes());
            directory.extend(FLAGS.to_le_bytes());
            directory.extend(8u16.to_le_bytes());
            directory.extend(DATE);
            directory.extend(entry.checksum.to_le_bytes());
            directory.extend(short(entry.packed));
            directory.extend(short(entry.size));
            directory.extend((entry.name.len() as u16).to_le_bytes());
            directory.extend((if large.is_empty() { 0 } else { large.len() as u16 + 4 }).to_le_bytes());
            directory.extend([0; 10]);
            directory.extend(short(entry.start));
            directory.extend(entry.name.as_bytes());
            if !large.is_empty() {
                directory.extend(1u16.to_le_bytes());
                directory.extend((large.len() as u16).to_le_bytes());
                directory.extend(large);
            }
        }
        self.put(&directory)?;
        let (count, size) = (self.entries.len() as u64, directory.len() as u64);
        let mut end = Vec::new();
        if count >= u16::MAX as u64 || start >= LARGE || size >= LARGE {
            end.extend(b"PK\x06\x06");
            end.extend(44u64.to_le_bytes());
            end.extend(45u16.to_le_bytes());
            end.extend(45u16.to_le_bytes());
            end.extend([0; 8]);
            for n in [count, count, size, start] {
                end.extend(n.to_le_bytes());
            }
            end.extend(b"PK\x06\x07");
            end.extend([0; 4]);
            end.extend(self.at.to_le_bytes());
            end.extend(1u32.to_le_bytes());
        }
        end.extend(b"PK\x05\x06");
        end.extend([0; 4]);
        end.extend((count.min(u16::MAX as u64) as u16).to_le_bytes());
        end.extend((count.min(u16::MAX as u64) as u16).to_le_bytes());
        end.extend((size.min(LARGE) as u32).to_le_bytes());
        end.extend((start.min(LARGE) as u32).to_le_bytes());
        end.extend([0; 2]);
        self.put(&end)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::FormatError;
    use crate::archive::Archive;

    #[test]
    fn packed_files_unpack_to_what_they_were() {
        let long: Vec<u8> = (0..5_000_000u32).flat_map(|i| (i / 7).to_string().into_bytes()).collect();
        let mut packer = Packer::new(Cursor::new(Vec::new())).unwrap();
        packer.add("empty", b"").unwrap();
        packer.add("a/Büchse.txt", b"hello").unwrap();
        packer.add("long", &long).unwrap();
        packer.add_stream("stream", &long[..3_000_000]).unwrap();
        packer.add_pieces("pieces", 3, |i| vec![b'0' + i as u8; i]).unwrap();
        let data = packer.finish().unwrap().into_inner();
        assert!(data.len() < long.len() / 3);

        let archive = Archive::new(data.clone()).unwrap();
        assert_eq!(archive.read("empty").unwrap().unwrap(), b"");
        assert_eq!(archive.read("/A/Büchse.TXT").unwrap().unwrap(), b"hello");
        assert!(archive.read("long").unwrap().unwrap() == long);
        assert!(archive.read("stream").unwrap().unwrap() == long[..3_000_000]);
        assert_eq!(archive.read("pieces").unwrap().unwrap(), b"122");
        assert!(archive.read("missing").unwrap().is_none());

        // Another implementation agrees.
        let mut other = zip::ZipArchive::new(Cursor::new(&data)).unwrap();
        let mut text = Vec::new();
        other.by_name("long").unwrap().read_to_end(&mut text).unwrap();
        assert!(text == long);
    }

    #[test]
    fn no_two_names_mean_the_same() {
        let mut packer = Packer::new(Cursor::new(Vec::new())).unwrap();
        packer.add("a/b.gcode", b"mine").unwrap();
        for name in [
            "a/b.gcode",
            "A/B.gcode",
            "/a/b.gcode",
            "./a/b.gcode",
            "a//b.gcode",
            "a/./b.gcode",
            "x/../a/b.gcode",
            "a\\b.gcode",
            "a/b.gcode ",
            "a/b.gcode.",
            "a/b.gcode/",
            "a/b.gcode\0",
            "a/b.gcode\0.txt",
            "a/b\u{7f}.gcode",
            "",
        ] {
            assert!(packer.add(name, b"theirs").is_err(), "{name:?}");
        }
        packer.add("a/c.gcode", b"").unwrap();
        let archive = Archive::new(packer.finish().unwrap().into_inner()).unwrap();
        assert_eq!(archive.names().collect::<Vec<_>>(), ["a/b.gcode", "a/c.gcode"]);
    }

    #[test]
    fn archives_with_far_too_much_in_them_are_refused() {
        let mut packer = Packer::new(Cursor::new(Vec::new())).unwrap();
        packer.add_pieces("bomb", 300, |_| vec![0; 1 << 20]).unwrap();
        let data = packer.finish().unwrap().into_inner();
        assert!(data.len() < 1 << 20);
        let archive = Archive::new(data).unwrap();
        assert!(matches!(archive.read("bomb"), Err(FormatError::TooLarge(name)) if name == "bomb"));
    }

    #[test]
    fn damage_is_noticed() {
        let mut packer = Packer::new(Cursor::new(Vec::new())).unwrap();
        packer.add("a", &[b"some text", [7; 500].as_slice()].concat()).unwrap();
        let data = packer.finish().unwrap().into_inner();
        for at in 0..data.len() {
            let mut data = data.clone();
            data[at] ^= 0x55;
            if let Ok(archive) = Archive::new(data) {
                let _ = archive.read("a");
            }
        }
        for end in 0..data.len() {
            assert!(Archive::new(data[..end].to_vec()).is_err());
        }
    }
}
