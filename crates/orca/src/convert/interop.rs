//! `interop/orca.toml`: what Orca calls the presets of the library.
//!
//! ```toml
//! [printer."bambu/p1s"]
//! "Bambu Lab P1S 0.4 nozzle" = { nozzle = 0.4 }
//!
//! [filament."bambu/pla-basic"]
//! "Bambu PLA Basic @BBL P1P" = { printer = "bambu/p1p", nozzle = [0.4, 0.6, 0.8], formerly = ["PLA @P1P"] }
//!
//! [models]
//! "Bambu Lab P1S" = "bambu/p1s"
//! ```
//!
//! A preset of Orca is the new one in the circumstances that its facts describe. `any` lists alternatives, and nothing at
//! all is everywhere. `setting` is an id that Bambu Lab's printers know.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use toml_edit::{Array, DocumentMut, InlineTable, Item, Key, TableLike, Value};

use super::model::{Extruder, Facts, Flow, Id, Interop, Mode, NewLibrary};
use crate::kind::Kind;

pub const FILE: &str = "interop/orca.toml";

const HEADER: &str = "\
# What OrcaSlicer 2.5.4 and Bambu Studio call the presets of this library. Only their importer and exporter read this.
# Each preset of Orca is listed under the one that it became, with the facts under which it is that one.
";

/// The tables by kind.
const KINDS: [(Kind, &str); 3] =
    [(Kind::Printer, "printer"), (Kind::Filament, "filament"), (Kind::Process, "process")];

/// The file, taken apart.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Names {
    /// By kind and name.
    pub presets: Vec<Interop>,
    /// See [`NewLibrary::bases`].
    pub bases: BTreeMap<(Kind, String), Id>,
    pub models: BTreeMap<String, Id>,
    pub filament_ids: BTreeMap<String, BTreeSet<Id>>,
}

#[derive(Debug, thiserror::Error)]
pub enum InteropError {
    #[error(transparent)]
    Toml(#[from] toml_edit::TomlError),
    #[error("`{0}` is not as expected")]
    Shape(String),
}

fn texts<T>(list: &[T], text: impl Fn(&T) -> Value) -> Option<Value> {
    match list {
        [] => None,
        [one] => Some(text(one)),
        many => Some(Value::Array(many.iter().map(text).collect::<Array>())),
    }
}

fn facts(facts: &Facts) -> InlineTable {
    let nozzle = |nozzle: &u32| (f64::from(*nozzle) / 1000.0).into();
    let fields = [
        ("printer", texts(&facts.printer, |id| (&*id.0).into())),
        ("nozzle", texts(&facts.nozzle, nozzle)),
        ("nozzle_flow", texts(&facts.nozzle_flow, |flow| flow.name().into())),
        ("nozzle_material", texts(&facts.nozzle_material, |material| (*material).into())),
        ("extruder", texts(&facts.extruder, |extruder| extruder.name().into())),
        ("tool", texts(&facts.tool, |tool| i64::from(*tool).into())),
        ("mode", texts(&facts.mode, |mode| mode.name().into())),
        ("process", texts(&facts.process, |id| (&*id.0).into())),
    ];
    fields.into_iter().filter_map(|(name, value)| Some((name, value?))).collect()
}

/// The text of the file.
pub fn write(library: &NewLibrary) -> String {
    fn line(out: &mut String, key: &str, value: impl Into<Value>) {
        _ = writeln!(out, "{} = {}", Key::new(key).display_repr(), value.into().decorated("", ""));
    }
    let mut out = HEADER.to_owned();
    for (kind, name) in KINDS {
        let mut by_id: BTreeMap<&Id, Vec<&Interop>> = BTreeMap::new();
        for entry in library.interop.iter().filter(|entry| entry.kind == kind) {
            by_id.entry(&entry.id).or_default().push(entry);
        }
        for (id, entries) in by_id {
            _ = writeln!(out, "\n[{name}.{}]", Key::new(&id.0).display_repr());
            for entry in entries {
                let mut table = match &entry.facts[..] {
                    [] => InlineTable::new(),
                    // On printers it is known already which one is meant.
                    [one] if kind == Kind::Printer => facts(&Facts { printer: Vec::new(), ..one.clone() }),
                    [one] => facts(one),
                    many => {
                        let any = many.iter().map(|one| Value::InlineTable(facts(one)));
                        InlineTable::from_iter([("any", Value::Array(any.collect()))])
                    }
                };
                if !entry.old_names.is_empty() {
                    table.insert("formerly", Value::Array(entry.old_names.iter().collect()));
                }
                if let Some(id) = &entry.setting_id {
                    table.insert("setting", id.into());
                }
                line(&mut out, &entry.name, table);
            }
        }
    }
    out.push_str("\n# Names that Orca's own files extend, and what comes closest here.\n");
    for (kind, name) in KINDS {
        _ = writeln!(out, "\n[bases.{name}]");
        let of_kind = library.bases.iter().filter(|((of, _), _)| *of == kind);
        of_kind.for_each(|((_, name), id)| line(&mut out, name, &*id.0));
    }
    out.push_str("\n# `printer_model` of projects.\n[models]\n");
    library.models.iter().for_each(|(name, id)| line(&mut out, name, &*id.0));
    out.push_str(
        "\n# `filament_ids` of projects. Makers tune a filament for their printers under the same id.\n",
    );
    out.push_str("[filament_ids]\n");
    for (name, ids) in &library.filament_ids {
        let ids: Vec<_> = ids.iter().collect();
        texts(&ids, |id| (&*id.0).into()).into_iter().for_each(|ids| line(&mut out, name, ids));
    }
    out
}

/// Reads the text of the file.
pub fn read(text: &str) -> Result<Names, InteropError> {
    let document: DocumentMut = text.parse()?;
    let mut names = Names::default();
    for (kind, name) in KINDS {
        for (id, entries) in table(document.as_table(), name)?.iter() {
            for (name, entry) in shape(id, entries.as_table_like())?.iter() {
                let entry = shape(name, entry.as_table_like())?;
                let mut facts = match entry.get("any") {
                    Some(any) => {
                        let any = shape(name, any.as_array())?.iter();
                        any.map(|one| read_facts(shape(name, one.as_inline_table())?)).collect()
                    }
                    None => read_facts(entry).map(|facts| vec![facts]),
                }?;
                if kind == Kind::Printer {
                    facts.iter_mut().for_each(|facts| facts.printer = vec![Id(id.to_owned())]);
                }
                facts.retain(|facts| !facts.is_empty());
                names.presets.push(Interop {
                    kind,
                    name: name.to_owned(),
                    old_names: list(entry, "formerly", |value| value.as_str().map(Into::into))?,
                    id: Id(id.to_owned()),
                    facts,
                    setting_id: entry.get("setting").and_then(Item::as_str).map(Into::into),
                });
            }
        }
        for (old, id) in table(table(document.as_table(), "bases")?, name)?.iter() {
            names.bases.insert((kind, old.to_owned()), Id(shape(old, id.as_str())?.to_owned()));
        }
    }
    names.presets.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
    for (name, id) in table(document.as_table(), "models")?.iter() {
        names.models.insert(name.to_owned(), Id(shape(name, id.as_str())?.to_owned()));
    }
    let ids = table(document.as_table(), "filament_ids")?;
    for (name, _) in ids.iter() {
        let ids = list(ids, name, |id| id.as_str().map(|id| Id(id.into())))?;
        names.filament_ids.insert(name.to_owned(), ids.into_iter().collect());
    }
    Ok(names)
}

fn shape<T>(name: &str, value: Option<T>) -> Result<T, InteropError> {
    value.ok_or_else(|| InteropError::Shape(name.to_owned()))
}

fn table<'a>(parent: &'a dyn TableLike, name: &str) -> Result<&'a dyn TableLike, InteropError> {
    shape(name, parent.get(name).and_then(Item::as_table_like))
}

