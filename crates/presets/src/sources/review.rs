//! Whether a library from elsewhere can be used at all, before anybody is asked about it.

use std::collections::HashMap;
use std::path::Path;

use rayon::prelude::*;

use super::archive::MAX_TEXT_FILE;
use super::content;
use crate::check::{Finding, FindingKind, Severity, check_library};
use crate::libraries::Libraries;
use crate::library::{Library, LibraryError};
use crate::names::{Kind, LibraryId, PresetId};
use crate::{MANIFEST, Manifest};

/// Presets that extend each other in one line. Three or four are usual.
pub const MAX_DEPTH: usize = 16;
/// Settings and fields that this version does not know, in all presets.
pub const MAX_PROBLEMS: usize = 20_000;
/// How many of the texts are read for all presets together, with those of what they extend.
const MAX_INHERITED: u64 = 2 << 30;
/// What the checks compare: the text of all presets with every name of every printer.
const MAX_COMPARED: u64 = 100 << 30;

#[derive(Debug, thiserror::Error)]
pub enum ReviewError {
    #[error(
        "the library is written for a newer version of rslicer (schema {needed}, this one reads {known})"
    )]
    NewerSchema { needed: u32, known: u32 },
    #[error("the library has no presets")]
    Empty,
    #[error("the library is unreasonable: {0}")]
    Excessive(&'static str),
    #[error("the library has mistakes that would break presets; the first of {}: {}", .0.len(), .0[0])]
    Broken(Vec<Finding>),
    #[error(transparent)]
    Library(#[from] LibraryError),
}

/// Reads the manifest and refuses libraries that this program cannot read.
pub(crate) fn manifest(folder: &Path) -> Result<Manifest, ReviewError> {
    let path = folder.join(MANIFEST);
    let text = crate::file::read_text(&path).map_err(LibraryError::Manifest)?;
    let known = rslicer_config::SCHEMA;
    // The rest of the manifest may look different in later versions.
    let document = text.parse::<toml_edit::DocumentMut>().ok();
    let schema = document.and_then(|document| document.get("schema")?.as_integer());
    if let Some(needed) =
        schema.and_then(|schema| u32::try_from(schema).ok()).filter(|schema| *schema > known)
    {
        return Err(ReviewError::NewerSchema { needed, known });
    }
    let (manifest, _) =
        Manifest::parse(&text, MANIFEST).map_err(|error| LibraryError::Manifest(error.into()))?;
    Ok(manifest)
}

/// Checks a library thoroughly and returns what is worth telling. Mistakes that break presets are an error.
///
/// `others` are the libraries that it may name.
pub(crate) fn review(folder: &Path, others: &Libraries) -> Result<Vec<Finding>, ReviewError> {
    let library = Library::open_folder(folder)?;
    if library.entries().is_empty() && library.problems().is_empty() {
        return Err(ReviewError::Empty);
    }
    is_reasonable(folder, &library)?;
    let home = library.id().clone();
    drop(library);
    let mut findings = check_library(folder, others)?;
    let top = format!("{}{}", folder.display(), std::path::MAIN_SEPARATOR);
    for finding in &mut findings {
        if let Some(inner) = finding.file.strip_prefix(&top) {
            finding.file = inner.into();
        }
    }
    let broken: Vec<_> = findings.iter().filter(|finding| breaks(&finding.kind, &home)).cloned().collect();
    if broken.is_empty() { Ok(findings) } else { Err(ReviewError::Broken(broken)) }
}

/// Whether presets cannot be used because of this. Values that this version cannot read are no reason, as they may be meant
/// for a later one.
fn breaks(kind: &FindingKind, home: &LibraryId) -> bool {
    match kind {
        FindingKind::Dangling { field, to, .. } | FindingKind::WrongKind { field, to, .. } => {
            // What else is missing elsewhere may only be newer than what is here.
            to.library == *home || *field == "extends"
        }
        FindingKind::Unreadable(_) | FindingKind::DuplicateId { .. } | FindingKind::Cycle(_) => true,
        _ => false,
    }
}

pub(crate) fn has_errors(findings: &[Finding]) -> bool {
    findings.iter().any(|finding| finding.severity() == Severity::Error)
}

/// Refuses libraries that are made to keep the checks, or lists of presets, busy for hours. All of this takes a time that
/// only grows with the size of the library.
fn is_reasonable(folder: &Path, library: &Library) -> Result<(), ReviewError> {
    let sizes: HashMap<String, u64> = content::files(folder)?
        .into_iter()
        .map(|(name, path)| (name, path.metadata().map_or(0, |data| data.len())))
        .collect();
    if sizes
        .iter()
        .any(|(name, size)| content::role(name) == Some(content::Role::Preset) && *size > MAX_TEXT_FILE)
    {
        return Err(ReviewError::Excessive("a preset has more than 1 MB"));
    }
    let entries: HashMap<(Kind, &PresetId), &crate::Entry> =
        library.entries().iter().map(|entry| ((entry.kind(), &entry.id), entry)).collect();
    let (mut text, mut inherited, mut names) = (0, 0u64, 0u64);
    for entry in library.entries() {
        text += sizes.get(&entry.path()).copied().unwrap_or(0);
        let mut next = Some(entry);
        let mut depth = 0;
        while let Some(one) = next {
            depth += 1;
            if depth > MAX_DEPTH {
                // Also what goes in circles.
                return Err(ReviewError::Excessive("its presets extend each other in too long a line"));
            }
            inherited += sizes.get(&one.path()).copied().unwrap_or(0);
            if entry.kind() == Kind::Printer {
                names += 1 + one.formerly.len() as u64;
            }
            let parent =
                one.extends.as_ref().filter(|to| to.library.as_ref().is_none_or(|l| l == library.id()));
            next = parent.and_then(|parent| entries.get(&(one.kind(), &parent.id)).copied());
        }
    }
    if inherited > MAX_INHERITED || text.saturating_mul(names) > MAX_COMPARED {
        return Err(ReviewError::Excessive("its presets take too long to check"));
    }
    let problems = library.entries().par_iter().map(|entry| {
        // Read again, so that not all of them stay in memory.
        let preset = crate::PresetFile::read(&folder.join(entry.path()));
        preset.map_or(0, |file| file.preset().problems.len())
    });
    if problems.sum::<usize>() > MAX_PROBLEMS {
        return Err(ReviewError::Excessive("it has too many settings that this version does not know"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(tempfile::TempDir);

    impl Folder {
        fn new() -> Self {
            let folder = Self(tempfile::tempdir().unwrap());
            folder.write("library.toml", "schema = 1\nid = \"acme\"\nname = \"Acme\"\n")
        }

        fn write(self, name: &str, text: &str) -> Self {
            let path = self.0.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
            self
        }

        fn filament(self, id: &str, more: &str) -> Self {
            let text = format!("schema = 1\nkind = \"filament\"\nid = \"{id}\"\nname = \"{id}\"\n{more}");
            self.write(&format!("filaments/{id}.toml"), &text)
        }

        fn review(&self) -> Result<Vec<Finding>, ReviewError> {
            review(self.0.path(), &Libraries::new())
        }
    }

    fn is_broken(result: Result<Vec<Finding>, ReviewError>) -> bool {
        matches!(result, Err(ReviewError::Broken(_)))
    }

    #[test]
    fn mistakes_that_break_presets_are_refused() {
        let good = Folder::new().filament("a", "").filament("b", "extends = \"a\"\n");
        assert_eq!(good.review().unwrap(), []);
        assert!(is_broken(good.filament("c", "extends = \"gone\"\n").review()));
        assert!(is_broken(Folder::new().filament("a", "x = [\n").review()));
        assert!(is_broken(Folder::new().filament("a", "").write("filaments/z.toml", "").review()));
        // Later versions may know these.
        let findings = Folder::new().filament("a", "[settings.new]\nthing = 1\n").review().unwrap();
        assert_eq!((findings.len(), findings[0].file.as_str()), (1, "filaments/a.toml"));
        assert!(!has_errors(&findings));
    }

    #[test]
    fn presets_that_go_in_circles_or_too_deep_are_refused() {
        let circle = Folder::new().filament("a", "extends = \"b\"\n").filament("b", "extends = \"a\"\n");
        assert!(matches!(circle.review(), Err(ReviewError::Excessive(_))));
        let mut line = Folder::new().filament("p0", "");
        for n in 1..=MAX_DEPTH {
            line = line.filament(&format!("p{n}"), &format!("extends = \"p{}\"\n", n - 1));
        }
        assert!(matches!(line.review(), Err(ReviewError::Excessive(_))));
    }

    #[test]
    fn what_would_take_hours_to_check_is_refused() {
        let unknown: String = (0..=MAX_PROBLEMS).map(|n| format!("x{n} = 1\n")).collect();
        let folder = Folder::new().filament("a", &format!("[settings.new]\n{unknown}"));
        assert!(matches!(folder.review(), Err(ReviewError::Excessive(_))));

        // Many conditions, for a printer with many names.
        let names: Vec<String> = (0..60_000).map(|n| format!("\"n{n}\"")).collect();
        let printer = |id: &str, more: &str| {
            format!("schema = 1\nkind = \"printer\"\nid = \"{id}\"\nname = \"x\"\n{more}")
        };
        let mut folder = Folder::new()
            .write("printers/base.toml", &printer("base", &format!("formerly = [{}]\n", names.join(","))));
        for n in 0..200 {
            folder = folder
                .write(&format!("printers/p{n}.toml"), &printer(&format!("p{n}"), "extends = \"base\"\n"));
        }
        for n in 0..12 {
            let list = format!("[for]\nprinter = [{}]\n", names.join(","));
            folder = folder.filament(&format!("f{n}"), &list);
        }
        assert!(matches!(folder.review(), Err(ReviewError::Excessive(_))));
    }

    #[test]
    fn libraries_for_later_versions_say_so() {
        let folder = Folder::new().write("library.toml", "schema = 99\nnew = { layout = true }\n");
        assert!(matches!(manifest(folder.0.path()), Err(ReviewError::NewerSchema { needed: 99, .. })));
    }
}
