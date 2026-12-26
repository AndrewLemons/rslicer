//! What people and editors need to write preset files: a list of all settings, and a JSON Schema. Both are made from the
//! option table. See docs/PRESETS.md.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;

use anyhow::Context;
use rslicer_config::enums::{BedType, ExtruderType, NozzleType, NozzleVolumeType, ThumbnailFormat};
use rslicer_config::file_value::{EncodeError, Holds, encode};
use rslicer_config::keys as config_keys;
use rslicer_config::{
    ConfigEnum, Form, Kind, MAX_FILAMENTS, OptionDef, OptionId, PresetKind, Presets, Role, SCHEMA,
};
use serde_json::{Map, Value as Json, json};
use toml_edit::Value as Toml;

use crate::root;

const LIST: &str = "docs/SETTINGS.md";
const JSON_SCHEMA: &str = "library/schema/preset.schema.json";

pub fn write() -> anyhow::Result<()> {
    for (path, content) in [(LIST, list()), (JSON_SCHEMA, json_schema_text())] {
        let file = root().join(path);
        fs::create_dir_all(file.parent().expect("the path has a folder"))?;
        fs::write(&file, &content).with_context(|| format!("cannot write {path}"))?;
        println!("{path}: {} KB", content.len() / 1024);
    }
    Ok(())
}

// What both say.

/// The text about a setting, or at least its label. What replaces it for a filament has none of its own.
fn tooltip(def: &'static OptionDef) -> &'static str {
    let base = def.overrides.map_or(def, OptionId::def);
    let texts = [def.tooltip, base.tooltip, def.title(), base.title()];
    texts.into_iter().map(str::trim).find(|text| !text.is_empty()).unwrap_or_default()
}

fn default(id: OptionId) -> Option<Toml> {
    let value = match encode(id, id.default_value()) {
        // Machine limits have one for each mode of the printer; the first is the usual mode.
        Err(EncodeError::Several(..)) => encode(id, &id.default_value().select([0])),
        value => value,
    };
    value.ok().map(|value| value.decorated("", ""))
}

fn has_numbers(def: &OptionDef) -> bool {
    matches!(def.kind, Kind::Int | Kind::Float | Kind::Percent | Kind::FloatOrPercent)
}

/// The choices of a setting. Those that are not offered any more can still be in files.
fn choices(def: &OptionDef) -> Option<&'static [&'static str]> {
    match (def.kind, def.form) {
        (Kind::Enum(info), _) => Some(info.canonical),
        (_, Form::BedType) => Some(BedType::INFO.canonical),
        _ => None,
    }
}

/// The unit of plain numbers. Orca's texts name the percent sign for what can be a percentage as well.
fn unit(def: &OptionDef) -> &'static str {
    match def.kind {
        Kind::Percent => "%",
        _ => def.unit.trim_end_matches(" or %"),
    }
}

fn zero(def: &OptionDef) -> Option<String> {
    def.zero_is.map(|id| format!("0 stands for `{}`.", id.name()))
}

// The list of settings.

const INTRODUCTION: &str = "\
# Settings

<!-- Made from crates/config/options by `cargo xtask settings`. Do not edit. -->

All settings by group, as preset files, the command line, G-code templates and the interface name them. How to write
their values is described in [PRESETS.md](PRESETS.md).

- **Type**: *per tool* takes one value for all tools or a list with one for each. *list* always takes a list.
- **Range**: numbers beyond it are refused. For what can be a percentage, it is about both.
- **Presets**: the kinds of presets that can have the setting. If a filament has a setting of the printer or the process,
  its value goes before theirs, and `\"printer\"` or `\"process\"` leaves it to them again. Settings of a *project* are
  in no preset.
- **Orca**: the name in OrcaSlicer, which templates and the command line take as well.
";

