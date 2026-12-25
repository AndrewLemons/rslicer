//! Compiles `options/**/*.toml` into the option table, the typed keys and the typed configs.
//!
//! One data file per group keeps a definition in one place; generating plain code from it is faster to compile than a
//! macro over 800 options, and the generated structs are ordinary Rust for readers and tools.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::{env, fs};

use serde::Deserialize;
use toml::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    preset: String,
    #[serde(default = "setting")]
    role: String,
}

fn setting() -> String {
    "setting".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Def {
    /// `group.name` in our own files. Overrides take that of the option they override.
    name: Option<String>,
    role: Option<String>,
    /// The option that this one replaces for a filament.
    overrides: Option<String>,
    /// The option whose value a zero stands for.
    zero_is: Option<String>,
    /// How our own files write a text that is really something else.
    form: Option<String>,
    #[serde(default)]
    gcode: bool,
    /// All slots of the list belong to one preset, although they are for a filament.
    #[serde(default)]
    whole_list: bool,
    #[serde(rename = "type")]
    ty: String,
    default: Option<Value>,
    min: Option<f64>,
    max: Option<f64>,
    percent_above: Option<f64>,
    ratio_over: Option<String>,
    #[serde(default)]
    label: String,
    #[serde(default)]
    full_label: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    tooltip: String,
    #[serde(default)]
    unit: String,
    mode: Option<String>,
    presets: Option<Vec<String>>,
    per: Option<String>,
    steps: Option<Vec<String>>,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    choices: Vec<Value>,
    editor: Option<String>,
    #[serde(default)]
    multiline: bool,
    #[serde(default)]
    full_width: bool,
    #[serde(default)]
    readonly: bool,
    height: Option<u8>,
    cli: Option<bool>,
}

struct Entry {
    key: String,
    scope: &'static str,
    group: String,
    preset: String,
    role: String,
    def: Def,
}

const SCOPES: [(&str, &str); 4] =
    [("region", "Region"), ("object", "Object"), ("print", "Print"), ("", "None")];

fn main() {
    println!("cargo::rerun-if-changed=options");
    println!("cargo::rerun-if-changed=migrations");
    println!("cargo::rerun-if-changed=build.rs");

    let mut entries = Vec::new();
    let mut groups: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
    for (dir, scope) in SCOPES {
        let mut files: Vec<_> = fs::read_dir(Path::new("options").join(dir))
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "toml"))
            .filter(|p| !["cli.toml", "placeholders.toml"].iter().any(|other| p.ends_with(other)))
            .collect();
        files.sort();
        for file in files {
            let text = fs::read_to_string(&file).unwrap();
            let doc =
                text.lines().next().and_then(|l| l.strip_prefix("# ")).expect("files start with a comment");
            let group = file.file_stem().unwrap().to_str().unwrap().to_owned();
            let mut table: toml::Table = text.parse().unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            let header: Group = table.remove("group").expect("files have a [group]").try_into().unwrap();
            groups.entry(scope).or_default().push((group.clone(), doc.to_owned()));
            for (key, value) in table {
                let def = value.try_into().unwrap_or_else(|e| panic!("{}: {key}: {e}", file.display()));
                entries.push(Entry {
                    key,
                    scope,
                    group: group.clone(),
                    preset: header.preset.clone(),
                    role: header.role.clone(),
                    def,
                });
            }
        }
    }

    // The table is sorted so that lookups can use binary search; groups keep the order of their file.
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by(|a, b| entries[*a].key.cmp(&entries[*b].key));
    let out = env::var("OUT_DIR").unwrap();
    fs::write(Path::new(&out).join("options.rs"), table_code(&entries, &order)).unwrap();
    fs::write(Path::new(&out).join("keys.rs"), keys_code(&entries, &order)).unwrap();
    fs::write(Path::new(&out).join("configs.rs"), configs_code(&entries, &groups)).unwrap();
    fs::write(Path::new(&out).join("migrations.rs"), migrations_code()).unwrap();
    let cli = fs::read_to_string("options/cli.toml").unwrap();
    fs::write(Path::new(&out).join("cli.rs"), cli_code(&cli)).unwrap();
    let placeholders = fs::read_to_string("options/placeholders.toml").unwrap();
    fs::write(Path::new(&out).join("placeholders.rs"), placeholders_code(&placeholders)).unwrap();
}

