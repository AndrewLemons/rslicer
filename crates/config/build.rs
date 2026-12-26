//! Compiles `options/*.toml` into the option table, the typed keys and the typed configs.
//!
//! One data file per group keeps a definition in one place; generating plain code from it is faster to compile than a
//! macro over 800 options, and the generated structs are ordinary Rust for readers and tools.
//!
//! The headers in the files are the paths of the options, and everything else follows from them, as the documentation of
//! the crate describes: `[wall.loops]` in `wall.toml` is the name `wall.loops`, the constant `keys::WALL_LOOPS` and the
//! field `config.wall.loops`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::{env, fs};

use serde::Deserialize;
use toml::Value;

/// What holds for the options of a file that do not say otherwise.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Defaults {
    scope: Scope,
    presets: Vec<String>,
}

/// The typed config that has an option.
#[derive(Clone, Copy, Deserialize, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Region,
    Object,
    Print,
    None,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Def {
    /// The name in OrcaSlicer, for options that it has.
    orca: Option<String>,
    scope: Option<Scope>,
    /// The option whose value a zero stands for.
    zero_is: Option<String>,
    /// How our own files write a text that is really something else.
    form: Option<String>,
    #[serde(default)]
    gcode: bool,
    /// Whether the text is a template. All G-code is.
    #[serde(default)]
    template: bool,
    /// All slots of the list belong to one preset, although they are for a filament.
    #[serde(default)]
    whole_list: bool,
    #[serde(rename = "type")]
    ty: String,
    default: Option<Value>,
    min: Option<f64>,
    max: Option<f64>,
    /// The least and the greatest number that is not a mistake, where that is not what the unit suggests.
    limits: Option<[f64; 2]>,
    /// Whether this holds names, or words as short as names.
    #[serde(default)]
    is_name: bool,
    /// What a stranger's value can do. Whoever adds an option has to think about it, so there is no default.
    harm: Option<String>,
    /// What gets hot, for options with the harm `heat`.
    heats: Option<String>,
    /// Whether the value is chosen for the size of the nozzle.
    #[serde(default)]
    nozzle_sized: bool,
    /// Why slicing does not look at the option, if it does not.
    unread: Option<String>,
    percent_above: Option<f64>,
    ratio_over: Option<String>,
    #[serde(default)]
    label: String,
    #[serde(default)]
    full_label: String,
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
    /// `group.name`, and `filament.group.name` for what replaces that for a filament.
    path: String,
    scope: Scope,
    presets: Vec<String>,
    def: Def,
}

/// Options below this replace the one that has the rest of their path as its name.
const OVERRIDES: &str = "filament";
/// Groups of options that are not settings.
const BOOKKEEPING: &str = "bookkeeping";
const CONNECTION: &str = "connection";

impl Entry {
    fn group(&self) -> &str {
        self.path.split('.').next().unwrap()
    }

    /// The path of the option that this one replaces for a filament.
    fn overrides(&self) -> Option<&str> {
        self.path.strip_prefix(OVERRIDES)?.strip_prefix('.')
    }

    /// The name in files. Overrides share that of the option they override.
    fn name(&self) -> &str {
        self.overrides().unwrap_or(&self.path)
    }

    fn role(&self) -> &'static str {
        match self.group() {
            BOOKKEEPING => "Bookkeeping",
            CONNECTION => "Connection",
            _ => "Setting",
        }
    }

    fn constant(&self) -> String {
        self.path.replace('.', "_").to_uppercase()
    }

    /// Where a typed config has the option: its path, as an expression.
    fn field(&self) -> String {
        self.path.split('.').map(identifier).collect::<Vec<_>>().join(".")
    }
}

/// A part of a path as a name in Rust. Only `type` needs care so far.
fn identifier(part: &str) -> String {
    const KEYWORDS: [&str; 8] = ["type", "loop", "move", "match", "in", "enum", "macro", "use"];
    if KEYWORDS.contains(&part) { format!("r#{part}") } else { part.to_owned() }
}