fn list() -> String {
    let mut groups: BTreeMap<&str, BTreeMap<&str, Vec<OptionId>>> = BTreeMap::new();
    for id in OptionId::all().filter(|id| id.is_setting()) {
        let name = id.name();
        let group = name.split('.').next().unwrap_or(name);
        groups.entry(group).or_default().entry(name).or_default().push(id);
    }
    let mut text = INTRODUCTION.to_owned();
    let count: usize = groups.values().map(BTreeMap::len).sum();
    let _ = writeln!(text, "\n{count} settings in {} groups.", groups.len());
    for (group, settings) in groups {
        let _ = write!(
            text,
            "\n## {group}\n\n\
             | Setting | Type | Unit | Default | Range | Presets | Description | Orca |\n\
             | --- | --- | --- | --- | --- | --- | --- | --- |\n"
        );
        for (name, mut ids) in settings {
            text.push_str(&row(name, &mut ids));
        }
    }
    text.push_str(
        "\n## Options of Orca that are not settings\n\n\
         They serve Orca's way to keep presets, say what our files say elsewhere, or have no effect any more: ",
    );
    text.push_str(&keys(OptionId::all().filter(|id| id.def().role == Role::Bookkeeping)));
    text.push_str(".\n\nHow to reach a printer is no part of a preset: ");
    text.push_str(&keys(OptionId::all().filter(|id| id.def().role == Role::Connection)));
    text.push_str(".\n");
    text
}

fn keys(ids: impl Iterator<Item = OptionId>) -> String {
    let keys: BTreeSet<_> = ids.map(OptionId::key).collect();
    keys.into_iter().map(|key| format!("`{key}`")).collect::<Vec<_>>().join(", ")
}

/// A line for the options of one name: that of the printer or the process, and that which replaces it for a filament.
fn row(name: &str, ids: &mut [OptionId]) -> String {
    ids.sort_by_key(|id| id.def().overrides.is_some());
    let main = ids[0];
    let def = main.def();
    let kinds = PresetKind::ALL.iter().filter(|kind| ids.iter().any(|id| id.is_in(**kind)));
    let mut kinds: Vec<_> = kinds.map(|kind| kind.name()).collect();
    if kinds.is_empty() && def.presets.contains(Presets::PROJECT) {
        kinds.push("project");
    }
    let range = if has_numbers(def) {
        let (low, high) = def.limits();
        format!("{low} to {high}")
    } else {
        String::new()
    };
    let mut description = first_sentence(tooltip(def));
    if let Some(choices) = choices(def) {
        let choices: Vec<_> = choices.iter().map(|choice| format!("`{choice}`")).collect();
        let _ = write!(description, " One of {}.", choices.join(", "));
    }
    if let Some(zero) = zero(def) {
        let _ = write!(description, " {zero}");
    }
    let cells = [
        format!("`{name}`"),
        type_words(def),
        unit(def).into(),
        default(main).map(|value| default_cell(&value)).unwrap_or_default(),
        range,
        kinds.join(", "),
        description.trim().into(),
        ids.iter().map(|id| format!("`{}`", id.key())).collect::<Vec<_>>().join(", "),
    ];
    let cells: Vec<_> = cells.iter().map(|cell| cell.replace('|', "\\|")).collect();
    format!("| {} |\n", cells.join(" | "))
}

fn type_words(def: &OptionDef) -> String {
    let one = match (def.form, def.kind) {
        (Form::Numbers, _) => "numbers",
        (Form::Pair, _) => "pair of numbers",
        (Form::Triples, _) => "list of three numbers each",
        (Form::Outline, _) | (_, Kind::Points) => "outline",
        (Form::Volumes, _) => "list of volumes",
        (Form::Thumbnails, _) => "list of pictures",
        (Form::Ramming, _) => "table",
        (Form::BedType, _) | (_, Kind::Enum(_)) => "choice",
        (_, Kind::Bool) => "switch",
        (_, Kind::Int) => "whole number",
        (_, Kind::Float) => "number",
        (_, Kind::Percent) => "percentage",
        (_, Kind::FloatOrPercent) => "number or percentage",
        (_, Kind::Point) => "point",
        (_, Kind::String) if def.is_gcode => "G-code",
        (_, Kind::String) => "text",
    };
    match def.holds() {
        Holds::One => one.into(),
        Holds::PerTool => format!("{one}, per tool"),
        Holds::List if matches!(def.kind, Kind::Point) => "outline".into(),
        Holds::List => format!("{one}, list"),
    }
}