/// The files `2.toml`, `3.toml` and so on, without a gap.
fn migrations_code() -> String {
    let count = fs::read_dir("migrations").unwrap().filter(|f| {
        let path = f.as_ref().unwrap().path();
        path.extension().is_some_and(|e| e == "toml")
    });
    let mut out = String::from("const MIGRATIONS: &[&str] = &[\n");
    for schema in 2..2 + count.count() {
        let path = Path::new("migrations").join(format!("{schema}.toml"));
        writeln!(
            out,
            "{:?},",
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        )
        .unwrap();
    }
    out + "];\n"
}

/// The parts of a type such as `[enum:NozzleType?]`.
struct Type<'a> {
    base: &'a str,
    list: bool,
    nullable: bool,
}

fn parse_type(ty: &str) -> Type<'_> {
    let inner = ty.strip_prefix('[').and_then(|t| t.strip_suffix(']'));
    let base = inner.unwrap_or(ty);
    Type { base: base.trim_end_matches('?'), list: inner.is_some(), nullable: base.ends_with('?') }
}

fn kind_code(base: &str) -> String {
    match base {
        "bool" => "Kind::Bool".into(),
        "int" => "Kind::Int".into(),
        "float" => "Kind::Float".into(),
        "percent" => "Kind::Percent".into(),
        "float_or_percent" => "Kind::FloatOrPercent".into(),
        "point" => "Kind::Point".into(),
        "points" => "Kind::Points".into(),
        "string" => "Kind::String".into(),
        _ => {
            let name = base.strip_prefix("enum:").unwrap_or_else(|| panic!("unknown type {base}"));
            format!("Kind::Enum(<crate::enums::{name} as crate::value::ConfigEnum>::INFO)")
        }
    }
}

/// The Rust type of a typed option.
fn rust_type(def: &Def) -> String {
    let ty = parse_type(&def.ty);
    let element = match ty.base {
        "bool" => "bool",
        "int" => "i32",
        "float" => "f64",
        "percent" => "crate::Percent",
        "float_or_percent" => "crate::FloatOrPercent",
        "point" => "crate::DVec2",
        "points" => "std::sync::Arc<[crate::DVec2]>",
        "string" => "std::sync::Arc<str>",
        base => &format!("crate::enums::{}", &base["enum:".len()..]),
    };
    // An option that is nil by default means "not set"; elsewhere nil only defers to another preset, which is settled
    // before a value is read.
    let unset = ty.nullable && defaults(def).iter().any(|d| d == "nil");
    match (ty.list, unset) {
        (false, _) => element.to_owned(),
        (true, false) => format!("crate::List<{element}>"),
        (true, true) => format!("crate::List<Option<{element}>>"),
    }
}

fn scalar_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Integer(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Boolean(b) => if *b { "1" } else { "0" }.into(),
        _ => panic!("unsupported default {v:?}"),
    }
}

fn defaults(def: &Def) -> Vec<String> {
    match def.default.as_ref().expect("options have a default") {
        Value::Array(items) => items.iter().map(scalar_text).collect(),
        v => vec![scalar_text(v)],
    }
}

fn pascal(text: &str) -> String {
    text.split('_').map(|w| w[..1].to_uppercase() + &w[1..]).collect()
}

fn opt<T: std::fmt::Debug>(v: &Option<T>) -> String {
    format!("{v:?}")
}

fn choices_code(choices: &[Value]) -> String {
    let mut out = String::from("&[");
    for choice in choices {
        let (value, label) = match choice {
            Value::String(s) => (s.as_str(), s.as_str()),
            Value::Array(pair) => (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()),
            _ => panic!("choices are strings or pairs of strings"),
        };
        write!(out, "Choice {{ value: {value:?}, label: {label:?} }},").unwrap();
    }
    out + "]"
}

/// Where options are in the sorted table, by key.
struct Ranks<'a> {
    entries: &'a [Entry],
    order: &'a [usize],
}

