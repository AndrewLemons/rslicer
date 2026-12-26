//! The case list in `cases.toml` and the command lines it stands for.

use std::collections::BTreeMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    /// With `each`, `{}` stands for the value.
    pub name: String,
    /// Relative to the reference source tree, or to `crates/parity/fixtures`. Draco files are converted to STL first.
    pub models: Vec<String>,
    /// Key into the `printer` tables.
    pub printer: String,
    /// Overrides the printer's own filament; one entry per loaded filament.
    #[serde(default)]
    pub filaments: Vec<String>,
    /// How many times to load the printer's own filament.
    #[serde(default = "one")]
    pub filament_count: usize,
    /// 1-based filament of each model.
    #[serde(default)]
    pub filament_ids: Vec<u32>,
    #[serde(default)]
    pub set: BTreeMap<String, String>,
    /// Expands the case once per value of one setting, or of `printer`.
    pub each: Option<Each>,
    /// Lets the reference arrange the plate and save a project first; both slicers then slice that project, so
    /// that nesting does not decide the comparison.
    #[serde(default)]
    pub project: bool,
    /// Report rows that the reference's own algorithm does not pin down (random numbers, or results that tip on the last
    /// digit). They warn instead of failing. Say why in the manifest.
    #[serde(default)]
    pub unstable: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Each {
    pub key: String,
    pub values: Vec<String>,
}

fn one() -> usize {
    1
}

/// A set of system presets, each written `Vendor/Preset name`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Printer {
    pub machine: String,
    pub process: String,
    pub filament: String,
    /// Settings for all of its cases, which they can override.
    #[serde(default)]
    pub set: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    printer: BTreeMap<String, Printer>,
    case: Vec<Case>,
}

pub struct Corpus {
    pub cases: Vec<Case>,
    printers: BTreeMap<String, Printer>,
    pub root: PathBuf,
}

