//! Unpacks what strangers have packed.
//!
//! Nothing of an archive is trusted: neither sizes nor names, nor that it is a library at all. Only files that
//! libraries consist of are written, and only under names that mean the same on every system.

use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::path::Path;

use super::content;

/// As it is downloaded.
pub const MAX_ARCHIVE: u64 = 64 << 20;
/// All that is unpacked to disk.
pub const MAX_UNPACKED: u64 = 256 << 20;
/// All presets together. In memory, a preset takes up to some hundred times the size of its file while it is read, and
/// ten times later.
pub const MAX_TEXT: u64 = 32 << 20;
/// One preset. Those of manufacturers with the longest G-code have a tenth.
pub const MAX_PRESET: u64 = 256 << 10;
/// One of the other texts.
const MAX_OTHER: u64 = 4 << 20;
/// One picture or model.
pub const MAX_ASSET: u64 = 32 << 20;
/// Files and folders, those that are not needed included.
pub const MAX_ENTRIES: usize = 50_000;
/// What a packed tar may grow to, with everything that is skipped.
const MAX_STREAM: u64 = 1 << 30;
const MAX_NAME: usize = 240;

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error(
        "it is a web page and not an archive; give the address of a .zip or .tar.gz file or of a Git repository"
    )]
    WebPage,
    #[error("it is neither a .zip nor a .tar.gz archive")]
    NoArchive,
    #[error("the archive is damaged: {0}")]
    Damaged(String),
    #[error("the archive has no library.toml at its top")]
    NoManifest,
    #[error("the archive contains several libraries, in {}", .0.join(" and "))]
    Several(Vec<String>),
    #[error("the archive has more than {MAX_ENTRIES} files")]
    TooMany,
    #[error("`{name}` is larger than the {} kB that are allowed", limit >> 10)]
    FileTooLarge { name: String, limit: u64 },
    #[error("unpacked, the {what} of the archive take more than the {} MB that are allowed", limit >> 20)]
    TooLarge { what: &'static str, limit: u64 },
    #[error("the archive has a file named `{0}`, which leads out of its folder")]
    Escapes(String),
    #[error(
        "the archive has a file named `{0}`, which not every system can store; use letters, digits, `-`, `_` and `.`"
    )]
    BadName(String),
    #[error("the archive has two files named `{0}`")]
    Twice(String),
    #[error("`{0}` in the archive is a link or something else that is not a file")]
    NotAFile(String),
    #[error("cannot unpack: {0}")]
    Write(#[from] std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    File,
    Folder,
    Other,
}

type Visit<'a> = &'a mut dyn FnMut(&str, Kind, &mut dyn Read) -> Result<(), ArchiveError>;

/// Unpacks the library of an archive into an empty folder, and returns how many files were left out because libraries
/// have no such files.
pub(crate) fn unpack(archive: &[u8], folder: &Path) -> Result<usize, ArchiveError> {
    let top = find_top(archive)?;
    let mut names = HashSet::new();
    let (mut total, mut text) = (0, 0);
    let mut skipped = 0;
    each(archive, &mut |name, kind, data| {
        let Some(name) = plain(name)?.strip_prefix(&top).map(str::to_owned) else {
            skipped += usize::from(kind == Kind::File);
            return Ok(());
        };
        let Some(role) = content::role(&name) else {
            skipped += usize::from(kind == Kind::File);
            return Ok(());
        };
        match kind {
            Kind::Folder => return Ok(()),
            Kind::Other => return Err(ArchiveError::NotAFile(shown(&name))),
            Kind::File => {}
        }
        if !is_portable(&name) {
            return Err(ArchiveError::BadName(shown(&name)));
        }
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(ArchiveError::Twice(name));
        }
        let limit = match role {
            content::Role::Preset => MAX_PRESET,
            content::Role::Asset => MAX_ASSET,
            content::Role::Other => MAX_OTHER,
        };
        let mut raw = Vec::new();
        data.take(limit + 1).read_to_end(&mut raw).map_err(damaged)?;
        let size = raw.len() as u64;
        if size > limit {
            return Err(ArchiveError::FileTooLarge { name, limit });
        }
        total += size;
        if role != content::Role::Asset {
            text += size;
        }
        if text > MAX_TEXT {
            return Err(ArchiveError::TooLarge { what: "presets", limit: MAX_TEXT });
        }
        if total > MAX_UNPACKED {
            return Err(ArchiveError::TooLarge { what: "files", limit: MAX_UNPACKED });
        }
        let path = folder.join(&name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // It fails if something is there under a name that this system takes for the same.
        std::io::Write::write_all(&mut std::fs::File::create_new(&path)?, &raw)?;
        Ok(())
    })?;
    Ok(skipped)
}