impl Ranks<'_> {
    fn find(&self, key: &str, user: &str) -> usize {
        let found = self.order.binary_search_by(|i| self.entries[*i].key.as_str().cmp(key));
        found.unwrap_or_else(|_| panic!("{user}: there is no option {key}"))
    }

    fn id_code(&self, key: Option<&str>, user: &str) -> String {
        key.map_or("None".into(), |key| format!("Some(OptionId::new({}))", self.find(key, user)))
    }

    fn overridden_by(&self, key: &str) -> Option<&str> {
        let mut by = self.entries.iter().filter(|e| e.def.overrides.as_deref() == Some(key));
        let first = by.next().map(|e| e.key.as_str());
        assert!(by.next().is_none(), "{key}: overridden twice");
        first
    }

    /// The name of an option, which is its key as long as it has none.
    fn name<'a>(&'a self, e: &'a Entry) -> &'a str {
        match (&e.def.overrides, &e.def.name) {
            (Some(_), Some(_)) => panic!("{}: overrides have the name of what they override", e.key),
            (Some(base), None) => self.name(&self.entries[self.order[self.find(base, &e.key)]]),
            (None, name) => name.as_deref().unwrap_or(&e.key),
        }
    }
}

fn role(e: &Entry) -> &str {
    e.def.role.as_deref().unwrap_or(&e.role)
}

/// The names of all settings with their places in the table, sorted. Overrides are found through what they override.
fn names_code(ranks: &Ranks) -> String {
    let mut names: Vec<_> = (ranks.order.iter().enumerate())
        .map(|(rank, i)| (&ranks.entries[*i], rank))
        .filter(|(e, _)| role(e) == "setting" && e.def.overrides.is_none())
        .map(|(e, rank)| (ranks.name(e), rank))
        .collect();
    names.sort_unstable();
    for pair in names.windows(2) {
        assert_ne!(pair[0].0, pair[1].0, "two settings have this name");
    }
    let mut out = format!("static NAMES: [(&str, OptionId); {}] = [\n", names.len());
    for (name, rank) in names {
        writeln!(out, "({name:?}, OptionId::new({rank})),").unwrap();
    }
    out + "];\n"
}

fn def_code(e: &Entry, ranks: &Ranks) -> String {
    let d = &e.def;
    let ty = parse_type(&d.ty);
    let one_preset = [e.preset.clone()];
    let presets = d.presets.as_deref().unwrap_or(&one_preset).iter().map(|p| match p.as_str() {
        "process" => 1,
        "filament" => 2,
        "printer" => 4,
        "project" | "none" => 8,
        _ => panic!("{}: unknown preset {p}", e.key),
    });
    assert_eq!(
        e.scope == "None",
        d.steps.is_none(),
        "{}: options read by the slicer list their steps",
        e.key
    );
    let steps: Vec<_> = d.steps.iter().flatten().map(|s| format!("crate::Step::{}", pascal(s))).collect();
    format!(
        "OptionDef {{ key: {:?}, name: {:?}, role: Role::{}, overrides: {}, overridden_by: {}, zero_is: {}, form: Form::{}, \
         is_gcode: {}, is_whole_list: {}, kind: {}, is_list: {}, nullable: {}, default: &{:?}, min: {}, max: {}, \
         percent_above: {:?}, ratio_over: {}, label: {:?}, full_label: {:?}, category: {:?}, tooltip: {:?}, \
         unit: {:?}, mode: Mode::{}, choices: {}, editor: Editor::{}, multiline: {}, full_width: {}, readonly: {}, \
         height: {}, presets: Presets({}), scope: Scope::{}, group: {:?}, per: {}, steps: Steps::of(&[{}]), cli: {}, \
         aliases: &{:?} }},\n",
        e.key,
        ranks.name(e),
        pascal(role(e)),
        ranks.id_code(d.overrides.as_deref(), &e.key),
        ranks.id_code(ranks.overridden_by(&e.key), &e.key),
        ranks.id_code(d.zero_is.as_deref(), &e.key),
        pascal(d.form.as_deref().unwrap_or("plain")),
        d.gcode,
        d.whole_list,
        kind_code(ty.base),
        ty.list,
        ty.nullable,
        defaults(d),
        opt(&d.min),
        opt(&d.max),
        d.percent_above.unwrap_or(1.0),
        opt(&d.ratio_over),
        d.label,
        d.full_label,
        d.category,
        d.tooltip,
        d.unit,
        pascal(d.mode.as_deref().unwrap_or("simple")),
        choices_code(&d.choices),
        pascal(d.editor.as_deref().unwrap_or("default")),
        d.multiline,
        d.full_width,
        d.readonly,
        opt(&d.height),
        presets.fold(0, |a, b| a | b),
        e.scope,
        e.group,
        d.per.as_ref().map_or("None".into(), |p| format!("Some(Per::{})", pascal(p))),
        steps.join(","),
        d.cli.unwrap_or(true),
        d.aliases,
    )
}

