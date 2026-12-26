//! From the text of a file to a [`Preset`].
//!
//! Only a header that does not say what the file is makes reading fail. Everything else that cannot be used is noted
//! in [`Preset::problems`], because files of newer versions must still work as far as they can.

use std::collections::BTreeMap;
use std::sync::Arc;

use rslicer_config::{file_value, schema};
use toml_edit::{Document, Item, Key, TableLike, Value};

use crate::facts::Conditions;
use crate::names::{IdError, Kind, PresetId, Reference};
use crate::options::{self, Found};
use crate::preset::{
    Bed, FilamentSection, Installed, Preset, PrinterSection, Problem, ProblemKind, Section, Selection,
    Stated, When,
};

/// A file does not say what it is.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{file}:{line}: {reason}")]
pub struct ParseError {
    pub file: Arc<str>,
    /// Counted from 1.
    pub line: u32,
    pub reason: ParseReason,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ParseReason {
    #[error("this is not valid TOML: {0}")]
    Toml(String),
    #[error("`{field}` is missing; it must be {expected}")]
    Missing { field: &'static str, expected: &'static str },
    #[error("`{field}` must be {expected}, not {found}")]
    Wrong { field: &'static str, expected: &'static str, found: String },
    #[error("`{field}`: {error}")]
    Id { field: &'static str, error: IdError },
}

/// Turns positions in a text into line numbers.
pub(crate) struct Lines(Vec<usize>);

impl Lines {
    fn new(text: &str) -> Self {
        Self(text.bytes().enumerate().filter(|(_, byte)| *byte == b'\n').map(|(i, _)| i).collect())
    }

    /// The line of a position, counted from 1.
    fn at(&self, position: usize) -> u32 {
        self.0.partition_point(|end| *end < position) as u32 + 1
    }
}

/// The lines of fields that refer to something, by their full names. For messages about what they refer to.
pub(crate) type Marks = Vec<(&'static str, u32)>;

/// Reads values and notes what is wrong with them.
pub(crate) struct Reader {
    file: Arc<str>,
    lines: Lines,
    pub problems: Vec<Problem>,
    pub marks: Marks,
}

const ID: &str = "an id such as \"bambu/p1s\"";
const IDS: &str = "an id such as \"bambu/p1s\" or a list of ids";
const SCHEMA: &str = "a whole number, the version of the file format";
const TEXT: &str = "text in quotes";
const TEXTS: &str = "text in quotes or a list of texts";
const DIAMETERS: &str = "a diameter in mm or a list of them";
const DIAMETER: &str = "a diameter in mm";
const CODES: &str = "a table of texts such as { bambu = \"GFA00\" }";

pub(crate) fn preset(text: &str, file: &Arc<str>) -> Result<(Preset, Marks), ParseError> {
    let (mut reader, document) = Reader::open(text, file)?;
    let schema = document.get("schema").and_then(Item::as_integer);
    let kind = document.get("kind").and_then(Item::as_str).and_then(Kind::from_name);
    let mut root = document.into_table();
    if let (Some(schema @ 1..), Some(kind)) = (schema.and_then(|v| u32::try_from(v).ok()), kind)
        && schema < rslicer_config::SCHEMA
    {
        // What moves keeps its position in the text, so that messages name the lines of the file.
        each_settings(&mut root, &mut |settings| _ = schema::upgrade(kind, schema, settings));
    }
    let preset = reader.preset(&root)?;
    Ok((preset, reader.marks))
}

/// Calls `each` with the settings of every scope.
pub(crate) fn each_settings(root: &mut dyn TableLike, each: &mut dyn FnMut(&mut dyn TableLike)) {
    let mut visit = |scope: &mut dyn TableLike| {
        if let Some(settings) = scope.get_mut("settings").and_then(Item::as_table_like_mut) {
            each(settings);
        }
    };
    visit(root);
    match root.get_mut("when") {
        Some(Item::ArrayOfTables(tables)) => tables.iter_mut().for_each(|table| visit(table)),
        Some(Item::Value(Value::Array(list))) => {
            list.iter_mut().filter_map(Value::as_inline_table_mut).for_each(|table| visit(table));
        }
        _ => {}
    }
}

/// What was found instead of what was expected, in plain words.
fn found(item: &Item) -> String {
    match item {
        Item::Value(value) => value_found(value),
        Item::None | Item::Table(_) | Item::ArrayOfTables(_) => "a table".into(),
    }
}

pub(crate) fn value_found(value: &Value) -> String {
    match value {
        Value::String(text) => {
            let text = text.value();
            let short: String = text.chars().take(40).collect();
            let more = if short.len() < text.len() { "..." } else { "" };
            format!("the text {short:?}{more}")
        }
        Value::Integer(v) => format!("the number {}", v.value()),
        Value::Float(v) => format!("the number {}", v.value()),
        Value::Boolean(v) => format!("`{}`", v.value()),
        Value::Datetime(_) => "a date".into(),
        Value::Array(list) if list.is_empty() => "an empty list".into(),
        Value::Array(_) => "a list".into(),
        Value::InlineTable(_) => "a table".into(),
    }
}

pub(crate) fn number(value: &Value) -> Option<f64> {
    value.as_float().or_else(|| value.as_integer().map(|v| v as f64)).filter(|v| v.is_finite())
}

fn string(value: &Value) -> Option<String> {
    value.as_str().map(Into::into)
}

/// The items of a list, or a value that stands for a list of one. `None` if one of them is not as `read` needs it, or
/// if there are none.
fn one_or_more<T>(item: &Item, read: impl Fn(&Value) -> Option<T>) -> Option<Vec<T>> {
    match item.as_value()? {
        Value::Array(list) if list.is_empty() => None,
        Value::Array(list) => list.iter().map(read).collect(),
        value => read(value).map(|one| vec![one]),
    }
}

/// The tables of an array, written as `[[name]]` or in one line.
fn tables(item: &Item) -> Option<Vec<&dyn TableLike>> {
    match item {
        Item::ArrayOfTables(tables) => Some(tables.iter().map(|table| table as &dyn TableLike).collect()),
        Item::Value(Value::Array(list)) => {
            list.iter().map(|one| one.as_inline_table().map(|table| table as &dyn TableLike)).collect()
        }
        _ => None,
    }
}

impl Reader {
    pub fn open<'a>(text: &'a str, file: &Arc<str>) -> Result<(Self, Document<&'a str>), ParseError> {
        let lines = Lines::new(text);
        let document = Document::parse(text).map_err(|error| ParseError {
            file: file.clone(),
            line: error.span().map_or(1, |span| lines.at(span.start)),
            reason: ParseReason::Toml(error.message().trim_end().replace('\n', "; ")),
        })?;
        Ok((Self { file: file.clone(), lines, problems: Vec::new(), marks: Vec::new() }, document))
    }

    pub fn line(&self, key: Option<&Key>, item: &Item) -> u32 {
        let span = key.and_then(Key::span).or_else(|| item.span());
        span.map_or(1, |span| self.lines.at(span.start))
    }

    pub fn error(&self, line: u32, reason: ParseReason) -> ParseError {
        ParseError { file: self.file.clone(), line, reason }
    }

    fn problem(&mut self, line: u32, kind: ProblemKind) {
        self.problems.push(Problem { line, kind });
    }

    /// A field that must be right for the file to be of use.
    pub fn header<T>(
        &mut self,
        table: &dyn TableLike,
        field: &'static str,
        expected: &'static str,
        read: impl Fn(&Item) -> Option<T>,
    ) -> Result<Option<T>, ParseError> {
        let Some((key, item)) = table.get_key_value(field) else { return Ok(None) };
        let line = self.line(Some(key), item);
        self.marks.push((field, line));
        match read(item) {
            Some(value) => Ok(Some(value)),
            None => Err(self.error(line, ParseReason::Wrong { field, expected, found: found(item) })),
        }
    }

    pub fn text(&mut self, table: &dyn TableLike, field: &'static str) -> Result<Option<String>, ParseError> {
        self.header(table, field, TEXT, |item| item.as_str().map(Into::into))
    }

    pub fn required<T>(
        &self,
        field: &'static str,
        expected: &'static str,
        value: Option<T>,
    ) -> Result<T, ParseError> {
        value.ok_or_else(|| self.error(1, ParseReason::Missing { field, expected }))
    }

    pub fn schema(&mut self, table: &dyn TableLike) -> Result<u32, ParseError> {
        let schema = self.header(table, "schema", SCHEMA, |item| {
            item.as_integer().and_then(|v| u32::try_from(v).ok()).filter(|v| *v > 0)
        })?;
        self.required("schema", SCHEMA, schema)
    }

    fn mark(&self, field: &str) -> u32 {
        self.marks.iter().find(|(name, _)| *name == field).map_or(1, |(_, line)| *line)
    }

    /// Turns text of the header into an id.
    pub fn id<T>(&self, field: &'static str, id: Result<T, IdError>) -> Result<T, ParseError> {
        id.map_err(|error| self.error(self.mark(field), ParseReason::Id { field, error }))
    }

    fn preset(&mut self, root: &dyn TableLike) -> Result<Preset, ParseError> {
        const KINDS: &str = "\"printer\", \"filament\" or \"process\"";
        let schema = self.schema(root)?;
        let kind = self.header(root, "kind", KINDS, |item| item.as_str().and_then(Kind::from_name))?;
        let kind = self.required("kind", KINDS, kind)?;
        let id = self.text(root, "id")?;
        let id = self.id("id", self.required("id", ID, id)?.parse())?;
        let name = self.text(root, "name")?;
        let name = self.required("name", TEXT, name)?;
        let extends = match self.text(root, "extends")? {
            Some(parent) => Some(self.id("extends", parent.parse::<Reference>())?),
            None => None,
        };
        let is_abstract = self.header(root, "abstract", "`true` or `false`", Item::as_bool)?;
        let description = self.text(root, "description")?.unwrap_or_default();
        let formerly = self.header(root, "formerly", IDS, |item| one_or_more(item, string))?;
        let formerly = formerly.unwrap_or_default();
        let formerly = formerly.iter().map(|id| id.parse::<PresetId>());
        let formerly = self.id("formerly", formerly.collect::<Result<_, _>>())?;

        let replaces = match self.text(root, "replaces")? {
            Some(other) => Some(self.id("replaces", other.parse::<Reference>())?),
            None => None,
        };

        let mut preset = Preset {
            schema,
            id,
            name,
            extends,
            is_abstract: is_abstract.unwrap_or(false),
            description,
            formerly,
            replaces,
            ..Preset::new(kind, PresetId::new("x").expect("a letter is an id"), "")
        };
        for (name, item) in root.iter() {
            let line = self.line(root.key(name), item);
            match name {
                "schema" | "kind" | "id" | "name" | "extends" | "abstract" | "description" | "formerly"
                | "replaces" => {}
                "for" => {
                    self.marks.push(("for", line));
                    let all = tables(item).or_else(|| Some(vec![self.table(line, "for", item)?]));
                    preset.offered_for = Some(match all {
                        Some(all) => all.into_iter().map(|table| self.conditions(table, None).0).collect(),
                        // What cannot be read must not offer the preset everywhere.
                        None => {
                            vec![Conditions { not_understood: vec!["for".into()], ..Conditions::default() }]
                        }
                    });
                }
                "settings" => {
                    if let Some(table) = self.table(line, "settings", item) {
                        self.settings(table, &mut String::new(), kind, &mut preset.settings);
                    }
                }
                "when" => {
                    let Some(tables) = tables(item) else {
                        let field = name.into();
                        let expected = "written as [[when]]";
                        self.problem(line, ProblemKind::BadField { field, expected, found: found(item) });
                        continue;
                    };
                    for table in tables {
                        let when = self.when(table, kind, line);
                        preset.when.push(when);
                    }
                }
                _ => self.section(name, line, item, &mut preset.section),
            }
        }
        preset.problems = std::mem::take(&mut self.problems);
        // Thousands of presets are kept in memory.
        preset.settings.shrink_to_fit();
        preset.when.shrink_to_fit();
        preset.when.iter_mut().for_each(|when| when.settings.shrink_to_fit());
        preset.problems.sort_by_key(|problem| problem.line);
        Ok(preset)
    }

    fn table<'a>(&mut self, line: u32, field: &str, item: &'a Item) -> Option<&'a dyn TableLike> {
        let table = item.as_table_like();
        if table.is_none() {
            let (field, found) = (field.into(), found(item));
            self.problem(line, ProblemKind::BadField { field, expected: "a table", found });
        }
        table
    }