/// The folder in the archive that is the library: its top, or the only folder there with a manifest, as Git services
/// put everything into one that they name.
fn find_top(archive: &[u8]) -> Result<String, ArchiveError> {
    let mut tops = Vec::new();
    each(archive, &mut |name, kind, _| {
        let name = plain(name)?;
        let top = name.strip_suffix(crate::MANIFEST);
        if kind == Kind::File
            && let Some(top) = top.filter(|top| top.is_empty() || top.find('/') == Some(top.len() - 1))
            && !tops.iter().any(|other| other == top)
        {
            tops.push(top.to_owned());
        }
        Ok(())
    })?;
    if tops.iter().any(String::is_empty) {
        return Ok(String::new());
    }
    match tops.len() {
        0 => Err(ArchiveError::NoManifest),
        1 => Ok(tops.remove(0)),
        _ => Err(ArchiveError::Several(tops.iter().take(5).map(|top| shown(top)).collect())),
    }
}

/// Refuses names that lead elsewhere, whether the file is needed or not: honest archives have none.
fn plain(name: &str) -> Result<&str, ArchiveError> {
    let mut rest = name;
    // `tar czf presets.tar.gz .` writes all names like this.
    while let Some(shorter) = rest.strip_prefix("./") {
        rest = shorter;
    }
    let has_drive = rest.as_bytes().get(1) == Some(&b':');
    if rest.starts_with(['/', '\\']) || has_drive || rest.split(['/', '\\']).any(|part| part == "..") {
        return Err(ArchiveError::Escapes(shown(name)));
    }
    Ok(rest)
}

/// Whether a path is the same on every system, whatever that does with capitals and accents.
pub(crate) fn is_portable(path: &str) -> bool {
    path.len() <= MAX_NAME
        && path.split('/').all(|part| {
            let is_allowed = |c: char| c.is_ascii_alphanumeric() || " ._-+()&,@=#'".contains(c);
            let stem = part.split('.').next().unwrap_or(part).trim_end().to_ascii_lowercase();
            let is_device = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
                || (["com", "lpt"].iter().any(|port| stem.strip_prefix(port).is_some_and(is_digit)));
            !part.is_empty()
                && part.chars().all(is_allowed)
                && !part.starts_with([' ', '.'])
                && !part.ends_with([' ', '.'])
                && !is_device
        })
}

fn is_digit(text: &str) -> bool {
    text.len() == 1 && text.bytes().all(|b| b.is_ascii_digit())
}

/// A name for a message.
fn shown(name: &str) -> String {
    rslicer_config::names::clean_name(name)
}

fn damaged(error: impl std::fmt::Display) -> ArchiveError {
    ArchiveError::Damaged(shown(&error.to_string()))
}

fn each(archive: &[u8], visit: Visit) -> Result<(), ArchiveError> {
    if archive.starts_with(b"PK\x03\x04") {
        each_zip(archive, visit)
    } else if archive.starts_with(&[0x1f, 0x8b]) {
        each_tar(archive, visit)
    } else if archive.trim_ascii_start().starts_with(b"<") {
        Err(ArchiveError::WebPage)
    } else {
        Err(ArchiveError::NoArchive)
    }
}

fn each_zip(archive: &[u8], visit: Visit) -> Result<(), ArchiveError> {
    // Each entry of the directory takes some hundred bytes of memory as soon as the archive is opened. Counting their marks
    // takes none.
    if memchr::memmem::find_iter(archive, b"PK\x01\x02").nth(MAX_ENTRIES).is_some() {
        return Err(ArchiveError::TooMany);
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(archive)).map_err(damaged)?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(damaged)?;
        let name = String::from_utf8(entry.name_raw().to_vec());
        let name =
            name.map_err(|error| ArchiveError::BadName(shown(&String::from_utf8_lossy(error.as_bytes()))))?;
        let kind = if entry.is_symlink() {
            Kind::Other
        } else if name.ends_with('/') {
            Kind::Folder
        } else {
            Kind::File
        };
        visit(&name, kind, &mut entry)?;
    }
    Ok(())
}