fn main() {
    println!("cargo::rerun-if-changed=options");
    println!("cargo::rerun-if-changed=migrations");
    println!("cargo::rerun-if-changed=build.rs");

    let mut entries = Vec::new();
    let mut docs = BTreeMap::new();
    let mut files: Vec<_> = fs::read_dir("options")
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .filter(|p| !["cli.toml", "placeholders.toml"].iter().any(|other| p.ends_with(other)))
        .collect();
    files.sort();
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        let doc = text.lines().next().and_then(|l| l.strip_prefix("# ")).expect("files start with a comment");
        let group = file.file_stem().unwrap().to_str().unwrap().to_owned();
        let mut table: toml::Table = text.parse().unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let defaults = table.remove("defaults").expect("files have [defaults]").try_into().unwrap();
        for (name, value) in table {
            assert_eq!(name, group, "{}: the file has the name of its group", file.display());
            read_options(name, value, &defaults, &mut entries);
        }
        docs.insert(group, doc.to_owned());
    }

    let out = env::var("OUT_DIR").unwrap();
    let write = |name: &str, code: String| fs::write(Path::new(&out).join(name), code).unwrap();
    write("configs.rs", configs_code(&entries, &docs));
    // Sorted, so that lookups can use binary search.
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    write("options.rs", table_code(&entries));
    write("groups.rs", format!("static GROUPS: &[(&str, &str)] = &{:?};\n", docs.iter().collect::<Vec<_>>()));
    write("keys.rs", keys_code(&entries));
    write("migrations.rs", migrations_code());
    write("cli.rs", cli_code(&fs::read_to_string("options/cli.toml").unwrap()));
    write("placeholders.rs", placeholders_code(&fs::read_to_string("options/placeholders.toml").unwrap()));
}

