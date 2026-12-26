//! `<data>/libraries.toml`: which libraries were added. People may edit it too, so changes keep all that is not theirs.

use std::io::Write;
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Table, TableLike, Value};

use super::SourceError;
use super::address::Source;
use super::content::ContentHash;
use crate::names::LibraryId;

const HEAD: &str = "\
# Libraries of presets that were added to rslicer. You may edit this file; comments stay.
# `enabled` uses the presets, `updates` looks for new versions without being asked, `pin` stays at one version.

";

/// One state of a library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content {
    pub version: String,
    pub schema: u32,
    pub hash: ContentHash,
}

/// A library that the user added, or what is known about updates of the built-in one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub id: LibraryId,
    /// `None` for the official library at its usual address.
    pub source: Option<Source>,
    pub enabled: bool,
    /// Whether to look for updates without being asked.
    pub updates: bool,
    /// The version to stay at.
    pub pin: Option<String>,
    /// What is in use. `None` before the first agreement, and for folders, which change on their own.
    pub installed: Option<Content>,
    /// What the user agreed to last.
    pub agreed: Option<ContentHash>,
    /// What was fetched and waits for the user to agree.
    pub staged: Option<Content>,
}

impl Added {
    pub(crate) fn new(id: LibraryId, source: Option<Source>) -> Self {
        Self {
            id,
            source,
            enabled: true,
            updates: true,
            pin: None,
            installed: None,
            agreed: None,
            staged: None,
        }
    }

    pub fn folder(&self) -> Option<&Path> {
        match &self.source {
            Some(Source::Folder(folder)) => Some(folder),
            _ => None,
        }
    }

    /// Whether the user has agreed to what would be used now.
    pub fn is_agreed(&self) -> bool {
        match (&self.installed, self.folder()) {
            // Changes in a folder of one's own need no word.
            (_, Some(_)) => self.agreed.is_some(),
            (Some(installed), None) => self.agreed == Some(installed.hash),
            (None, None) => false,
        }
    }
}

#[derive(Debug)]
pub(crate) struct List {
    path: PathBuf,
    document: DocumentMut,
    /// The file is empty or does not exist, and will explain itself.
    is_new: bool,
}

impl List {
    pub fn read(path: PathBuf) -> Result<Self, SourceError> {
        let text = match crate::file::read_text(&path) {
            Ok(text) => text,
            Err(crate::FileError::Read { error, .. }) if error.kind() == std::io::ErrorKind::NotFound => {
                String::new()
            }
            Err(error) => return Err(SourceError::List(error.to_string())),
        };
        let document = text.parse().map_err(|error: toml_edit::TomlError| {
            let line = error.span().map_or(1, |span| 1 + text[..span.start].matches('\n').count());
            SourceError::List(format!("{}:{line}: {}", path.display(), error.message()))
        })?;
        Ok(Self { is_new: text.trim().is_empty(), path, document })
    }

    pub fn save(&self) -> Result<(), SourceError> {
        let head = if self.is_new { HEAD } else { "" };
        write_file(&self.path, format!("{head}{}", self.document).as_bytes())
    }

    /// All libraries in the order of the file, and what is wrong with the others.
    pub fn entries(&self) -> (Vec<Added>, Vec<String>) {
        let mut entries = Vec::new();
        let mut problems = Vec::new();
        for (id, item) in
            self.document.get("library").and_then(Item::as_table_like).into_iter().flat_map(|t| t.iter())
        {
            match entry(id, item) {
                Ok(entry) => entries.push(entry),
                Err(problem) => problems.push(format!("{}: `{id}`: {problem}", self.path.display())),
            }
        }
        (entries, problems)
    }

