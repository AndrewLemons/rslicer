//! Preset files that people and the program take turns editing.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::file_value::{self, EncodeError, ValueError};
use rslicer_config::schema::{self, Change};
use rslicer_config::{OptionId, Value};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike};

use crate::facts::Conditions;
use crate::names::{Kind, PresetId, Reference};
use crate::options::{self, Found};
use crate::parse::{self, Marks, ParseError};
use crate::preset::{Preset, Scope, Section};
use crate::write::{self, Fields};

/// No preset comes near this. It keeps a wrong file from filling the memory.
const MAX_SIZE: u64 = 4 << 20;

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("{} cannot be read: {error}", .path.display())]
    Read { path: PathBuf, error: std::io::Error },
    #[error("{} has more than {} MB", .path.display(), MAX_SIZE >> 20)]
    TooLarge { path: PathBuf },
    #[error("{} cannot be written: {error}", .path.display())]
    Write { path: PathBuf, error: std::io::Error },
    #[error(transparent)]
    Parse(#[from] ParseError),
}

/// Why a file was left as it is.
#[derive(Debug, thiserror::Error)]
pub enum EditError {
    #[error(
        "the file was made for a newer version (schema {found}, this one knows {known}) and cannot be edited"
    )]
    Newer { found: u32, known: u32 },
    #[error("`{0}` cannot be set in {1} presets")]
    NotOfKind(OptionId, Kind),
    #[error(transparent)]
    NoForm(#[from] EncodeError),
    #[error(transparent)]
    BadValue(#[from] ValueError),
    #[error("the preset has no [[when]] table of number {}", .0 + 1)]
    NoSuchWhen(usize),
    #[error("a {0} preset cannot become a {1} preset")]
    OtherKind(Kind, Kind),
    #[error("the file would not be readable any more: {0}")]
    Broken(#[from] ParseError),
}

/// A preset together with the text of its file.
///
/// Edits change only the lines they are about: comments, order, formatting and whatever this version does not know
/// stay. An edit that fails changes nothing.
#[derive(Clone, Debug)]
pub struct PresetFile {
    text: String,
    file: Arc<str>,
    preset: Preset,
    marks: Marks,
}

impl PresetFile {
    /// Reads the text of a file; `file` is what messages call it.
    pub fn parse(text: impl Into<String>, file: &str) -> Result<Self, ParseError> {
        let (text, file) = (text.into(), file.into());
        let (preset, marks) = parse::preset(&text, &file)?;
        Ok(Self { text, file, preset, marks })
    }

    pub fn read(path: &Path) -> Result<Self, FileError> {
        Ok(Self::parse(read_text(path)?, &path.to_string_lossy())?)
    }

    /// A new file in the usual layout.
    ///
    /// What the preset has under [`problems`](Preset::problems) is left out.
    pub fn new(preset: &Preset, file: &str) -> Result<Self, EditError> {
        Ok(Self::parse(preset.to_toml()?, file)?)
    }

    pub fn preset(&self) -> &Preset {
        &self.preset
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// What messages call the file.
    pub fn file(&self) -> &str {
        &self.file
    }

    pub(crate) fn marks(&self) -> &Marks {
        &self.marks
    }

    /// Writes the file so that it is never seen half written.
    pub fn save(&self, path: &Path) -> Result<(), FileError> {
        let error = |error| FileError::Write { path: path.to_owned(), error };
        let folder = path.parent().unwrap_or(Path::new(""));
        std::fs::create_dir_all(folder).map_err(error)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let draft = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
        let write = || {
            let mut file = std::fs::File::create(&draft)?;
            file.write_all(self.text.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&draft, path)
        };
        write().map_err(|e| {
            _ = std::fs::remove_file(&draft);
            error(e)
        })
    }

    fn edit(
        &mut self,
        change: impl FnOnce(&mut DocumentMut, &Preset) -> Result<(), EditError>,
    ) -> Result<(), EditError> {
        let (found, known) = (self.preset.schema, rslicer_config::SCHEMA);
        if found > known {
            return Err(EditError::Newer { found, known });
        }
        let mut document: DocumentMut = self.text.parse().map_err(|error: toml_edit::TomlError| {
            EditError::Broken(ParseError {
                file: self.file.clone(),
                line: 1,
                reason: parse::ParseReason::Toml(error.message().into()),
            })
        })?;
        if found < known {
            // Whoever saves a file has it in the form of today; until then it stays as it was.
            self.bring_up_to_date(&mut document);
        }
        change(&mut document, &self.preset)?;
        let mut text = document.to_string();
        if self.text.contains("\r\n") && !text.contains("\r\n") {
            text = text.replace('\n', "\r\n");
        }
        let (preset, marks) = parse::preset(&text, &self.file)?;
        (self.text, self.preset, self.marks) = (text, preset, marks);
        Ok(())
    }

    fn bring_up_to_date(&self, document: &mut DocumentMut) -> Vec<Change> {
        let mut changes = Vec::new();
        parse::each_settings(document.as_table_mut(), &mut |settings| {
            changes.extend(schema::upgrade(self.preset.kind(), self.preset.schema, settings).changes);
        });
        if let Some(schema) = document.get_mut("schema") {
            replace_item(schema, i64::from(rslicer_config::SCHEMA).into());
        }
        changes
    }

    /// Rewrites a file of an older schema in the current one, and returns what became of its settings.
    ///
    /// All other edits do this too. Keep a copy of the file before saving it.
    pub fn upgrade(&mut self) -> Result<Vec<Change>, EditError> {
        let mut changes = Vec::new();
        if self.preset.schema < rslicer_config::SCHEMA {
            changes = self.bring_up_to_date(&mut self.text.parse().unwrap_or_default());
        }
        self.edit(|_, _| Ok(()))?;
        Ok(changes)
    }

    /// Sets a setting in one scope.
    pub fn set(&mut self, scope: Scope, id: OptionId, value: &Value) -> Result<(), EditError> {
        let kind = self.preset.kind();
        let name = id.name();
        if options::find(kind, name) != Found::Option(id) {
            return Err(EditError::NotOfKind(id, kind));
        }
        let written = file_value::encode(id, value)?;
        // Values beyond the limits of the setting would be ignored when the file is read.
        file_value::decode_value(id, &written)?;
        self.edit(|document, _| {
            let container = container(document, scope)?;
            match locate(container, name).and_then(Item::as_value_mut) {
                Some(old) => replace(old, written),
                None => {
                    // It may be there as a table of its own.
                    while remove(container, name) {}
                    insert(document, scope, name, written)?;
                }
            }
            Ok(())
        })
    }

    /// Removes a setting from one scope, so that it has the value of the parent or of an earlier scope again.
    pub fn unset(&mut self, scope: Scope, id: OptionId) -> Result<(), EditError> {
        let name = id.name();
        self.edit(|document, _| {
            let holder: &mut dyn TableLike = container(document, scope)?;
            // A setting can be stated twice under different spellings of its tables.
            while remove(holder, name) {}
            let settings = holder.get("settings").and_then(Item::as_table);
            if settings.is_some_and(|settings| settings.is_empty() && !has_comment(settings)) {
                holder.remove("settings");
            }
            Ok(())
        })
    }

    pub fn set_name(&mut self, name: &str) -> Result<(), EditError> {
        self.set_header(|preset| preset.name = name.into())
    }

    pub fn set_description(&mut self, description: &str) -> Result<(), EditError> {
        self.set_header(|preset| preset.description = description.into())
    }

    pub fn set_extends(&mut self, parent: Option<Reference>) -> Result<(), EditError> {
        self.set_header(|preset| preset.extends = parent)
    }

    pub fn set_abstract(&mut self, is_abstract: bool) -> Result<(), EditError> {
        self.set_header(|preset| preset.is_abstract = is_abstract)
    }

    /// Changes the id and keeps the old one as a former id, so that references still work.
    pub fn set_id(&mut self, id: PresetId) -> Result<(), EditError> {
        self.set_header(|preset| {
            let old = std::mem::replace(&mut preset.id, id);
            preset.formerly.retain(|former| *former != preset.id && *former != old);
            if old != preset.id {
                preset.formerly.push(old);
            }
        })
    }

    fn set_header(&mut self, change: impl FnOnce(&mut Preset)) -> Result<(), EditError> {
        self.edit(|document, preset| {
            let mut new = preset.clone();
            change(&mut new);
            let (old, new) = (write::header(preset), write::header(&new));
            // New fields go after the one that is before them in the usual order.
            let order: Vec<_> = old.iter().map(|(name, _)| *name).collect();
            let root = document.as_table_mut();
            let is_new = new.iter().any(|(name, value)| value.is_some() && !root.contains_key(name));
            apply(root, old, new);
            if is_new {
                let is_as_expected = |a: &str, b: &str| {
                    let place = |name| order.iter().position(|one| *one == name);
                    place(a).cmp(&place(b))
                };
                let names: Vec<String> =
                    root.get_values().iter().map(|(path, _)| path[0].get().into()).collect();
                let last = names.len() - 1;
                // Files that are ordered otherwise keep their order and get the field at the end.
                if names[..last].is_sorted_by(|a, b| is_as_expected(a, b).is_le()) {
                    root.sort_values_by(|a, _, b, _| is_as_expected(a.get(), b.get()));
                }
            }
            Ok(())
        })
    }

    /// Changes `[printer]`, `[installed]` or `[filament]`.
    pub fn set_section(&mut self, section: &Section) -> Result<(), EditError> {
        if section.kind() != self.preset.kind() {
            return Err(EditError::OtherKind(self.preset.kind(), section.kind()));
        }
        self.edit(|document, preset| {
            let old = write::sections(&preset.section);
            for ((name, old), (_, new)) in old.into_iter().zip(write::sections(section)) {
                set_table(document, name, Some((old, new)));
            }
            Ok(())
        })
    }

    /// Changes `[for]`; `None` offers the preset for all printers.
    pub fn set_offered_for(&mut self, conditions: Option<&Conditions>) -> Result<(), EditError> {
        self.edit(|document, preset| {
            let old = preset.offered_for.as_ref().map(write::facts).unwrap_or_default();
            set_table(document, "for", conditions.map(|new| (old, write::facts(new))));
            Ok(())
        })
    }

    /// Adds a `[[when]]` table at the end, where it goes before all others, and returns its index.
    pub fn add_when(&mut self, conditions: &Conditions) -> Result<usize, EditError> {
        self.edit(|document, _| {
            unfold(document);
            let position = last_position(document.as_table()) + 1;
            let mut table = Table::new();
            table.set_position(Some(position));
            apply(&mut table, Vec::new(), write::facts(conditions));
            let when = document.entry("when").or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
            if let Some(tables) = when.as_array_of_tables_mut() {
                tables.push(table);
            }
            Ok(())
        })?;
        Ok(self.preset.when.len() - 1)
    }

    /// Changes what a `[[when]]` table asks for.
    pub fn set_when(&mut self, index: usize, conditions: &Conditions) -> Result<(), EditError> {
        self.edit(|document, preset| {
            let old = preset.when.get(index).ok_or(EditError::NoSuchWhen(index))?;
            apply(
                container(document, Scope::When(index))?,
                write::facts(&old.conditions),
                write::facts(conditions),
            );
            Ok(())
        })
    }

    pub fn remove_when(&mut self, index: usize) -> Result<(), EditError> {
        self.edit(|document, _| {
            container(document, Scope::When(index))?;
            if let Some(tables) = document.get_mut("when").and_then(Item::as_array_of_tables_mut) {
                tables.remove(index);
                if tables.is_empty() {
                    document.remove("when");
                }
            }
            Ok(())
        })
    }
}

pub(crate) fn read_text(path: &Path) -> Result<String, FileError> {
    let error = |error| FileError::Read { path: path.to_owned(), error };
    if std::fs::metadata(path).map_err(error)?.len() > MAX_SIZE {
        return Err(FileError::TooLarge { path: path.to_owned() });
    }
    std::fs::read_to_string(path).map_err(error)
}

/// The table that has the `settings` of a scope.
fn container(document: &mut DocumentMut, scope: Scope) -> Result<&mut Table, EditError> {
    match scope {
        Scope::Always => Ok(document.as_table_mut()),
        Scope::When(index) => {
            let missing = || EditError::NoSuchWhen(index);
            unfold(document);
            let tables = document.get_mut("when").and_then(Item::as_array_of_tables_mut);
            tables.and_then(|tables| tables.get_mut(index)).ok_or_else(missing)
        }
    }
}

/// Turns `when = [{ ... }]` into `[[when]]`, which is easier to add to. Comments go above the table they were next to.
fn unfold(document: &mut DocumentMut) {
    let comments = |raw: Option<&toml_edit::RawString>| -> String {
        let lines = raw.and_then(|raw| raw.as_str()).unwrap_or_default().lines();
        lines.map(str::trim).filter(|line| line.starts_with('#')).flat_map(|line| [line, "\n"]).collect()
    };
    let root = document.as_table_mut();
    let Some(Item::Value(toml_edit::Value::Array(array))) = root.get("when") else { return };
    let around = |decor: &toml_edit::Decor| comments(decor.prefix()) + &comments(decor.suffix());
    let mut above: Vec<String> = array.iter().map(|value| around(value.decor())).collect();
    let mut rest = comments(Some(array.trailing())) + &around(array.decor());
    if let Some(key) = root.key("when") {
        rest = around(key.leaf_decor()) + &rest;
    }
    match above.first_mut() {
        Some(first) => first.insert_str(0, &rest),
        None => above.push(rest),
    }
    let Some(when) = root.remove("when") else { return };
    let item = match when.into_array_of_tables() {
        Ok(mut tables) => {
            for (table, comments) in tables.iter_mut().zip(above) {
                table.decor_mut().set_prefix(format!("\n{comments}"));
            }
            Item::ArrayOfTables(tables)
        }
        Err(other) => other,
    };
    // Inserting it again gives the key the usual space around it.
    root.insert("when", item);
}

/// Replaces a value and keeps the space and the comment around it.
fn replace(old: &mut toml_edit::Value, value: toml_edit::Value) {
    let decor = old.decor().clone();
    *old = value;
    *old.decor_mut() = decor;
}

fn replace_item(item: &mut Item, value: toml_edit::Value) {
    match item.as_value_mut() {
        Some(old) => replace(old, value),
        None => *item = Item::Value(value),
    }
}

/// Changes the fields that differ between `old` and `new`, and nothing else in the table.
fn apply(table: &mut dyn TableLike, old: Fields, new: Fields) {
    let same = |a: &Option<toml_edit::Value>, b: &Option<toml_edit::Value>| {
        a.as_ref().map(ToString::to_string) == b.as_ref().map(ToString::to_string)
    };
    for (name, new) in new {
        let old = old.iter().find(|(old, _)| *old == name).and_then(|(_, value)| value.clone());
        if same(&old, &new) {
            continue;
        }
        let Some(new) = new else {
            table.remove(name);
            continue;
        };
        match (table.get_mut(name), old, new) {
            // Tables may have fields that this version does not know.
            (Some(item), old, toml_edit::Value::InlineTable(new)) if item.is_table_like() => {
                let old = old.as_ref().and_then(|old| old.as_inline_table());
                let inner = item.as_table_like_mut().expect("checked above");
                for (gone, _) in old.into_iter().flat_map(|old| old.iter()) {
                    if !new.contains_key(gone) {
                        inner.remove(gone);
                    }
                }
                for (key, value) in new.iter() {
                    let is_same =
                        old.and_then(|old| old.get(key)).map(ToString::to_string) == Some(value.to_string());
                    match inner.get_mut(key) {
                        Some(_) if is_same => {}
                        Some(item) => replace_item(item, value.clone()),
                        None => _ = inner.insert(key, Item::Value(value.clone())),
                    }
                }
            }
            (Some(item), _, new) => replace_item(item, new),
            (None, _, new) => _ = table.insert(name, Item::Value(new)),
        }
    }
}

/// Changes a table at the top of the document, adds it in its usual place, or removes it.
fn set_table(document: &mut DocumentMut, name: &str, change: Option<(Fields, Fields)>) {
    const ORDER: [&str; 5] = ["printer", "installed", "filament", "process", "for"];
    let Some((old, new)) = change else {
        document.remove(name);
        return;
    };
    let root = document.as_table_mut();
    if !root.contains_key(name) {
        if name != "for" && new.iter().all(|(_, value)| value.is_none()) {
            return;
        }
        spread(root);
        let rank = ORDER.iter().position(|one| *one == name).unwrap_or(ORDER.len());
        let before = ORDER[..rank].iter().filter_map(|one| root.get(one)?.as_table());
        let position = before.map(last_position).max().unwrap_or(0) + 1;
        let mut table = Table::new();
        table.set_position(Some(position));
        root.insert(name, Item::Table(table));
    }
    if let Some(table) = root.get_mut(name).and_then(Item::as_table_like_mut) {
        apply(table, old, new);
    }
}

/// Finds a setting by its full name, however its tables are written.
fn locate<'a>(holder: &'a mut dyn TableLike, name: &str) -> Option<&'a mut Item> {
    fn find<'a>(table: &'a mut dyn TableLike, name: &str) -> Option<&'a mut Item> {
        // The last one counts, as it does in reading.
        let (key, rest) = matching(table, name).pop()?;
        match rest {
            None => table.get_mut(&key),
            Some(rest) => find(table.get_mut(&key)?.as_table_like_mut()?, &rest),
        }
    }
    find(holder.get_mut("settings")?.as_table_like_mut()?, name)
}

