//! `index.toml`: the releases that a source offers.

use std::cmp::Ordering;

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};
use url::Url;

use crate::manifest::compare_versions;

/// One `[[release]]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub schema: u32,
    pub version: String,
    /// Relative ones begin at the index.
    pub url: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IndexError {
    #[error("the list of releases cannot be read: {0}")]
    Toml(String),
    #[error("the list of releases names none that is complete, with `schema`, `version`, `url` and `sha256`")]
    Empty,
    #[error("there is no version {version}, only {}", .has.join(", "))]
    NoSuchVersion { version: String, has: Vec<String> },
    #[error("the newest release needs a newer version of rslicer (schema {needed}, this one reads {known})")]
    NewerSchema { needed: u32, known: u32 },
    #[error("release {version} has an address that cannot be used: {url}")]
    BadUrl { version: String, url: String },
}

/// More than any library needs; the texts are shown to people.
const MAX_TEXT: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Index {
    releases: Vec<Release>,
}

/// What an index offers this program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offer {
    pub release: Release,
    /// A newer release that only newer programs can read.
    pub beyond: Option<Release>,
}

impl Index {
    /// Reads all releases that are complete. Others may be meant for programs to come.
    pub fn parse(text: &str) -> Result<Self, IndexError> {
        let document: DocumentMut =
            text.parse().map_err(|error: toml_edit::TomlError| IndexError::Toml(error.message().into()))?;
        let tables = document.get("release").and_then(Item::as_array_of_tables);
        let releases: Vec<_> = tables.into_iter().flatten().filter_map(release).collect();
        if releases.is_empty() { Err(IndexError::Empty) } else { Ok(Self { releases }) }
    }

    /// The newest release that this program can read, or the one of a version.
    pub fn choose(&self, known: u32, version: Option<&str>) -> Result<Offer, IndexError> {
        let is_wanted = |release: &&Release| {
            version.is_none_or(|version| compare_versions(&release.version, version).is_eq())
        };
        // Of a version in several schemas, the newest schema was not converted.
        let newest = |list: &mut dyn Iterator<Item = &Release>| {
            list.max_by(|a, b| compare_versions(&a.version, &b.version).then(a.schema.cmp(&b.schema)))
                .cloned()
        };
        let wanted = || self.releases.iter().filter(is_wanted);
        let Some(newest_of_all) = newest(&mut wanted()) else {
            let has = self.releases.iter().take(20).map(|release| release.version.clone()).collect();
            return Err(IndexError::NoSuchVersion { version: version.unwrap_or_default().into(), has });
        };
        let needed = newest_of_all.schema;
        let release = newest(&mut wanted().filter(|release| release.schema <= known))
            .ok_or(IndexError::NewerSchema { needed, known })?;
        let is_beyond = compare_versions(&newest_of_all.version, &release.version) == Ordering::Greater;
        Ok(Offer { release, beyond: is_beyond.then_some(newest_of_all) })
    }
}

impl Release {
    /// The address of the archive, given that of the index.
    pub(crate) fn address(&self, index: &Url) -> Result<Url, IndexError> {
        let url = index
            .join(&self.url)
            .ok()
            .filter(|url| url.scheme() == "https" && url.username().is_empty() && url.password().is_none());
        url.ok_or_else(|| IndexError::BadUrl { version: self.version.clone(), url: self.url.clone() })
    }
}

fn release(table: &Table) -> Option<Release> {
    let text = |name| table.get(name)?.as_str().map(str::to_owned);
    let sha256 = text("sha256")?.to_ascii_lowercase();
    let is_hash = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
    let version = text("version").filter(|version| !version.is_empty() && version.len() <= MAX_TEXT)?;
    let schema = u32::try_from(table.get("schema")?.as_integer()?).ok().filter(|schema| *schema > 0)?;
    is_hash.then_some(Release { schema, version, url: text("url")?, sha256 })
}