    /// Calls `each` with the name, line and content of the fields of a table; it returns whether it knows the field.
    fn fields(
        &mut self,
        prefix: &'static str,
        table: &dyn TableLike,
        mut each: impl FnMut(&mut Self, &str, u32, &Item) -> bool,
    ) {
        for (name, item) in table.iter() {
            let line = self.line(table.key(name), item);
            if !each(self, name, line, item) {
                self.problem(line, ProblemKind::UnknownField(format!("{prefix}.{name}")));
            }
        }
    }

    /// Reads a field that can be done without.
    fn read<T>(
        &mut self,
        field: &'static str,
        line: u32,
        item: &Item,
        expected: &'static str,
        read: impl Fn(&Item) -> Option<T>,
    ) -> Option<T> {
        self.marks.push((field, line));
        let value = read(item);
        if value.is_none() {
            self.problem(line, ProblemKind::BadField { field: field.into(), expected, found: found(item) });
        }
        value
    }

    fn references(&mut self, field: &'static str, line: u32, item: &Item) -> Vec<Reference> {
        // An empty list says something here: nothing is chosen.
        if item.as_array().is_some_and(|list| list.is_empty()) {
            return Vec::new();
        }
        let ids = self.read(field, line, item, IDS, |item| one_or_more(item, string)).unwrap_or_default();
        let mut references = Vec::with_capacity(ids.len());
        for id in ids {
            match id.parse() {
                Ok(reference) => references.push(reference),
                Err(error) => self.problem(line, ProblemKind::BadId { field: field.into(), error }),
            }
        }
        references
    }

