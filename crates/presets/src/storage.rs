//! Changes to the files of a folder that are done as a whole, survive crashes, and can be taken back byte by byte.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Something went wrong with a file or a folder.
#[derive(Debug, thiserror::Error)]
#[error("{}: {error}", .path.display())]
pub struct StorageError {
    pub path: PathBuf,
    pub error: io::Error,
}

pub(crate) fn failed(path: &Path) -> impl FnOnce(io::Error) -> StorageError {
    let path = path.to_owned();
    |error| StorageError { path, error }
}

type Content = Option<Arc<[u8]>>;

/// One file before and after a change; `None` if there was none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileChange {
    /// From the top of the folder, with `/` between its parts.
    pub path: String,
    pub before: Content,
    pub after: Content,
}

/// What a change made of your presets, down to the bytes of their files. It can be taken back and done again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub(crate) files: Vec<FileChange>,
}

impl Change {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub(crate) fn inverse(&self) -> Self {
        let turn = |file: &FileChange| FileChange {
            path: file.path.clone(),
            before: file.after.clone(),
            after: file.before.clone(),
        };
        Self { files: self.files.iter().rev().map(turn).collect() }
    }

    /// The first file that is not as it was before the change.
    pub(crate) fn conflict(&self, folder: &Path) -> Result<Option<PathBuf>, StorageError> {
        for file in &self.files {
            let path = folder.join(&file.path);
            if read(&path)? != file.before {
                return Ok(Some(path));
            }
        }
        Ok(None)
    }

    /// Writes the files. If that fails, those already written get their old contents back.
    pub(crate) fn write(&self, folder: &Path) -> Result<(), StorageError> {
        // What is new comes first: after a crash there may be too much, but nothing is lost.
        let (new, gone): (Vec<_>, Vec<_>) = self.files.iter().partition(|file| file.after.is_some());
        let sync = if gone.is_empty() { Sync::Soon } else { Sync::Now };
        let mut done: Vec<&FileChange> = Vec::new();
        for file in new.into_iter().chain(gone) {
            if let Err(error) = put(folder, &file.path, &file.after, sync) {
                for file in done.into_iter().rev() {
                    if let Err(error) = put(folder, &file.path, &file.before, Sync::Now) {
                        tracing::error!("a file could not be put back: {error}");
                    }
                }
                return Err(error);
            }
            done.push(file);
        }
        Ok(())
    }
}

/// The content of a file, if there is one.
pub(crate) fn read(path: &Path) -> Result<Content, StorageError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes.into())),
        Err(error) if is_absent(&error) => Ok(None),
        Err(error) => Err(failed(path)(error)),
    }
}

/// Also if what should be its folder is a file.
fn is_absent(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

fn put(folder: &Path, name: &str, content: &Content, sync: Sync) -> Result<(), StorageError> {
    let path = folder.join(name);
    if let Some(content) = content {
        return write_with(&path, content, sync);
    }
    match fs::remove_file(&path) {
        Err(error) if !is_absent(&error) => return Err(failed(&path)(error)),
        _ => {}
    }
    // Folders that are empty now go too, but not those at the top. This fails for those that are not empty.
    let mut parents: Vec<_> = Path::new(name).ancestors().skip(1).collect();
    parents.truncate(parents.len().saturating_sub(2));
    _ = parents.into_iter().try_for_each(|parent| fs::remove_dir(folder.join(parent)));
    Ok(())
}

/// When the disk has to know the new name of a file.
#[derive(Clone, Copy, PartialEq)]
enum Sync {
    Now,
    /// Within moments: until then a crash may bring back the old content, but nothing else. Disks take milliseconds for it, in
    /// which nobody has to wait.
    Soon,
}

/// Replaces a file such that a crash leaves either the old or the new content. Only the user can read it.
pub(crate) fn write(path: &Path, content: &[u8]) -> Result<(), StorageError> {
    write_with(path, content, Sync::Now)
}

/// As [`write`], without waiting until the disk has it for good.
pub(crate) fn write_soon(path: &Path, content: &[u8]) -> Result<(), StorageError> {
    write_with(path, content, Sync::Soon)
}

/// Has the content of a file on the disk before anything that is written after it.
fn sync_before_others(file: &File) -> io::Result<()> {
    // What `sync_all` asks of a Mac empties the cache of the disk, which takes ten times as long.
    #[cfg(target_os = "macos")]
    if nix::fcntl::fcntl(file, nix::fcntl::FcntlArg::F_BARRIERFSYNC).is_ok() {
        return Ok(());
    }
    // Not all kinds of disks know it.
    file.sync_all()
}

fn write_with(path: &Path, content: &[u8], sync: Sync) -> Result<(), StorageError> {
    let folder = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder).map_err(failed(folder))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // Files that begin with a dot are no presets, so a draft that is left behind does no harm.
    let draft = folder.join(format!(".{name}.{}.tmp", std::process::id()));
    let write = || {
        let mut options = File::options();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&draft)?;
        file.write_all(content)?;
        match sync {
            Sync::Now => file.sync_all()?,
            Sync::Soon => sync_before_others(&file)?,
        }
        drop(file);
        fs::rename(&draft, path)?;
        #[cfg(unix)]
        {
            let folder = File::open(folder)?;
            if sync == Sync::Now {
                return folder.sync_all();
            }
            std::thread::spawn(move || {
                if let Err(error) = folder.sync_all() {
                    tracing::warn!(%error, "a folder may lose its last change in a crash");
                }
            });
        }
        #[cfg(not(unix))]
        let _ = sync;
        Ok(())
    };
    write().map_err(|error| {
        _ = fs::remove_file(&draft);
        failed(path)(error)
    })
}

