//! Copies of unsaved work, for when the application or the computer stops unexpectedly.
//!
//! Each running application has a folder of its own in the data directory and keeps a lock on it. A folder with a project
//! that nobody holds the lock of is left over from a crash. Work the user saved or gave up leaves nothing behind.

use std::fs::File;
use std::io::{self, Read as _};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::*;
use crate::state::salvage::salvage;

/// Work has to rest for this long before a copy is made, and copies are this far apart. Large projects are copied less
/// often, so that this never takes more than a small part of the time.
const REST: Duration = Duration::from_secs(5);
const INTERVAL: Duration = Duration::from_secs(30);
const SHARE: u32 = 20;
/// The system does not wait much longer for an application that it ends.
const LAST: Duration = Duration::from_secs(4);
/// More copies than this are not offered at once, because each keeps a file open. The others wait for another start.
const MOST: usize = 20;
/// A name and a path are shorter.
const LONGEST_ABOUT: u64 = 64 * 1024;
/// Empty folders this old belong to nobody.
const OLD: Duration = Duration::from_secs(24 * 60 * 60);

/// A folder with a copy of a project. Nobody else uses it as long as this exists.
#[derive(Debug)]
pub struct Slot {
    folder: PathBuf,
    _lock: File,
}

/// What a crash left.
#[derive(Debug)]
pub struct Found {
    pub(super) slot: Slot,
    pub name: String,
    /// The file it was opened from or saved to.
    pub file: Option<PathBuf>,
    pub time: SystemTime,
    pub(super) partly_read: bool,
    pub(super) is_settled: bool,
}

/// What there is to know about a copy besides the project itself.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct About {
    version: u32,
    name: String,
    file: Option<PathBuf>,
    partly_read: bool,
    /// Coming back to it needs no question about what the user did or answered.
    is_settled: bool,
}

#[derive(Default)]
pub struct Session {
    /// Where the folders of all sessions are. Without it, nothing is kept.
    root: Option<PathBuf>,
    slot: Option<Slot>,
    /// The state that the copy has.
    state: Option<u64>,
    last: Option<Instant>,
    /// How long it took to write the last copy.
    cost: Duration,
    /// Left by crashes, latest first.
    pub found: Vec<Found>,
}