fn each_tar(archive: &[u8], visit: Visit) -> Result<(), ArchiveError> {
    let stream = Limited { inner: flate2::bufread::MultiGzDecoder::new(archive), left: MAX_STREAM };
    let mut tar = tar::Archive::new(stream);
    let error = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::FileTooLarge => ArchiveError::TooLarge { what: "contents", limit: MAX_STREAM },
        _ => damaged(error),
    };
    // Long names are in entries of their own before the file. The crate would read them whole, whatever their size.
    let mut long_name: Option<Vec<u8>> = None;
    let entries = tar.entries().map_err(damaged)?.raw(true);
    for (count, entry) in entries.enumerate() {
        if count >= MAX_ENTRIES {
            return Err(ArchiveError::TooMany);
        }
        let mut entry = entry.map_err(error)?;
        let kind = entry.header().entry_type();
        if kind.is_gnu_longname() || kind.is_pax_local_extensions() {
            let mut raw = Vec::new();
            (&mut entry).take(64 << 10).read_to_end(&mut raw).map_err(error)?;
            if kind.is_gnu_longname() {
                raw.truncate(raw.iter().position(|b| *b == 0).unwrap_or(raw.len()));
                long_name = Some(raw);
            } else if let Some(name) = pax_path(&raw) {
                long_name = Some(name.to_vec());
            }
            continue;
        }
        if kind.is_pax_global_extensions() || kind.is_gnu_longlink() {
            continue;
        }
        let name = long_name.take().unwrap_or_else(|| entry.header().path_bytes().into_owned());
        let name = std::str::from_utf8(&name)
            .map_err(|_| ArchiveError::BadName(shown(&String::from_utf8_lossy(&name))))?;
        let kind = match kind {
            tar::EntryType::Regular | tar::EntryType::Continuous if name.ends_with('/') => Kind::Folder,
            tar::EntryType::Regular | tar::EntryType::Continuous => Kind::File,
            tar::EntryType::Directory => Kind::Folder,
            _ => Kind::Other,
        };
        visit(name, kind, &mut entry)?;
    }
    Ok(())
}

/// The name in a pax header, which consists of lines such as `21 path=long/name.toml`.
fn pax_path(mut raw: &[u8]) -> Option<&[u8]> {
    let mut path = None;
    while let Some(space) = raw.iter().position(|b| *b == b' ') {
        let len: usize = std::str::from_utf8(&raw[..space]).ok()?.parse().ok()?;
        let line = raw.get(space + 1..len.checked_sub(1)?)?;
        path = line.strip_prefix(b"path=").or(path);
        raw = &raw[len..];
    }
    path
}

