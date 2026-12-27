//! Where the programs keep the presets and libraries of the user.

use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum DataFolderError {
    /// Builds for development and tests must not work on the user's own data by accident.
    #[error("this is a build for development, which leaves your own data in {} alone", .0.display())]
    Protected(PathBuf),
    #[error("the name of the data folder is empty")]
    Empty,
    #[error("there is no folder for data on this system")]
    Unknown,
}

/// The folder that was given, or else the usual one of the user, which need not exist. Builds for development and test runs only
/// get the latter with `user_data`.
pub fn data_folder(given: Option<PathBuf>, user_data: bool) -> Result<PathBuf, DataFolderError> {
    let own =
        directories::ProjectDirs::from("com", "lemonyclick", "rslicer").map(|d| d.config_dir().to_owned());
    let is_test = cfg!(test) || std::env::var_os("NEXTEST").is_some();
    let is_guarded = cfg!(debug_assertions) || is_test || is_trial();
    choose(given, own, is_guarded && !user_data)
}

/// Whether this program lies where Cargo puts the builds of other profiles than `release`.
fn is_trial() -> bool {
    let program = std::env::current_exe().ok();
    let folder = program.as_deref().and_then(Path::parent);
    folder.is_some_and(|f| !f.ends_with("release") && f.with_file_name("CACHEDIR.TAG").exists())
}

fn choose(
    given: Option<PathBuf>,
    own: Option<PathBuf>,
    is_guarded: bool,
) -> Result<PathBuf, DataFolderError> {
    if given.as_ref().is_some_and(|given| given.as_os_str().is_empty()) {
        return Err(DataFolderError::Empty);
    }
    let chosen = given.or_else(|| own.clone()).ok_or(DataFolderError::Unknown)?;
    match own {
        Some(own) if is_guarded && real(&chosen).starts_with(real(&own)) => {
            Err(DataFolderError::Protected(own))
        }
        _ => Ok(chosen),
    }
}

/// Without links and `..`, also if the last folders do not exist yet.
fn real(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    path.canonicalize().unwrap_or_else(|_| match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real(parent).join(name),
        _ => path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn development_builds_leave_the_users_data_alone() {
        let folder = tempfile::tempdir().unwrap();
        let own = folder.path().join("own");
        let other = folder.path().join("other");
        let choose = |given: Option<&Path>, is_guarded| {
            choose(given.map(Path::to_owned), Some(own.clone()), is_guarded).ok()
        };
        assert_eq!(choose(None, false), Some(own.clone()));
        assert_eq!(choose(None, true), None);
        assert_eq!(choose(Some(&own), true), None);
        assert_eq!(choose(Some(&own.join("deeper")), true), None);
        assert_eq!(choose(Some(&other), true), Some(other.clone()));
        assert_eq!(choose(Some(Path::new("")), false), None);
        #[cfg(unix)]
        {
            std::fs::create_dir(&own).unwrap();
            std::os::unix::fs::symlink(&own, &other).unwrap();
            assert_eq!(choose(Some(&other), true), None);
        }
        assert!(matches!(data_folder(None, false), Err(DataFolderError::Protected(_))));
    }
}