/// Collects the options in a table. A table with a text under `type` is one; others are groups of them.
fn read_options(path: String, value: Value, defaults: &Defaults, entries: &mut Vec<Entry>) {
    let Value::Table(table) = value else { panic!("{path}: groups only have options") };
    if !table.get("type").is_some_and(Value::is_str) {
        for (name, value) in table {
            read_options(format!("{path}.{name}"), value, defaults, entries);
        }
        return;
    }
    let mut def: Def = Value::Table(table).try_into().unwrap_or_else(|e| panic!("{path}: {e}"));
    let scope = def.scope.unwrap_or(defaults.scope);
    let presets = def.presets.take().unwrap_or_else(|| defaults.presets.clone());
    entries.push(Entry { path, scope, presets, def });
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

/// The parts of a type such as `[enum:NozzleMaterial?]`.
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

/// Where an option is in the sorted table.
fn rank(entries: &[Entry], path: &str) -> Option<usize> {
    entries.binary_search_by(|e| e.path.as_str().cmp(path)).ok()
}

/// Names with their places in the table, sorted.
fn index_code(table: &str, mut names: Vec<(&str, usize)>) -> String {
    names.sort_unstable();
    for pair in names.windows(2) {
        assert_ne!(pair[0].0, pair[1].0, "two options have this name");
    }
    let mut out = format!("static {table}: [(&str, OptionId); {}] = [\n", names.len());
    for (name, rank) in names {
        writeln!(out, "({name:?}, OptionId::new({rank})),").unwrap();
    }
    out + "];\n"
}

fn def_code(e: &Entry, entries: &[Entry]) -> String {
    let d = &e.def;
    let ty = parse_type(&d.ty);
    let presets = e.presets.iter().map(|p| match p.as_str() {
        "process" => 1,
        "filament" => 2,
        "printer" => 4,
        "project" | "none" => 8,
        _ => panic!("{}: unknown preset {p}", e.path),
    });
    assert_eq!(
        e.scope == Scope::None,
        d.steps.is_none(),
        "{}: options read by the slicer list their steps",
        e.path
    );
    let steps: Vec<_> = d.steps.iter().flatten().map(|s| format!("crate::Step::{}", pascal(s))).collect();
    let id = |path: Option<&str>| {
        path.map_or("None".into(), |path| {
            let rank = rank(entries, path).unwrap_or_else(|| panic!("{}: there is no option {path}", e.path));
            format!("Some(OptionId::new({rank}))")
        })
    };
    let override_path = format!("{OVERRIDES}.{}", e.path);
    let overridden_by = rank(entries, &override_path).map(|_| override_path.as_str());
    let harm = match (d.harm.as_deref(), e.role()) {
        (Some("none"), _) => "None".into(),
        (Some(harm), _) => format!("Some(crate::Harm::{})", pascal(harm)),
        // Files cannot bring them at all.
        (None, "Connection") => "Some(crate::Harm::Other)".into(),
        (None, _) => panic!("{}: say what harm a stranger's value can do, or `none`", e.path),
    };
    assert_eq!(d.harm.as_deref() == Some("heat"), d.heats.is_some(), "{}: say what the heat is for", e.path);
    let unread = match (d.unread.as_deref(), e.role()) {
        (Some(why), _) => format!("Some(crate::Unread::{})", pascal(why)),
        (None, "Connection") => "Some(crate::Unread::Connection)".into(),
        (None, _) if e.overrides().is_some() && e.scope == Scope::None => {
            "Some(crate::Unread::Override)".into()
        }
        (None, _) => "None".into(),
    };
    format!(
        "OptionDef {{ orca: {:?}, name: {:?}, path: {:?}, group: {:?}, role: Role::{}, overrides: {}, overridden_by: {}, \
         zero_is: {}, form: Form::{}, is_gcode: {}, is_template: {}, is_whole_list: {}, is_name: {}, kind: {}, is_list: {}, nullable: {}, \
         default: &{:?}, min: {}, max: {}, own_limits: {:?}, percent_above: {:?}, ratio_over: {}, label: {:?}, \
         full_label: {:?}, tooltip: {:?}, unit: {:?}, mode: Mode::{}, choices: {}, editor: Editor::{}, multiline: {}, \
         full_width: {}, readonly: {}, height: {}, presets: Presets({}), scope: Scope::{:?}, per: {}, \
         steps: Steps::of(&[{}]), harm: {harm}, heats: {}, is_nozzle_sized: {}, unread: {unread}, cli: {}, aliases: &{:?} }},\n",
        d.orca,
        e.name(),
        e.path,
        e.group(),
        e.role(),
        id(e.overrides()),
        id(overridden_by),
        id(d.zero_is.as_deref()),
        pascal(d.form.as_deref().unwrap_or("plain")),
        d.gcode,
        d.gcode || d.template,
        d.whole_list,
        d.is_name,
        kind_code(ty.base),
        ty.list,
        ty.nullable,
        defaults(d),
        opt(&d.min),
        opt(&d.max),
        d.limits.map(|[low, high]| (low, high)),
        d.percent_above.unwrap_or(1.0),
        id(d.ratio_over.as_deref()),
        d.label,
        d.full_label,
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
        d.per.as_ref().map_or("None".into(), |p| format!("Some(Per::{})", pascal(p))),
        steps.join(","),
        d.heats.as_ref().map_or("None".into(), |what| format!("Some(crate::Heats::{})", pascal(what))),
        d.nozzle_sized,
        d.cli.unwrap_or(true),
        d.aliases,
    )
}

fn table_code(entries: &[Entry]) -> String {
    let mut out = format!("static OPTIONS: [OptionDef; {}] = [\n", entries.len());
    for e in entries {
        out += &def_code(e, entries);
    }
    // Overrides are found through what they override.
    let ranked = || entries.iter().enumerate();
    let is_named = |e: &Entry| e.role() == "Setting" && e.overrides().is_none();
    let names = ranked().filter(|(_, e)| is_named(e)).map(|(rank, e)| (e.name(), rank)).collect();
    let orca = ranked().filter_map(|(rank, e)| Some((e.def.orca.as_deref()?, rank))).collect();
    out + "];\n" + &index_code("NAMES", names) + &index_code("ORCA_NAMES", orca)
}

fn doc_code(e: &Entry) -> String {
    let d = &e.def;
    let mut text = format!("`{}`", e.path);
    let label = if d.full_label.is_empty() { &d.label } else { &d.full_label };
    if !label.is_empty() {
        write!(text, ": {label}").unwrap();
    }
    if !d.unit.is_empty() {
        write!(text, " ({})", d.unit).unwrap();
    }
    format!("#[doc = {text:?}]\n")
}

fn keys_code(entries: &[Entry]) -> String {
    let mut out = String::new();
    for (rank, e) in entries.iter().enumerate() {
        let (doc, name, ty) = (doc_code(e), e.constant(), rust_type(&e.def));
        writeln!(out, "{doc}pub const {name}: Key<{ty}> = Key::new({rank});").unwrap();
    }
    out
}

/// The options of a scope whose paths begin with the same parts, in the order of the files. A struct stands for them.
struct Node<'a> {
    parts: Vec<&'a str>,
    options: Vec<&'a Entry>,
    children: Vec<Node<'a>>,
}