/// Adds a release at the top of an index, in place of the one with its version and schema. `text` is empty for a new one.
pub(crate) fn add(text: &str, new: &Release) -> Result<String, IndexError> {
    let mut document: DocumentMut =
        text.parse().map_err(|error: toml_edit::TomlError| IndexError::Toml(error.message().into()))?;
    let item = document.entry("release").or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
    let Some(tables) = item.as_array_of_tables_mut() else {
        return Err(IndexError::Toml("`release` must be written as [[release]]".into()));
    };
    let is_same = |table: &Table| {
        table.get("version").and_then(Item::as_str) == Some(&new.version)
            && table.get("schema").and_then(Item::as_integer) == Some(new.schema.into())
    };
    let fill = |table: &mut Table| {
        table["schema"] = toml_edit::value(i64::from(new.schema));
        table["version"] = toml_edit::value(&new.version);
        table["url"] = toml_edit::value(&new.url);
        table["sha256"] = toml_edit::value(&new.sha256);
    };
    let same = tables.iter().position(is_same);
    match same.and_then(|index| tables.get_mut(index)) {
        Some(table) => fill(table),
        None => {
            let mut table = Table::new();
            fill(&mut table);
            tables.push(table);
        }
    }
    Ok(document.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(releases: &[(u32, &str)]) -> Index {
        let text = releases.iter().fold(String::new(), |text, (schema, version)| {
            let release = Release {
                schema: *schema,
                version: (*version).into(),
                url: format!("a-{version}.zip"),
                sha256: "ab".repeat(32),
            };
            add(&text, &release).unwrap()
        });
        Index::parse(&text).unwrap()
    }

    #[test]
    fn the_newest_readable_release_is_chosen() {
        let index = index(&[(1, "1.9"), (1, "1.10"), (2, "2.0"), (1, "1.2")]);
        let offer = index.choose(1, None).unwrap();
        assert_eq!(offer.release.version, "1.10");
        assert_eq!(offer.beyond.unwrap().schema, 2);
        let offer = index.choose(2, None).unwrap();
        assert_eq!((offer.release.version.as_str(), offer.beyond), ("2.0", None));
        assert_eq!(index.choose(1, Some("1.2.0")).unwrap().release.version, "1.2");
        assert_eq!(index.choose(1, Some("2.0")), Err(IndexError::NewerSchema { needed: 2, known: 1 }));
        assert!(matches!(index.choose(1, Some("3")), Err(IndexError::NoSuchVersion { .. })));
    }

    #[test]
    fn a_version_can_be_there_for_several_schemas() {
        let index = index(&[(1, "3.0"), (2, "3.0")]);
        let offer = index.choose(1, None).unwrap();
        assert_eq!((offer.release.schema, offer.beyond), (1, None));
        assert_eq!(index.choose(2, None).unwrap().release.schema, 2);
    }

    #[test]
    fn incomplete_releases_do_not_count() {
        assert_eq!(Index::parse(""), Err(IndexError::Empty));
        assert!(matches!(Index::parse("<html>"), Err(IndexError::Toml(_))));
        let text = "[[release]]\nschema = 1\nversion = \"1\"\nurl = \"a.zip\"\nsha256 = \"12\"\n";
        assert_eq!(Index::parse(text), Err(IndexError::Empty));
    }

    #[test]
    fn archives_are_found_from_the_index() {
        let base = Url::parse("https://example.org/presets/index.toml").unwrap();
        let address = |url: &str| {
            let mut release = index(&[(1, "1")]).releases[0].clone();
            release.url = url.into();
            release.address(&base).map(String::from).ok()
        };
        assert_eq!(address("a.zip").as_deref(), Some("https://example.org/presets/a.zip"));
        assert_eq!(address("https://other.org/a.zip").as_deref(), Some("https://other.org/a.zip"));
        for bad in ["http://example.org/a.zip", "file:///a.zip", "https://me:x@example.org/a.zip"] {
            assert_eq!(address(bad), None, "{bad}");
        }
    }

    #[test]
    fn comments_of_an_index_stay() {
        let release =
            Release { schema: 1, version: "1.0".into(), url: "a.zip".into(), sha256: "ab".repeat(32) };
        let first = add("# Ours.\n", &release).unwrap();
        assert!(first.contains("# Ours."), "{first}");
        let again = add(&first, &Release { url: "b.zip".into(), ..release }).unwrap();
        assert_eq!(again, first.replace("a.zip", "b.zip"));
    }
}
