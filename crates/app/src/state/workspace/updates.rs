//! Newer versions of the app, and where the project lives on the web.
//!
//! The app asks GitHub for the latest release at most once a day, unless the user switched that off. The request says which
//! program and version asks, and nothing else. Nothing is downloaded or installed: the user is shown the page of the release.

use std::time::{SystemTime, UNIX_EPOCH};

use rslicer_presets::compare_versions;
use rslicer_presets::sources::{Fetch, FetchError};
use serde_json::Value;
use url::Url;

use super::{Done, NoteAction, NoteKind, Workspace};
use crate::jobs::JobKey;

/// The home of the project.
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// In seconds, between two checks that nobody asked for.
const INTERVAL: u64 = 24 * 60 * 60;
/// The answer has the notes of the release in it.
const MAX_ANSWER: u64 = 1 << 20;
const MAX_VERSION: usize = 40;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Release {
    pub version: String,
    pub page: String,
}

/// The page for reporting a problem, with what the app knows about itself filled in.
pub fn report_page() -> String {
    let mut page = Url::parse(REPOSITORY).expect("an address");
    page.path_segments_mut().expect("a web address").extend(["issues", "new"]);
    let system = format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH);
    page.query_pairs_mut()
        .append_pair("template", "bug_report.yml")
        .append_pair("version", VERSION)
        .append_pair("system", &system);
    page.into()
}

/// The latest release if it is newer than this program. Without any release there is none.
fn newer(fetch: &dyn Fetch) -> Result<Option<Release>, FetchError> {
    let address = REPOSITORY.replace("https://github.com/", "https://api.github.com/repos/");
    let address = Url::parse(&format!("{address}/releases/latest")).expect("an address");
    let answer = match fetch.get(&address, MAX_ANSWER) {
        Err(FetchError::NotFound(_)) => return Ok(None),
        answer => answer?,
    };
    release(&answer)
        .map(|release| compare_versions(&release.version, VERSION).is_gt().then_some(release))
        .ok_or_else(|| FetchError::Failed {
            host: "GitHub".into(),
            reason: "the answer makes no sense".into(),
        })
}

fn release(answer: &[u8]) -> Option<Release> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    let version = answer["tag_name"].as_str()?.trim_start_matches('v');
    let is_plain = version.starts_with(|c: char| c.is_ascii_digit())
        && version.len() <= MAX_VERSION
        && version.chars().all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c));
    let page = format!("{REPOSITORY}/releases/tag/v{version}");
    is_plain.then(|| Release { version: version.into(), page })
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

impl Workspace {
    /// Looks for a newer version if it is time to and the user has nothing against it.
    pub fn look_for_new_version(&mut self) {
        // A clock that was set back must not keep the app from ever looking again.
        let is_recent = now().checked_sub(self.prefs.last_update_check).is_some_and(|past| past < INTERVAL);
        if self.prefs.checks_for_updates && !is_recent {
            self.ask_for_newest(false);
        }
    }

    /// Looks for a newer version, and says what came of it in any case if the user `asked`.
    pub(super) fn ask_for_newest(&mut self, asked: bool) {
        let place = self.shelf.place();
        self.jobs.start(JobKey::Updates, "Checking for updates", move |_| {
            Done::Newest(asked, newer(place.web()).map_err(|error| error.to_string()))
        });
    }