/// The keys of a table that lead to a setting, with what is left of its name after them.
fn matching(table: &dyn TableLike, name: &str) -> Vec<(String, Option<String>)> {
    fn leads(item: &Item, name: &str) -> bool {
        let Some(table) = item.as_table_like() else { return false };
        table.iter().any(|(key, item)| match name.strip_prefix(key) {
            Some("") => true,
            Some(rest) => rest.strip_prefix('.').is_some_and(|rest| leads(item, rest)),
            None => false,
        })
    }
    let mut keys = Vec::new();
    for (key, item) in table.iter() {
        match name.strip_prefix(key) {
            Some("") => keys.push((key.to_owned(), None)),
            Some(rest) => {
                if let Some(rest) = rest.strip_prefix('.').filter(|rest| leads(item, rest)) {
                    keys.push((key.to_owned(), Some(rest.to_owned())));
                }
            }
            None => {}
        }
    }
    keys
}

/// Removes one statement of a setting, and its table if that is empty then.
fn remove(holder: &mut dyn TableLike, name: &str) -> bool {
    fn cut(table: &mut dyn TableLike, name: &str) -> bool {
        let Some((key, rest)) = matching(table, name).pop() else { return false };
        let Some(rest) = rest else { return table.remove(&key).is_some() };
        let Some(item) = table.get_mut(&key) else { return false };
        let is_cut = item.as_table_like_mut().is_some_and(|inner| cut(inner, &rest));
        let is_empty = item.as_table_like().is_some_and(|inner| inner.is_empty());
        if is_empty && !item.as_table().is_some_and(has_comment) {
            table.remove(&key);
        }
        is_cut
    }
    holder.get_mut("settings").and_then(Item::as_table_like_mut).is_some_and(|settings| cut(settings, name))
}

