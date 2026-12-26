//! Whether somebody changed the files that are read in place.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use super::{Sources, content};
use crate::names::LibraryId;

/// What the files of the libraries were like that are read in place: folders that were added, and the user's own. Compare it with
/// a later one.
///
/// It goes by the size and time of each file and not by its content, so that asking takes little.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiskState(BTreeMap<LibraryId, [u8; 32]>);

impl DiskState {
    /// The libraries that are not the same in both, or are only in one.
    pub fn changed<'a>(&'a self, before: &'a Self) -> impl Iterator<Item = &'a LibraryId> {
        let is_other = |(id, state): &(&LibraryId, &[u8; 32])| before.0.get(*id) != Some(*state);
        let gone = before.0.keys().filter(|id| !self.0.contains_key(*id));
        self.0.iter().filter(is_other).map(|(id, _)| id).chain(gone)
    }
}

impl Sources {
    /// What the libraries that are read in place look like now. Libraries that were fetched only change through [`Sources`].
    ///
    /// Ask before [`libraries`](Self::libraries), so that nothing is missed that changes in between, and again whenever the
    /// program gets the focus: open the libraries anew if the answer is another. Saving in the user's own library changes it as
    /// well.
    pub fn disk_state(&self) -> DiskState {
        let added = self.added().iter().filter(|one| one.enabled && one.is_agreed());
        let added = added.filter_map(|one| Some((one.id.clone(), state_of(one.folder()?))));
        let own = LibraryId::new(LibraryId::OWN).expect("the id is valid");
        DiskState(added.chain([(own, state_of(&self.own_folder()))]).collect())
    }
}

/// Folders that cannot be read have a state too: it changes once they can be.
fn state_of(folder: &Path) -> [u8; 32] {
    let mut hash = Sha256::new();
    for (name, path) in content::files(folder).unwrap_or_default() {
        let data = path.metadata().ok();
        let time = data.as_ref().and_then(|data| data.modified().ok());
        let time = time.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok()).unwrap_or_default();
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update(data.map_or(0, |data| data.len()).to_le_bytes());
        hash.update(time.as_nanos().to_le_bytes());
    }
    hash.finalize().into()
}