    fn codes(&mut self, field: &'static str, line: u32, item: &Item) -> BTreeMap<String, String> {
        let read = |item: &Item| {
            let table = item.as_table_like()?;
            table.iter().map(|(maker, code)| Some((maker.to_owned(), code.as_str()?.to_owned()))).collect()
        };
        self.read(field, line, item, CODES, read).unwrap_or_default()
    }

    fn section(&mut self, name: &str, line: u32, item: &Item, section: &mut Section) {
        match (name, section) {
            ("printer", Section::Printer(section)) => {
                if let Some(table) = self.table(line, name, item) {
                    self.printer(table, section);
                }
            }
            ("installed", Section::Printer(section)) => {
                if let Some(table) = self.table(line, name, item) {
                    section.installed = self.installed(table);
                }
            }
            ("filament", Section::Filament(FilamentSection { codes })) => {
                if let Some(table) = self.table(line, name, item) {
                    self.fields("filament", table, |reader, name, line, item| {
                        if name == "codes" {
                            *codes = reader.codes("filament.codes", line, item);
                        }
                        name == "codes"
                    });
                }
            }
            // It has no fields yet.
            ("process", Section::Process) => {
                if let Some(table) = self.table(line, name, item) {
                    self.fields("process", table, |_, _, _, _| false);
                }
            }
            _ => self.problem(line, ProblemKind::UnknownField(name.into())),
        }
    }

