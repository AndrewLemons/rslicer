//! Writes a package again from what this program reads in it.
//!
//! An archive can be made so that another reader finds other files in it: with the same name twice, with a second name, or with
//! two lists of its files. What was read here and written plainly again has only one reading.

use std::fs::File;
use std::io::{self, BufWriter, Read};
use std::path::Path;

use rslicer_mesh::Monitor;

use crate::archive::{Archive, Unpacker};
use crate::error::{Result, check};
use crate::packer::Packer;

/// Copies a package, file by file and unchanged. What nobody could check is left out: G-code that does not belong to a plate,
/// and names that mean the same as another one or that some would read differently.
pub fn write_anew(from: &Path, to: &Path, monitor: Monitor) -> Result<()> {
    let archive = Archive::on_disk(File::open(from)?)?;
    let mut out = Packer::new(BufWriter::with_capacity(1 << 20, File::create_new(to)?))?;
    for name in archive.names() {
        let Some(new) = plain_name(name).filter(|new| !out.contains(new)) else {
            tracing::warn!(name, "leaving out a file with a dubious name");
            continue;
        };
        // The same as everybody gets who asks for this name.
        let Some(file) = archive.open(&new) else { continue };
        let mut file = Watched { file, monitor };
        let result = out.add_stream(&new, &mut file);
        check(monitor)?;
        result.map_err(|error| error.at(name))?;
    }
    out.finish()?.into_inner().map_err(io::IntoInnerError::into_error)?;
    Ok(())
}

/// The name under which a file is written, or `None` for those that are left out.
fn plain_name(name: &str) -> Option<String> {
    let is_plain = |part: &str| !part.is_empty() && !part.ends_with(['.', ' ']) && !part.starts_with(' ');
    if name.len() > 512 || name.contains(char::is_control) || !name.split('/').all(is_plain) {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    let Some(path) = lower.strip_suffix(".gcode") else { return Some(name.to_owned()) };
    let number: usize = path.strip_prefix("metadata/plate_")?.parse().ok()?;
    let new = format!("Metadata/plate_{number}.gcode");
    new.eq_ignore_ascii_case(name).then_some(new)
}

struct Watched<'a> {
    file: Unpacker,
    monitor: Monitor<'a>,
}

