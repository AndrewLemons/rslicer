//! Presets as they were, for undo.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use crate::catalog::Catalog;
use crate::kind::Kind;
use crate::preset::Origin;
use crate::store::{FolderLock, StoreError, Stored, remove, remove_file, write_atomically};

/// One of the user's presets at some moment, down to the bytes of its files, or that there was none of its name.
#[derive(Clone, Debug)]
pub struct Version {
    kind: Kind,
    name: Arc<str>,
    stored: Option<Box<(Stored, Files)>>,
}

/// The preset and the notes about it, as far as they exist.
type Files = [Option<Vec<u8>>; 2];

fn read(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(StoreError::io(path)(error)),
    }
}

impl Catalog {
    /// Remembers a preset before or after it is changed.
    pub fn version(&self, kind: Kind, name: &str) -> Result<Version, StoreError> {
        let stored = self.own(kind).find(|stored| *stored.preset.name == *name);
        let stored = stored.map(|stored| {
            let path = stored.path.as_ref().filter(|_| stored.preset.origin == Origin::User);
            let files = match path {
                Some(path) => [read(path)?, read(&path.with_extension("info"))?],
                None => [None, None],
            };
            Ok(Box::new((stored.clone(), files)))
        });
        Ok(Version { kind, name: name.into(), stored: stored.transpose()? })
    }

    /// Goes from one version of a preset to another. Fails if it is not in the first one any more, or if others are based
    /// on a preset that would be gone.
    pub fn switch(&mut self, from: &Version, to: &Version) -> Result<(), StoreError> {
        let (kind, name) = (from.kind, &from.name);
        let now = self.version(kind, name)?;
        let look = |version: &Version| {
            version.stored.as_ref().map(|stored| (stored.0.preset.config.clone(), stored.1[0].clone()))
        };
        if to.name != *name || look(&now) != look(from) {
            return Err(StoreError::Changed(name.to_string()));
        }
        let by = self.children(kind, name);
        if to.stored.is_none() && !by.is_empty() {
            return Err(StoreError::InUse { name: name.to_string(), by });
        }
        let path = |version: &Version| {
            let stored = version.stored.as_ref().filter(|stored| stored.0.preset.origin == Origin::User);
            stored.and_then(|stored| stored.0.path.clone())
        };
        let (old, new) = (path(&now), path(to));
        if old.is_some() || new.is_some() {
            let _lock = FolderLock::take(self.folder()?)?;
            if let (Some(path), Some(stored)) = (&new, &to.stored) {
                for (path, bytes) in [path.clone(), path.with_extension("info")].iter().zip(&stored.1) {
                    match bytes {
                        Some(bytes) => write_atomically(path, bytes)?,
                        None => remove_file(path)?,
                    }
                }
            }
            if let Some(old) = old.filter(|old| Some(old) != new.as_ref()) {
                remove(&old)?;
            }
        }
        match &to.stored {
            Some(stored) => {
                let preset = self.insert(stored.0.clone());
                self.update_children(&preset);
            }
            None => self.forget(kind, name),
        }
        Ok(())
    }
}
