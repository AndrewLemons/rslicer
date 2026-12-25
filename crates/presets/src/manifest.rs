//! `library.toml`: what a library says about itself.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use toml_edit::{Item, TableLike};

use crate::names::LibraryId;
use crate::parse::{ParseError, ParseReason, Reader};
use crate::preset::{Problem, ProblemKind};

/// The name of the file.
pub const MANIFEST: &str = "library.toml";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// Of all files of the library.
    pub schema: u32,
    pub id: LibraryId,
    pub name: String,
    /// Compare with [`compare_versions`].
    pub version: String,
    pub description: String,
    pub license: String,
    pub authors: Vec<String>,
    pub homepage: String,
    /// The libraries whose presets this one names, and where to get them.
    pub dependencies: BTreeMap<LibraryId, Dependency>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Dependency {
    /// Address or folder.
    pub source: Option<String>,
}

impl Manifest {
    /// Reads the text of a manifest; `file` is what messages call it. What could not be used is returned too.
    pub fn parse(text: &str, file: &str) -> Result<(Self, Vec<Problem>), ParseError> {
        const ID: &str = "an id such as \"my-presets\"";
        const TEXT: &str = "text in quotes";
        const TEXTS: &str = "a list of texts";
        const TABLES: &str = "a table such as { source = \"https://example.org/presets\" }";
        let file: Arc<str> = file.into();
        let (mut reader, document) = Reader::open(text, &file)?;
        let root: &dyn TableLike = document.as_table();
        let schema = reader.schema(root)?;
        let id = reader.text(root, "id")?;
        let id = reader.id("id", reader.required("id", ID, id)?.parse())?;
        let name = reader.text(root, "name")?;
        let name = reader.required("name", TEXT, name)?;
        let authors = reader.header(root, "authors", TEXTS, |item| {
            item.as_array()?.iter().map(|author| author.as_str().map(Into::into)).collect()
        })?;
        let dependencies: Vec<(String, Dependency)> = reader
            .header(root, "dependencies", TABLES, |item| {
                let read = |(id, item): (&str, &Item)| {
                    let source = item.as_table_like()?.get("source").map(|source| source.as_str());
                    let source = source.map_or(Some(None), |text| text.map(|text| Some(text.into())))?;
                    Some((id.to_owned(), Dependency { source }))
                };
                item.as_table_like()?.iter().map(read).collect()
            })?
            .unwrap_or_default();
        let dependencies = dependencies.into_iter().map(|(id, dependency)| Ok((id.parse()?, dependency)));
        let mut manifest = Self {
            schema,
            id,
            name,
            version: reader.text(root, "version")?.unwrap_or_default(),
            description: reader.text(root, "description")?.unwrap_or_default(),
            license: reader.text(root, "license")?.unwrap_or_default(),
            authors: authors.unwrap_or_default(),
            homepage: reader.text(root, "homepage")?.unwrap_or_default(),
            dependencies: BTreeMap::new(),
        };
        manifest.dependencies = reader.id("dependencies", dependencies.collect())?;
        for (name, item) in root.iter() {
            const KNOWN: [&str; 9] = [
                "schema",
                "id",
                "name",
                "version",
                "description",
                "license",
                "authors",
                "homepage",
                "dependencies",
            ];
            if !KNOWN.contains(&name) {
                let line = reader.line(root.key(name), item);
                reader.problems.push(Problem { line, kind: ProblemKind::UnknownField(name.into()) });
            }
        }
        Ok((manifest, reader.problems))
    }

    /// Whether the presets may name those of another library.
    pub(crate) fn may_name(&self, library: &LibraryId) -> bool {
        // The official library is always there.
        *library == self.id
            || library.as_str() == LibraryId::OFFICIAL
            || self.dependencies.contains_key(library)
    }

    pub(crate) fn missing(file: &str) -> ParseError {
        let reason = ParseReason::Missing { field: MANIFEST, expected: "at the top of the library" };
        ParseError { file: file.into(), line: 1, reason }
    }
}

/// Orders versions of libraries: part by part, and numbers by their value.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    fn part(text: &str) -> (bool, usize, &str) {
        let is_number = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let digits = if is_number { text.trim_start_matches('0') } else { text };
        // Of numbers without leading zeros, the longer one is larger. Words come before numbers: `1.0.beta` < `1.0.1`.
        (is_number, if is_number { digits.len() } else { 0 }, digits)
    }
    let split = |c: char| matches!(c, '.' | '-' | '+' | '_');
    let (mut a, mut b) = (a.split(split), b.split(split));
    loop {
        // A missing part is a zero.
        let order = match (a.next(), b.next()) {
            (None, None) => return Ordering::Equal,
            (a, b) => part(a.unwrap_or("0")).cmp(&part(b.unwrap_or("0"))),
        };
        if order.is_ne() {
            return order;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
schema = 1
id = "rslicer"
name = "rslicer presets"
version = "2026.12.0"
description = "Text."
license = "AGPL-3.0-only"
authors = ["a", "b"]
homepage = "https://example.org"
mirror = "x"

[dependencies]
other = { source = "https://example.org/other-presets" }
"#;

    #[test]
    fn manifests_are_read() {
        let (manifest, problems) = Manifest::parse(FULL, "library.toml").unwrap();
        assert_eq!((manifest.id.as_str(), manifest.version.as_str()), ("rslicer", "2026.12.0"));
        assert_eq!(manifest.authors, ["a", "b"]);
        let other = &manifest.dependencies[&LibraryId::new("other").unwrap()];
        assert_eq!(other.source.as_deref(), Some("https://example.org/other-presets"));
        assert_eq!(problems, [Problem { line: 10, kind: ProblemKind::UnknownField("mirror".into()) }]);
    }

    #[test]
    fn mistakes_name_their_line() {
        let error = |text: &str| Manifest::parse(text, "library.toml").unwrap_err().to_string();
        assert_eq!(
            error("schema = 1\nname = \"x\""),
            "library.toml:1: `id` is missing; it must be an id such as \"my-presets\""
        );
        assert_eq!(
            error("schema = 1\nid = \"x\"\nname = 5"),
            "library.toml:3: `name` must be text in quotes, not the number 5"
        );
        let bad = error("schema = 1\nid = \"x\"\nname = \"x\"\n[dependencies]\nA = {}");
        assert!(bad.starts_with("library.toml:4: `dependencies`: `A` contains"), "{bad}");
    }

    #[test]
    fn versions_compare_as_numbers() {
        for (low, high) in [
            ("2026.9.0", "2026.12.0"),
            ("2026.12", "2026.12.1"),
            ("1.9", "1.10"),
            ("1.0.beta", "1.0.0"),
            ("9", "99999999999999999999999"),
        ] {
            assert_eq!(compare_versions(low, high), Ordering::Less, "{low} {high}");
            assert_eq!(compare_versions(high, low), Ordering::Greater, "{low} {high}");
        }
        assert_eq!(compare_versions("1.0", "1.00.0"), Ordering::Equal);
    }
}