impl<'a> Node<'a> {
    fn new(parts: Vec<&'a str>, entries: &[&'a Entry]) -> Self {
        let mut node = Self { parts, options: Vec::new(), children: Vec::new() };
        let depth = node.parts.len();
        let part = |e: &&'a Entry| e.path.split('.').nth(depth).unwrap();
        for e in entries {
            if e.path.split('.').count() == depth + 1 {
                node.options.push(e);
            } else if !node.children.iter().any(|child| child.parts[depth] == part(e)) {
                let inside: Vec<_> = entries.iter().copied().filter(|other| part(other) == part(e)).collect();
                let parts = node.parts.iter().copied().chain([part(e)]).collect();
                node.children.push(Node::new(parts, &inside));
            }
        }
        node
    }

    /// The name of the struct, which joins the parts: `SeamScarf`.
    fn name(&self) -> String {
        self.parts.iter().map(|part| pascal(part)).collect()
    }

    /// The structs of this node and of those within.
    fn code(&self, doc: &str, out: &mut String) {
        let name = self.name();
        writeln!(out, "#[doc = {doc:?}]\n#[derive(Clone, Debug, PartialEq)]\npub struct {name} {{").unwrap();
        let last = |e: &Entry| identifier(e.path.rsplit('.').next().unwrap());
        for e in &self.options {
            writeln!(out, "{}pub {}: {},", doc_code(e), last(e), rust_type(&e.def)).unwrap();
        }
        let child_doc = |child: &Node| format!("The settings `{}.*`.", child.parts.join("."));
        let child_field = |child: &Node| identifier(child.parts.last().unwrap());
        for child in &self.children {
            writeln!(out, "#[doc = {:?}]\npub {}: {},", child_doc(child), child_field(child), child.name())
                .unwrap();
        }
        writeln!(out, "}}\n#[allow(clippy::derivable_impls)]\nimpl Default for {name} {{ fn default() -> Self {{ Self {{").unwrap();
        for e in &self.options {
            writeln!(out, "{}: keys::{}.default_value(),", last(e), e.constant()).unwrap();
        }
        for child in &self.children {
            writeln!(out, "{}: Default::default(),", child_field(child)).unwrap();
        }
        writeln!(out, "}} }} }}").unwrap();
        self.children.iter().for_each(|child| child.code(&child_doc(child), out));
    }
}

/// The options of a group as a list.
fn group_code(name: &str, options: &[&Entry], out: &mut String) {
    writeln!(out, "impl Group for {name} {{ fn ids(&self) -> &'static [OptionId] {{ &[").unwrap();
    for e in options {
        writeln!(out, "keys::{}.id,", e.constant()).unwrap();
    }
    writeln!(out, "] }}").unwrap();
    for (sig, mutability) in [
        ("field(&self, i: usize) -> &dyn Field", "&"),
        ("field_mut(&mut self, i: usize) -> &mut dyn Field", "&mut "),
    ] {
        writeln!(out, "fn {sig} {{ match i {{").unwrap();
        for (i, e) in options.iter().enumerate() {
            // Without the group.
            let field = e.field();
            let (_, field) = field.split_once('.').unwrap();
            writeln!(out, "{i} => {mutability}self.{field},").unwrap();
        }
        writeln!(out, "_ => unreachable!() }} }}").unwrap();
    }
    writeln!(out, "}}").unwrap();
}

fn configs_code(entries: &[Entry], docs: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for (scope, module, doc) in [
        (
            Scope::Region,
            "region",
            "Settings that can differ between the regions of a layer: per object, volume, modifier or height range.",
        ),
        (Scope::Object, "object", "Settings that can differ between objects."),
        (Scope::Print, "print", "Settings that apply to a whole print."),
    ] {
        let options: Vec<_> = entries.iter().filter(|e| e.scope == scope).collect();
        let root = Node::new(Vec::new(), &options);
        writeln!(out, "pub mod {module} {{ use crate::settings::*; use crate::{{keys, OptionId}};").unwrap();
        for group in &root.children {
            group.code(&docs[group.parts[0]], &mut out);
            let options: Vec<_> = options.iter().copied().filter(|e| e.group() == group.parts[0]).collect();
            group_code(&group.name(), &options, &mut out);
        }
        writeln!(out, "}}").unwrap();

        let config = format!("{scope:?}Config");
        writeln!(
            out,
            "#[doc = {doc:?}]\n#[derive(Clone, Debug, Default, PartialEq)]\npub struct {config} {{"
        )
        .unwrap();
        for group in &root.children {
            let (field, name) = (group.parts[0], group.name());
            writeln!(out, "#[doc = {:?}]\npub {}: {module}::{name},", docs[field], identifier(field))
                .unwrap();
        }
        writeln!(out, "}}\nimpl Groups for {config} {{").unwrap();
        let list = |r: &str| {
            let fields = root.children.iter().map(|group| format!("{r}self.{}", identifier(group.parts[0])));
            fields.collect::<Vec<_>>().join(", ")
        };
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
