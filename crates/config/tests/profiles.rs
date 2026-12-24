//! Checks against the profiles that ship with OrcaSlicer. Needs the reference sources:
//! `cargo nextest run -p rslicer-config --run-ignored only`

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rslicer_config::{ConfigFile, DynamicConfig, LoadReport, Lookup, keys};

fn profiles() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.reference/orca-v2.5.4/resources/profiles")
}

fn json_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            json_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "json") {
            out.push(path);
        }
    }
}

/// The process, filament and machine presets of all vendors.
fn load_all() -> Vec<(PathBuf, ConfigFile, LoadReport)> {
    let mut paths = Vec::new();
    for vendor in std::fs::read_dir(profiles()).unwrap() {
        for kind in ["process", "filament", "machine"] {
            let dir = vendor.as_ref().unwrap().path().join(kind);
            if dir.is_dir() {
                json_files(&dir, &mut paths);
            }
        }
    }
    paths.sort();
    let load = |path: PathBuf| {
        let text = std::fs::read_to_string(&path).unwrap();
        let (file, report) =
            ConfigFile::from_json(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        (path, file, report)
    };
    paths
        .into_iter()
        .map(load)
        .filter(|(_, file, _)| file.meta.kind.as_deref() != Some("machine_model"))
        .collect()
}

#[test]
#[ignore = "needs the reference sources"]
fn all_profiles_load() {
    let start = Instant::now();
    let presets = load_all();
    let elapsed = start.elapsed();
    let settings: usize = presets.iter().map(|(_, file, _)| file.config.len()).sum();
    println!("{} presets with {settings} settings in {elapsed:?}", presets.len());

    let mut problems = BTreeMap::<String, usize>::new();
    for (_, file, report) in &presets {
        for key in &report.unknown {
            *problems.entry(format!("unknown {key}")).or_default() += 1;
        }
        for (kind, list) in [("substituted", &report.substituted), ("invalid", &report.invalid)] {
            for p in list {
                *problems.entry(format!("{kind} {} = {:?}", p.id, p.text)).or_default() += 1;
            }
        }
        let (again, report) = ConfigFile::from_json(&file.to_json()).unwrap();
        assert!(report.is_clean(), "{report:?}");
        assert_eq!(again, *file);
    }
    for (problem, count) in &problems {
        println!("{count:6} {problem}");
    }
    // Two offsets that are not written as `XxY`, and a temperature of "V".
    assert_eq!(problems.keys().filter(|p| p.starts_with("invalid")).count(), 3);
}

/// The settings of a preset on top of those of its parents.
fn inherited(name: &str, presets: &HashMap<&str, &ConfigFile>) -> Option<DynamicConfig> {
    let file = presets.get(name)?;
    let parent = file.config.get(keys::INHERITS).filter(|p| !p.is_empty());
    let mut config = match parent {
        Some(parent) => inherited(&parent, presets)?,
        None => DynamicConfig::new(),
    };
    for include in &file.meta.include {
        config.apply(&inherited(include, presets)?);
    }
    config.apply(&file.config);
    Some(config)
}

#[test]
#[ignore = "needs the reference sources"]
fn all_profiles_find_their_parents() {
    let files = load_all();
    let mut vendors = BTreeMap::<PathBuf, HashMap<&str, &ConfigFile>>::new();
    let kinds = ["process", "filament", "machine"];
    for (path, file, _) in &files {
        let dir = path.ancestors().find(|p| p.file_name().is_some_and(|n| kinds.iter().any(|k| *k == n)));
        vendors.entry(dir.unwrap().to_owned()).or_default().insert(&file.meta.name, file);
    }
    let library = vendors
        .iter()
        .find(|(dir, _)| dir.ends_with("OrcaFilamentLibrary/filament"))
        .map(|(_, presets)| presets.clone())
        .unwrap();
    for (dir, presets) in &vendors {
        let mut known = library.clone();
        known.extend(presets);
        for name in presets.keys() {
            assert!(inherited(name, &known).is_some(), "{}: {name}", dir.display());
        }
    }
}