fn default_cell(value: &Toml) -> String {
    const LONGEST: usize = 40;
    let text = value.to_string();
    if text.is_empty() || text == "\"\"" || text == "[]" {
        String::new()
    } else if text.len() > LONGEST || text.contains(['\n', '`']) {
        "*long*".into()
    } else {
        format!("`{text}`")
    }
}

/// The first sentence of a text in one line, with nothing that Markdown would read as HTML.
fn first_sentence(text: &str) -> String {
    let paragraph = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let is_end = |(at, _): &(usize, &str)| {
        let before = &paragraph[..*at];
        let next = paragraph[at + 1..].trim_start().chars().next();
        !["e.g", "i.e", "etc", "vs", "approx"].iter().any(|short| before.ends_with(short))
            && next.is_some_and(|c| !c.is_lowercase())
    };
    let end = paragraph.match_indices(". ").find(is_end).map_or(paragraph.len(), |(at, _)| at + 1);
    let mut sentence = paragraph[..end].trim_end_matches([':', ' ']).replace('<', "&lt;");
    if !sentence.is_empty() && !sentence.ends_with(['.', '!', '?']) {
        sentence.push('.');
    }
    sentence
}

// The schema. Editors for TOML know different versions of JSON Schema, so it keeps to what all have in common.

/// A percentage as `file_value` reads it.
const PERCENTAGE: &str = r"^\s*[-+]?([0-9]+\.?[0-9]*|\.[0-9]+)\s*%$";
const WHOLE_PERCENTAGE: &str = r"^\s*[-+]?[0-9]+(\.0*)?\s*%$";
const ID: &str = r"^[a-z0-9]([a-z0-9.-]*[a-z0-9])?(/[a-z0-9]([a-z0-9.-]*[a-z0-9])?)*$";
const REFERENCE: &str =
    r"^([a-z0-9]([a-z0-9.-]*[a-z0-9])?:)?[a-z0-9]([a-z0-9.-]*[a-z0-9])?(/[a-z0-9]([a-z0-9.-]*[a-z0-9])?)*$";

fn json_schema_text() -> String {
    let mut text = serde_json::to_string_pretty(&json_schema()).expect("the keys are texts");
    text.push('\n');
    text
}

fn json_schema() -> Json {
    let mut definitions = Map::new();
    let offered =
        "Where the preset is offered. Without it: where its parent is. Without anything in it: everywhere.";
    for kind in [PresetKind::Filament, PresetKind::Process] {
        let mut table = facts(offered, None);
        if kind == PresetKind::Filament {
            table["properties"]["process"] = one_or_more(
                json!({ "type": "string", "pattern": REFERENCE }),
                "The chosen process is one of these presets or extends it.",
            );
        }
        definitions.insert(format!("{kind}_for"), table);
    }
    for kind in PresetKind::ALL {
        let settings = format!("{kind}_settings");
        let mut when = facts(
            "Settings that only hold under conditions. Tables apply in the order written, later ones on top.",
            Some(json!({ "$ref": format!("#/definitions/{settings}") })),
        );
        if kind == PresetKind::Printer {
            // Either the fact or the fields that differ.
            let fields = sections(kind).swap_remove(0).1;
            when["properties"]["printer"] = json!({ "anyOf": [when["properties"]["printer"], fields] });
        }
        definitions.insert(settings, settings_of(kind));
        definitions.insert(format!("{kind}_when"), when);
        definitions.insert(kind.name().into(), preset(kind));
    }
    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "Preset of rslicer",
        "description": "A printer, a filament or a process. See docs/PRESETS.md of rslicer.",
        "oneOf": PresetKind::ALL.map(|kind| json!({ "$ref": format!("#/definitions/{kind}") })),
        "definitions": definitions,
    })
}

fn object(description: &str, properties: Json) -> Json {
    json!({
        "type": "object",
        "description": description,
        "properties": properties,
        "additionalProperties": false,
    })
}

