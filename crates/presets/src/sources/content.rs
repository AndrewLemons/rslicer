//! The files that a library consists of.

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use sha2::{Digest, Sha256};

use crate::library::{LibraryError, files_below};
use crate::manifest::MANIFEST;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Preset,
    Asset,
    /// The manifest, and texts for people.
    Other,
}

const TEXTS: [&str; 6] = [MANIFEST, "interop/orca.toml", "README.md", "LICENSE", "LICENSE.md", "LICENSE.txt"];
/// Pictures and models that the program can open.
const ASSETS: [&str; 5] = ["png", "jpg", "jpeg", "svg", "stl"];

/// What a file is for the library that has it at this path. Libraries may have other files, but nothing reads them.
pub(crate) fn role(path: &str) -> Option<Role> {
    if TEXTS.contains(&path) {
        return Some(Role::Other);
    }
    let (top, rest) = path.split_once('/')?;
    // As `files_below` has it.
    if rest.split('/').any(|part| part.starts_with('.')) {
        return None;
    }
    let (_, extension) = rest.rsplit_once('.')?;
    match top {
        "printers" | "filaments" | "processes" => (extension == "toml").then_some(Role::Preset),
        "assets" => ASSETS.contains(&extension.to_ascii_lowercase().as_str()).then_some(Role::Asset),
        _ => None,
    }
}

/// All files of a library folder that count, sorted by their paths in it.
pub(crate) fn files(folder: &Path) -> Result<Vec<(String, PathBuf)>, LibraryError> {
    let mut files = Vec::new();
    for top in ["assets", "filaments", "interop", "printers", "processes"] {
        files.extend(files_below(folder, top)?);
    }
    files.retain(|(name, _)| role(name).is_some());
    let texts =
        TEXTS.iter().filter(|name| !name.contains('/')).map(|name| (String::from(*name), folder.join(name)));
    files.extend(texts.filter(|(_, path)| path.symlink_metadata().is_ok_and(|data| data.is_file())));
    files.sort_unstable();
    Ok(files)
}

/// SHA-256 over all files of a library, so that it is the same for the same content, however it was packed.
///
/// Git services pack a repository anew when they are asked for it, and the result may differ each time.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn of_folder(folder: &Path) -> Result<Self, LibraryError> {
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 64 << 10];
        for (name, path) in files(folder)? {
            let failed = |error| LibraryError::Folder { path: path.clone(), error };
            let mut file = std::fs::File::open(&path).map_err(failed)?;
            let mut content = Sha256::new();
            loop {
                match file.read(&mut buffer).map_err(failed)? {
                    0 => break,
                    count => content.update(&buffer[..count]),
                }
            }
            // Both parts have an end that nothing in them can imitate.
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            hash.update(content.finalize());
        }
        Ok(Self(hash.finalize().into()))
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use fmt::Write;
    bytes.iter().fold(String::new(), |mut text, byte| {
        _ = write!(text, "{byte:02x}");
        text
    })
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

impl fmt::Debug for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentHash({self})")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("expected 64 digits of a SHA-256 hash")]
pub struct HashError;

impl FromStr for ContentHash {
    type Err = HashError;

    fn from_str(text: &str) -> Result<Self, HashError> {
        let mut bytes = [0; 32];
        if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(HashError);
        }
        for (byte, digits) in bytes.iter_mut().zip(text.as_bytes().chunks(2)) {
            let digits = std::str::from_utf8(digits).map_err(|_| HashError)?;
            *byte = u8::from_str_radix(digits, 16).map_err(|_| HashError)?;
        }
        Ok(Self(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_is_that_of_what_counts() {
        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = folder.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let hash = || ContentHash::of_folder(folder.path()).unwrap();
        write("library.toml", "a");
        write("filaments/a.toml", "b");
        let before = hash();
        write(".git/config", "x");
        write("filaments/notes.txt", "x");
        assert_eq!(hash(), before);
        write("filaments/a.toml", "c");
        let changed = hash();
        assert_ne!(changed, before);
        std::fs::rename(folder.path().join("filaments/a.toml"), folder.path().join("filaments/b.toml"))
            .unwrap();
        assert_ne!(hash(), changed);
        assert_eq!(changed.to_string().parse(), Ok(changed));
        assert!("12".parse::<ContentHash>().is_err());
    }
}
