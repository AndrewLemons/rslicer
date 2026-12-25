//! `rslicer preset`: single presets, by their ids.

use std::borrow::Cow;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use clap::ValueEnum;
use rslicer_config::names::visible;
use rslicer_config::{DynamicConfig, OptionId, file_value};
use rslicer_presets::check::check_file;
use rslicer_presets::{
    Conditions, CopyAs, Facts, Found, Kind, Libraries, Library, LibraryId, MANIFEST, OwnLibrary, PresetFile,
    PresetKey, Reference, Scope, Traced,
};
use serde_json::{Value, json};

use crate::library::{table, tell_findings};
use crate::{data, hinted, print_json};

#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    data: data::Args,
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand)]
enum Command {
    /// List presets. Those that only others build on are left out.
    List {
        #[arg(long)]
        kind: Option<KindArg>,
        /// Only those that are offered for this printer.
        #[arg(long = "for", value_name = "PRINTER")]
        printer: Option<Reference>,
        /// For another nozzle than the one that is installed, in mm.
        #[arg(long, value_name = "MM", requires = "printer")]
        nozzle: Option<f64>,
        /// Only those with all of these words in their name, id, brand or material.
        #[arg(long, value_name = "WORDS")]
        search: Option<String>,
    },
    /// Show the file of a preset.
    Show {
        /// Such as bambu/p1s, or my:garage to name the library too.
        id: Reference,
        /// If several kinds have the id.
        #[arg(long)]
        kind: Option<KindArg>,
    },
    /// Tell which value each setting has, and which file says so.
    Explain {
        id: Reference,
        /// One setting, such as retraction.length, or a group, such as retraction. All of them if absent.
        setting: Option<String>,
        #[arg(long)]
        kind: Option<KindArg>,
        #[command(flatten)]
        facts: FactArgs,
    },
    /// Look for mistakes in a preset file. The exit code is 1 if there are any that matter.
    Validate { file: PathBuf },
    /// Rewrite a preset file for this version of rslicer, and keep a copy of the old one beside it.
    Upgrade { file: PathBuf },
    /// Make a preset of your own that builds on another one.
    New {
        name: String,
        /// The preset to build on.
        #[arg(long, value_name = "ID")]
        extends: Reference,
        #[arg(long)]
        kind: Option<KindArg>,
        /// Change a setting, with the value as in a preset file: --set temperature.nozzle=215. Can be repeated.
        #[arg(long, value_name = "SETTING=VALUE")]
        set: Vec<String>,
    },
}

#[derive(clap::Args)]
struct FactArgs {
    /// The printer that the values are for.
    #[arg(long)]
    printer: Option<Reference>,
    /// Diameter of the nozzle in mm, if not the one that is installed.
    #[arg(long, value_name = "MM")]
    nozzle: Option<f64>,
    /// Flow type of the nozzle, such as standard or high.
    #[arg(long, value_name = "TYPE")]
    nozzle_flow: Option<String>,
    /// Number of the tool, for printers with several.
    #[arg(long, value_name = "NUMBER")]
    tool: Option<u32>,
}

#[derive(Clone, Copy, ValueEnum)]
enum KindArg {
    Printer,
    Filament,
    Process,
}

impl From<KindArg> for Kind {
    fn from(kind: KindArg) -> Self {
        match kind {
            KindArg::Printer => Self::Printer,
            KindArg::Filament => Self::Filament,
            KindArg::Process => Self::Process,
        }
    }
}

pub fn run(args: Args, as_json: bool) -> Result<()> {
    match args.command {
        Command::List { kind, printer, nozzle, search } => {
            let search = search.unwrap_or_default();
            list(&args.data.libraries()?, kind.map(Kind::from), printer.as_ref(), nozzle, &search, as_json)
        }
        Command::Show { id, kind } => show(&args.data.libraries()?, &id, kind.map(Kind::from), as_json),
        Command::Explain { id, setting, kind, facts } => {
            let libraries = args.data.libraries()?;
            explain(&libraries, &id, setting.as_deref(), kind.map(Kind::from), &facts, as_json)
        }
        Command::Validate { file } => validate(&file, args.data.libraries()?, as_json),
        Command::Upgrade { file } => upgrade(&file, as_json),
        Command::New { name, extends, kind, set } => {
            new(&args.data, &name, &extends, kind.map(Kind::from), &set, as_json)
        }
    }
}