/// Fails once more was read than is allowed.
struct Limited<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Limited<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.left = self.left.checked_sub(count as u64).ok_or(std::io::ErrorKind::FileTooLarge)?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    const MANIFEST: (&str, &[u8]) = ("library.toml", b"id = 1");

    fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// Writes the names as they are, which the builder of the crate refuses for bad ones.
    fn header(name: &str, kind: tar::EntryType, size: usize) -> tar::Header {
        let mut header = tar::Header::new_ustar();
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.set_size(size as u64);
        header.set_mode(0o644);
        header.set_cksum();
        header
    }

    fn gzipped(raw: &[u8]) -> Vec<u8> {
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gzip.write_all(raw).unwrap();
        gzip.finish().unwrap()
    }

    fn tarred(files: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (name, kind, data) in files {
            tar.append(&header(name, *kind, data.len()), *data).unwrap();
        }
        gzipped(&tar.into_inner().unwrap())
    }

    /// The files that are unpacked, and how many are not.
    fn unpacked(archive: &[u8]) -> Result<(Vec<String>, usize), ArchiveError> {
        let folder = tempfile::tempdir().unwrap();
        let skipped = unpack(archive, folder.path())?;
        let files = content::files(folder.path()).unwrap();
        Ok((files.into_iter().map(|(name, _)| name).collect(), skipped))
    }

    /// The same files in both formats.
    fn both(files: &[(&str, &[u8])]) -> [Result<(Vec<String>, usize), ArchiveError>; 2] {
        let entries: Vec<_> =
            files.iter().map(|(name, data)| (*name, tar::EntryType::Regular, *data)).collect();
        [unpacked(&zipped(files)), unpacked(&tarred(&entries))]
    }

    #[test]
    fn only_files_of_libraries_are_unpacked() {
        let files: &[(&str, &[u8])] = &[
            ("presets-main/library.toml", b""),
            ("presets-main/filaments/a/b.toml", b""),
            ("presets-main/assets/a/b.png", b""),
            ("presets-main/README.md", b""),
            ("presets-main/.github/workflows/build.yml", b""),
            ("presets-main/printers/run.sh", b""),
            ("presets-main/assets/a.exe", b""),
            ("presets-main/filaments/.hidden.toml", b""),
            ("elsewhere/filaments/c.toml", b""),
        ];
        for result in both(files) {
            let (names, skipped) = result.unwrap();
            assert_eq!(names, ["README.md", "assets/a/b.png", "filaments/a/b.toml", "library.toml"]);
            assert_eq!(skipped, 5);
        }
    }

    #[test]
    fn the_library_is_at_the_top() {
        for result in both(&[("./library.toml", b""), ("./printers/a.toml", b"")]) {
            assert_eq!(result.unwrap().0, ["library.toml", "printers/a.toml"]);
        }
        for result in both(&[("a/b/library.toml", b"")]) {
            assert!(matches!(result, Err(ArchiveError::NoManifest)), "{result:?}");
        }
        for result in both(&[("a/library.toml", b""), ("b/library.toml", b"")]) {
            assert!(matches!(result, Err(ArchiveError::Several(_))), "{result:?}");
        }
    }

    #[test]
    fn names_that_lead_elsewhere_are_refused() {
        for name in [
            "../filaments/a.toml",
            "filaments/../../a.toml",
            "/filaments/a.toml",
            "filaments\\..\\..\\a.toml",
            "C:/filaments/a.toml",
            "\\\\server\\a.toml",
            "x/../../y",
        ] {
            for result in both(&[MANIFEST, (name, b"")]) {
                assert!(matches!(result, Err(ArchiveError::Escapes(_))), "{name}: {result:?}");
            }
        }
    }

    #[test]
    fn names_that_some_systems_cannot_store_are_refused() {
        for name in [
            "filaments/con.toml",
            "filaments/COM1.toml",
            "filaments/nul/a.toml",
            "filaments/a /b.toml",
            "filaments/a./b.toml",
            "filaments/a:b.toml",
            "filaments/a\u{202e}.toml",
            "filaments/e\u{301}.toml",
            "filaments/\u{ff0e}\u{ff0e}/a.toml",
            "filaments//a.toml",
            "filaments/a\nb.toml",
        ] {
            for result in both(&[MANIFEST, (name, b"")]) {
                assert!(matches!(result, Err(ArchiveError::BadName(_))), "{name}: {result:?}");
            }
        }
        for result in both(&[MANIFEST, ("filaments/a.toml", b""), ("filaments/A.toml", b"")]) {
            assert!(matches!(result, Err(ArchiveError::Twice(_))), "{result:?}");
        }
        let long = format!("filaments/{}.toml", "a".repeat(300));
        let result = unpacked(&zipped(&[MANIFEST, (&long, b"")]));
        assert!(matches!(result, Err(ArchiveError::BadName(_))), "{result:?}");
    }

    #[test]
    fn links_and_devices_are_refused() {
        use tar::EntryType;
        for kind in [EntryType::Symlink, EntryType::Link, EntryType::Fifo, EntryType::Char, EntryType::Block]
        {
            let archive =
                tarred(&[("library.toml", EntryType::Regular, b""), ("filaments/a.toml", kind, b"")]);
            let result = unpacked(&archive);
            assert!(matches!(result, Err(ArchiveError::NotAFile(_))), "{kind:?}: {result:?}");
        }
        // Repositories may have links elsewhere.
        let archive = tarred(&[("library.toml", EntryType::Regular, b""), ("docs", EntryType::Symlink, b"")]);
        assert_eq!(unpacked(&archive).unwrap().0, ["library.toml"]);

        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("library.toml", options).unwrap();
        zip.add_symlink("filaments/a.toml", "/etc/passwd", options).unwrap();
        let result = unpacked(&zip.finish().unwrap().into_inner());
        assert!(matches!(result, Err(ArchiveError::NotAFile(_))), "{result:?}");
    }

    #[test]
    fn small_archives_cannot_become_large() {
        let big = vec![b' '; MAX_PRESET as usize + 1];
        for result in both(&[MANIFEST, ("filaments/a.toml", &big)]) {
            assert!(matches!(result, Err(ArchiveError::FileTooLarge { .. })), "{result:?}");
        }
        let names: Vec<_> = (0..129).map(|n| format!("filaments/{n}.toml")).collect();
        let mut files = vec![MANIFEST];
        files.extend(names.iter().map(|name| (name.as_str(), &big[1..])));
        for result in both(&files) {
            assert!(matches!(result, Err(ArchiveError::TooLarge { what: "presets", .. })), "{result:?}");
        }
        // Even what is skipped has to be read in a tar.
        let zeros = std::io::repeat(0).take(MAX_STREAM + (2 << 20));
        let mut raw = Vec::new();
        let gzip = flate2::read::GzEncoder::new(zeros, flate2::Compression::fast());
        let head = header("x.bin", tar::EntryType::Regular, 7 << 30);
        std::io::copy(&mut head.as_bytes().chain(std::io::empty()), &mut raw).unwrap();
        let mut archive = gzipped(&raw);
        { gzip }.read_to_end(&mut archive).unwrap();
        assert!(archive.len() < 16 << 20);
        let result = unpacked(&archive);
        assert!(matches!(result, Err(ArchiveError::TooLarge { what: "contents", .. })), "{result:?}");
    }

    #[test]
    fn the_number_of_files_is_limited() {
        let names: Vec<_> = (0..=MAX_ENTRIES).map(|n| format!("{n}")).collect();
        let files: Vec<(&str, &[u8])> = names.iter().map(|name| (name.as_str(), &b""[..])).collect();
        for result in both(&files) {
            assert!(matches!(result, Err(ArchiveError::TooMany)), "{result:?}");
        }
    }

    #[test]
    fn long_names_in_tars_are_read() {
        use tar::EntryType;
        let gnu = tarred(&[
            ("library.toml", EntryType::Regular, b""),
            ("././@LongLink", EntryType::GNULongName, b"filaments/long.toml\0"),
            ("filaments/lo", EntryType::Regular, b""),
        ]);
        let pax = tarred(&[
            ("pax_global_header", EntryType::XGlobalHeader, b"14 comment=ab\n"),
            ("library.toml", EntryType::Regular, b""),
            ("PaxHeaders/lo", EntryType::XHeader, b"13 mtime=100\n28 path=filaments/long.toml\n"),
            ("filaments/lo", EntryType::Regular, b""),
        ]);
        for archive in [gnu, pax] {
            assert_eq!(unpacked(&archive).unwrap().0, ["filaments/long.toml", "library.toml"]);
        }
        for damaged in
            ["99 path=a\n", "0 path=a\n", "x path=a\n", "9999999999999999999999 path=a\n", " ", "1 "]
        {
            assert_eq!(pax_path(damaged.as_bytes()), None, "{damaged}");
        }
    }

    #[test]
    fn what_is_no_archive_says_so() {
        assert!(matches!(unpacked(b"<!doctype html><p>"), Err(ArchiveError::WebPage)));
        assert!(matches!(unpacked(b"plain"), Err(ArchiveError::NoArchive)));
        assert!(matches!(unpacked(b""), Err(ArchiveError::NoArchive)));
        let whole = zipped(&[MANIFEST, ("filaments/a.toml", b"text")]);
        for len in 4..whole.len() {
            assert!(unpacked(&whole[..len]).is_err(), "{len}");
        }
        let mut whole = tarred(&[("library.toml", tar::EntryType::Regular, b"text")]);
        whole.truncate(whole.len() / 2);
        assert!(matches!(unpacked(&whole), Err(ArchiveError::Damaged(_))));
    }
}
