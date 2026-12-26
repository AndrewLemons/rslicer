//! Checks what the programs are built from: licenses that go with ours, and no C or C++. Also collects the texts of the
//! licenses, which have to come with the programs.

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

/// Systems that the programs are for.
pub const TARGETS: [&str; 3] = ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"];

/// Licenses under which something may become part of a program under the AGPL, version 3. The ones without a comment ask
/// for little more than a notice.
const COMPATIBLE: [&str; 13] = [
    "0BSD",
    // Goes with version 3 of the GPL family, not with version 2.
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    // For the list of certificate authorities.
    "CDLA-Permissive-2.0",
    "ISC",
    "MIT",
    // The files stay under it, and its text allows the combination as long as they are not "incompatible with secondary
    // licenses".
    "MPL-2.0",
    "Unicode-3.0",
    "Unlicense",
    "Zlib",
    // Our own.
    "AGPL-3.0-only",
];

/// Crates that help to build or to find code in other languages.
const FOREIGN: [&str; 12] = [
    "bindgen",
    "cc",
    "clang-sys",
    "cmake",
    "cxx",
    "cxx-build",
    "gcc",
    "meson-next",
    "nasm-rs",
    "pkg-config",
    "system-deps",
    "vcpkg",
];

/// Crates that may have one of [`FOREIGN`] or link a library, as long as they do not have the feature.
const EXPLAINED: [(&str, Option<&str>, &str); 8] = [
    ("smithay-client-toolkit", None, "finds the keyboard library of the system"),
    ("x11-dl", None, "finds the X11 libraries of the system"),
    (
        "objc-sys",
        Some("unstable-exception"),
        "links the Objective-C runtime of macOS, compiles C only for exceptions",
    ),
    ("wayland-backend", Some("log"), "compiles C only for logs"),
    ("wayland-sys", None, "finds the Wayland libraries of the system"),
    ("yeslogic-fontconfig-sys", None, "finds the Fontconfig library of the system"),
    ("rayon-core", None, "links nothing, only makes sure that there is one of it"),
    ("wasm-bindgen-shared", None, "links nothing, only makes sure that there is one of it"),
];

struct Package {
    name: String,
    version: String,
    license: Option<String>,
    authors: Vec<String>,
    repository: Option<String>,
    folder: PathBuf,
    links: Option<String>,
    is_ours: bool,
}

/// The packages that programs are made from, by name and version.
struct Graph {
    packages: BTreeMap<String, Package>,
    features: BTreeMap<String, Vec<String>>,
    /// Names of what each one may build with.
    helpers: BTreeMap<String, Vec<String>>,
}

fn cargo(args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo).args(args).arg("--locked").current_dir(super::root()).output()?;
    ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    Ok(output.stdout)
}

impl Graph {
    /// For one system. Without `builds`, only what ends up in the programs.
    fn of(target: &str, builds: bool) -> anyhow::Result<Self> {
        // Only this knows what is really used. `cargo metadata` adds the features of tests and of other systems.
        let edges = if builds { "normal,build" } else { "normal,no-proc-macro" };
        let mut args =
            vec!["tree", "--target", target, "--edges", edges, "--prefix=none", "--format={p}|{f}"];
        args.extend(PROGRAMS.iter().flat_map(|program| ["--package", program]));
        let tree = String::from_utf8(cargo(&args)?)?;
        let mut features = BTreeMap::new();
        for line in tree.lines() {
            let Some((package, list)) = line.split_once('|') else { continue };
            let [name, version, ..] = package.split(' ').collect::<Vec<_>>()[..] else {
                bail!("`cargo tree` says {line}");
            };
            // The features are followed by a mark if the package was listed before.
            let list = list.trim_end_matches("(*)").trim().split(',').map(str::to_owned);
            features.insert(format!("{name} {}", version.trim_start_matches('v')), list.collect());
        }
        ensure!(
            PROGRAMS.iter().all(|p| features.keys().any(|k| k.starts_with(p))),
            "the programs are missing"
        );

        let metadata: Value = serde_json::from_slice(&cargo(&["metadata", "--format-version=1"])?)?;
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
        let mut graph = Self { packages: BTreeMap::new(), features, helpers: BTreeMap::new() };
        for package in list(&metadata["packages"]) {
            let (name, version) = (text(&package["name"]), text(&package["version"]));
            let id = format!("{name} {version}");
            if !graph.features.contains_key(&id) {
                continue;
            }
            let is_used = |name: &String| graph.features.keys().any(|id| id.split(' ').next() == Some(name));
            let dependencies = list(&package["dependencies"]);
            let helpers = dependencies.iter().filter(|d| d["kind"] == "build").map(|d| text(&d["name"]));
            graph.helpers.insert(id.clone(), helpers.filter(is_used).collect());
            let manifest = PathBuf::from(text(&package["manifest_path"]));
            graph.packages.insert(
                id,
                Package {
                    name,
                    version,
                    license: package["license"].as_str().map(str::to_owned),
                    authors: list(&package["authors"]).iter().map(text).collect(),
                    repository: package["repository"].as_str().map(str::to_owned),
                    folder: manifest.parent().unwrap_or(Path::new("")).to_owned(),
                    links: package["links"].as_str().map(str::to_owned),
                    is_ours: package["source"].is_null(),
                },
            );
        }
        ensure!(graph.packages.len() == graph.features.len(), "`cargo tree` and `cargo metadata` disagree");
        Ok(graph)
    }