/// Finds a preset. Without a library, your own go first, then those that come with the program.
fn find<'a>(libraries: &'a Libraries, id: &Reference, kind: Option<Kind>) -> Result<(Kind, Found<'a>)> {
    let kinds = Kind::ALL.into_iter().filter(|one| kind.is_none_or(|kind| kind == *one));
    let mut found: Vec<(Kind, Found)> = Vec::new();
    for kind in kinds {
        let homes = libraries.iter().map(|library| library.id());
        let homes = homes.filter(|home| id.library.as_ref().is_none_or(|library| library == *home));
        let of_kind = homes.filter_map(|home| libraries.find(kind, &id.within(home)));
        let rank = |found: &Found| match found.library.id().as_str() {
            LibraryId::OWN => 0,
            LibraryId::OFFICIAL => 1,
            _ => 2,
        };
        found.extend(of_kind.min_by_key(rank).map(|found| (kind, found)));
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => {
            let what = kind.map_or("preset", Kind::name);
            Err(hinted(
                anyhow!("there is no {what} `{id}`"),
                "`rslicer preset list --search <WORDS>` finds presets",
            ))
        }
        _ => {
            let kinds: Vec<_> = found.iter().map(|(kind, _)| kind.name()).collect();
            Err(hinted(anyhow!("`{id}` is a {}", kinds.join(" and a ")), "choose one with --kind"))
        }
    }
}

fn facts_of(
    libraries: &Libraries,
    printer: &Reference,
    tool: Option<u32>,
    nozzle: Option<f64>,
) -> Result<Facts> {
    let (_, found) = find(libraries, printer, Some(Kind::Printer))?;
    let facts = libraries.facts(&found.key(), tool)?;
    Ok(match nozzle {
        Some(nozzle) => facts.with_nozzle(nozzle),
        None => facts,
    })
}

fn list(
    libraries: &Libraries,
    kind: Option<Kind>,
    printer: Option<&Reference>,
    nozzle: Option<f64>,
    search: &str,
    as_json: bool,
) -> Result<()> {
    let facts = printer.map(|printer| facts_of(libraries, printer, None, nozzle)).transpose()?;
    let mut rows = Vec::new();
    let mut all = Vec::new();
    for kind in Kind::ALL.into_iter().filter(|one| kind.is_none_or(|kind| kind == *one)) {
        // A printer is not offered for another one.
        if kind == Kind::Printer && facts.is_some() {
            continue;
        }
        for found in libraries.search(kind, search, facts.as_ref()) {
            let (key, name) = (found.key(), &found.entry().name);
            if as_json {
                let shown = libraries.summary(found).map(|summary| summary.shown).unwrap_or_default();
                all.push(json!({
                    "kind": kind.name(), "library": key.library.as_str(), "id": key.id.as_str(), "name": name,
                    "brand": shown.brand, "material": shown.material, "layer_height": shown.layer_height,
                }));
            } else {
                rows.push([kind.to_string(), short(&key), name.to_string()]);
            }
        }
    }
    if as_json { print_json(&all.into()) } else { table(&rows) }
}

/// The id as people can give it: presets that come with the program need no library.
fn short(key: &PresetKey) -> String {
    if key.library.as_str() == LibraryId::OFFICIAL { key.id.to_string() } else { key.to_string() }
}

fn show(libraries: &Libraries, id: &Reference, kind: Option<Kind>, as_json: bool) -> Result<()> {
    let (kind, found) = find(libraries, id, kind)?;
    let (library, entry) = (found.library, found.entry());
    let text = library.text(kind, &entry.id).context("the preset is gone")??;
    let line = libraries.ancestry(found)?;
    let file = library.file_name(entry);
    if as_json {
        let extends: Vec<_> = line[1..].iter().map(|one| one.key().to_string()).collect();
        return print_json(&json!({
            "kind": kind.name(), "library": library.id().as_str(), "id": entry.id.as_str(), "name": entry.name,
            "abstract": entry.is_abstract, "extends": extends, "file": file, "text": text,
        }));
    }
    let mut out = std::io::stdout().lock();
    let names: Vec<_> = line.iter().map(|one| one.key().to_string()).collect();
    writeln!(out, "# {}", visible(&file))?;
    if names.len() > 1 {
        writeln!(out, "# {}", names.join(" extends "))?;
    }
    write!(out, "{}", for_people(&text))?;
    Ok(())
}