    pub fn put(&mut self, new: &Added) -> Result<(), SourceError> {
        let broken = || SourceError::List(format!("{}: `library` must be a table", self.path.display()));
        let all = self.document.entry("library").or_insert_with(|| {
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        });
        let all = all.as_table_like_mut().ok_or_else(broken)?;
        let old = all.get(new.id.as_str()).and_then(|item| entry(new.id.as_str(), item).ok());
        if !all.get(new.id.as_str()).is_some_and(Item::is_table_like) {
            all.insert(new.id.as_str(), Item::Table(Table::new()));
        }
        let table = all.get_mut(new.id.as_str()).and_then(Item::as_table_like_mut).ok_or_else(broken)?;
        // An address may have been written in another of its forms.
        if old.as_ref().is_none_or(|old| old.source != new.source) {
            set(table, "source", new.source.as_ref().map(|source| source.to_string().into()));
        }
        set(table, "enabled", Some(new.enabled.into()));
        if new.folder().is_none() {
            set(table, "updates", Some(new.updates.into()));
        }
        set(table, "pin", new.pin.as_deref().map(Into::into));
        set_content(table, new.installed.as_ref());
        set(table, "agreed", new.agreed.map(|hash| hash.to_string().into()));
        match &new.staged {
            None => _ = table.remove("staged"),
            Some(staged) => {
                if !table.get("staged").is_some_and(Item::is_table_like) {
                    table.insert("staged", Item::Table(Table::new()));
                }
                if let Some(table) = table.get_mut("staged").and_then(Item::as_table_like_mut) {
                    set_content(table, Some(staged));
                }
            }
        }
        Ok(())
    }

    pub fn remove(&mut self, id: &LibraryId) {
        if let Some(all) = self.document.get_mut("library").and_then(Item::as_table_like_mut) {
            all.remove(id.as_str());
        }
    }
}

fn set_content(table: &mut dyn TableLike, content: Option<&Content>) {
    set(table, "version", content.map(|content| content.version.as_str().into()));
    set(table, "schema", content.map(|content| i64::from(content.schema).into()));
    set(table, "hash", content.map(|content| content.hash.to_string().into()));
}

