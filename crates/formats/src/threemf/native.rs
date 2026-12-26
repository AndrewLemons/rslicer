//! The files of our own in a project: its presets, and what plates, objects and parts change. The settings that other programs
//! read next to these say the same in their words, as far as those can.

use std::collections::BTreeSet;
use std::io::{Read, Seek, Write};

use rslicer_config::{DynamicConfig, LoadReport, Problem};
use rslicer_model::{Document, Object, Plate};
use rslicer_presets::{LibraryId, MANIFEST};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike, value};

use super::settings::{is_of_plates, merge};
use crate::archive::Archive;
use crate::error::Result;
use crate::packer::Packer;
use crate::presets::table::{put_all, read_all};
use crate::presets::{Carried, File, MAX_FILE, MAX_FILES, MAX_FILES_TEXT, MAX_SETUP, MAX_TABLES};
use crate::scene::Notes;

/// All our files are here. Nothing else can have such a name.
pub(super) const FOLDER: &str = "Metadata/rslicer/";
const SETUP: &str = "Metadata/rslicer/setup.toml";
const OVERRIDES: &str = "Metadata/rslicer/overrides.toml";
const PRESETS: &str = "Metadata/rslicer/presets/";

const HEAD: &str = "# What plates, objects, parts and height ranges change. They are counted from 1, objects in the order of the \
                    model.\n";
/// Of the file with the changes. Projects can have thousands of parts.
const MAX_OVERRIDES: usize = 16 << 20;
/// Values and tables in one file. Each takes far more memory than its text.
const MAX_VALUES: usize = 1 << 19;

/// Whether a text becomes a tree that fits into memory.
fn is_reasonable(text: &str) -> bool {
    text.bytes().filter(|c| matches!(c, b'=' | b',' | b'[' | b'{' | b'.')).count() <= MAX_VALUES
}

pub(super) fn add_presets<W: Write + Seek>(out: &mut Packer<W>, carried: &Carried) -> Result<()> {
    out.add(SETUP, carried.to_toml().as_bytes())?;
    carried.texts().try_for_each(|(path, text)| out.add(&format!("{PRESETS}{path}"), text.as_bytes()))
}

/// Adds what is changed in some places. The objects are those of the file, in their order.
pub(super) fn add_overrides<W: Write + Seek>(
    out: &mut Packer<W>,
    document: &Document,
    objects: &[&Object],
) -> Result<()> {
    let text = write_overrides(document, objects);
    if text.len() > MAX_OVERRIDES || !is_reasonable(&text) {
        // The other files have it too.
        tracing::warn!("there are too many changes for a file of our own");
        return Ok(());
    }
    if text.is_empty() { Ok(()) } else { out.add(OVERRIDES, text.as_bytes()) }
}

fn write_overrides(document: &Document, objects: &[&Object]) -> String {
    let table = |settings: &DynamicConfig| {
        let mut table = Table::new();
        put_all(&mut table, settings);
        table
    };
    let numbered = |number: usize, settings: &DynamicConfig| {
        let mut table = table(settings);
        let is_empty = table.is_empty();
        table.insert("number", value(number as i64));
        (table, is_empty)
    };
    let used = |(table, is_empty): (Table, bool)| (!is_empty).then_some(table);
    let mut root = DocumentMut::new();
    let plates = document.plates.iter().zip(1..);
    let plates: ArrayOfTables = plates.filter_map(|(plate, i)| used(numbered(i, &plate.settings))).collect();
    let objects = objects.iter().zip(1..).filter_map(|(object, number)| {
        let (mut root, mut is_empty) = numbered(number, &object.settings);
        // Readers leave out parts without triangles.
        let parts = object.parts.iter().filter(|part| !part.mesh.is_empty()).zip(1..);
        let parts: ArrayOfTables = parts.filter_map(|(part, i)| used(numbered(i, &part.settings))).collect();
        let ranges = object.height_ranges.iter().filter(|range| !range.settings.is_empty()).map(|range| {
            let mut table = table(&range.settings);
            table.insert("from", value(range.from));
            table.insert("to", value(range.to));
            table
        });
        for (name, tables) in [("part", parts), ("range", ranges.collect())] {
            if !tables.is_empty() {
                is_empty = false;
                root.insert(name, Item::ArrayOfTables(tables));
            }
        }
        used((root, is_empty))
    });
    let objects: ArrayOfTables = objects.collect();
    if plates.is_empty() && objects.is_empty() {
        return String::new();
    }
    root.insert("schema", value(i64::from(rslicer_config::SCHEMA)));
    for (name, tables) in [("plate", plates), ("object", objects)] {
        if !tables.is_empty() {
            root.insert(name, Item::ArrayOfTables(tables));
        }
    }
    format!("{HEAD}{root}")
}

/// Unpacks a text that must not be longer than `limit`.
fn read_text(archive: &Archive, name: &str, limit: usize) -> Result<Option<Result<String, String>>> {
    let Some(file) = archive.open(name) else { return Ok(None) };
    let mut data = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut data).map_err(|e| crate::FormatError::from(e).at(name))?;
    if data.len() > limit {
        return Ok(Some(Err(format!("{name} is too large"))));
    }
    let text = String::from_utf8(data).map_err(|_| format!("{name} is not text"));
    Ok(Some(text.and_then(|text| match is_reasonable(&text) {
        true => Ok(text),
        false => Err(format!("{name} has too many values")),
    })))
}