/// The text of a file, which must not command the terminal but is as it is for other programs.
fn for_people(text: &str) -> Cow<'_, str> {
    if !std::io::stdout().is_terminal() {
        return text.into();
    }
    let show = |c: char| match c {
        '\n' | '\t' | ' ' => c.to_string(),
        c => visible(c.encode_utf8(&mut [0; 4])),
    };
    text.chars().map(show).collect::<String>().into()
}

fn explain(
    libraries: &Libraries,
    id: &Reference,
    setting: Option<&str>,
    kind: Option<Kind>,
    given: &FactArgs,
    as_json: bool,
) -> Result<()> {
    let (kind, found) = find(libraries, id, kind)?;
    let printer = match (&given.printer, kind) {
        (Some(printer), _) => Some(printer.clone()),
        // Printers are their own.
        (None, Kind::Printer) => Some(found.key().into()),
        _ => None,
    };
    let mut facts = match &printer {
        Some(printer) => facts_of(libraries, printer, given.tool, given.nozzle)?,
        None => Facts { nozzle: given.nozzle, tool: given.tool, ..Facts::default() },
    };
    if let Some(flow) = &given.nozzle_flow {
        facts = facts.with_nozzle_flow(flow);
    }
    let chain = libraries.chain(kind, &found.key())?;
    let wanted = setting.map(|setting| settings(kind, setting)).transpose()?;
    let mut traced = chain.trace(&facts);
    traced.retain(|one| wanted.as_ref().is_none_or(|wanted| wanted.contains(&one.id)));
    traced.sort_by_key(|one| one.id.name());

    if as_json {
        let all: Vec<_> = traced.iter().map(|one| traced_json(one, &chain)).collect();
        let printer = facts.printer.first().map(ToString::to_string);
        return print_json(&json!({
            "kind": kind.name(), "id": found.key().to_string(), "printer": printer, "nozzle": facts.nozzle,
            "settings": all,
        }));
    }
    let mut out = std::io::stdout().lock();
    if printer.is_none() && chain.presets().any(|(_, preset)| !preset.when.is_empty()) {
        writeln!(out, "# Values can differ for some printers: name yours with --printer.")?;
    }
    if let Some([id]) = wanted.as_deref() {
        return explain_one(&mut out, *id, traced.first(), &chain);
    }
    if traced.is_empty() {
        writeln!(out, "# No preset says anything about this, so the defaults of rslicer hold.")?;
    }
    drop(out);
    let rows: Vec<_> = traced
        .iter()
        .map(|one| {
            let origin = one.origin();
            let value = value_text(one.id, &origin.value);
            let mut lines = value.lines().filter(|line| *line != "'''" && *line != "\"\"\"");
            let first = lines.next().unwrap_or_default().to_owned();
            let more = lines.count();
            let value = if more > 0 { format!("{first} ... ({more} more lines)") } else { first };
            [one.id.name().to_owned(), value, place(origin, &chain)]
        })
        .collect();
    table(&rows)
}

/// All that is known about one setting: every place that states it, the one that counts first.
fn explain_one(
    out: &mut impl Write,
    id: OptionId,
    traced: Option<&Traced>,
    chain: &rslicer_presets::Chain,
) -> Result<()> {
    let default = value_text(id, id.default_value());
    let Some(traced) = traced else {
        writeln!(out, "{} = {default}", id.name())?;
        writeln!(out, "  the default of rslicer; no preset says anything about it")?;
        return Ok(());
    };
    let origin = traced.origin();
    writeln!(out, "{} = {}", id.name(), for_people(&value_text(id, &origin.value)))?;
    writeln!(out, "  {}", visible(&place(origin, chain)))?;
    for replaced in traced.replaced() {
        let value = value_text(id, &replaced.value);
        writeln!(out, "  instead of {} from {}", visible(value.trim()), visible(&place(replaced, chain)))?;
    }
    writeln!(out, "  instead of {}, the default of rslicer", visible(default.trim()))?;
    Ok(())
}