/// Sets or removes a value, and leaves the comment beside it.
fn set(table: &mut dyn TableLike, name: &str, value: Option<Value>) {
    let Some(mut value) = value else {
        table.remove(name);
        return;
    };
    match table.get_mut(name).and_then(Item::as_value_mut) {
        Some(old) => {
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None => _ = table.insert(name, Item::Value(value)),
    }
}

fn entry(id: &str, item: &Item) -> Result<Added, String> {
    fn get<T>(
        table: &dyn TableLike,
        name: &str,
        read: impl Fn(&Item) -> Option<T>,
    ) -> Result<Option<T>, String> {
        let wrong = || format!("the value of `{name}` cannot be used");
        table.get(name).map(|item| read(item).ok_or_else(wrong)).transpose()
    }
    fn text(table: &dyn TableLike, name: &str) -> Result<Option<String>, String> {
        get(table, name, |item| item.as_str().map(Into::into))
    }
    fn hash(table: &dyn TableLike, name: &str) -> Result<Option<ContentHash>, String> {
        get(table, name, |item| item.as_str()?.parse().ok())
    }
    fn content(table: &dyn TableLike) -> Result<Option<Content>, String> {
        let schema = get(table, "schema", |item| u32::try_from(item.as_integer()?).ok())?;
        Ok(match (text(table, "version")?, schema, hash(table, "hash")?) {
            (Some(version), Some(schema), Some(hash)) => Some(Content { version, schema, hash }),
            _ => None,
        })
    }
    let id = LibraryId::new(id).map_err(|error| error.to_string())?;
    let table = item.as_table_like().ok_or("expected a table")?;
    let source = text(table, "source")?.map(|source| Source::parse(&source)).transpose();
    let source = source.map_err(|error| error.to_string())?;
    if id.is_project() {
        return Err("ids that begin with `project-` are kept for the presets of projects".into());
    }
    if source.is_none() && id.as_str() != LibraryId::OFFICIAL {
        return Err("`source` is missing; it must be an address or a folder".into());
    }
    if id.as_str() == LibraryId::OWN {
        return Err("this is the id of your own library, which needs no entry".into());
    }
    let staged = table.get("staged").and_then(Item::as_table_like).map(content).transpose()?.flatten();
    Ok(Added {
        source,
        enabled: get(table, "enabled", Item::as_bool)?.unwrap_or(true),
        updates: get(table, "updates", Item::as_bool)?.unwrap_or(true),
        pin: text(table, "pin")?,
        installed: content(table)?,
        agreed: hash(table, "agreed")?,
        staged,
        id,
    })
}

/// Writes a file so that it is never seen half written.
pub(crate) fn write_file(path: &Path, data: &[u8]) -> Result<(), SourceError> {
    let failed = |error| SourceError::file(path, error);
    let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder).map_err(failed)?;
    let mut draft = tempfile::NamedTempFile::new_in(folder).map_err(failed)?;
    draft.write_all(data).and_then(|()| draft.as_file().sync_all()).map_err(failed)?;
    // Temporary files are private, which this one need not be.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).map_or(0o644, |data| data.permissions().mode());
        draft.as_file().set_permissions(std::fs::Permissions::from_mode(mode)).map_err(failed)?;
    }
    draft.persist(path).map_err(|error| failed(error.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(version: &str, digit: &str) -> Content {
        Content { version: version.into(), schema: 1, hash: digit.repeat(64).parse().unwrap() }
    }

    #[test]
    fn what_was_added_is_read_again() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("libraries.toml");
        let mut list = List::read(path.clone()).unwrap();
        let mut acme =
            Added::new("acme".parse().unwrap(), Some(Source::parse("github.com/acme/presets").unwrap()));
        acme.installed = Some(content("1.0", "a"));
        acme.agreed = Some(content("", "a").hash);
        acme.staged = Some(content("1.1", "b"));
        acme.pin = Some("1.1".into());
        let mut work = Added::new("work".parse().unwrap(), Some(Source::Folder(folder.path().into())));
        work.enabled = false;
        list.put(&acme).unwrap();
        list.put(&work).unwrap();
        list.save().unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().starts_with(HEAD));
        let read = List::read(path.clone()).unwrap();
        assert_eq!(read.entries(), (vec![acme.clone(), work.clone()], vec![]));
        assert!(acme.is_agreed() && !work.is_agreed());

        list.remove(&acme.id);
        list.save().unwrap();
        assert_eq!(List::read(path).unwrap().entries().0, [work]);
    }

    #[test]
    fn edits_of_people_stay() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("libraries.toml");
        let hash = "a".repeat(64);
        let text = format!(
            "# Mine.\n[library.acme]\nsource = \"github.com/acme/presets\" # good ones\nupdates = false # no hurry\n\
             enabled = true\nversion = \"1.0\"\nschema = 1\nhash = \"{hash}\"\nnote = \"x\"\n\n[library.bad]\n\
             enabled = true\n\n[library.\"No Id\"]\nsource = \"github.com/a/b\"\n"
        );
        std::fs::write(&path, &text).unwrap();
        let mut list = List::read(path).unwrap();
        let (mut entries, problems) = list.entries();
        assert_eq!((entries.len(), problems.len()), (1, 2), "{problems:?}");
        let mut acme = entries.remove(0);
        assert!(!acme.updates);
        list.put(&acme).unwrap();
        assert_eq!(list.document.to_string(), text);
        acme.updates = true;
        list.put(&acme).unwrap();
        assert_eq!(list.document.to_string(), text.replace("false # no", "true # no"));
    }

    #[test]
    fn a_broken_file_is_not_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("libraries.toml");
        std::fs::write(&path, "[library.acme]\nsource = \n").unwrap();
        let error = List::read(path).unwrap_err().to_string();
        assert!(error.contains("libraries.toml:2:"), "{error}");
    }
}
