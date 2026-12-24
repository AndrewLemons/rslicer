use std::io;

use rslicer_mesh::MeshError;

use crate::archive::TooMuch;

/// Why a file could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    #[error(transparent)]
    Io(io::Error),
    #[error("the archive is damaged: {0}")]
    Zip(zip::result::ZipError),
    /// The file breaks the rules of its format.
    #[error("{place}: {problem}")]
    Damaged {
        /// The part of the file, or its format if it has no parts.
        place: String,
        problem: String,
    },
    /// The file may be fine, but uses something that this version cannot read.
    #[error("not supported: {0}")]
    Unsupported(String),
    #[error("the file does not contain any geometry")]
    Empty,
    /// The contents are out of proportion to the file, as in files made to exhaust memory.
    #[error("{0} is too large")]
    TooLarge(String),
    #[error(transparent)]
    Mesh(MeshError),
    #[error("cancelled")]
    Cancelled,
}

pub type Result<T, E = FormatError> = std::result::Result<T, E>;

impl FormatError {
    pub(crate) fn damaged(place: impl Into<String>, problem: impl Into<String>) -> Self {
        Self::Damaged { place: place.into(), problem: problem.into() }
    }

    /// Says which part of a file has the problem, unless that is known.
    pub(crate) fn at(self, name: &str) -> Self {
        match self {
            Self::Damaged { place, problem } if place.is_empty() => Self::damaged(name, problem),
            Self::TooLarge(_) => Self::TooLarge(name.to_owned()),
            other => other,
        }
    }
}

impl From<io::Error> for FormatError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            _ if error.get_ref().is_some_and(|e| e.is::<TooMuch>()) => {
                Self::TooLarge("what the archive contains".into())
            }
            // From decoders, not from the disk.
            io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::UnexpectedEof => {
                Self::damaged("", error.to_string())
            }
            _ => Self::Io(error),
        }
    }
}

impl From<MeshError> for FormatError {
    fn from(error: MeshError) -> Self {
        match error {
            MeshError::Cancelled => Self::Cancelled,
            error => Self::Mesh(error),
        }
    }
}

impl From<zip::result::ZipError> for FormatError {
    fn from(error: zip::result::ZipError) -> Self {
        match error {
            zip::result::ZipError::Io(error) => Self::from(error).at("the archive"),
            error => Self::Zip(error),
        }
    }
}

/// Stops if the user does not want to wait any longer.
pub(crate) fn check(monitor: rslicer_mesh::Monitor) -> Result<()> {
    if monitor.cancelled.is_some_and(|cancelled| cancelled()) { Err(FormatError::Cancelled) } else { Ok(()) }
}