/// Whether there is a comment above or beside the header of a table.
fn has_comment(table: &Table) -> bool {
    let decor = table.decor();
    [decor.prefix(), decor.suffix()]
        .into_iter()
        .flatten()
        .any(|raw| raw.as_str().is_some_and(|s| s.contains('#')))
}

/// Adds a setting that its scope does not have yet.
fn insert(
    document: &mut DocumentMut,
    scope: Scope,
    name: &str,
    value: toml_edit::Value,
) -> Result<(), EditError> {
    let (group, key) = write::split(name);
    // The table exists, in whatever form.
    let holder = container(document, scope)?;
    if let Some(table) = group_table(holder, group) {
        table.insert(key, Item::Value(value));
        return Ok(());
    }

    // A new table is written after those of its scope that go before it in the alphabet, wherever these are.
    spread(document.as_table_mut());
    let own_end = |table: &Table| {
        let inner = table.iter().filter(|(name, _)| *name != "settings");
        let inner = inner.filter_map(|(_, item)| item.as_table()).map(last_position).max();
        inner.unwrap_or(0).max(table.position().unwrap_or(0))
    };
    let holder = container(document, scope)?;
    let start = own_end(holder);
    let settings = holder.entry("settings").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    let mut position = start + 1;
    if let Some(settings) = settings.as_table() {
        let mut groups: Vec<_> = settings
            .iter()
            .filter_map(|(name, item)| Some((name, item.as_table()?)))
            .filter(|(_, table)| !table.is_dotted())
            .collect();
        if !settings.is_implicit() {
            position = settings.position().unwrap_or(start) + 1;
        }
        groups.sort_by_key(|(_, table)| last_position(table));
        let top = group.split('.').next().unwrap_or(group);
        if let Some((_, before)) = groups.iter().rev().find(|(name, _)| *name <= top) {
            position = last_position(before) + 1;
        } else if let Some((_, first)) = groups.first() {
            position = first_position(first) - 1;
        }
    }
    let mut table = settings.as_table_like_mut();
    for part in group.split('.').filter(|part| !part.is_empty()) {
        let Some(outer) = table else { break };
        if !outer.contains_key(part) {
            let mut inner = Table::new();
            inner.set_implicit(true);
            if matches!(scope, Scope::When(_)) {
                inner.decor_mut().set_prefix("");
            }
            outer.insert(part, Item::Table(inner));
        }
        table = outer.get_mut(part).and_then(Item::as_table_like_mut);
    }
    if let Some(table) = table {
        table.insert(key, Item::Value(value));
    }
    // The innermost table gets a header.
    let mut item = Some(settings);
    for part in group.split('.').filter(|part| !part.is_empty()) {
        item = item.and_then(|item| item.get_mut(part));
    }
    if let Some(table) = item.and_then(Item::as_table_mut)
        && table.is_implicit()
    {
        table.set_implicit(false);
        table.set_position(Some(position));
    }
    Ok(())
}