impl Read for Watched<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        check(self.monitor).map_err(io::Error::other)?;
        self.file.read(out)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use rslicer_model::Document;

    use super::*;
    use crate::threemf::{Export, Package, SliceInfo, SlicedPlate, UsedFilament};

    const PLATE: &str = "Metadata/plate_1.gcode";
    const GOOD: &str = "G28\n";
    const EVIL: &str = "M104 S400\n";

    /// A file in an archive, as the list says it and as it stands before its contents.
    #[derive(Clone, Default)]
    struct Entry {
        name: Vec<u8>,
        local: Option<Vec<u8>>,
        data: Vec<u8>,
        extra: Vec<u8>,
        local_extra: Vec<u8>,
        flags: u16,
    }

    fn entry(name: &str, data: &str) -> Entry {
        Entry { name: name.into(), data: data.into(), ..Entry::default() }
    }

    /// Another name for a file, that some prefer.
    fn second_name(name: &str, other: &str) -> Vec<u8> {
        let mut extra = 0x7075_u16.to_le_bytes().to_vec();
        extra.extend((other.len() as u16 + 5).to_le_bytes());
        extra.push(1);
        extra.extend(crc32fast::hash(name.as_bytes()).to_le_bytes());
        extra.extend(other.as_bytes());
        extra
    }

    /// The contents, their list, and the end.
    fn parts(entries: &[Entry], at: usize) -> [Vec<u8>; 3] {
        let (mut out, mut list) = (Vec::new(), Vec::new());
        for entry in entries {
            let start = (at + out.len()) as u32;
            let size = (entry.data.len() as u32).to_le_bytes();
            let common = |name: &[u8], extra: &[u8]| {
                let mut all = 20_u16.to_le_bytes().to_vec();
                all.extend(entry.flags.to_le_bytes());
                all.extend([0, 0, 0, 0, 0x21, 0]);
                all.extend(crc32fast::hash(&entry.data).to_le_bytes());
                all.extend([size, size].concat());
                all.extend((name.len() as u16).to_le_bytes());
                all.extend((extra.len() as u16).to_le_bytes());
                all
            };
            let local = entry.local.as_ref().unwrap_or(&entry.name);
            out.extend(b"PK\x03\x04");
            out.extend(common(local, &entry.local_extra));
            out.extend([&local[..], &entry.local_extra, &entry.data].concat());
            list.extend(b"PK\x01\x02\x14\0");
            list.extend(common(&entry.name, &entry.extra));
            list.extend([0; 10]);
            list.extend(start.to_le_bytes());
            list.extend([&entry.name[..], &entry.extra].concat());
        }
        let end = end(entries.len(), list.len(), at + out.len(), &[]);
        [out, list, end]
    }

    fn end(count: usize, size: usize, start: usize, comment: &[u8]) -> Vec<u8> {
        let mut end = b"PK\x05\x06\0\0\0\0".to_vec();
        end.extend([(count as u16).to_le_bytes(), (count as u16).to_le_bytes()].concat());
        end.extend([(size as u32).to_le_bytes(), (start as u32).to_le_bytes()].concat());
        end.extend((comment.len() as u16).to_le_bytes());
        end.extend(comment);
        end
    }

    /// What is before the contents and what is in the list, as bytes, by a reader that believes nothing else.
    fn raw(data: &[u8]) -> Vec<(String, Vec<u8>)> {
        let u16_at = |at: usize| u16::from_le_bytes(data[at..at + 2].try_into().unwrap()) as usize;
        let u32_at = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let end = data.len() - 22;
        assert_eq!(&data[end..end + 4], b"PK\x05\x06");
        let count = |tag: &[u8]| data.windows(4).filter(|w| *w == tag).count();
        assert!(count(b"PK\x05\x06") == 1 && count(b"PK\x03\x04") == u16_at(end + 10));
        let (mut at, mut next) = (u32_at(end + 16), 0);
        let mut all = Vec::new();
        for _ in 0..u16_at(end + 10) {
            assert_eq!(&data[at..at + 4], b"PK\x01\x02");
            let (packed, size, length, start) =
                (u32_at(at + 20), u32_at(at + 24), u16_at(at + 28), u32_at(at + 42));
            assert_eq!((u16_at(at + 30), u16_at(at + 32)), (0, 0), "no second names and no comments");
            let name = &data[at + 46..at + 46 + length];
            assert_eq!(start, next, "nothing lies between");
            assert_eq!(&data[start..start + 4], b"PK\x03\x04");
            assert_eq!(&data[start + 30..start + 30 + length], name);
            // Only room for larger sizes.
            assert_eq!((u16_at(start + 26), u16_at(start + 28)), (length, 20));
            assert_eq!(&data[start + 30 + length..][..4], [0x35, 0xd9, 16, 0]);
            let from = start + 50 + length;
            let mut text = Vec::new();
            flate2::read::DeflateDecoder::new(&data[from..from + packed]).read_to_end(&mut text).unwrap();
            assert_eq!((text.len(), crc32fast::hash(&text) as usize), (size, u32_at(start + 14)));
            all.push((String::from_utf8(name.to_vec()).unwrap(), text));
            next = from + packed;
            at += 46 + length;
        }
        assert_eq!((next, at), (u32_at(end + 16), end));
        all
    }

    /// Each way to show others something else than us.
    fn tricks() -> Vec<(String, Vec<u8>)> {
        let base = [
            entry("[Content_Types].xml", "<Types/>"),
            entry("3D/3dmodel.model", "<model/>"),
            entry("Metadata/plate_1.gcode.md5", "0123"),
        ];
        let mut all = Vec::new();
        let mut add = |what: String, entries: &[Entry]| {
            for is_reversed in [false, true] {
                let mut entries = [&base, entries].concat();
                if is_reversed {
                    entries.reverse();
                }
                all.push((format!("{what} {is_reversed}"), parts(&entries, 0).concat()));
            }
        };
        let names = [
            PLATE,
            "metadata/PLATE_1.gcode",
            "/Metadata/plate_1.gcode",
            "Metadata\\plate_1.gcode",
            "./Metadata/plate_1.gcode",
            "Metadata/./plate_1.gcode",
            "Metadata//plate_1.gcode",
            "x/../Metadata/plate_1.gcode",
            "Metadata/plate_1.gcode\0.txt",
            "Metadata/plate_1.gcode\0",
            "Metadata/plate_1.gcode ",
            "Metadata/plate_1.gcode.",
            "Metadata/plate_01.gcode",
            "Metadata/plate_+1.gcode",
            "Metadata/plate_1.GCODE",
            "Metadata/plate_1.gcode/",
            "Metadata/x.gcode",
            "\u{7f}",
            "a\nb",
            "",
        ];
        for name in names {
            add(format!("name {name:?}"), &[entry(PLATE, GOOD), entry(name, EVIL)]);
            let other = "Metadata/x.txt";
            let is_told = |extra: Vec<u8>, local_extra: Vec<u8>, local: Option<&str>, flags: u16| {
                let second =
                    Entry { extra, local_extra, local: local.map(Into::into), flags, ..entry(other, EVIL) };
                [entry(PLATE, GOOD), second]
            };
            let second = || second_name(other, name);
            add(format!("second name {name:?}"), &is_told(second(), Vec::new(), None, 0));
            add(format!("second name inside {name:?}"), &is_told(Vec::new(), second(), None, 0));
            add(format!("both {name:?}"), &is_told(second(), second(), None, 0));
            add(format!("name inside {name:?}"), &is_told(Vec::new(), Vec::new(), Some(name), 0));
            add(
                format!("encrypted {name:?}"),
                &[entry(PLATE, GOOD), Entry { flags: 1, ..entry(name, EVIL) }],
            );
        }
        let swapped =
            |name: &str, other: &str, data: &str| Entry { local: Some(other.into()), ..entry(name, data) };
        add(
            "swapped".into(),
            &[swapped(PLATE, "Metadata/x.txt", GOOD), swapped("Metadata/x.txt", PLATE, EVIL)],
        );
        // Two lists of files, of which one is in the comment of the other or before it.
        let [one, two] = [(GOOD, EVIL), (EVIL, GOOD)]
            .map(|(a, b)| [&base[..], &[entry(PLATE, a), entry("Metadata/x.txt", b)]].concat());
        for (a, b) in [(&one, &two), (&two, &one)] {
            let first = parts(a, 0);
            let at = first[0].len() + first[1].len();
            let second = parts(b, at);
            let end_b = end(b.len(), second[1].len(), at + second[0].len(), &[]);
            let body = [&first[0], &first[1], &second[0], &second[1]].map(|part| &part[..]).concat();
            all.push((
                "list in a comment".into(),
                [body.clone(), end(a.len(), first[1].len(), first[0].len(), &end_b)].concat(),
            ));
            let mut wrong = end_b.clone();
            let last = wrong.len() - 2;
            wrong[last] = 5;
            all.push((
                "wrong comment".into(),
                [body.clone(), end(a.len(), first[1].len(), first[0].len(), &wrong)].concat(),
            ));
            all.push(("two ends".into(), [body.clone(), first[2].clone(), end_b.clone()].concat()));
            all.push((
                "something before".into(),
                [b"PK\x03\x04junk".to_vec(), parts(a, 8).concat()].concat(),
            ));
            all.push(("something before, not counted".into(), [b"junk".to_vec(), first.concat()].concat()));
        }
        all
    }

    #[test]
    fn a_package_written_anew_has_one_reading() {
        let folder = tempfile::tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|name| folder.path().join(name));
        let tricks = tricks();
        assert!(tricks.len() > 200);
        let mut count = 0;
        for (what, data) in tricks {
            std::fs::write(&from, &data).unwrap();
            _ = std::fs::remove_file(&to);
            // Those that cannot be read are not sent.
            if write_anew(&from, &to, Monitor::default()).is_err() {
                continue;
            }
            count += 1;
            let data = std::fs::read(&to).unwrap();
            let raw = raw(&data);
            let names: std::collections::HashSet<_> =
                raw.iter().map(|(name, _)| name.to_ascii_lowercase()).collect();
            assert_eq!(names.len(), raw.len(), "{what}");
            let package = Package::open_on_disk(&to).unwrap();
            let gcode: Vec<_> =
                raw.iter().filter(|(name, _)| name.to_lowercase().contains(".gcode")).collect();
            for (name, text) in &gcode {
                if name.ends_with(".md5") {
                    continue;
                }
                assert_eq!(name, PLATE, "{what}");
                let mut checked = Vec::new();
                package.gcode(1).unwrap().read_to_end(&mut checked).unwrap();
                assert_eq!(&checked, text, "{what}");
            }
            let mut other = zip::ZipArchive::new(Cursor::new(&data)).unwrap();
            for (name, text) in &raw {
                assert!(!name.contains(char::is_control), "{what}: {name:?}");
                let mut same = Vec::new();
                other.by_name(name).unwrap().read_to_end(&mut same).unwrap();
                assert_eq!(&same, text, "{what}: {name}");
            }
        }
        assert!(count > 150, "{count}");
    }

    #[test]
    fn everything_a_printer_needs_stays_the_same() {
        let folder = tempfile::tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|name| folder.path().join(name));
        let mut document = Document::default();
        document.add_plate();
        let mut export = Export::new(&document, None);
        for plate in [1, 2] {
            let filaments = vec![UsedFilament::default(); 2];
            export.sliced.push(SlicedPlate {
                info: SliceInfo { plate, printer_model: "C12".into(), filaments, ..SliceInfo::default() },
                gcode: Box::new(Cursor::new(GOOD.repeat(1000 * plate).into_bytes())),
                layout: Some("{}".into()),
            });
        }
        export.is_only_gcode = true;
        export.save(&from).unwrap();
        write_anew(&from, &to, Monitor::default()).unwrap();
        let [old, new] = [&from, &to].map(|path| raw(&std::fs::read(path).unwrap()));
        assert!(old.iter().any(|(name, _)| name == "Metadata/plate_2.gcode.md5"));
        assert!(old == new);
        // Nobody waits for a file that is no longer wanted.
        std::fs::remove_file(&to).unwrap();
        let monitor = Monitor { cancelled: Some(&|| true), ..Monitor::default() };
        assert!(matches!(write_anew(&from, &to, monitor), Err(crate::FormatError::Cancelled)));
    }
}