/// A list, or a single value in place of a list with one element.
fn list<T>(
    table: &dyn TableLike,
    name: &str,
    read: impl Fn(&Value) -> Option<T>,
) -> Result<Vec<T>, InteropError> {
    match table.get(name).and_then(Item::as_value) {
        None => Ok(Vec::new()),
        Some(Value::Array(list)) => shape(name, list.iter().map(&read).collect()),
        Some(one) => Ok(vec![shape(name, read(one))?]),
    }
}

fn read_facts(table: &dyn TableLike) -> Result<Facts, InteropError> {
    fn known<T: Copy>(all: &[T], name: impl Fn(T) -> &'static str) -> impl Fn(&Value) -> Option<T> {
        move |value| all.iter().copied().find(|one| Some(name(*one)) == value.as_str())
    }
    let id = |value: &Value| value.as_str().map(|id| Id(id.into()));
    let nozzle = |value: &Value| value.as_float().map(super::corpus::micrometres);
    let material = |value: &Value| {
        let known = <rslicer_config::enums::NozzleMaterial as rslicer_config::ConfigEnum>::INFO.names;
        known.iter().copied().find(|word| Some(*word) == value.as_str())
    };
    Ok(Facts {
        printer: list(table, "printer", id)?,
        nozzle: list(table, "nozzle", nozzle)?,
        nozzle_flow: list(table, "nozzle_flow", known(&Flow::ALL, Flow::name))?,
        nozzle_material: list(table, "nozzle_material", material)?,
        extruder: list(table, "extruder", known(&[Extruder::DirectDrive, Extruder::Bowden], Extruder::name))?,
        tool: list(table, "tool", |value| value.as_integer()?.try_into().ok())?,
        mode: list(table, "mode", known(&[Mode::Normal, Mode::Quiet], Mode::name))?,
        process: list(table, "process", id)?,
    })
}