fn value_text(id: OptionId, value: &rslicer_config::Value) -> String {
    file_value::encode(id, value)
        .map_or_else(|_| rslicer_config::text::format_value(value), |one| one.to_string())
}

fn condition(
    scope: impl Into<Option<Scope>>,
    key: &PresetKey,
    chain: &rslicer_presets::Chain,
) -> Option<String> {
    let Some(Scope::When(index)) = scope.into() else { return None };
    let (_, preset) = chain.presets().find(|(one, _)| *one == key)?;
    Some(facts_text(&preset.when.get(index)?.conditions))
}

/// The preset, the line in its file, and for which printers it says this.
fn place(origin: &rslicer_presets::Origin, chain: &rslicer_presets::Chain) -> String {
    if origin.line == 0 {
        return format!("what is installed, by {}", origin.preset);
    }
    let condition = condition(origin.scope, origin.preset, chain);
    let condition = condition.map(|condition| format!(", when {condition}")).unwrap_or_default();
    format!("{}, line {}{condition}", origin.preset, origin.line)
}

/// The facts of a table on one line.
fn facts_text(conditions: &Conditions) -> String {
    fn join<T: ToString>(name: &str, list: &[T]) -> Option<String> {
        let words: Vec<_> = list.iter().take(4).map(ToString::to_string).collect();
        let more = if list.len() > 4 { format!(" or {} others", list.len() - 4) } else { String::new() };
        (!list.is_empty()).then(|| format!("{name} is {}{more}", words.join(" or ")))
    }
    let all = [
        join("printer", &conditions.printer),
        join("nozzle", &conditions.nozzle),
        join("nozzle_flow", &conditions.nozzle_flow),
        join("nozzle_material", &conditions.nozzle_material),
        join("extruder", &conditions.extruder),
        join("tags", &conditions.tags).map(|text| text.replace(" or ", " and ")),
        join("tool", &conditions.tool),
        join("mode", &conditions.mode),
        join("process", &conditions.process),
    ];
    all.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

fn traced_json(one: &Traced, chain: &rslicer_presets::Chain) -> Value {
    let origin = |origin: &rslicer_presets::Origin| {
        json!({
            "value": value_json(one.id, &origin.value), "preset": origin.preset.to_string(), "file": origin.file,
            "line": origin.line, "when": condition(origin.scope, origin.preset, chain),
        })
    };
    let mut value = json!({ "setting": one.id.name() });
    if let (Some(value), Value::Object(origin)) = (value.as_object_mut(), origin(one.origin())) {
        value.extend(origin);
    }
    value["replaced"] = one.replaced().map(origin).collect();
    value
}

/// A value with the type that it has in files.
fn value_json(id: OptionId, value: &rslicer_config::Value) -> Value {
    fn convert(value: &toml_edit::Value) -> Value {
        match value {
            toml_edit::Value::String(text) => text.value().as_str().into(),
            toml_edit::Value::Integer(number) => (*number.value()).into(),
            toml_edit::Value::Float(number) => (*number.value()).into(),
            toml_edit::Value::Boolean(is_on) => (*is_on.value()).into(),
            toml_edit::Value::Array(list) => list.iter().map(convert).collect(),
            other => other.to_string().into(),
        }
    }
    file_value::encode(id, value)
        .map_or_else(|_| rslicer_config::text::format_value(value).into(), |value| convert(&value))
}

/// The settings that a name stands for: one, or all of a group.
fn settings(kind: Kind, name: &str) -> Result<Vec<OptionId>> {
    if let Some(id) = OptionId::from_name_in(kind, name) {
        return Ok(vec![id]);
    }
    let group = format!("{name}.");
    let of_group: Vec<_> = kind.settings().filter(|id| id.name().starts_with(&group)).collect();
    if !of_group.is_empty() {
        return Ok(of_group);
    }
    let last = name.rsplit('.').next().unwrap_or(name);
    let near = kind.settings().map(OptionId::name).filter(|other| other.contains(last)).take(5);
    let near: Vec<_> = near.collect();
    let hint = if near.is_empty() {
        "docs/SETTINGS.md lists all settings".to_owned()
    } else {
        format!("there are {}", near.join(", "))
    };
    Err(hinted(anyhow!("{kind} presets have no setting `{name}`"), hint))
}

/// The library folder that a file is in.
fn home_of(file: &Path) -> Option<PathBuf> {
    let file = std::path::absolute(file).ok()?;
    file.ancestors().skip(1).find(|folder| folder.join(MANIFEST).is_file()).map(Path::to_owned)
}

fn validate(path: &Path, mut libraries: Libraries, as_json: bool) -> Result<()> {
    let file = PresetFile::read(path)?;
    let home = match home_of(path) {
        Some(folder) => {
            let library = Library::open_folder(&folder)?;
            let id = library.id().clone();
            libraries.insert(library);
            id
        }
        None => OwnLibrary::id(),
    };
    tell_findings(path, &check_file(&file, &home, &libraries), as_json)
}

fn upgrade(path: &Path, as_json: bool) -> Result<()> {
    let mut file = PresetFile::read(path)?;
    let (from, to) = (file.preset().schema, rslicer_config::SCHEMA);
    if from == to {
        let text = format!("{} is for this version already", path.display());
        return tell(as_json, json!({ "from": from, "to": to, "changes": [], "backup": null }), &[text]);
    }
    let old = file.text().to_owned();
    let changes: Vec<_> = file.upgrade()?.iter().map(ToString::to_string).collect();
    let backup = back_up(path, &old)?;
    file.save(path)?;
    let value = json!({ "from": from, "to": to, "changes": changes, "backup": backup.to_string_lossy() });
    let mut lines = changes;
    lines.push(format!("the old file is {}", backup.display()));
    tell(as_json, value, &lines)
}

/// Keeps the old content beside a file, under a name that libraries do not take for a preset.
fn back_up(path: &Path, text: &str) -> Result<PathBuf> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let time = chrono::Local::now().format("%Y-%m-%d-%H%M%S");
    for number in 0..100 {
        let again = if number == 0 { String::new() } else { format!("-{number}") };
        let backup = path.with_file_name(format!("{name}.{time}{again}.bak"));
        match std::fs::File::create_new(&backup) {
            Ok(mut file) => {
                file.write_all(text.as_bytes()).and_then(|()| file.sync_all())?;
                return Ok(backup);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error).with_context(|| format!("cannot write {}", backup.display())),
        }
    }
    bail!("there are too many copies of {}", path.display())
}