    pub(super) fn found_newest(&mut self, asked: bool, found: Result<Option<Release>, String>) {
        let found = match found {
            Ok(found) => found,
            Err(error) if asked => return self.fail(format!("could not check for updates: {error}")),
            Err(error) => return tracing::debug!(%error, "could not check for updates"),
        };
        self.prefs.last_update_check = now();
        match found {
            // Each version is announced once.
            Some(new) if asked || self.prefs.last_update_seen != new.version => {
                let text = format!("rslicer {} is available. You have {VERSION}", new.version);
                self.note(NoteKind::Info, text, Some(NoteAction::Browse(new.page)));
                self.prefs.last_update_seen = new.version;
            }
            None if asked => {
                self.note(NoteKind::Success, format!("rslicer {VERSION} is the newest version"), None);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tempfile::TempDir;

    use super::super::tests::{settle, with_shelf};
    use super::*;
    use crate::state::command::Command;
    use crate::state::prefs::Prefs;
    use crate::state::shelf::Shelf;

    /// Answers with a release of this name, or as GitHub does if there is none.
    struct GitHub(Option<&'static str>, AtomicUsize);

    impl Fetch for GitHub {
        fn get(&self, address: &Url, _: u64) -> Result<Vec<u8>, FetchError> {
            assert_eq!(address.host_str(), Some("api.github.com"));
            assert!(address.path().starts_with("/repos/") && address.path().ends_with("/releases/latest"));
            self.1.fetch_add(1, Ordering::Relaxed);
            let tag = self.0.ok_or_else(|| FetchError::NotFound(address.clone()))?;
            Ok(format!(r#"{{"tag_name": "{tag}", "html_url": "https://evil.example"}}"#).into_bytes())
        }
    }

    fn with(tag: Option<&'static str>) -> (TempDir, Arc<GitHub>, Workspace) {
        let data = TempDir::new().unwrap();
        let web = Arc::new(GitHub(tag, AtomicUsize::new(0)));
        let shelf = Shelf::open(data.path(), rslicer_library::official(), web.clone());
        let mut w = with_shelf(shelf, Prefs::default());
        w.notes.clear();
        (data, web, w)
    }

    #[test]
    fn a_new_version_is_announced_once_and_looked_for_once_a_day() {
        let (_data, web, mut w) = with(Some("v999.0.0"));
        for _ in 0..2 {
            w.look_for_new_version();
            settle(&mut w);
        }
        assert_eq!((w.notes.len(), web.1.load(Ordering::Relaxed)), (1, 1));
        let page = format!("{REPOSITORY}/releases/tag/v999.0.0");
        assert_eq!(w.notes[0].action, Some(NoteAction::Browse(page)), "never where the answer leads");
        w.prefs.last_update_check = 0;
        w.look_for_new_version();
        settle(&mut w);
        assert_eq!((w.notes.len(), web.1.load(Ordering::Relaxed)), (1, 2));
        w.run(Command::CheckUpdates);
        settle(&mut w);
        assert_eq!(w.notes.len(), 2, "who asks gets an answer");
    }

    #[test]
    fn nobody_is_asked_if_the_user_does_not_want_it() {
        let (_data, web, mut w) = with(Some("v999.0.0"));
        w.prefs.checks_for_updates = false;
        w.look_for_new_version();
        settle(&mut w);
        assert_eq!((w.notes.len(), web.1.load(Ordering::Relaxed)), (0, 0));
    }

    #[test]
    fn nothing_new_is_only_told_to_who_asks() {
        for tag in [None, Some(concat!("v", env!("CARGO_PKG_VERSION"))), Some("v0.0.1")] {
            let (_data, _, mut w) = with(tag);
            w.look_for_new_version();
            settle(&mut w);
            assert_eq!(w.notes, []);
            w.run(Command::CheckUpdates);
            settle(&mut w);
            assert_eq!(w.notes[0].kind, NoteKind::Success);
        }
    }

    #[test]
    fn answers_that_make_no_sense_are_refused() {
        for tag in ["latest", "v1.0\\u202e", "v", "1 2"] {
            assert_eq!(release(format!(r#"{{"tag_name": "{tag}"}}"#).as_bytes()), None, "{tag}");
        }
        assert_eq!(release(b"<html>"), None);
        assert!(release(br#"{"tag_name": "v1.2.0-rc.1"}"#).is_some());
    }

    #[test]
    fn a_report_says_which_version_it_is_about() {
        let page = report_page();
        assert!(page.starts_with(&format!("{REPOSITORY}/issues/new?template=")) && page.contains(VERSION));
    }
}