    fn printer(&mut self, table: &dyn TableLike, section: &mut PrinterSection) {
        let text = |item: &Item| item.as_str().map(String::from);
        let texts = |item: &Item| one_or_more(item, string);
        self.fields("printer", table, |reader, name, line, item| {
            match name {
                "maker" => section.maker = reader.read("printer.maker", line, item, TEXT, text),
                "model" => section.model = reader.read("printer.model", line, item, TEXT, text),
                "nozzles" => {
                    let read = |item: &Item| one_or_more(item, diameter);
                    section.nozzles =
                        reader.read("printer.nozzles", line, item, DIAMETERS, read).unwrap_or_default();
                }
                "default_nozzle" => {
                    let read = |item: &Item| item.as_value().and_then(diameter);
                    section.default_nozzle =
                        reader.read("printer.default_nozzle", line, item, DIAMETER, read);
                }
                "default_nozzle_material" => {
                    section.default_nozzle_material = reader
                        .read("printer.default_nozzle_material", line, item, TEXTS, texts)
                        .unwrap_or_default();
                }
                "hotend_model" => {
                    section.hotend_model = reader.read("printer.hotend_model", line, item, TEXT, text);
                }
                "host_type" => section.host_type = reader.read("printer.host_type", line, item, TEXT, text),
                "nozzle_flows" => {
                    section.nozzle_flows =
                        reader.read("printer.nozzle_flows", line, item, TEXTS, texts).unwrap_or_default();
                }
                "tags" if item.as_array().is_some_and(|list| list.is_empty()) => {
                    section.tags = Some(Vec::new());
                }
                "tags" => section.tags = reader.read("printer.tags", line, item, TEXTS, texts),
                "tools" => {
                    const TOOLS: &str = "a whole number from 1";
                    let read = |item: &Item| u32::try_from(item.as_integer()?).ok().filter(|v| *v > 0);
                    section.tools = reader.read("printer.tools", line, item, TOOLS, read);
                }
                "starter_filaments" => {
                    section.starter_filaments =
                        Some(reader.references("printer.starter_filaments", line, item));
                }
                "runs_gcode_of" => {
                    section.runs_gcode_of = Some(reader.references("printer.runs_gcode_of", line, item));
                }
                "unsupported_plates" if item.as_array().is_some_and(|list| list.is_empty()) => {
                    section.unsupported_plates = Some(Vec::new());
                }
                "unsupported_plates" => {
                    section.unsupported_plates =
                        reader.read("printer.unsupported_plates", line, item, TEXTS, texts);
                }
                "image" => section.image = reader.read("printer.image", line, item, TEXT, text),
                "codes" => section.codes = reader.codes("printer.codes", line, item),
                "bed" => {
                    let Some(table) = reader.table(line, "printer.bed", item) else { return true };
                    let mut bed = Bed::default();
                    reader.fields("printer.bed", table, |reader, name, line, item| {
                        match name {
                            "model" => bed.model = reader.read("printer.bed.model", line, item, TEXT, text),
                            "texture" => {
                                bed.texture = reader.read("printer.bed.texture", line, item, TEXT, text);
                            }
                            _ => return false,
                        }
                        true
                    });
                    section.bed = bed;
                }
                "default" => {
                    let Some(table) = reader.table(line, "printer.default", item) else { return true };
                    let mut default = Selection::default();
                    reader.fields("printer.default", table, |reader, name, line, item| {
                        match name {
                            "process" => {
                                let ids = reader.references("printer.default.process", line, item);
                                default.process = ids.into_iter().next();
                            }
                            "filaments" => {
                                default.filaments =
                                    Some(reader.references("printer.default.filaments", line, item));
                            }
                            _ => return false,
                        }
                        true
                    });
                    section.default = default;
                }
                _ => return false,
            }
            true
        });
    }

