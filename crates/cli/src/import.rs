//! `rslicer preset import`: presets of OrcaSlicer and Bambu Studio become the user's own.

use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;

use anyhow::{Result, anyhow};
use rslicer_orca::import::{Import, read, read_installation};
use rslicer_presets::trust::Risk;
use rslicer_presets::{Favorites, Installed, Kind, Libraries, OwnLibrary, PresetKey};
use serde_json::{Value, json};

use crate::find::short;
use crate::{NOT_AGREED, Told, data, hinted, print_json, risks, visible, warn};

/// Risks that are listed for each preset; `--json` has all of them.
const MAX_RISKS: usize = 10;

#[derive(clap::Args)]
pub struct Args {
    /// A preset (.json), a bundle (.orca_printer, .orca_filament, .orca_bundle, .bbscfg, .bbsflmt, .zip), or the data folder of
    /// OrcaSlicer or Bambu Studio.
    path: PathBuf,
    /// Take everything over without asking, also what could do harm.
    #[arg(long, conflicts_with = "safe")]
    yes: bool,
    /// Leave out what could do harm, such as G-code and very high temperatures.
    #[arg(long)]
    safe: bool,
}

pub fn run(args: &Args, data: &data::Args, as_json: bool) -> Result<()> {
    let sources = data.sources()?;
    let mut libraries = data.libraries()?;
    let mut own = OwnLibrary::open(sources.own_folder(), &mut libraries)?;
    own.sources = sources.addresses();
    if !args.path.exists() {
        return Err(anyhow!("{}: no such file or folder", args.path.display()));
    }
    let mut import = match args.path.is_dir() {
        true => read_installation(&args.path, &libraries)?,
        false => read(&args.path, &libraries)?,
    };
    let mut dangers: Vec<Vec<Risk>> = Vec::new();
    for one in &mut import.presets {
        dangers.push(match args.safe {
            true => one.incoming.make_safe(&libraries)?,
            false => libraries.file_risks(&one.incoming)?,
        });
    }
    if !as_json {
        tell(&import, &dangers)?;
    }
    let is_agreed = args.yes || dangers.iter().all(Vec::is_empty) || (!as_json && ask()?);
    let mut added = Vec::new();
    let mut failed = Vec::new();
    if is_agreed {
        let saved = import.save(&own, &mut libraries);
        for (one, saved) in import.presets.iter().zip(saved) {
            match saved {
                Ok(saved) => added.push((one.incoming.preset().kind(), saved.key, one.name.clone())),
                Err(error) => failed.push(format!("“{}”: {error}", one.name)),
            }
        }
        for (model, installed) in &import.printers {
            if has_printer(&libraries, model, installed) {
                continue;
            }
            match own.add_printer(&mut libraries, model, None, installed) {
                Ok(saved) => {
                    let found = libraries.find(Kind::Printer, &saved.key);
                    let name = found.map(|one| one.entry().name.to_string()).unwrap_or_default();
                    added.push((Kind::Printer, saved.key, name));
                }
                Err(error) => failed.push(format!("the printer `{}`: {error}", short(model))),
            }
        }
        if !import.favorites.is_empty() {
            let mut favorites = Favorites::open(&data.find()?)?;
            for (kind, preset) in &import.favorites {
                favorites.mark(&libraries, *kind, preset, true)?;
            }
        }
    }
    report(&import, &dangers, &added, &failed, as_json)?;
    if !is_agreed {
        let text = "nothing was imported: some of it could do harm, see above. --yes takes it over, --safe leaves that out";
        return Err(Told { text: text.into(), code: NOT_AGREED }.into());
    }
    if !failed.is_empty() {
        return Err(Told { text: failed.join("\n"), code: 1 }.into());
    }
    if added.is_empty() && import.favorites.is_empty() && !as_json {
        return Err(hinted(anyhow!("there was nothing to import"), "presets of vendors are here already"));
    }
    Ok(())
}

/// Whether the user has such a printer, perhaps from an earlier import.
fn has_printer(libraries: &Libraries, model: &PresetKey, installed: &Installed) -> bool {
    let nozzles = libraries.facts_with(model, installed, None).map(|facts| facts.nozzle).ok();
    libraries.my_printers().iter().filter_map(|one| one.details.as_ref().ok()).any(|one| {
        let nozzle = one.facts.first().map(|facts| facts.nozzle);
        one.model.as_ref().is_some_and(|(key, _)| key == model) && nozzle == nozzles
    })
}

/// Says what is not as it was, and what could do harm.
fn tell(import: &Import, dangers: &[Vec<Risk>]) -> Result<()> {
    for one in &import.left_out {
        warn(&format!("{} is left out: {}", one.file.display(), one.why));
    }
    for one in &import.presets {
        one.notes.iter().for_each(|note| warn(&format!("“{}”: {note}", one.name)));
    }
    let mut out = std::io::stdout().lock();
    for (one, dangers) in import.presets.iter().zip(dangers).filter(|(_, dangers)| !dangers.is_empty()) {
        writeln!(out, "{} “{}” could do harm:", one.incoming.preset().kind(), visible(&one.name))?;
        // The settings of printers with several nozzles are listed for each.
        let mut lines: Vec<String> = Vec::new();
        for risk in dangers {
            let line = risks::danger(&risk.danger);
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        for line in lines.iter().take(MAX_RISKS) {
            writeln!(out, "  {}", visible(line))?;
        }
        if lines.len() > MAX_RISKS {
            writeln!(out, "  and {} more", lines.len() - MAX_RISKS)?;
        }
    }
    Ok(())
}

fn ask() -> Result<bool> {
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return Ok(false);
    }
    eprint!("Import it? [y/N] ");
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

fn report(
    import: &Import,
    dangers: &[Vec<Risk>],
    added: &[(Kind, PresetKey, String)],
    failed: &[String],
    as_json: bool,
) -> Result<()> {
    if !as_json {
        let mut out = std::io::stdout().lock();
        for (kind, key, name) in added {
            writeln!(out, "{kind} “{}” is `{}` now", visible(name), short(key))?;
        }
        return Ok(());
    }
    let found = import.presets.iter().zip(dangers).map(|(one, dangers)| {
        json!({
            "kind": one.incoming.preset().kind().name(), "name": one.name, "file": one.file.to_string_lossy(),
            "notes": one.notes.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "risks": dangers.iter().map(risks::to_json).collect::<Vec<_>>(),
        })
    });
    let left = import.left_out.iter();
    let left = left.map(|one| json!({ "file": one.file.to_string_lossy(), "why": one.why.to_string() }));
    let mut ids: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (kind, key, _) in added {
        ids.entry(kind.name()).or_default().push(key.to_string());
    }
    print_json(&json!({
        "found": found.collect::<Vec<Value>>(), "left_out": left.collect::<Vec<Value>>(), "added": ids, "failed": failed,
    }))
}