impl Corpus {
    pub fn load(root: &Path) -> Result<Corpus> {
        let path = root.join("crates/parity/cases.toml");
        let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let manifest: Manifest =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        let mut cases = Vec::new();
        for case in manifest.case {
            match case.each.clone() {
                None => cases.push(case),
                Some(each) => cases.extend(each.values.iter().map(|value| {
                    let mut one = Case { name: case.name.replace("{}", value), each: None, ..case.clone() };
                    if each.key == "printer" {
                        one.printer.clone_from(value);
                    } else {
                        one.set.insert(each.key.clone(), value.clone());
                    }
                    one
                })),
            }
        }
        let mut names: Vec<&str> = cases.iter().map(|c| c.name.as_str()).collect();
        names.sort_unstable();
        if let Some(pair) = names.windows(2).find(|w| w[0] == w[1]) {
            bail!("two cases are called {}", pair[0]);
        }
        if let Some(case) = cases.iter().find(|c| !manifest.printer.contains_key(&c.printer)) {
            bail!("{}: no printer {}", case.name, case.printer);
        }
        for case in &mut cases {
            for (key, value) in &manifest.printer[&case.printer].set {
                case.set.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        Ok(Corpus { cases, printers: manifest.printer, root: root.to_owned() })
    }

    pub fn printer(&self, case: &Case) -> &Printer {
        &self.printers[&case.printer]
    }

    fn filaments(&self, case: &Case) -> Result<Vec<String>> {
        let names = if case.filaments.is_empty() {
            vec![self.printer(case).filament.clone(); case.filament_count]
        } else {
            case.filaments.clone()
        };
        names.iter().map(|name| Ok(self.preset("filament", name)?.display().to_string())).collect()
    }

    /// Cases matching any of the comma-separated tags, exact names or name fragments.
    pub fn select(&self, filter: Option<&str>) -> Result<Vec<&Case>> {
        let Some(filter) = filter else { return Ok(self.cases.iter().collect()) };
        if let Some(case) = self.cases.iter().find(|c| c.name == filter) {
            return Ok(vec![case]);
        }
        let wanted: Vec<&str> = filter.split(',').collect();
        let hit =
            |case: &&Case| wanted.iter().any(|w| case.name.contains(w) || case.tags.iter().any(|t| t == w));
        let cases: Vec<&Case> = self.cases.iter().filter(hit).collect();
        if cases.is_empty() {
            bail!("no case matches {filter:?}; see `cargo parity list`");
        }
        Ok(cases)
    }

    pub fn orca(&self) -> PathBuf {
        self.root.join(".reference/orca-v2.5.4")
    }

    pub fn dir(&self, case: &Case) -> PathBuf {
        self.root.join(".reference/cases").join(&case.name)
    }

    pub fn models(&self, case: &Case) -> Result<Vec<PathBuf>> {
        let find = |model: &String| {
            let path = [self.orca().join(model), self.root.join("crates/parity/fixtures").join(model)]
                .into_iter()
                .find(|path| path.is_file())
                .with_context(|| format!("{}: no model {model}", case.name))?;
            Ok(if path.extension().is_some_and(|e| e == "drc") { self.converted(&path) } else { path })
        };
        case.models.iter().map(find).collect()
    }

    /// Draco sources and the STL files that stand in for them.
    pub fn conversions(&self, case: &Case) -> Vec<(PathBuf, PathBuf)> {
        let sources = case.models.iter().filter(|m| m.ends_with(".drc")).map(|m| self.orca().join(m));
        sources.map(|source| (source.clone(), self.converted(&source))).collect()
    }

    fn converted(&self, source: &Path) -> PathBuf {
        let name = source.file_stem().unwrap_or_default().to_string_lossy();
        self.root.join(format!(".reference/cases/.models/{name}.stl"))
    }

    pub fn preset(&self, kind: &str, preset: &str) -> Result<PathBuf> {
        let (vendor, name) =
            preset.split_once('/').with_context(|| format!("{preset:?} is not Vendor/Name"))?;
        let path = self.orca().join(format!("resources/profiles/{vendor}/{kind}/{name}.json"));
        if !path.is_file() {
            bail!("no profile {}", path.display());
        }
        Ok(path)
    }

    pub fn project_file(&self, case: &Case) -> PathBuf {
        self.dir(case).join("project.3mf")
    }

    /// Arguments of the official app, without the output directory and action.
    pub fn reference_inputs(&self, case: &Case) -> Result<Vec<String>> {
        let text = |path: PathBuf| path.display().to_string();
        let mut args = Vec::new();
        let printer = self.printer(case);
        let machine = text(self.preset("machine", &printer.machine)?);
        let process = text(self.preset("process", &printer.process)?);
        args.extend(["--load-settings".into(), format!("{machine};{process}")]);
        args.extend(["--load-filaments".into(), self.filaments(case)?.join(";")]);
        if !case.filament_ids.is_empty() {
            args.extend(["--load-filament-ids".into(), join(&case.filament_ids)]);
        }
        for (key, value) in &case.set {
            // `--flag=value` is the only form that works for booleans too.
            args.push(format!("--{}={value}", key.replace('_', "-")));
        }
        args.extend(self.models(case)?.into_iter().map(text));
        Ok(args)
    }

    /// A setting in the G-code of the reference.
    fn reference_setting(&self, case: &Case, key: &str) -> Option<String> {
        let file = std::fs::File::open(self.dir(case).join("reference/plate_1.gcode")).ok()?;
        let prefix = format!("; {key} = ");
        let lines = std::io::BufReader::new(file).lines().map_while(Result::ok);
        lines.filter_map(|line| line.strip_prefix(&prefix).map(str::to_owned)).last()
    }

    /// Arguments of `rslicer`, as specified in docs/PARITY.md.
    pub fn rslicer_args(&self, case: &Case, output: &Path) -> Result<Vec<String>> {
        let text = |path: PathBuf| path.display().to_string();
        let mut args = vec!["slice".to_owned()];
        if case.project {
            args.push(text(self.project_file(case)));
        } else {
            let printer = self.printer(case);
            args.extend(["--printer".into(), text(self.preset("machine", &printer.machine)?)]);
            args.extend(["--process".into(), text(self.preset("process", &printer.process)?)]);
            for filament in self.filaments(case)? {
                args.extend(["--filament".into(), filament]);
            }
            if !case.filament_ids.is_empty() {
                args.extend(["--filament-ids".into(), join(&case.filament_ids)]);
            }
            for (key, value) in &case.set {
                args.extend(["--set".into(), format!("{key}={value}")]);
            }
            // The official app moves towers that have no room, and not always to the closest place. Its command line gives
            // filaments another colour than its window.
            for key in ["wipe_tower_x", "wipe_tower_y", "filament_colour"] {
                if let Some(value) = self.reference_setting(case, key) {
                    args.extend(["--set".into(), format!("{key}={value}")]);
                }
            }
            args.extend(self.models(case)?.into_iter().map(text));
        }
        args.extend(["--output-dir".into(), output.display().to_string()]);
        // There is no such folder, so the presets and libraries of whoever runs this do not matter.
        args.extend(["--datadir".into(), text(output.join("data"))]);
        Ok(args)
    }
}

fn join(ids: &[u32]) -> String {
    ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_parses_and_expands() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let corpus = Corpus::load(&root).unwrap();
        assert!(
            corpus
                .cases
                .iter()
                .any(|c| c.name == "infill-gyroid" && c.set["sparse_infill_pattern"] == "gyroid")
        );
        assert!(corpus.select(Some("no such case")).is_err());
        assert!(corpus.cases.iter().all(|c| c.set.contains_key("curr_bed_type")), "never left to a default");
    }
}