    fn installed(&mut self, table: &dyn TableLike) -> Installed {
        let mut installed = Installed::default();
        self.fields("installed", table, |reader, name, line, item| {
            match name {
                "nozzle" => {
                    let read = |item: &Item| one_or_more(item, diameter);
                    installed.nozzle =
                        reader.read("installed.nozzle", line, item, DIAMETERS, read).unwrap_or_default();
                }
                "nozzle_flow" => {
                    let read = |item: &Item| one_or_more(item, string);
                    installed.nozzle_flow =
                        reader.read("installed.nozzle_flow", line, item, TEXTS, read).unwrap_or_default();
                }
                "nozzle_material" => {
                    let read = |item: &Item| one_or_more(item, string);
                    installed.nozzle_material =
                        reader.read("installed.nozzle_material", line, item, TEXTS, read).unwrap_or_default();
                }
                _ => return false,
            }
            true
        });
        installed
    }

    fn when(&mut self, table: &dyn TableLike, kind: Kind, start: u32) -> When {
        // The position of a table's header is not available for tables that others are nested in.
        let first = table.iter().filter_map(|(name, _)| table.key(name)?.span()).map(|span| span.start).min();
        let line = first.map_or(start, |position| self.lines.at(position));
        let (conditions, printer) = self.conditions(table, Some(kind));
        let mut when = When { conditions, printer, settings: Vec::new(), line };
        if let Some(item) = table.get("settings")
            && let Some(table) = self.table(line, "when.settings", item)
        {
            self.settings(table, &mut String::new(), kind, &mut when.settings);
        }
        when
    }

