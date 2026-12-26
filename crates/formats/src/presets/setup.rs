//! The file with the setup, and the manifests of the libraries in a project.

use std::collections::BTreeMap;

use rslicer_config::names::clean_name;
use rslicer_config::{DynamicConfig, LoadReport, MAX_FILAMENTS};
use rslicer_presets::{Choice, Installed, Kind, LibraryId, PresetKey, PrinterInUse, Reference, Setup};
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, Value, value};

use super::table::{MAX_LISTED, of_kind, put_all, read_all, read_kind};
use super::{Carried, Note, Used};

const HEAD: &str = "# The presets of this project, and what was changed about them. `presets` has copies of those that are not in \
                    the official library.\n";
/// Libraries that a project can name.
const MAX_LIBRARIES: usize = 200;

pub(super) fn write(carried: &Carried) -> String {
    let Setup { printer, process, filaments, project } = &carried.setup;
    let mut document = DocumentMut::new();
    let root = document.as_table_mut();
    root.insert("schema", value(i64::from(rslicer_config::SCHEMA)));
    let mut notes = carried.notes.iter();
    let mut table = |kind, preset: &PresetKey, edits: &DynamicConfig, installed: Option<&Installed>| {
        let mut table = Table::new();
        table.insert("preset", value(preset.to_string()));
        if let Some(Note { name, hash }) = notes.next() {
            for (field, text) in [("name", name), ("hash", hash)] {
                if !text.is_empty() {
                    table.insert(field, value(text));
                }
            }
        }
        let installed = installed.map(write_installed).filter(|installed| !installed.is_empty());
        installed.map(|installed| table.insert("installed", Item::Table(installed)));
        let settings = of_kind(kind, edits);
        if !settings.is_empty() {
            table.insert("settings", Item::Table(settings));
        }
        table
    };
    let installed = Some(&printer.installed);
    let printer = table(Kind::Printer, &printer.preset, &printer.edits, installed);
    root.insert("printer", Item::Table(printer));
    root.insert("process", Item::Table(table(Kind::Process, &process.preset, &process.edits, None)));
    let filaments = filaments.iter().map(|one| table(Kind::Filament, &one.preset, &one.edits, None));
    root.insert("filaments", Item::ArrayOfTables(filaments.collect::<ArrayOfTables>()));
    let mut own = Table::new();
    own.set_implicit(true);
    put_all(&mut own, project);
    if !own.is_empty() {
        root.insert("project", Item::Table(own));
    }
    let mut libraries = Table::new();
    libraries.set_implicit(true);
    for (id, used) in &carried.libraries {
        let mut table = Table::new();
        table.insert("version", value(&used.version));
        if let Some(source) = &used.source {
            table.insert("source", value(source));
        }
        libraries.insert(id.as_str(), Item::Table(table));
    }
    if !libraries.is_empty() {
        root.insert("libraries", Item::Table(libraries));
    }
    format!("{HEAD}{document}")
}

fn write_installed(installed: &Installed) -> Table {
    let Installed { nozzle, nozzle_flow, nozzle_material } = installed;
    let mut table = Table::new();
    if !nozzle.is_empty() {
        table.insert("nozzle", value(nozzle.iter().copied().collect::<Array>()));
    }
    for (name, words) in [("nozzle_flow", nozzle_flow), ("nozzle_material", nozzle_material)] {
        if !words.is_empty() {
            table.insert(name, value(words.iter().collect::<Array>()));
        }
    }
    table
}

pub(super) fn read(text: &str) -> Result<Carried, String> {
    let document: DocumentMut = text.parse().map_err(|error: toml_edit::TomlError| error.to_string())?;
    let root = document.as_table();
    let schema = root.get("schema").and_then(Item::as_integer).and_then(|schema| u32::try_from(schema).ok());
    let schema = schema.filter(|schema| *schema > 0).ok_or("`schema` is missing")?;
    let mut reader = Reader { schema, report: LoadReport::default(), notes: Vec::new() };
    reader.check(root, "", &["schema", "printer", "process", "filaments", "project", "libraries"]);

    let printer = root.get("printer").and_then(Item::as_table_like).ok_or("there is no printer")?;
    let Choice { preset, edits } = reader.choice(Kind::Printer, printer)?;
    let installed = match printer.get("installed").and_then(Item::as_table_like) {
        Some(table) => reader.installed(table)?,
        None => Installed::default(),
    };
    let process = root.get("process").and_then(Item::as_table_like).ok_or("there is no process")?;
    let process = reader.choice(Kind::Process, process)?;
    let filaments = root.get("filaments").and_then(Item::as_array_of_tables);
    let filaments = filaments.filter(|list| !list.is_empty()).ok_or("there is no filament")?;
    if filaments.len() > MAX_FILAMENTS {
        return Err(format!("there are more than {MAX_FILAMENTS} filaments"));
    }
    let filaments = filaments.iter().map(|table| reader.choice(Kind::Filament, table));
    let filaments = filaments.collect::<Result<_, _>>()?;
    let project = match root.get("project").and_then(Item::as_table_like) {
        Some(table) => read_all(table, schema, &mut reader.report),
        None => DynamicConfig::new(),
    };
    let libraries = root.get("libraries").and_then(Item::as_table_like).map(read_libraries);
    Ok(Carried {
        setup: Setup { printer: PrinterInUse { preset, installed, edits }, process, filaments, project },
        schema,
        notes: reader.notes,
        libraries: libraries.unwrap_or_default(),
        files: Vec::new(),
        report: reader.report,
    })
}