fn preset(kind: PresetKind) -> Json {
    let mut table = object(
        &format!("A {kind} preset."),
        json!({
            "schema": {
                "type": "integer", "enum": [SCHEMA],
                "description": "Version of the file format.",
            },
            "kind": { "type": "string", "enum": [kind.name()], "description": "What the preset is for." },
            "id": {
                "type": "string", "pattern": ID, "maxLength": 200,
                "description": "Key within its library and kind, by convention `brand/product`. The path of the file in \
                                a library is the same.",
            },
            "name": {
                "type": "string",
                "description": "What people see. Without the printer or the nozzle, which are shown from the data.",
            },
            "extends": {
                "type": "string", "pattern": REFERENCE,
                "description": "The preset of the same kind that this one builds on. `library:id` names one of another \
                                library.",
            },
            "abstract": {
                "type": "boolean", "default": false,
                "description": "Whether this is only a base for others, and never offered for printing.",
            },
            "description": { "type": "string", "description": "One or two sentences." },
            "formerly": one_or_more(
                json!({ "type": "string", "pattern": ID }),
                "Earlier ids of this preset, so that references to them still work.",
            ),
            "replaces": {
                "type": "string", "pattern": REFERENCE,
                "description": "The preset that this one stands in for: where both are offered, only this one is shown.",
            },
            "settings": { "$ref": format!("#/definitions/{kind}_settings") },
            "when": { "type": "array", "items": { "$ref": format!("#/definitions/{kind}_when") } },
        }),
    );
    table["required"] = json!(["schema", "kind", "id", "name"]);
    if kind != PresetKind::Printer {
        let one = json!({ "$ref": format!("#/definitions/{kind}_for") });
        table["properties"]["for"] = json!({ "anyOf": [one, { "type": "array", "items": one }] });
    }
    for (name, section) in sections(kind) {
        table["properties"][name] = section;
    }
    table
}

/// What describes a thing without being a setting.
fn sections(kind: PresetKind) -> Vec<(&'static str, Json)> {
    let text = |description: &str| json!({ "type": "string", "description": description });
    let codes = |description: &str| {
        json!({
            "type": "object", "additionalProperties": { "type": "string" }, "description": description,
        })
    };
    let reference = json!({ "type": "string", "pattern": REFERENCE });
    let filaments = json!({
        "anyOf": [reference, { "type": "array", "items": reference }],
        "description": "Filament presets.",
    });
    match kind {
        PresetKind::Printer => {
            let default = json!({
                "process": {
                    "type": "string", "pattern": REFERENCE, "description": "A process preset.",
                },
                "filaments": filaments.clone(),
            });
            let bed = json!({
                "model": text("Path of an STL file in the library."),
                "texture": text("Path of a picture in the library."),
            });
            let printer = json!({
                "maker": text("The maker's name as people write it, such as `Bambu Lab`."),
                "model": text(
                    "What G-code and templates call the model. Without it: the maker with the name of the preset.",
                ),
                "nozzles": one_or_more(diameter(), "Diameters of the nozzles that can be installed, in mm."),
                "default_nozzle": described(diameter(), "The nozzle that the printer comes with, in mm."),
                "default_nozzle_material": one_or_more(
                    words(NozzleType::INFO.canonical),
                    "What the nozzles are made of that the printer comes with, or a list with one for each tool. A \
                     `[when.printer]` says where it depends on the diameter.",
                ),
                "nozzle_flows": one_or_more(
                    words(NozzleVolumeType::INFO.canonical), "Flow types of the nozzles that can be installed.",
                ),
                "tools": {
                    "type": "integer", "minimum": 1, "default": 1,
                    "description": "How many tools (extruders) the printer has.",
                },
                "tags": {
                    "anyOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }],
                    "description": "Words that conditions can ask for, such as `enclosed`.",
                },
                "image": text("Path of a picture in the library."),
                "bed": object("How the bed looks.", bed),
                "hotend_model": text("Path of an STL file in the library: the print head, to show its size."),
                "default": object("What is selected with a new printer.", default),
                "starter_filaments": described(filaments.clone(), "Filaments to offer when the printer is added."),
                "runs_gcode_of": described(filaments, "Printers whose G-code this one can also print."),
                "unsupported_plates": described(
                    json!({ "anyOf": [
                        words(BedType::INFO.canonical), { "type": "array", "items": words(BedType::INFO.canonical) },
                    ] }),
                    "Build plates that do not fit the printer.",
                ),
                "host_type": described(
                    words(rslicer_presets::HOST_TYPES),
                    "How such a printer is usually reached: what to begin with when one is added.",
                ),
                "codes": codes("What makers call the printer on the network, by maker."),
            });
            let installed = json!({
                "nozzle": one_or_more(diameter(), "Diameter in mm, or a list with one for each tool."),
                "nozzle_flow": one_or_more(
                    words(NozzleVolumeType::INFO.canonical), "Flow type, or a list with one for each tool.",
                ),
                "nozzle_material": one_or_more(
                    words(NozzleType::INFO.canonical), "Material, or a list with one for each tool.",
                ),
            });
            vec![
                ("printer", object("What there is to know about the printer besides settings.", printer)),
                ("installed", object("What is installed in a printer that you own.", installed)),
            ]
        }
        PresetKind::Filament => {
            let codes = codes("What the tag of a spool or a feeder reports, by maker.");
            vec![(
                "filament",
                object(
                    "What there is to know about the filament besides settings.",
                    json!({ "codes": codes }),
                ),
            )]
        }
        // It takes the table, but there is nothing to say in it yet.
        PresetKind::Process => vec![("process", object("Has no fields yet.", json!({})))],
    }
}

