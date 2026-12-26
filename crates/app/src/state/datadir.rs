//! Where preferences and presets are kept, and what to say when that is not possible.

use std::path::PathBuf;

use rslicer_presets::sources::{DataFolderError, data_folder};

#[derive(Debug, thiserror::Error)]
pub enum DataDirError {
    #[error("{0}; pass --datadir DIR, or --user-data to use it")]
    Protected(DataFolderError),
    #[error("--datadir needs a folder")]
    Missing,
    #[error("{0}; pass --datadir DIR")]
    Unknown(DataFolderError),
}

/// The folder given on the command line, or else the user's, by the rule that all our programs have in common.
pub fn find(given: Option<PathBuf>, user_data: bool) -> Result<PathBuf, DataDirError> {
    data_folder(given, user_data).map_err(|error| match error {
        DataFolderError::Protected(_) => DataDirError::Protected(error),
        DataFolderError::Empty => DataDirError::Missing,
        DataFolderError::Unknown => DataDirError::Unknown(error),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn development_builds_leave_the_users_data_alone() {
        let error = find(None, false).unwrap_err();
        assert!(matches!(error, DataDirError::Protected(_)));
        assert!(
            error.to_string().ends_with("alone; pass --datadir DIR, or --user-data to use it"),
            "{error}"
        );
        assert!(matches!(find(Some("".into()), false), Err(DataDirError::Missing)));
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(find(Some(folder.path().into()), false).unwrap(), folder.path());
    }
}