struct Reader {
    schema: u32,
    report: LoadReport,
    notes: Vec<Note>,
}

impl Reader {
    /// Notes fields that a newer version may know.
    fn check(&mut self, table: &dyn TableLike, prefix: &str, known: &[&str]) {
        for (name, _) in table.iter().filter(|(name, _)| !known.contains(name)) {
            let name = clean_name(&format!("{prefix}{name}"));
            if self.report.unknown.len() < MAX_LISTED && !self.report.unknown.contains(&name) {
                self.report.unknown.push(name);
            }
        }
    }

    fn choice(&mut self, kind: Kind, table: &dyn TableLike) -> Result<Choice, String> {
        let prefix = format!("{kind}.");
        let known = ["preset", "name", "hash", "settings", "installed"];
        self.check(table, &prefix, &known[..if kind == Kind::Printer { 5 } else { 4 }]);
        let text = |name| table.get(name).and_then(Item::as_str);
        let preset = text("preset").ok_or_else(|| format!("a {kind} has no `preset`"))?;
        let preset = match preset.parse::<Reference>().map_err(|error| error.to_string())? {
            Reference { library: Some(library), id } => PresetKey { library, id },
            Reference { library: None, id } => return Err(format!("`{id}` does not name its library")),
        };
        self.notes.push(Note {
            name: clean_name(text("name").unwrap_or_default()),
            hash: clean_name(text("hash").unwrap_or_default()),
        });
        let edits = read_kind(kind, table.get("settings"), self.schema, &mut self.report);
        Ok(Choice { preset, edits })
    }

    fn installed(&mut self, table: &dyn TableLike) -> Result<Installed, String> {
        self.check(table, "printer.installed.", &["nozzle", "nozzle_flow", "nozzle_material"]);
        fn list<T>(
            table: &dyn TableLike,
            name: &str,
            read: impl Fn(&Value) -> Option<T>,
        ) -> Result<Vec<T>, String> {
            let Some(item) = table.get(name) else { return Ok(Vec::new()) };
            let list = item.as_array().filter(|list| list.len() <= MAX_FILAMENTS);
            let list = list.and_then(|list| list.iter().map(read).collect());
            list.ok_or_else(|| format!("`installed.{name}` is not a list of what can be installed"))
        }
        let diameter = |value: &Value| {
            let number = value.as_float().or(value.as_integer().map(|number| number as f64));
            number.filter(|number| *number > 0.0 && *number <= 10.0)
        };
        let word = |value: &Value| value.as_str().map(clean_name);
        Ok(Installed {
            nozzle: list(table, "nozzle", diameter)?,
            nozzle_flow: list(table, "nozzle_flow", word)?,
            nozzle_material: list(table, "nozzle_material", word)?,
        })
    }
}

fn read_libraries(table: &dyn TableLike) -> BTreeMap<LibraryId, Used> {
    let read = |(id, item): (&str, &Item)| {
        let text = |name| item.as_table_like()?.get(name)?.as_str().map(clean_name);
        // People are shown this and may open it.
        let source = text("source").filter(|address| address.starts_with("https://"));
        Some((id.parse().ok()?, Used { version: text("version").unwrap_or_default(), source }))
    };
    table.iter().take(MAX_LIBRARIES).filter_map(read).collect()
}

/// The manifest of the copies from one library, which makes them a library again.
pub(super) fn manifest(id: &LibraryId, used: &Used) -> String {
    let mut document = manifest_of(id);
    if !used.version.is_empty() {
        document.insert("version", value(&used.version));
    }
    document.to_string()
}

/// The manifest of the library that a project has here. It tells where the copies are from.
pub(super) fn project_manifest(id: &LibraryId, from: &BTreeMap<LibraryId, Used>) -> String {
    let mut document = manifest_of(id);
    let mut dependencies = Table::new();
    for (id, used) in from {
        let mut dependency = InlineTable::new();
        if let Some(source) = &used.source {
            dependency.insert("source", source.into());
        }
        dependencies.insert(id.as_str(), value(dependency));
    }
    document.insert("dependencies", Item::Table(dependencies));
    document.to_string()
}

fn manifest_of(id: &LibraryId) -> DocumentMut {
    let mut document = DocumentMut::new();
    document.insert("schema", value(i64::from(rslicer_config::SCHEMA)));
    document.insert("id", value(id.as_str()));
    document.insert("name", value(id.as_str()));
    document.insert("description", value("Copies for a project"));
    document
}
