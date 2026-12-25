//! Small files in the data folder that hold lists of texts. People may edit them, so changes keep all that is not theirs.

use std::path::{Path, PathBuf};

use toml_edit::{Array, DocumentMut, Item, Table, Value};

use crate::file::{FileError, read_text};
use crate::storage::{self, FolderLock, StorageError};

/// A file with choices of the user cannot be read or written.
#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Read(#[from] FileError),
    #[error("{}:{line}: {message}", .path.display())]
    Broken { path: PathBuf, line: usize, message: String },
}

#[derive(Clone, Debug)]
pub(crate) struct ListFile {
    path: PathBuf,
    /// Explains the file to people, when it is new.
    head: &'static str,
    document: DocumentMut,
}

impl ListFile {
    /// The file need not exist.
    pub fn open(folder: &Path, name: &str, head: &'static str) -> Result<Self, ListError> {
        let path = folder.join(name);
        let document = read(&path)?;
        Ok(Self { path, head, document })
    }

    /// The texts of a list, which is in a table unless `table` is empty.
    pub fn get(&self, table: &str, name: &str) -> impl Iterator<Item = &str> {
        let holder = if table.is_empty() { Some(self.document.as_item()) } else { self.document.get(table) };
        let list = holder.and_then(|holder| holder.get(name)).and_then(Item::as_array);
        list.into_iter().flatten().filter_map(Value::as_str)
    }

    /// Changes a list as it is in the file now: another instance of the program may have changed it.
    pub fn change(
        &mut self,
        table: &str,
        name: &str,
        change: impl FnOnce(&mut Vec<String>),
    ) -> Result<(), ListError> {
        let _lock = FolderLock::take(self.path.parent().unwrap_or(Path::new(".")))?;
        self.document = read(&self.path)?;
        let old: Vec<String> = self.get(table, name).map(Into::into).collect();
        let mut new = old.clone();
        change(&mut new);
        if new == old {
            return Ok(());
        }
        let mut document = self.document.clone();
        let broken = |name: &str| ListError::Broken {
            path: self.path.clone(),
            line: 1,
            message: format!("`{name}` must be a {}", if name == table { "table" } else { "list" }),
        };
        let holder = if table.is_empty() {
            document.as_table_mut()
        } else {
            let holder = document.entry(table).or_insert_with(|| Item::Table(Table::new()));
            holder.as_table_mut().ok_or_else(|| broken(table))?
        };
        let list = holder.entry(name).or_insert_with(|| Array::new().into());
        let list = list.as_array_mut().ok_or_else(|| broken(name))?;
        // Entries go with the comments before them.
        let known: Vec<Value> = list.iter().cloned().collect();
        list.clear();
        for text in &new {
            match known.iter().find(|value| value.as_str() == Some(text)) {
                Some(value) => list.push_formatted(value.clone()),
                None => list.push_formatted(Value::from(text).decorated("\n    ", "")),
            }
        }
        list.set_trailing_comma(!new.is_empty());
        if new.is_empty() {
            list.set_trailing("");
        } else if list.trailing().as_str().is_none_or(str::is_empty) {
            list.set_trailing("\n");
        }
        let is_new = self.document.to_string().trim().is_empty();
        let text = format!("{}{document}", if is_new { self.head } else { "" });
        storage::write(&self.path, text.as_bytes())?;
        self.document = read(&self.path)?;
        Ok(())
    }
}

fn read(path: &Path) -> Result<DocumentMut, ListError> {
    let text = match read_text(path) {
        Err(FileError::Read { error, .. }) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        text => text?,
    };
    text.parse().map_err(|error: toml_edit::TomlError| ListError::Broken {
        path: path.to_owned(),
        line: error.span().map_or(1, |span| 1 + text[..span.start].matches('\n').count()),
        message: error.message().to_owned(),
    })
}