/// Keeps a copy of a file as `<folder>/backups/<name> <date>.toml`, and returns where it is.
pub(crate) fn back_up(folder: &Path, name: &str, content: &[u8]) -> Result<PathBuf, StorageError> {
    let stem = name.strip_suffix(".toml").unwrap_or(name);
    let time = chrono::Local::now().format("%Y-%m-%d %H%M%S");
    let mut number = 1;
    loop {
        let again = if number == 1 { String::new() } else { format!(" {number}") };
        let path = folder.join(format!("backups/{stem} {time}{again}.toml"));
        if path.try_exists().map_err(failed(&path))? {
            number += 1;
            continue;
        }
        write(&path, content)?;
        return Ok(path);
    }
}

/// Keeps other instances of the program from changing the folder until it is dropped.
#[derive(Debug)]
pub(crate) struct FolderLock(#[expect(dead_code, reason = "closing it gives the lock back")] File);

impl FolderLock {
    pub fn take(folder: &Path) -> Result<Self, StorageError> {
        fs::create_dir_all(folder).map_err(failed(folder))?;
        let path = folder.join(".lock");
        let file = File::options().write(true).create(true).truncate(false).open(&path);
        let file = file.map_err(failed(&path))?;
        match file.lock() {
            Ok(()) => {}
            // Some network drives cannot lock. That must not keep anyone from saving.
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                tracing::warn!("cannot lock {}", path.display());
            }
            Err(error) => return Err(failed(&path)(error)),
        }
        Ok(Self(file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(path: &str, before: Option<&str>, after: Option<&str>) -> FileChange {
        let content = |text: Option<&str>| text.map(|text| text.as_bytes().into());
        FileChange { path: path.into(), before: content(before), after: content(after) }
    }

    #[test]
    fn changes_go_both_ways() {
        let folder = tempfile::tempdir().unwrap();
        let (a, b) = (folder.path().join("filaments/x/a.toml"), folder.path().join("filaments/b.toml"));
        write(&a, b"a").unwrap();
        let files =
            vec![change("filaments/x/a.toml", Some("a"), None), change("filaments/b.toml", None, Some("b"))];
        let change = Change { files };
        assert_eq!(change.conflict(folder.path()).unwrap(), None);
        change.write(folder.path()).unwrap();
        assert!(!a.parent().unwrap().exists(), "the folder went with its last file");
        assert_eq!(fs::read(&b).unwrap(), b"b");
        assert!(change.conflict(folder.path()).unwrap().is_some(), "it cannot be done twice");
        let back = change.inverse();
        assert_eq!(back.conflict(folder.path()).unwrap(), None);
        back.write(folder.path()).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"a");
        assert!(!b.exists() && b.parent().unwrap().exists());
        assert_eq!(back.inverse(), change);
    }

    #[test]
    fn a_change_that_fails_leaves_nothing() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir_all(folder.path().join("filaments/b.toml/in the way")).unwrap();
        let files =
            vec![change("filaments/a.toml", None, Some("a")), change("filaments/b.toml", None, Some("b"))];
        Change { files }.write(folder.path()).unwrap_err();
        assert!(!folder.path().join("filaments/a.toml").exists());
    }

    #[test]
    fn backups_never_replace_each_other() {
        let folder = tempfile::tempdir().unwrap();
        let mut backups = std::collections::BTreeSet::new();
        for text in ["one", "two", "three"] {
            let backup = back_up(folder.path(), "filaments/pla.toml", text.as_bytes()).unwrap();
            assert_eq!(fs::read_to_string(&backup).unwrap(), text);
            backups.insert(backup);
        }
        assert_eq!(backups.len(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("deep/a.toml");
        write(&path, b"one").unwrap();
        write(&path, b"two").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
}