fn table_code(entries: &[Entry], order: &[usize]) -> String {
    let ranks = Ranks { entries, order };
    let mut out = format!("static OPTIONS: [OptionDef; {}] = [\n", entries.len());
    for i in order {
        out += &def_code(&entries[*i], &ranks);
    }
    out + "];\n" + &names_code(&ranks)
}

fn doc_code(d: &Def) -> String {
    let mut text = if d.full_label.is_empty() { d.label.clone() } else { d.full_label.clone() };
    if text.is_empty() {
        return text;
    }
    if !d.unit.is_empty() {
        write!(text, " ({})", d.unit).unwrap();
    }
    format!("#[doc = {text:?}]\n")
}

fn keys_code(entries: &[Entry], order: &[usize]) -> String {
    let mut out = String::new();
    for (rank, i) in order.iter().enumerate() {
        let Entry { key, def, .. } = &entries[*i];
        let name = key.to_uppercase();
        writeln!(out, "{}pub const {name}: Key<{}> = Key::new({rank});", doc_code(def), rust_type(def))
            .unwrap();
    }
    out
}

fn configs_code(entries: &[Entry], groups: &BTreeMap<&str, Vec<(String, String)>>) -> String {
    let mut out = String::new();
    for (scope, groups) in groups.iter().filter(|(scope, _)| **scope != "None") {
        writeln!(
            out,
            "pub mod {} {{ use crate::settings::*; use crate::{{keys, OptionId}};",
            scope.to_lowercase()
        )
        .unwrap();
        for (group, doc) in groups {
            let fields: Vec<_> = entries.iter().filter(|e| e.scope == *scope && e.group == *group).collect();
            let name = pascal(group);
            writeln!(out, "#[doc = {doc:?}]\n#[derive(Clone, Debug, PartialEq)]\npub struct {name} {{")
                .unwrap();
            for e in &fields {
                writeln!(out, "{}pub {}: {},", doc_code(&e.def), field(&e.key), rust_type(&e.def)).unwrap();
            }
            writeln!(out, "}}\nimpl Default for {name} {{ fn default() -> Self {{ Self {{").unwrap();
            for e in &fields {
                writeln!(out, "{}: keys::{}.default_value(),", field(&e.key), e.key.to_uppercase()).unwrap();
            }
            writeln!(out, "}} }} }}\nimpl Group for {name} {{ fn ids(&self) -> &'static [OptionId] {{ &[")
                .unwrap();
            for e in &fields {
                writeln!(out, "keys::{}.id,", e.key.to_uppercase()).unwrap();
            }
            for (sig, mutability) in [
                ("field(&self, i: usize) -> &dyn Field", "&"),
                ("field_mut(&mut self, i: usize) -> &mut dyn Field", "&mut "),
            ] {
                writeln!(out, "{} fn {sig} {{ match i {{", if mutability == "&" { "] }" } else { "" })
                    .unwrap();
                for (i, e) in fields.iter().enumerate() {
                    writeln!(out, "{i} => {mutability}self.{},", field(&e.key)).unwrap();
                }
                writeln!(out, "_ => unreachable!() }} }}").unwrap();
            }
            writeln!(out, "}}").unwrap();
        }
        writeln!(out, "}}").unwrap();
        let module = scope.to_lowercase();
        let doc = match *scope {
            "Region" => {
                "Settings that can differ between the regions of a layer: per object, volume, modifier or height range."
            }
            "Object" => "Settings that can differ between objects.",
            _ => "Settings that apply to a whole print.",
        };
        writeln!(
            out,
            "#[doc = {doc:?}]\n#[derive(Clone, Debug, Default, PartialEq)]\npub struct {scope}Config {{"
        )
        .unwrap();
        for (group, doc) in groups {
            writeln!(out, "#[doc = {doc:?}]\npub {group}: {module}::{},", pascal(group)).unwrap();
        }
        writeln!(out, "}}\nimpl Groups for {scope}Config {{").unwrap();
        let list =
            |r: &str| groups.iter().map(|(g, _)| format!("{r}self.{g}")).collect::<Vec<_>>().join(", ");
        writeln!(
            out,
            "fn groups(&self) -> impl Iterator<Item = &dyn Group> {{ [{}].into_iter() }}",
            list("&").replacen(',', " as &dyn Group,", 1)
        )
        .unwrap();
        writeln!(
            out,
            "fn groups_mut(&mut self) -> impl Iterator<Item = &mut dyn Group> {{ [{}].into_iter() }}\n}}",
            list("&mut ").replacen(',', " as &mut dyn Group,", 1)
        )
        .unwrap();
    }
    out
}