fn tell(as_json: bool, value: Value, lines: &[String]) -> Result<()> {
    if as_json {
        return print_json(&value);
    }
    let mut out = std::io::stdout().lock();
    for line in lines {
        writeln!(out, "{}", visible(line))?;
    }
    Ok(())
}

fn new(
    data: &data::Args,
    name: &str,
    extends: &Reference,
    kind: Option<Kind>,
    set: &[String],
    as_json: bool,
) -> Result<()> {
    let sources = data.sources()?;
    let mut libraries = data.libraries()?;
    let mut own = OwnLibrary::open(sources.own_folder(), &mut libraries)?;
    own.sources = sources.addresses();
    let (kind, parent) = find(&libraries, extends, kind)?;
    let parent = parent.key();
    let edits = edits(kind, set)?;
    let saved = own.save_as(&mut libraries, kind, &parent, name, CopyAs::Linked, &edits, &[])?;
    let found = libraries.find(kind, &saved.key).context("the new preset cannot be found")?;
    let file = found.library.file_name(found.entry());
    let value = json!({ "kind": kind.name(), "id": saved.key.to_string(), "file": file });
    tell(as_json, value, &[format!("{kind} `{}` is in {file}", saved.key)])
}

fn edits(kind: Kind, set: &[String]) -> Result<DynamicConfig> {
    let mut edits = DynamicConfig::new();
    for text in set {
        let (name, value) = text.split_once('=').ok_or_else(|| anyhow!("`{text}` is not SETTING=VALUE"))?;
        let name = name.trim();
        let [id] = settings(kind, name)?[..] else {
            bail!("`{name}` is a group of settings; name one of them");
        };
        // Words need no quotes here.
        let value = value.trim().parse().unwrap_or_else(|_| toml_edit::Value::from(value.trim()));
        edits.set_value(id, file_value::decode_value(id, &value)?)?;
    }
    Ok(edits)
}