/// A table of conditions, with the settings that hold under them.
fn facts(description: &str, settings: Option<Json>) -> Json {
    let mut table = object(
        description,
        json!({
            "printer": one_or_more(
                json!({ "type": "string", "pattern": REFERENCE }),
                "The printer is one of these presets or extends it.",
            ),
            "nozzle": one_or_more(diameter(), "The installed nozzle has one of these diameters in mm."),
            "nozzle_flow": one_or_more(
                words(NozzleVolumeType::INFO.canonical), "The installed nozzle is of one of these flow types.",
            ),
            "nozzle_material": one_or_more(
                words(NozzleType::INFO.canonical), "The installed nozzle is made of one of these materials.",
            ),
            "extruder": one_or_more(
                words(ExtruderType::INFO.canonical), "The extruder is of one of these types.",
            ),
            "tags": one_or_more(json!({ "type": "string" }), "The printer has all of these tags."),
            "tool": one_or_more(
                json!({ "type": "integer", "minimum": 1 }),
                "The value is for one of these tools of a printer with several, counted from 1.",
            ),
            "mode": one_or_more(
                words(&["normal", "quiet"]), "The printer runs in one of these modes. For settings of printers.",
            ),
        }),
    );
    if let Some(settings) = settings {
        table["properties"]["settings"] = settings;
    }
    table
}

fn words(words: &[&str]) -> Json {
    json!({ "type": "string", "enum": words })
}

fn diameter() -> Json {
    json!({ "type": "number", "exclusiveMinimum": 0 })
}

fn described(mut schema: Json, description: &str) -> Json {
    schema["description"] = description.into();
    schema
}

fn one_or_more(one: Json, description: &str) -> Json {
    json!({ "anyOf": [one, { "type": "array", "items": one, "minItems": 1 }], "description": description })
}

fn settings_of(kind: PresetKind) -> Json {
    let mut settings = object("Settings by group.", json!({}));
    // These are said under [installed].
    let is_installed =
        |id: &OptionId| [config_keys::NOZZLE_DIAMETER.id, config_keys::NOZZLE_TYPE.id].contains(id);
    for id in kind.settings().filter(|id| !is_installed(id)) {
        let mut parts: Vec<_> = id.name().split('.').collect();
        let last = parts.pop().expect("splitting gives at least one part");
        let mut table = &mut settings;
        let mut group = String::new();
        for part in parts {
            group = if group.is_empty() { part.into() } else { format!("{group}.{part}") };
            table = &mut table["properties"][part];
            if table.is_null() {
                *table = object(&format!("Settings of `{group}`."), json!({}));
            }
        }
        table["properties"][last] = setting(id);
    }
    settings
}