/// Reads the presets of a project. `None` if it has none, or none that can be used; then the settings for other programs
/// count.
pub(super) fn read_presets(
    archive: &Archive,
    report: &mut LoadReport,
    notes: &mut Notes,
) -> Result<Option<Carried>> {
    const BROKEN: &str = "The presets of the project are damaged, and only its settings are used";
    const COPY: &str = "A copy of a preset in the project is damaged and left out";
    let Some(text) = read_text(archive, SETUP, MAX_SETUP)? else { return Ok(None) };
    let mut carried = match text.and_then(|text| Carried::parse(&text)) {
        Ok(carried) => carried,
        Err(error) => {
            notes.missing(BROKEN, error);
            return Ok(None);
        }
    };
    merge(report, carried.report.clone());
    let (mut left, mut tables) = (MAX_FILES_TEXT, MAX_TABLES);
    let mut known = BTreeSet::new();
    let is_of_folder =
        |name: &&str| name.get(..PRESETS.len()).is_some_and(|n| n.eq_ignore_ascii_case(PRESETS));
    for name in archive.names().filter(is_of_folder) {
        let path = &name[PRESETS.len()..];
        let Some((library, path)) = path.split_once('/').filter(|(_, path)| *path != MANIFEST) else {
            continue;
        };
        // Nobody else is believed to have an official preset.
        if library == LibraryId::OFFICIAL || !path.ends_with(".toml") {
            continue;
        }
        if carried.files.len() == MAX_FILES {
            notes.missing("The project has more copies of presets than any needs", "");
            break;
        }
        let Some(text) = read_text(archive, name, MAX_FILE.min(left))? else { continue };
        let file = library.parse().map_err(|error: rslicer_presets::IdError| error.to_string());
        let file = file.and_then(|library| File::new(library, text?));
        match file {
            Ok(file) if file.tables > tables => {
                notes.missing(COPY, format!("{path}: it has too many conditions"))
            }
            Ok(file) => {
                (left, tables) = (left - file.text.len(), tables - file.tables);
                if known.insert((file.kind, file.library.clone(), file.id.clone())) {
                    carried.files.push(file);
                }
            }
            Err(error) => notes.missing(COPY, format!("{path}: {error}")),
        }
    }
    // Archives list their files in any order.
    carried.files.sort_by(|a, b| (a.kind, &a.library, &a.id).cmp(&(b.kind, &b.library, &b.id)));
    Ok(Some(carried))
}

/// What a project changes in some places, in the names of our own.
#[derive(Default)]
pub(super) struct Overrides {
    root: DocumentMut,
    schema: u32,
}

impl Overrides {
    pub fn read(archive: &Archive, notes: &mut Notes) -> Result<Self> {
        let Some(text) = read_text(archive, OVERRIDES, MAX_OVERRIDES)? else { return Ok(Self::default()) };
        let root = text.and_then(|text| {
            let root: DocumentMut = text.parse().map_err(|error: toml_edit::TomlError| error.to_string())?;
            let schema =
                root.get("schema").and_then(Item::as_integer).and_then(|one| u32::try_from(one).ok());
            let schema = schema.filter(|schema| *schema > 0).ok_or("`schema` is missing")?;
            Ok(Self { root, schema })
        });
        Ok(root.unwrap_or_else(|error| {
            // The files for other programs have the same.
            notes.add(crate::ProblemKind::Doubtful, "What objects and plates change may not be exact", error);
            Self::default()
        }))
    }

    /// Reads what the entry of a plate, an object or the like changes.
    fn settings(&self, table: &dyn TableLike, report: &mut LoadReport) -> DynamicConfig {
        let mut own = LoadReport::default();
        let settings = read_all(table, self.schema, &mut own);
        merge(report, own);
        settings
    }

    pub fn put_on_objects(&self, objects: &mut [Object], report: &mut LoadReport) {
        for (index, table) in numbered(self.root.get("object")) {
            let Some(object) = objects.get_mut(index) else { continue };
            object.settings.apply(&self.settings(table, report));
            for (index, table) in numbered(table.get("part")) {
                if index < object.parts.len() {
                    object.parts.at_mut(index).settings.apply(&self.settings(table, report));
                }
            }
            for table in tables(table.get("range")) {
                let bound = |name| table.get(name)?.as_float();
                let (Some(from), Some(to)) = (bound("from"), bound("to")) else { continue };
                // Which ranges there are is in the file that all programs read.
                let is_same = |a: f64, b: f64| (a - b).abs() < 1e-6;
                let mut ranges = object.height_ranges.iter_mut();
                if let Some(range) = ranges.find(|range| is_same(range.from, from) && is_same(range.to, to)) {
                    range.settings.apply(&self.settings(table, report));
                }
            }
        }
    }

    /// The number of the plate is counted from 1.
    pub fn put_on_plate(&self, number: usize, plate: &mut Plate, report: &mut LoadReport) {
        for (_, table) in numbered(self.root.get("plate")).filter(|(index, _)| index + 1 == number) {
            for (id, value) in self.settings(table, report).iter() {
                let one: DynamicConfig = [(id, value.clone())].into_iter().collect();
                // Nothing shows other settings of a plate.
                if is_of_plates(id) || plate.trial.as_ref().is_some_and(|trial| trial.allows(id, &one)) {
                    plate.settings.apply(&one);
                } else {
                    let text = one.text(id).unwrap_or_default();
                    merge(
                        report,
                        LoadReport { invalid: vec![Problem { id, text }], ..LoadReport::default() },
                    );
                }
            }
        }
    }
}

fn tables(item: Option<&Item>) -> impl Iterator<Item = &Table> {
    item.and_then(Item::as_array_of_tables).into_iter().flatten()
}

/// Tables with their number, counted from 0.
fn numbered(item: Option<&Item>) -> impl Iterator<Item = (usize, &Table)> {
    tables(item).filter_map(|table| {
        let number = usize::try_from(table.get("number")?.as_integer()?).ok()?;
        Some((number.checked_sub(1)?, table))
    })
}
