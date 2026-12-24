//! `rslicer presets`: the presets that come with rslicer.

use anyhow::{Result, anyhow};
use clap::ValueEnum;
use rslicer_config::text;
use rslicer_presets::{Catalog, Choice, Entry, Fit, Kind, Library, Preset};
use serde_json::{Value, json};
use std::io::Write;

use crate::{hinted, print_json};

#[derive(clap::Subcommand)]
pub enum Command {
    /// List presets by name.
    List {
        kind: Option<PresetKind>,
        /// Only those that go with this printer.
        #[arg(long, value_name = "NAME")]
        machine: Option<String>,
        /// Only those whose name has all of these words.
        #[arg(long, value_name = "WORDS")]
        search: Option<String>,
    },
    /// Show all settings of a preset.
    Show { kind: PresetKind, name: String },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum PresetKind {
    Machine,
    Process,
    Filament,
}

impl From<PresetKind> for Kind {
    fn from(kind: PresetKind) -> Self {
        match kind {
            PresetKind::Machine => Self::Printer,
            PresetKind::Process => Self::Process,
            PresetKind::Filament => Self::Filament,
        }
    }
}

pub fn run(command: Command, as_json: bool) -> Result<()> {
    match command {
        Command::List { kind, machine, search } => list(
            kind.map(Kind::from),
            machine.as_deref(),
            &search.unwrap_or_default().to_lowercase(),
            as_json,
        ),
        Command::Show { kind, name } => show(kind.into(), &name, as_json),
    }
}

fn find(kind: Kind, name: &str) -> Result<Preset> {
    let Some(found) = Library::embedded().find(kind, name) else {
        let hint = format!("`rslicer presets list {kind} --search <WORDS>` finds presets");
        return Err(hinted(anyhow!("there is no {kind} preset `{name}`"), hint));
    };
    Ok(Preset::from_system(found)?)
}

fn list(kind: Option<Kind>, machine: Option<&str>, search: &str, as_json: bool) -> Result<()> {
    let library = Library::embedded();
    let catalog = Catalog::new(library);
    let machine = machine.map(|name| find(Kind::Printer, name)).transpose()?.map(Choice::from);
    let fit = machine.map(|machine| Fit::new(&catalog, &machine));
    let mut out = std::io::stdout().lock();
    let mut all = serde_json::Map::new();
    for kind in Kind::ALL.into_iter().filter(|k| kind.is_none_or(|only| only == *k)) {
        let mut names = Vec::new();
        for preset in library.presets(kind) {
            let name = preset.name().to_lowercase();
            if !search.split_whitespace().all(|word| name.contains(word)) {
                continue;
            }
            if kind != Kind::Printer && fit.as_ref().is_some_and(|fit| !fit.accepts(Entry::System(preset))) {
                continue;
            }
            names.push(preset.name());
        }
        if as_json {
            all.insert(kind.to_string(), names.into());
        } else {
            for name in names {
                writeln!(out, "{kind}\t{name}")?;
            }
        }
    }
    if as_json { print_json(&Value::Object(all)) } else { Ok(()) }
}

fn show(kind: Kind, name: &str, as_json: bool) -> Result<()> {
    let preset = find(kind, name)?;
    let settings = preset.config.iter().map(|(id, value)| (id.key(), text::format_value(value)));
    if as_json {
        let settings: serde_json::Map<String, Value> =
            settings.map(|(key, value)| (key.to_owned(), value.into())).collect();
        return print_json(&json!({ "name": &*preset.name, "type": kind.name(), "settings": settings }));
    }
    let mut out = std::io::stdout().lock();
    for (key, value) in settings {
        writeln!(out, "{key} = {value}")?;
    }
    Ok(())
}