/// Work that nobody has shared yet is nobody else's business.
fn private_folder(folder: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// The folder keeps others out already, but files can be copied elsewhere with their permissions.
fn own_only(file: &Path) {
    #[cfg(unix)]
    if let Err(error) = std::fs::set_permissions(file, std::os::unix::fs::PermissionsExt::from_mode(0o600)) {
        tracing::warn!(%error, "could not make a copy of unsaved work private");
    }
    #[cfg(not(unix))]
    let _ = file;
}

impl Slot {
    /// Fails if somebody else holds it.
    fn hold(folder: PathBuf) -> io::Result<Self> {
        let path = folder.join("lock");
        // Opening a pipe would wait forever, and a link leads to something that is not ours.
        if path.symlink_metadata().is_ok_and(|there| !there.is_file()) {
            return Err(io::Error::other("the lock is not a file"));
        }
        let lock = File::options().create(true).truncate(false).write(true).open(&path)?;
        lock.try_lock()?;
        #[cfg(unix)]
        lock.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        Ok(Self { folder, _lock: lock })
    }

    fn new(root: &Path) -> io::Result<Self> {
        let now = chrono::Local::now().format("%Y-%m-%d %H%M%S");
        let folder = root.join(format!("{now} {}", std::process::id()));
        private_folder(&folder)?;
        Self::hold(folder)
    }

    pub(super) fn project(&self) -> PathBuf {
        self.folder.join("project.3mf")
    }

    fn about(&self) -> PathBuf {
        self.folder.join("about.json")
    }

    fn remove(self) {
        // Only the files that are ours: nothing else may ever be lost here.
        for file in [self.project(), self.about(), self.folder.join("lock")] {
            _ = std::fs::remove_file(file);
        }
        _ = std::fs::remove_dir(&self.folder);
    }
}

impl Found {
    /// When the copy in a folder was made. Removes folders that nobody has put one into.
    fn time(folder: &Path) -> Option<SystemTime> {
        let project = folder.join("project.3mf").symlink_metadata().ok();
        let Some(time) = project.map(|there| there.is_file().then(|| there.modified().ok())) else {
            let age = folder.metadata().and_then(|m| m.modified()).ok()?.elapsed().ok()?;
            if age > OLD
                && let Ok(slot) = Slot::hold(folder.into())
            {
                slot.remove();
            }
            return None;
        };
        time.flatten()
    }

    fn in_folder(folder: PathBuf, time: SystemTime) -> Option<Self> {
        let slot = Slot::hold(folder).ok()?;
        let mut about = Vec::new();
        if slot.about().symlink_metadata().is_ok_and(|there| there.is_file()) {
            let file = File::open(slot.about());
            _ = file.and_then(|file| file.take(LONGEST_ABOUT).read_to_end(&mut about));
        }
        let about = String::from_utf8_lossy(&about);
        let About { name, file, partly_read, is_settled, .. } = salvage(&about).value;
        let name = if name.is_empty() { "Untitled".into() } else { name };
        Some(Self { slot, name, file, time, partly_read, is_settled })
    }
}

impl Found {
    pub fn folder(&self) -> &Path {
        &self.slot.folder
    }
}

impl Session {
    /// Drops the copy, because the work is saved or given up.
    pub(super) fn clear(&mut self) {
        self.state = None;
        if let Some(slot) = self.slot.take() {
            slot.remove();
        }
    }

    /// Leaves the copy where it is, for another time.
    pub(super) fn release(&mut self) {
        (self.slot, self.state) = (None, None);
    }

    /// Goes on with the copy that the open project comes from.
    pub(super) fn adopt(&mut self, slot: Slot, state: u64) {
        self.slot = Some(slot);
        self.state = Some(state);
    }

    pub(super) fn kept(&mut self, state: u64, result: Result<(), EngineError>) {
        if let Some(started) = self.last {
            self.cost = started.elapsed();
        }
        match result {
            Ok(()) => self.state = Some(state),
            // Said once and tried again later: a full disk must not cover the work with messages.
            Err(error) => tracing::warn!(%error, "could not keep a copy of unsaved work"),
        }
    }

    fn wait(&self) -> Duration {
        let interval = INTERVAL.max(self.cost * SHARE);
        self.last.map_or(Duration::ZERO, |last| interval.saturating_sub(last.elapsed()))
    }
}

impl Workspace {
    /// Keeps copies of unsaved work below the data directory from now on, and finds those that crashes left there.
    pub fn keep_copies(&mut self, data: &Path) {
        let root = data.join("unsaved");
        let entries = std::fs::read_dir(&root).into_iter().flatten().flatten();
        let folders = entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
        let timed = folders.filter_map(|entry| Some((Found::time(&entry.path())?, entry.path())));
        let mut timed: Vec<_> = timed.collect();
        timed.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
        let found = timed.into_iter().filter_map(|(time, folder)| Found::in_folder(folder, time));
        self.session.found = found.take(MOST).collect();
        self.session.root = Some(root);
    }

    /// Opens what a crash left. The rest stays for later.
    pub fn recover(&mut self, index: usize) {
        if index < self.session.found.len() {
            let found = self.session.found.remove(index);
            let path = found.slot.project();
            self.read(Origin { path, recovered: Some(found), digest: None }, None, false);
        }
        self.session.found.clear();
    }

    pub fn forget_found(&mut self, index: usize) {
        if index < self.session.found.len() {
            self.session.found.remove(index).slot.remove();
        }
    }

    /// Drops the copy, because the work is saved or given up.
    pub fn end(&mut self) {
        self.jobs.cancel(JobKey::Keep);
        self.session.clear();
    }

    /// Makes a copy of unsaved work when it is time. Returns when to call again.
    pub(super) fn keep(&mut self) -> Option<Duration> {
        let root = self.session.root.clone()?;
        if !self.has_unsaved_work() {
            self.end();
            return None;
        }
        let state = self.history.state();
        if self.session.state == Some(state) || self.jobs.get(JobKey::Keep).is_some() {
            return None;
        }
        let wait = REST.saturating_sub(self.changed_at.elapsed()).max(self.session.wait());
        if !wait.is_zero() {
            return Some(wait);
        }
        self.write_copy(&root);
        None
    }

    /// Makes a last copy of unsaved work before the application ends, and waits for it for a moment.
    pub fn keep_at_the_end(&mut self) {
        let Some(root) = self.session.root.clone() else { return };
        self.jobs.cancel(JobKey::Keep);
        self.write_copy(&root);
        let start = Instant::now();
        while self.jobs.get(JobKey::Keep).is_some() && start.elapsed() < LAST {
            if self.jobs.take().is_none() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn write_copy(&mut self, root: &Path) -> Option<()> {
        self.session.last = Some(Instant::now());
        if self.session.slot.is_none() {
            match Slot::new(root) {
                Ok(slot) => self.session.slot = Some(slot),
                Err(error) => {
                    tracing::warn!(%error, "could not make a folder for unsaved work");
                    return None;
                }
            }
        }
        let state = self.history.state();
        let slot = self.session.slot.as_ref()?;
        let (path, about_path) = (slot.project(), slot.about());
        let about = About {
            version: 1,
            // Without a file, the first model says best what it was.
            name: match (&self.file, self.document().objects.iter().next()) {
                (Some(file), _) => file_name(file),
                (None, first) => first.map(|o| o.name.clone()).unwrap_or_default(),
            },
            file: self.file.clone(),
            partly_read: self.partly_read.is_some(),
            is_settled: self.is_settled(),
        };
        let (engine, document, presets) =
            (self.engine.clone(), self.document().clone(), self.resolved.clone());
        let addresses = self.shelf.addresses.clone();
        self.jobs.start(JobKey::Keep, "Keeping a copy", move |ctx| {
            let result = (|| {
                let json = serde_json::to_vec_pretty(&about).unwrap_or_default();
                crate::state::disk::write_atomically(&about_path, &json)
                    .map_err(|error| EngineError::Other(error.to_string()))?;
                engine.save(&document, &presets, &addresses, &path, ctx)?;
                own_only(&path);
                Ok(())
            })();
            Done::Kept(state, result)
        });
        Some(())
    }

    #[cfg(test)]
    pub(super) fn keep_now(&mut self) {
        self.changed_at = Instant::now().checked_sub(REST).unwrap_or_else(Instant::now);
        self.session.last = None;
    }
}