fn setting(id: OptionId) -> Json {
    let def = id.def();
    let mut one = one(def);
    if let Some(owner) = def.left_to() {
        let word =
            json!({ "type": "string", "enum": [owner], "description": format!("What the {owner} has.") });
        one = json!({ "anyOf": [one, word] });
    }
    let mut schema = match def.holds() {
        Holds::One => one,
        Holds::PerTool => {
            json!({ "anyOf": [one, { "type": "array", "items": one, "maxItems": MAX_FILAMENTS }] })
        }
        Holds::List => json!({ "type": "array", "items": one }),
    };
    let base = def.overrides.map_or(def, OptionId::def);
    let title = if def.title().is_empty() { base.title() } else { def.title() };
    if !title.is_empty() {
        schema["title"] = title.into();
    }
    schema["description"] = description(def).into();
    if let Some(default) = default(id) {
        schema["default"] = to_json(&default);
    }
    schema
}

fn description(def: &'static OptionDef) -> String {
    let mut facts = Vec::new();
    if has_numbers(def) {
        let (low, high) = def.limits();
        let unit = unit(def);
        facts.push(format!("From {low} to {high}{}{unit}.", if unit.is_empty() { "" } else { " " }));
    } else if !def.unit.is_empty() {
        facts.push(format!("In {}.", def.unit));
    }
    facts.extend(zero(def));
    if let Some(base) = def.overrides {
        let owner = PresetKind::ALL.iter().find(|kind| base.is_in(**kind));
        let owner = owner.map_or("printer", |kind| kind.name());
        facts.push(format!("Replaces that of the {owner}; `\"{owner}\"` takes back what a parent says."));
    }
    [tooltip(def), &facts.join(" ")]
        .iter()
        .filter(|text| !text.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The schema of a value, or of one in a list.
fn one(def: &OptionDef) -> Json {
    let (low, high) = def.limits();
    // Limits are whole numbers most of the time, and should look like it.
    let number = |kind: &str| json!({ "type": kind, "minimum": plain(low), "maximum": plain(high) });
    let coordinates = |count: usize| {
        let any = json!({ "type": "number" });
        json!({ "type": "array", "items": any, "minItems": count, "maxItems": count })
    };
    let percentage = json!({ "type": "string", "pattern": PERCENTAGE });
    let array = |items: Json| json!({ "type": "array", "items": items });
    let place = json!({ "type": "array", "items": number("number"), "minItems": 2, "maxItems": 2 });
    let table = |properties: Json, required: Json| {
        json!({
            "type": "object", "properties": properties, "required": required, "additionalProperties": false,
        })
    };
    let form = match def.form {
        Form::Plain => {
            return match def.kind {
                Kind::Bool => json!({ "type": "boolean" }),
                Kind::Int if def.unit == "%" => {
                    json!({ "anyOf": [number("integer"), { "type": "string", "pattern": WHOLE_PERCENTAGE }] })
                }
                Kind::Float if def.unit == "%" => json!({ "anyOf": [number("number"), percentage] }),
                Kind::Int => number("integer"),
                Kind::Float => number("number"),
                Kind::Percent => percentage,
                Kind::FloatOrPercent => json!({ "anyOf": [number("number"), percentage] }),
                Kind::Point => place,
                Kind::Points => array(place),
                Kind::Enum(info) => words(info.canonical),
                Kind::String => json!({ "type": "string" }),
            };
        }
        Form::BedType => {
            // Empty for `no choice`.
            let mut plates = BedType::INFO.canonical.to_vec();
            plates.push("");
            return words(&plates);
        }
        Form::Numbers => array(json!({ "type": "number" })),
        Form::Pair => coordinates(2),
        Form::Triples => array(coordinates(3)),
        Form::Outline => array(coordinates(2)),
        Form::Volumes => array(table(
            json!({
                "outline": { "type": "array", "items": coordinates(2), "minItems": 1 },
                "min_z": { "type": "number", "description": "Where the volume begins, in mm. Without it: the bed." },
                "max_z": { "type": "number", "description": "Where the volume ends, in mm. Without it: nowhere." },
            }),
            json!(["outline"]),
        )),
        Form::Thumbnails => array(table(
            json!({
                "size": described(coordinates(2), "Width and height in pixels."),
                "format": words(ThumbnailFormat::INFO.canonical),
            }),
            json!(["size"]),
        )),
        Form::Ramming => table(
            json!({
                "line_width": percentage,
                "line_spacing": percentage,
                "flow": described(array(json!({ "type": "number" })), "Flow in mm³/s, for each quarter of a second."),
                "curve": described(array(coordinates(2)), "Points of the curve: time in s, and flow in mm³/s."),
            }),
            json!(["line_width", "line_spacing", "flow", "curve"]),
        ),
    };
    // Orca's text for the same thing.
    json!({ "anyOf": [form, { "type": "string" }] })
}

fn plain(v: f64) -> Json {
    if v.fract() == 0.0 { json!(v as i64) } else { json!(v) }
}

fn to_json(value: &Toml) -> Json {
    match value {
        Toml::String(v) => json!(v.value()),
        Toml::Integer(v) => json!(v.value()),
        Toml::Float(v) => json!(v.value()),
        Toml::Boolean(v) => json!(v.value()),
        Toml::Datetime(v) => json!(v.value().to_string()),
        Toml::Array(list) => list.iter().map(to_json).collect(),
        Toml::InlineTable(table) => {
            Json::Object(table.iter().map(|(key, value)| (key.to_owned(), to_json(value))).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use jsonschema::Validator;
    use rslicer_config::file_value::{ValueError, decode_value};
    use toml_edit::DocumentMut;

    use super::*;

    fn validator() -> Validator {
        jsonschema::draft7::new(&json_schema()).unwrap()
    }

    fn document(text: &str) -> Json {
        let document: DocumentMut = text.parse().unwrap();
        to_json(&document.as_item().clone().into_value().unwrap())
    }

    fn complaints(validator: &Validator, preset: &Json) -> Vec<String> {
        validator.iter_errors(preset).map(|error| format!("{}: {error}", error.instance_path())).collect()
    }

    #[test]
    fn generated_files_are_up_to_date() {
        const HINT: &str = "run `cargo xtask settings`";
        let read =
            |path: &str| fs::read_to_string(root().join(path)).unwrap_or_default().replace("\r\n", "\n");
        assert!(read(LIST) == list(), "{LIST} is out of date: {HINT}");
        // The order of its keys depends on what else is built.
        let schema: Json = serde_json::from_str(&read(JSON_SCHEMA)).unwrap_or_default();
        assert!(schema == json_schema(), "{JSON_SCHEMA} is out of date: {HINT}");
    }

    /// The schema and the program agree on what a setting takes.
    #[test]
    fn schema_takes_what_the_program_reads() {
        const VALUES: &[&str] = &[
            "true",
            "1",
            "0",
            "-5",
            "0.5",
            "1e9",
            "'text'",
            "'printer'",
            "'process'",
            "''",
            "'50%'",
            "'50'",
            "'% 5'",
            "'.5 %'",
            "[]",
            "[1]",
            "[1, 2]",
            "[[1, 2]]",
            "[[1, 2, 3]]",
            "[1, 2, 3]",
            "[[0, 0], [9, 0], [9, 9]]",
            "[[[0, 0], [9, 0], [9, 9]]]",
            "[true, false]",
            "['a', 'b']",
            "['50%', 3]",
            "{ a = 1 }",
            "[{ size = [48, 48], format = 'png' }]",
            "[{ size = [48, 48], format = 'gif' }]",
            "[{ outline = [[0, 0], [9, 0], [9, 9]], max_z = 3 }]",
            "[{ min_z = 3 }]",
            "{ line_width = '120%', line_spacing = '100%', flow = [6.6], curve = [[0.05, 6.6]] }",
        ];
        let mut wrong = Vec::new();
        for id in PresetKind::ALL.into_iter().flat_map(PresetKind::settings) {
            let schema = jsonschema::draft7::new(&setting(id)).unwrap();
            let own = choices(id.def()).unwrap_or_default().iter().map(|choice| format!("'{choice}'"));
            let own = own.chain(default(id).map(|value| value.to_string()));
            for text in VALUES.iter().map(|text| (*text).to_owned()).chain(own) {
                let value: Toml = text.parse().unwrap();
                let read = decode_value(id, &value);
                // Patterns cannot say which percentages are too high.
                if text.contains('%') && matches!(read, Err(ValueError::OutOfRange { .. })) {
                    continue;
                }
                let is_read = read.is_ok();
                if schema.is_valid(&to_json(&value)) != is_read {
                    wrong.push(format!("{id} = {text}: read by the program: {is_read}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn schema_takes_the_examples_of_the_documentation() {
        let text = fs::read_to_string(root().join("docs/PRESETS.md")).unwrap();
        let blocks = text.split("```toml\n").skip(1).map(|block| block.split("```").next().unwrap());
        let presets: Vec<_> = blocks.filter(|block| block.contains("kind = ")).collect();
        assert!(!presets.is_empty());
        for preset in presets {
            assert_eq!(complaints(&validator(), &document(preset)), [""; 0]);
        }
    }

    fn files(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                files(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "toml") {
                found.push(path);
            }
        }
    }

    #[test]
    fn schema_takes_the_official_library() {
        let mut found = Vec::new();
        for kind in ["printers", "filaments", "processes"] {
            files(&root().join("library").join(kind), &mut found);
        }
        let validator = validator();
        for path in found {
            let preset = document(&fs::read_to_string(&path).unwrap());
            assert_eq!(complaints(&validator, &preset), [""; 0], "{}", path.display());
        }
    }

    #[test]
    fn schema_finds_mistakes() {
        let validator = validator();
        let header = "schema = 1\nkind = 'filament'\nid = 'a/b'\nname = 'B'\n";
        let is_fine = |more: &str| validator.is_valid(&document(&format!("{header}{more}")));
        assert!(is_fine(""));
        assert!(is_fine(
            "[settings.retraction]\nlength = 0.8\n[[when]]\nnozzle = 0.2\nsettings.flow.ratio = 0.9"
        ));
        assert!(is_fine(
            "replaces = 'x:a/c'\n[[for]]\nprinter = 'a'\n[[for]]\nprocess = ['b']\nnozzle_material = 'brass'"
        ));
        assert!(is_fine("[for]"));
        let printer = "schema = 1\nkind = 'printer'\nid = 'a'\nname = 'A'\n[printer]\ntools = 2\nruns_gcode_of = ['b']\n\
                       unsupported_plates = []\n[installed]\nnozzle = [0.4, 0.6]\nnozzle_material = 'brass'\n\
                       [[when]]\nnozzle = 0.2\n[when.printer]\ndefault = { process = 'fine' }\n\
                       [[when]]\nprinter = 'b'\n";
        assert_eq!(complaints(&validator, &document(printer)), [""; 0]);
        for wrong in [
            "[[when]]\nprocess = 'a'",
            "[[when]]\n[when.printer]\ntools = 1",
            "[settings.retraction]\nlenght = 0.8",
            "[settings.retraction]\nlength = '0.8'",
            // Of a process.
            "[settings.layer]\nheight = 0.2",
            "[printer]\nnozzles = 0.4",
            "[for]\nnozle = 0.4",
            "[[when]]\nextruder = 'direct'",
            "extends = 'Generic PLA'",
        ] {
            assert!(!is_fine(wrong), "{wrong}");
        }
        assert!(!validator.is_valid(&document("schema = 1\nkind = 'filament'\nname = 'B'")));
    }

    #[test]
    fn descriptions_are_cut_after_a_sentence() {
        assert_eq!(first_sentence("Takes a while, e.g. An hour. Or two."), "Takes a while, e.g. An hour.");
        assert_eq!(first_sentence("\nOne <line> of 0.4 mm\nand more"), "One &lt;line> of 0.4 mm.");
        assert_eq!(first_sentence(""), "");
    }
}