    /// Reads the facts of `[for]`, or of a `[[when]]` in a preset of the kind `when`, which can have more in it.
    fn conditions(
        &mut self,
        table: &dyn TableLike,
        when: Option<Kind>,
    ) -> (Conditions, Option<Box<PrinterSection>>) {
        let mut conditions = Conditions::default();
        let mut section = None;
        for (name, item) in table.iter() {
            let line = self.line(table.key(name), item);
            let texts = |item: &Item| one_or_more(item, string);
            match name {
                "settings" if when.is_some() => {}
                "printer" if when == Some(Kind::Printer) && item.is_table_like() => {
                    let mut fields = PrinterSection::default();
                    // Marks are for the fields that hold always.
                    let marks = self.marks.len();
                    if let Some(table) = item.as_table_like() {
                        self.printer(table, &mut fields);
                    }
                    self.marks.truncate(marks);
                    section = Some(Box::new(fields));
                }
                "printer" => {
                    let read = |item: &Item| one_or_more(item, |value| value.as_str()?.parse().ok());
                    if let Some(list) = self.fact("printer", IDS, line, item, &mut conditions, read) {
                        conditions.printer = list;
                    }
                }
                "nozzle" => {
                    let read = |item: &Item| one_or_more(item, diameter);
                    if let Some(list) = self.fact("nozzle", DIAMETERS, line, item, &mut conditions, read) {
                        conditions.nozzle = list;
                    }
                }
                "nozzle_flow" => {
                    if let Some(list) = self.fact("nozzle_flow", TEXTS, line, item, &mut conditions, texts) {
                        conditions.nozzle_flow = list;
                    }
                }
                "nozzle_material" => {
                    let list = self.fact("nozzle_material", TEXTS, line, item, &mut conditions, texts);
                    conditions.nozzle_material = list.unwrap_or_default();
                }
                "process" => {
                    let read = |item: &Item| one_or_more(item, |value| value.as_str()?.parse().ok());
                    let list = self.fact("process", IDS, line, item, &mut conditions, read);
                    conditions.process = list.unwrap_or_default();
                }
                "extruder" => {
                    if let Some(list) = self.fact("extruder", TEXTS, line, item, &mut conditions, texts) {
                        conditions.extruder = list;
                    }
                }
                "tags" => {
                    if let Some(list) = self.fact("tags", TEXTS, line, item, &mut conditions, texts) {
                        conditions.tags = list;
                    }
                }
                "tool" => {
                    const TOOLS: &str = "the number of a tool, from 1, or a list of them";
                    let tool =
                        |v: &Value| v.as_integer().and_then(|v| u32::try_from(v).ok()).filter(|v| *v > 0);
                    let read = |item: &Item| one_or_more(item, tool);
                    if let Some(list) = self.fact("tool", TOOLS, line, item, &mut conditions, read) {
                        conditions.tool = list;
                    }
                }
                "mode" => {
                    if let Some(list) = self.fact("mode", TEXTS, line, item, &mut conditions, texts) {
                        conditions.mode = list;
                    }
                }
                _ => {
                    self.problem(line, ProblemKind::UnknownFact(name.into()));
                    conditions.not_understood.push(name.into());
                }
            }
        }
        (conditions, section)
    }

