//! Collects the licenses of everything the programs are built from, whose texts have to come with them. `deny.toml` says
//! which licenses are allowed.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use anyhow::{Context, bail, ensure};
use serde_json::Value;
use spdx::{Expression, ParseMode};

/// What we ship.
const PROGRAMS: [&str; 2] = ["rslicer-app", "rslicer-cli"];

struct Package {
    name: String,
    version: String,
    license: Option<String>,
    authors: Vec<String>,
    repository: Option<String>,
    folder: PathBuf,
    is_ours: bool,
}

/// The packages that end up in the programs for a system, by name and version.
type Packages = BTreeMap<String, Package>;

fn cargo(args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo).args(args).arg("--locked").current_dir(super::root()).output()?;
    ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    Ok(output.stdout)
}

fn packages(target: &str) -> anyhow::Result<Packages> {
    // Only this knows what is really used. `cargo metadata` adds the packages of tests and of other systems.
    let mut args =
        vec!["tree", "--target", target, "--edges", "normal,no-proc-macro", "--prefix=none", "--format={p}"];
    args.extend(PROGRAMS.iter().flat_map(|program| ["--package", program]));
    let tree = String::from_utf8(cargo(&args)?)?;
    let mut used = BTreeSet::new();
    for line in tree.lines().filter(|line| !line.is_empty()) {
        let [name, version, ..] = line.split(' ').collect::<Vec<_>>()[..] else {
            bail!("`cargo tree` says {line}");
        };
        used.insert(format!("{name} {}", version.trim_start_matches('v')));
    }

    let metadata: Value = serde_json::from_slice(&cargo(&["metadata", "--format-version=1"])?)?;
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut packages = Packages::new();
    for package in list(&metadata["packages"]) {
        let (name, version) = (text(&package["name"]), text(&package["version"]));
        let id = format!("{name} {version}");
        if !used.contains(&id) {
            continue;
        }
        let manifest = PathBuf::from(text(&package["manifest_path"]));
        packages.insert(
            id,
            Package {
                name,
                version,
                license: package["license"].as_str().map(str::to_owned),
                authors: list(&package["authors"]).iter().map(text).collect(),
                repository: package["repository"].as_str().map(str::to_owned),
                folder: manifest.parent().unwrap_or(Path::new("")).to_owned(),
                is_ours: package["source"].is_null(),
            },
        );
    }
    ensure!(packages.len() == used.len(), "`cargo tree` and `cargo metadata` disagree");
    Ok(packages)
}

/// Names of files with the text of a license or with what it wants to be told.
fn is_notice(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["license", "licence", "copying", "notice", "copyright", "unlicense"].iter().any(|n| name.starts_with(n))
}

fn texts_of(package: &Package) -> anyhow::Result<Vec<String>> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut folders = vec![package.folder.clone(), package.folder.join("LICENSES")];
    folders.retain(|folder| folder.is_dir());
    for folder in folders {
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            let is_listed = path.file_name().and_then(|n| n.to_str()).is_some_and(is_notice);
            if path.is_file() && (is_listed || folder.ends_with("LICENSES")) {
                files.push(path);
            }
        }
    }
    files.sort_unstable();
    let read = |path: &PathBuf| -> anyhow::Result<String> {
        Ok(String::from_utf8_lossy(&fs::read(path)?).replace("\r\n", "\n").trim().to_owned())
    };
    files.iter().map(read).collect()
}

/// The text of a license for packages that do not bring it.
fn usual_text(package: &Package) -> anyhow::Result<String> {
    let license = package.license.as_deref().unwrap_or_default();
    let expression = Expression::parse_mode(license, ParseMode::LAX)
        .map_err(|error| anyhow::anyhow!("{license}: {}", error.reason))?;
    let ids: Vec<_> = expression.requirements().filter_map(|r| r.req.license.id()).collect();
    // Of alternatives, a short one will do.
    let chosen = ids.iter().find(|id| id.name == "MIT").or(ids.first());
    let id = chosen.with_context(|| format!("{}: there is no text for {license}", package.name))?;
    let authors = if package.authors.is_empty() {
        format!("the authors of {}", package.name)
    } else {
        package.authors.join(", ")
    };
    Ok(format!("Copyright (c) {authors}\n\n{}", id.text().trim()))
}

/// Everything that has to be said about the work of others in the programs for a system.
pub fn notice(target: &str) -> anyhow::Result<String> {
    const LINE: &str = "================================================================================";
    let mut by_text: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut list = BTreeSet::new();
    for package in packages(target)?.values().filter(|p| !p.is_ours) {
        let name = format!("{} {}", package.name, package.version);
        let license = package.license.as_deref().unwrap_or_default();
        let place = package.repository.as_deref().unwrap_or("crates.io");
        list.insert(format!("{name} ({license}), {place}"));
        let mut texts = texts_of(package)?;
        if texts.is_empty() {
            texts.push(usual_text(package)?);
        }
        for text in texts {
            by_text.entry(text).or_default().insert(name.clone());
        }
    }
    let root = super::root();
    for (what, file) in [
        ("Font: Inter", "crates/ui/assets/fonts/LICENSE-Inter.txt"),
        ("Font: Atkinson Hyperlegible Mono", "crates/ui/assets/fonts/OFL.txt"),
        ("Icons: Lucide", "crates/ui/assets/icons/LICENSE-lucide.txt"),
    ] {
        let text = fs::read_to_string(root.join(file)).with_context(|| format!("cannot read {file}"))?;
        list.insert(what.to_owned());
        by_text.entry(text.trim().to_owned()).or_default().insert(what.to_owned());
    }
    let boost = "Voronoi diagrams: after Boost.Polygon, Copyright Andrii Sydorchuk 2010-2012";
    let text = spdx::license_id("BSL-1.0").context("the license of Boost is not known")?.text();
    list.insert(boost.to_owned());
    by_text.entry(text.trim().to_owned()).or_default().insert(boost.to_owned());

    let mut out = String::from(
        "rslicer is free software under the GNU Affero General Public License, version 3; see LICENSE.\n\n\
         It is derived from OrcaSlicer (https://github.com/OrcaSlicer/OrcaSlicer), which is derived from Bambu Studio,\n\
         PrusaSlicer and Slic3r, all under the same license. The profiles of printers and filaments come from OrcaSlicer.\n\n\
         It contains the work of others:\n\n",
    );
    for entry in &list {
        writeln!(out, "- {entry}")?;
    }
    let mut texts: Vec<_> = by_text.iter().map(|(text, names)| (names, text)).collect();
    texts.sort_unstable();
    for (names, text) in texts {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        write!(out, "\n{LINE}\n{}\n{LINE}\n\n{text}\n", names.join("\n"))?;
    }
    Ok(out)
}