/// Option keys are valid identifiers, apart from Orca's capitals in units.
fn field(key: &str) -> String {
    key.to_lowercase()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliDef {
    kind: String,
    #[serde(rename = "type")]
    ty: String,
    default: Option<Value>,
    #[serde(default)]
    label: String,
    #[serde(default)]
    tooltip: String,
    #[serde(default)]
    unit: String,
    min: Option<f64>,
    max: Option<f64>,
    cli: Option<String>,
    #[serde(default)]
    cli_params: String,
    #[serde(default)]
    choices: Vec<Value>,
}

fn cli_code(text: &str) -> String {
    let mut table: toml::Table = text.parse().unwrap();
    table.remove("group");
    let mut out = format!("static CLI_OPTIONS: [CliOption; {}] = [\n", table.len());
    for (key, value) in table {
        let d: CliDef = value.try_into().unwrap_or_else(|e| panic!("cli.toml: {key}: {e}"));
        let ty = parse_type(&d.ty);
        let default = match &d.default {
            None => vec![],
            Some(Value::Array(items)) => items.iter().map(scalar_text).collect(),
            Some(v) => vec![scalar_text(v)],
        };
        let names = d.cli.unwrap_or_else(|| key.replace('_', "-"));
        let names: Vec<_> = names.split('|').collect();
        writeln!(
            out,
            "CliOption {{ key: {key:?}, group: CliGroup::{}, names: &{names:?}, kind: {}, is_list: {}, default: &{default:?}, \
             label: {:?}, tooltip: {:?}, unit: {:?}, params: {:?}, min: {}, max: {}, choices: {} }},",
            pascal(&d.kind),
            kind_code(ty.base),
            ty.list,
            d.label,
            d.tooltip,
            d.unit,
            d.cli_params,
            opt(&d.min),
            opt(&d.max),
            choices_code(&d.choices),
        )
        .unwrap();
    }
    out + "];\n"
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaceholderDef {
    #[serde(rename = "type")]
    ty: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    tooltip: String,
    #[serde(default)]
    templates: Vec<String>,
}

fn placeholders_code(text: &str) -> String {
    let table: BTreeMap<String, BTreeMap<String, PlaceholderDef>> =
        toml::from_str(text).unwrap_or_else(|e| panic!("placeholders.toml: {e}"));
    let mut out = String::from("static PLACEHOLDERS: &[Placeholder] = &[\n");
    for (group, items) in table {
        for (name, d) in items {
            let ty = parse_type(&d.ty);
            writeln!(
                out,
                "Placeholder {{ name: {name:?}, group: PlaceholderGroup::{}, kind: {}, is_list: {}, label: {:?}, \
                 tooltip: {:?}, templates: &{:?} }},",
                pascal(&group),
                kind_code(ty.base),
                ty.list,
                d.label,
                d.tooltip,
                d.templates,
            )
            .unwrap();
        }
    }
    out + "];\n"
}