    fn fact<T>(
        &mut self,
        field: &'static str,
        expected: &'static str,
        line: u32,
        item: &Item,
        conditions: &mut Conditions,
        read: impl Fn(&Item) -> Option<Vec<T>>,
    ) -> Option<Vec<T>> {
        let list = read(item);
        if list.is_none() {
            self.problem(line, ProblemKind::BadFact { field, expected, found: found(item) });
            conditions.not_understood.push(field.into());
        }
        list
    }

    /// Reads a table of settings and those within. `group` is its name, with a dot at the end unless empty.
    fn settings(&mut self, table: &dyn TableLike, group: &mut String, kind: Kind, stated: &mut Vec<Stated>) {
        let group_len = group.len();
        for (key, item) in table.iter() {
            group.push_str(key);
            let line = self.line(table.key(key), item);
            match (options::find(kind, group), item.as_table_like()) {
                (Found::Option(id), _) => match file_value::decode(id, item) {
                    Ok(value) => stated.push(Stated { id, value, line }),
                    Err(error) => self.problem(line, error.into()),
                },
                (Found::Nothing, Some(table)) => {
                    group.push('.');
                    self.settings(table, group, kind, stated);
                }
                (Found::Derived, _) => self.problem(line, ProblemKind::Derived(group.clone())),
                (Found::Elsewhere(belongs), _) => {
                    self.problem(line, ProblemKind::WrongKind { name: group.clone(), kind, belongs });
                }
                (Found::Nothing, None) if options::is_connection(group) => {
                    self.problem(line, ProblemKind::Connection(group.clone()));
                }
                (Found::Nothing, None) => {
                    self.problem(line, ProblemKind::UnknownSetting { name: group.clone(), similar: None });
                }
            }
            group.truncate(group_len);
        }
    }
}

fn diameter(value: &Value) -> Option<f64> {
    number(value).filter(|v| *v > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// There is no older schema yet, so this moves a setting the way a migration would.
    #[test]
    fn migrated_settings_keep_their_lines() {
        let text = "schema = 1\nkind = \"process\"\nid = \"a\"\nname = \"A\"\n\n[settings.walls]\ncount = 4\n\
                    [[when]]\nnozzle = 0.4\nsettings.walls.count = 5\n";
        let (mut reader, document) = Reader::open(text, &"a.toml".into()).unwrap();
        let mut root = document.into_table();
        each_settings(&mut root, &mut |settings| {
            let walls = settings.get_mut("walls").and_then(Item::as_table_like_mut).unwrap();
            let count = walls.remove("count").unwrap();
            let mut group = toml_edit::Table::new();
            group.insert("loops", count);
            settings.insert("wall", Item::Table(group));
        });
        let preset = reader.preset(&root).unwrap();
        assert_eq!(preset.problems, []);
        let line = |stated: &[Stated]| (stated[0].value.clone(), stated[0].line);
        assert_eq!(line(&preset.settings), (rslicer_config::Value::Int(4), 7));
        assert_eq!(line(&preset.when[0].settings), (rslicer_config::Value::Int(5), 10));
    }
}
