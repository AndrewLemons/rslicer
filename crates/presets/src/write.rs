//! From a [`Preset`] to the text of a file, in the one layout that new files have.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use rslicer_config::file_value::{self, EncodeError};
use toml_edit::{Array, InlineTable, Value};

use crate::facts::Conditions;
use crate::preset::{Preset, Section, Stated};

/// The fields of a table in the order they are written; `None` for those that are not set.
pub(crate) type Fields = Vec<(&'static str, Option<Value>)>;

pub(crate) fn one_or_list<T>(items: &[T], write: impl Fn(&T) -> Value) -> Option<Value> {
    match items {
        [] => None,
        [one] => Some(write(one)),
        many => Some(list(many, write)),
    }
}

pub(crate) fn list<T>(items: &[T], write: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(write).collect::<Array>())
}

pub(crate) fn text<T: ToString>(text: &T) -> Value {
    text.to_string().into()
}

fn table(fields: Fields) -> Option<Value> {
    let fields: InlineTable = fields.into_iter().filter_map(|(name, value)| Some((name, value?))).collect();
    (!fields.is_empty()).then_some(Value::InlineTable(fields))
}

fn codes(codes: &BTreeMap<String, String>) -> Option<Value> {
    let table: InlineTable = codes.iter().map(|(maker, code)| (maker.as_str(), text(code))).collect();
    (!table.is_empty()).then_some(Value::InlineTable(table))
}

/// A diameter as people write it: `0.4`, not `0.4000000059604645`.
pub(crate) fn number(v: &f64) -> Value {
    Value::from((v * 1e6).round() / 1e6)
}

pub(crate) fn header(preset: &Preset) -> Fields {
    vec![
        ("schema", Some(i64::from(preset.schema).into())),
        ("kind", Some(text(&preset.kind()))),
        ("id", Some(text(&preset.id))),
        ("name", Some(text(&preset.name))),
        ("extends", preset.extends.as_ref().map(text)),
        ("abstract", preset.is_abstract.then(|| true.into())),
        ("description", (!preset.description.is_empty()).then(|| text(&preset.description))),
        ("formerly", (!preset.formerly.is_empty()).then(|| list(&preset.formerly, text))),
    ]
}

/// The tables that belong to the kind.
pub(crate) fn sections(section: &Section) -> Vec<(&'static str, Fields)> {
    match section {
        Section::Printer(printer) => {
            let bed = table(vec![
                ("model", printer.bed.model.as_ref().map(text)),
                ("texture", printer.bed.texture.as_ref().map(text)),
            ]);
            let filaments = &printer.default.filaments;
            let default = table(vec![
                ("process", printer.default.process.as_ref().map(text)),
                ("filaments", (!filaments.is_empty()).then(|| list(filaments, text))),
            ]);
            let flows = &printer.nozzle_flows;
            vec![
                (
                    "printer",
                    vec![
                        ("nozzles", (!printer.nozzles.is_empty()).then(|| list(&printer.nozzles, number))),
                        ("default_nozzle", printer.default_nozzle.as_ref().map(number)),
                        ("nozzle_flows", (!flows.is_empty()).then(|| list(flows, text))),
                        ("tags", printer.tags.as_ref().map(|tags| list(tags, text))),
                        ("image", printer.image.as_ref().map(text)),
                        ("bed", bed),
                        ("default", default),
                        ("codes", codes(&printer.codes)),
                    ],
                ),
                (
                    "installed",
                    vec![
                        ("nozzle", one_or_list(&printer.installed.nozzle, number)),
                        ("nozzle_flow", one_or_list(&printer.installed.nozzle_flow, text)),
                    ],
                ),
            ]
        }
        Section::Filament(filament) => vec![("filament", vec![("codes", codes(&filament.codes))])],
        Section::Process => Vec::new(),
    }
}

pub(crate) fn facts(conditions: &Conditions) -> Fields {
    vec![
        ("printer", one_or_list(&conditions.printer, text)),
        ("nozzle", one_or_list(&conditions.nozzle, number)),
        ("nozzle_flow", one_or_list(&conditions.nozzle_flow, text)),
        ("extruder", one_or_list(&conditions.extruder, text)),
        ("tags", (!conditions.tags.is_empty()).then(|| list(&conditions.tags, text))),
        ("tool", one_or_list(&conditions.tool, |tool| i64::from(*tool).into())),
        ("mode", one_or_list(&conditions.mode, text)),
    ]
}

impl Preset {
    /// The text of a new file: header, kind, `[for]`, settings by group, then the `[[when]]` tables.
    ///
    /// What is in [`problems`](Self::problems) is not in it. Files that exist are changed with
    /// [`PresetFile`](crate::PresetFile), which keeps everything it is not told to change.
    ///
    /// It fails if a setting has a value that files have no form for.
    pub fn to_toml(&self) -> Result<String, EncodeError> {
        let mut out = String::new();
        fields(&mut out, header(self));
        for (name, content) in sections(&self.section) {
            if content.iter().any(|(_, value)| value.is_some()) {
                _ = writeln!(out, "\n[{name}]");
                fields(&mut out, content);
            }
        }
        if let Some(conditions) = &self.offered_for {
            out.push_str("\n[for]\n");
            fields(&mut out, facts(conditions));
        }
        settings(&mut out, "settings", &self.settings, "\n")?;
        for when in &self.when {
            out.push_str("\n[[when]]\n");
            fields(&mut out, facts(&when.conditions));
            settings(&mut out, "when.settings", &when.settings, "")?;
        }
        Ok(out)
    }
}

fn fields(out: &mut String, fields: Fields) {
    for (name, value) in fields {
        if let Some(value) = value {
            line(out, name, value);
        }
    }
}

fn line(out: &mut String, name: &str, value: Value) {
    let key = toml_edit::Key::new(name);
    _ = writeln!(out, "{} = {}", key.display_repr(), value.decorated("", ""));
}

fn settings(out: &mut String, table: &str, stated: &[Stated], gap: &str) -> Result<(), EncodeError> {
    // The last of several statements of a setting counts.
    let sorted: BTreeMap<_, _> = stated.iter().map(|one| (split(one.id.name()), one)).collect();
    let mut last = None;
    for ((group, name), one) in sorted {
        if last != Some(group) {
            out.push_str(gap);
            _ = match group {
                "" => writeln!(out, "[{table}]"),
                group => writeln!(out, "[{table}.{group}]"),
            };
            last = Some(group);
        }
        line(out, name, file_value::encode(one.id, &one.value)?);
    }
    Ok(())
}

/// The table and the key of a setting.
pub(crate) fn split(name: &str) -> (&str, &str) {
    name.rsplit_once('.').unwrap_or(("", name))
}
