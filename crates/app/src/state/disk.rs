//! Writing files so that nothing gets lost.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
#[error("{}: {source}", path.display())]
pub struct DiskError {
    pub path: PathBuf,
    pub source: io::Error,
}

impl DiskError {
    pub fn at(path: &Path) -> impl FnOnce(io::Error) -> Self {
        let path = path.to_owned();
        |source| Self { path, source }
    }
}

/// Replaces a file such that a crash leaves either the old or the new contents.
pub fn write_atomically(path: &Path, contents: &[u8]) -> Result<(), DiskError> {
    let folder = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder).map_err(DiskError::at(folder))?;
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = folder.join(name);
    let write = || {
        let mut options = File::options();
        options.write(true).create(true).truncate(true);
        // Work and preferences are nobody else's business.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temporary)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        #[cfg(unix)]
        File::open(folder)?.sync_all()?;
        Ok(())
    };
    write().map_err(|error| {
        _ = fs::remove_file(&temporary);
        DiskError::at(path)(error)
    })
}

/// Copies a file that is about to be replaced without having been understood to `<name> <date>.<extension>` beside it.
/// Returns where the copy is.
pub fn back_up(path: &Path, extension: &str) -> Result<PathBuf, DiskError> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let time = chrono::Local::now().format("%Y-%m-%d %H%M%S");
    let mut number = 1;
    let backup = loop {
        let again = if number == 1 { String::new() } else { format!(" {number}") };
        let backup = path.with_file_name(format!("{stem} {time}{again}.{extension}"));
        match File::options().write(true).create_new(true).open(&backup) {
            Ok(_) => break backup,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(DiskError::at(&backup)(error)),
        }
    };
    let copy = || {
        fs::copy(path, &backup)?;
        File::open(&backup)?.sync_all()
    };
    if let Err(error) = copy() {
        // What cannot be read can often still be moved.
        fs::rename(path, &backup).map_err(|_| {
            _ = fs::remove_file(&backup);
            DiskError::at(path)(error)
        })?;
    }
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_never_replace_each_other() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("deep").join("a.json");
        write_atomically(&path, b"one").unwrap();
        let first = back_up(&path, "json.bak").unwrap();
        write_atomically(&path, b"two").unwrap();
        let second = back_up(&path, "json.bak").unwrap();
        assert_ne!(first, second);
        assert_eq!((fs::read(first).unwrap(), fs::read(second).unwrap()), (b"one".to_vec(), b"two".to_vec()));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 3, "nothing temporary stays");
    }
}
