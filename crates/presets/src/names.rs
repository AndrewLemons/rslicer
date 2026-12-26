//! What presets and libraries are called by each other.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

pub use rslicer_config::PresetKind as Kind;
use serde::{Deserialize, Serialize};

/// The folder of a library that holds presets of a kind.
pub(crate) fn folder(kind: Kind) -> &'static str {
    match kind {
        Kind::Printer => "printers",
        Kind::Filament => "filaments",
        Kind::Process => "processes",
    }
}

/// An id breaks the rules for ids.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    #[error("an id cannot be empty")]
    Empty,
    #[error("`{0}` has more than {MAX_LEN} characters")]
    TooLong(String),
    #[error("`{id}` contains `{found}`; ids consist of a-z, 0-9, `.` and `-`{}", if *.slashes { ", with `/` between their parts" } else { "" })]
    Character { id: String, found: char, slashes: bool },
    #[error("each part of `{0}` must begin and end with a letter or a digit")]
    Part(String),
}

/// Ids are file names too, which systems limit to about 255 bytes.
const MAX_LEN: usize = 200;

fn check(id: &str, slashes: bool) -> Result<(), IdError> {
    if id.is_empty() {
        return Err(IdError::Empty);
    }
    if id.len() > MAX_LEN {
        return Err(IdError::TooLong(id.chars().take(40).chain("...".chars()).collect()));
    }
    let is_plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    let is_allowed = |c: char| is_plain(c) || c == '.' || c == '-' || (slashes && c == '/');
    if let Some(found) = id.chars().find(|c| !is_allowed(*c)) {
        return Err(IdError::Character { id: id.into(), found, slashes });
    }
    // This also keeps `..` and hidden files out of paths.
    if id.split('/').any(|part| !part.starts_with(is_plain) || !part.ends_with(is_plain)) {
        return Err(IdError::Part(id.into()));
    }
    Ok(())
}

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident, slashes: $slashes:literal) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(Arc<str>);

        impl $name {
            pub fn new(id: &str) -> Result<Self, IdError> {
                check(id, $slashes).map(|()| Self(id.into()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl FromStr for $name {
            type Err = IdError;

            fn from_str(id: &str) -> Result<Self, IdError> {
                Self::new(id)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(&self.0, f)
            }
        }
    };
}

id_type! {
    /// The key of a preset within its library and kind, such as `bambu/pla-basic`.
    PresetId, slashes: true
}

id_type! {
    /// The key of a library, such as `rslicer`.
    LibraryId, slashes: false
}

impl LibraryId {
    /// The library that comes with the program.
    pub const OFFICIAL: &str = "rslicer";
    /// The library of the user.
    pub const OWN: &str = "my";
    /// What the ids of libraries begin with that hold the presets of a project. A preset in one has the id of the library that
    /// it is from in front of its own: `my/garage`.
    pub const PROJECT: &str = "project-";

    /// Whether the id has a meaning for the program, so that no library from elsewhere can have it.
    pub fn is_reserved(&self) -> bool {
        [Self::OFFICIAL, Self::OWN].contains(&self.as_str()) || self.is_project()
    }

    pub fn is_project(&self) -> bool {
        self.as_str().starts_with(Self::PROJECT)
    }
}

/// How a file names a preset: `bambu/p1s` in its own library, or `rslicer:bambu/p1s` in another.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Reference {
    pub library: Option<LibraryId>,
    pub id: PresetId,
}

impl Reference {
    /// The preset that this means in a file of the library `home`.
    pub fn within(&self, home: &LibraryId) -> PresetKey {
        PresetKey { library: self.library.as_ref().unwrap_or(home).clone(), id: self.id.clone() }
    }

    pub(crate) fn means(&self, home: &LibraryId, key: &PresetKey) -> bool {
        self.id == key.id && *self.library.as_ref().unwrap_or(home) == key.library
    }
}

impl From<PresetId> for Reference {
    fn from(id: PresetId) -> Self {
        Self { library: None, id }
    }
}

impl From<PresetKey> for Reference {
    fn from(key: PresetKey) -> Self {
        Self { library: Some(key.library), id: key.id }
    }
}

impl FromStr for Reference {
    type Err = IdError;

    fn from_str(text: &str) -> Result<Self, IdError> {
        match text.split_once(':') {
            Some((library, id)) => Ok(Self { library: Some(library.parse()?), id: id.parse()? }),
            None => Ok(Self { library: None, id: text.parse()? }),
        }
    }
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(library) = &self.library {
            write!(f, "{library}:")?;
        }
        write!(f, "{}", self.id)
    }
}

/// Names a preset of a known kind among all libraries.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PresetKey {
    pub library: LibraryId,
    pub id: PresetId,
}

impl PresetKey {
    /// Whether a user made the preset: it is in the user's own library, or in a project as a copy from such a library.
    pub fn is_of_user(&self) -> bool {
        let is_copy = || self.id.as_str().split('/').next() == Some(LibraryId::OWN);
        self.library.as_str() == LibraryId::OWN || self.library.is_project() && is_copy()
    }
}

impl fmt::Display for PresetKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.library, self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_follow_their_grammar() {
        for id in ["generic/pla", "bambu/standard-0.20", "p1s", "a/b/c", "3d-fuel/x.2"] {
            assert_eq!(PresetId::new(id).unwrap().as_str(), id);
        }
        for id in ["", "Bambu/pla", "a b", "a//b", "/a", "a/", "../a", "a/..", ".a", "a-", "a_b", "é", "a:b"]
        {
            assert!(PresetId::new(id).is_err(), "{id}");
        }
        assert!(PresetId::new(&"a".repeat(201)).is_err());
        assert!(LibraryId::new("a/b").is_err());
        let error = PresetId::new("PLA/x").unwrap_err().to_string();
        assert_eq!(
            error,
            "`PLA/x` contains `P`; ids consist of a-z, 0-9, `.` and `-`, with `/` between their parts"
        );
    }

    #[test]
    fn some_libraries_have_a_meaning() {
        let is_reserved = |id: &str| LibraryId::new(id).unwrap().is_reserved();
        assert!(["my", "rslicer", "project-0a1b", "project-x"].into_iter().all(is_reserved));
        assert!(!["project", "my-presets", "projects-x"].into_iter().any(is_reserved));
        let is_of_user = |key: &str| {
            let (library, id) = key.split_once(':').unwrap();
            PresetKey { library: library.parse().unwrap(), id: id.parse().unwrap() }.is_of_user()
        };
        assert!(["my:garage", "project-1:my/garage"].into_iter().all(is_of_user));
        assert!(!["project-1:shop/x", "shop:my/x", "project-1:myself/x"].into_iter().any(is_of_user));
    }

    #[test]
    fn references_may_name_a_library() {
        let home = LibraryId::new("my").unwrap();
        let near: Reference = "bambu/p1s".parse().unwrap();
        let far: Reference = "rslicer:bambu/p1s".parse().unwrap();
        assert_eq!(near.within(&home).to_string(), "my:bambu/p1s");
        assert_eq!(far.within(&home).to_string(), "rslicer:bambu/p1s");
        assert_eq!((near.to_string(), far.to_string()), ("bambu/p1s".into(), "rslicer:bambu/p1s".into()));
        assert!(near.means(&home, &near.within(&home)) && !near.means(&home, &far.within(&home)));
        for bad in [":a", "a:", "a:b:c", "a/b:c"] {
            assert!(bad.parse::<Reference>().is_err(), "{bad}");
        }
    }
}
