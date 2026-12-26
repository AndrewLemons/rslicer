//! Fetched libraries in one file each, so that a start of the program does not read thousands of them.
//!
//! ```text
//! hash of the folder     32 bytes, the [`ContentHash`] that the user agreed to
//! hash of the pack       32 bytes, SHA-256
//! pack                   see [`pack`](crate::pack)
//! ```
//!
//! What is in use is then exactly what was agreed to, even if somebody changes the folder later. Otherwise this only saves
//! time: whatever is wrong with such a file, the folder is read instead, and packed again if it is still what
//! was agreed to.

use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{ContentHash, SourceError, Sources};
use crate::library::{Library, LibraryError};
use crate::names::LibraryId;
use crate::pack::{self, Quality};

const PACKS: &str = ".packs";
const HASH: usize = 32;

impl Sources {
    fn pack_file(&self, id: &LibraryId) -> PathBuf {
        self.fetched().join(PACKS).join(id.as_str())
    }

    /// Opens a library that was fetched and agreed to.
    pub(super) fn open_fetched(
        &self,
        id: &LibraryId,
        hash: ContentHash,
        folder: &Path,
    ) -> Result<Library, LibraryError> {
        // Without the folder there is nothing that was agreed to.
        if folder.is_dir()
            && let Some(library) = read(&self.pack_file(id), hash)
        {
            return Ok(library.with_folder(folder));
        }
        let library = Library::open_folder(folder)?;
        // Somebody may have changed the folder. Then it is used as it is, but must not pass for what was agreed to.
        if ContentHash::of_folder(folder)? == hash {
            self.write(id, hash, &library);
        }
        Ok(library)
    }

    /// Packs a library that was just agreed to.
    pub(super) fn pack(&self, id: &LibraryId, hash: ContentHash) {
        match Library::open_folder(&self.current(id)) {
            Ok(library) => self.write(id, hash, &library),
            Err(error) => tracing::warn!(library = %id, "the library cannot be packed: {error}"),
        }
    }

    fn write(&self, id: &LibraryId, hash: ContentHash, library: &Library) {
        // A pack has no place for what is wrong with a library, which people should go on to see.
        if !library.problems().is_empty() || !library.manifest_problems().is_empty() {
            return;
        }
        let path = self.pack_file(id);
        let write = || -> Result<(), Box<dyn std::error::Error>> {
            let pack = pack::presets(library, Quality::Fast)?;
            let folder = self.fetched().join(PACKS);
            std::fs::create_dir_all(&folder)?;
            let mut file = tempfile::NamedTempFile::new_in(&folder)?;
            for part in [hash.bytes().as_slice(), &Sha256::digest(&pack), &pack] {
                file.write_all(part)?;
            }
            // Other programs see the old file or the new one, but never a part.
            file.persist(&path)?;
            Ok(())
        };
        if let Err(error) = write() {
            tracing::warn!(library = %id, "the library is not packed, which only costs time: {error}");
        }
    }

    pub(super) fn discard_pack(&self, id: &LibraryId) -> Result<(), SourceError> {
        let path = self.pack_file(id);
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(SourceError::file(&path, error))
            }
            _ => Ok(()),
        }
    }
}

/// `None` if there is no pack of this content that can be used.
fn read(path: &Path, expected: ContentHash) -> Option<Library> {
    let mut data = std::fs::read(path).ok()?;
    let (content, rest) = data.split_first_chunk::<HASH>()?;
    let (sum, pack) = rest.split_first_chunk::<HASH>()?;
    if content != expected.bytes() || *sum != <[u8; HASH]>::from(Sha256::digest(pack)) {
        return None;
    }
    data.drain(..2 * HASH);
    // One of another version of the program has the wrong format.
    Library::from_pack(data).ok()
}