/// The table of a group of settings if it has a header or is part of another table.
fn group_table<'a>(holder: &'a mut dyn TableLike, group: &str) -> Option<&'a mut dyn TableLike> {
    let mut item = holder.get_mut("settings")?;
    for part in group.split('.').filter(|part| !part.is_empty()) {
        item = item.as_table_like_mut()?.get_mut(part)?;
    }
    if item.as_table().is_some_and(|table| table.is_implicit() && !table.is_dotted()) {
        return None;
    }
    item.as_table_like_mut()
}

/// Makes room between the positions of all tables, so that others can go between.
fn spread(table: &mut Table) {
    if let Some(position) = table.position() {
        table.set_position(Some(position * 4));
    }
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(table) => spread(table),
            Item::ArrayOfTables(tables) => tables.iter_mut().for_each(spread),
            _ => {}
        }
    }
}

fn positions(table: &Table, each: &mut impl FnMut(isize)) {
    if let Some(position) = table.position() {
        each(position);
    }
    for (_, item) in table.iter() {
        match item {
            Item::Table(table) => positions(table, each),
            Item::ArrayOfTables(tables) => tables.iter().for_each(|table| positions(table, each)),
            _ => {}
        }
    }
}

fn last_position(table: &Table) -> isize {
    let mut last = 0;
    positions(table, &mut |position| last = last.max(position));
    last
}

fn first_position(table: &Table) -> isize {
    let mut first = isize::MAX;
    positions(table, &mut |position| first = first.min(position));
    first
}