    /// What is wrong with the packages, in words.
    fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (id, package) in &self.packages {
            let name = format!("{} {}", package.name, package.version);
            if let Err(reason) = is_compatible(package.license.as_deref()) {
                problems.push(format!("{name}: {reason}"));
            }
            let features = &self.features[id];
            let explained = EXPLAINED.iter().find(|(known, ..)| *known == package.name);
            let is_explained = explained
                .is_some_and(|(_, feature, _)| feature.is_none_or(|f| !features.iter().any(|g| g == f)));
            if is_explained {
                continue;
            }
            for helper in self.helpers.get(id).into_iter().flatten().filter(|h| FOREIGN.contains(&&***h)) {
                problems.push(format!("{name}: builds with {helper}, so it may contain C or C++"));
            }
            if let Some(library) = &package.links {
                problems.push(format!("{name}: links the library {library}"));
            }
        }
        problems
    }
}

fn is_compatible(license: Option<&str>) -> Result<(), String> {
    let license = license.ok_or("does not state a license")?;
    let expression = Expression::parse_mode(license, ParseMode::LAX)
        .map_err(|error| format!("the license `{license}` is not understood: {}", error.reason))?;
    let is_met = expression
        .evaluate(|requirement| requirement.license.id().is_some_and(|id| COMPATIBLE.contains(&id.name)));
    is_met.then_some(()).ok_or_else(|| format!("the license `{license}` does not go with the AGPL"))
}

pub fn check() -> anyhow::Result<()> {
    let mut count = 0;
    for target in TARGETS {
        let graph = Graph::of(target, true)?;
        count = count.max(graph.packages.len());
        let problems = graph.problems();
        if !problems.is_empty() {
            bail!("for {target}:\n  {}", problems.join("\n  "));
        }
    }
    println!(
        "All licenses go with the AGPL, and there is no C or C++ (up to {count} packages for each system)."
    );
    Ok(())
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
    let graph = Graph::of(target, false)?;
    let mut by_text: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut list = BTreeSet::new();
    for package in graph.packages.values().filter(|p| !p.is_ours) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn licenses_are_understood() {
        for good in
            ["MIT", "MIT/Apache-2.0", "GPL-2.0-only OR ISC", "Apache-2.0 WITH LLVM-exception", "MPL-2.0"]
        {
            assert_eq!(is_compatible(Some(good)), Ok(()), "{good}");
        }
        for bad in [Some("GPL-2.0-only"), Some("MIT AND SSPL-1.0"), Some("Proprietary"), None] {
            assert!(is_compatible(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn foreign_code_is_found() {
        let package = |name: &str, links: Option<&str>| Package {
            name: name.into(),
            version: "1.0.0".into(),
            license: Some("MIT".into()),
            authors: Vec::new(),
            repository: None,
            folder: PathBuf::new(),
            links: links.map(str::to_owned),
            is_ours: false,
        };
        let packages =
            [("a", None), ("b", Some("z")), ("rayon-core", Some("rayon-core")), ("wayland-backend", None)];
        let graph = |features: &[&str]| Graph {
            packages: packages
                .iter()
                .map(|(name, links)| (name.to_string(), package(name, *links)))
                .collect(),
            features: packages
                .iter()
                .map(|(n, _)| (n.to_string(), features.iter().map(|f| f.to_string()).collect()))
                .collect(),
            helpers: ["a", "wayland-backend"].map(|n| (n.to_string(), vec!["cc".to_string()])).into(),
        };
        assert_eq!(graph(&[]).problems().len(), 2);
        assert_eq!(graph(&["log"]).problems().len(), 3);
    }
}
