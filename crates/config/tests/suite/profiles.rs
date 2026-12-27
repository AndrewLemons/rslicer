//! Checks against the profiles that ship with OrcaSlicer. Needs the reference sources:
//! `cargo nextest run -p rslicer-config --run-ignored only`

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rslicer_config::template::{Placeholder, PlaceholderGroup, to_orca_names, to_our_names};
use rslicer_config::{
    Condition, ConfigFile, DynamicConfig, Env, Kind, LoadReport, Lookup, Session, TemplateCache, Value,
    Variables, keys,
};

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
    let parent = file.config.get(keys::BOOKKEEPING_INHERITS).filter(|p| !p.is_empty());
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

/// Every template of the profiles can be filled in with the documented variables.
#[test]
#[ignore = "needs the reference sources"]
fn all_profile_templates_render() {
    let mut vars = Variables::new();
    let mut outputs = Variables::new();
    for p in Placeholder::all() {
        let one: Value = match p.kind {
            Kind::Bool => false.into(),
            Kind::Int => 1.into(),
            Kind::Float => 1.5.into(),
            Kind::String => "PLA".into(),
            _ => continue,
        };
        let value = match p.kind {
            _ if !p.is_list => one,
            Kind::Bool => vec![false; 16].into(),
            Kind::Int => vec![1; 16].into(),
            Kind::Float => vec![1.5; 16].into(),
            _ => vec![String::from("PLA"); 16].into(),
        };
        let target = if p.group == PlaceholderGroup::WritableState { &mut outputs } else { &mut vars };
        target.set(p.name, value);
    }
    let defaults = DynamicConfig::defaults();
    let templates = TemplateCache::default();
    let mut count = 0;
    let mut renamed = 0;
    let mut failures = BTreeSet::new();
    for (path, file, _) in load_all() {
        for (id, value) in file.config.iter() {
            if !(id.def().is_template) {
                continue;
            }
            let texts = match value {
                Value::Str(text) => vec![text.clone()],
                Value::Strs(texts) => texts.to_vec(),
                _ => continue,
            };
            for text in texts {
                count += 1;
                let render = |text: &str| {
                    let env = Env {
                        vars: &[&vars, &file.config, &defaults],
                        outputs: Some(&mut outputs.clone()),
                        session: Some(&mut Session::new(1)),
                        ..Env::default()
                    };
                    templates.get(text).and_then(|t| t.render(env))
                };
                let result = render(&text);
                // Files are read with our names in templates.
                let original = to_orca_names(&text);
                assert_eq!(to_our_names(&original), *text);
                if original != *text {
                    renamed += 1;
                    match (&result, render(&original)) {
                        (Ok(ours), Ok(orca)) => assert_eq!(*ours, orca, "{original}"),
                        (ours, orca) => assert!(ours.is_err() && orca.is_err(), "{ours:?} {orca:?}"),
                    }
                }
                if let Err(e) = result {
                    let name = path.file_stem().unwrap().to_str().unwrap();
                    failures.insert(format!("{name}: {id}: {e}"));
                }
            }
        }
        for key in [
            keys::BOOKKEEPING_COMPATIBLE_PRINTERS_CONDITION,
            keys::BOOKKEEPING_COMPATIBLE_PROCESSES_CONDITION,
        ] {
            if let Some(text) = file.config.get(key).filter(|text| !text.is_empty()) {
                count += 1;
                Condition::parse(&text).unwrap().evaluate(&[&vars, &file.config, &defaults]).unwrap();
            }
        }
    }
    println!("{count} templates, {renamed} of them with names of settings");
    for failure in &failures {
        println!("{failure}");
    }
    // Names that Orca does not know either.
    let unknown =
        ["used_tools", "chamber_temperatures", "nozzle_temperature_inital_layer", "retract_toolchange"];
    for failure in &failures {
        assert!(unknown.iter().any(|name| failure.contains(name)), "{failure}");
    }
}

/// Every value of the profiles can be written to a file of our own and read back.
#[test]
#[ignore = "needs the reference sources"]
fn all_values_round_trip_through_our_files() {
    use rslicer_config::file_value::{Holds, decode_value, encode};
    use rslicer_config::{Form, text};

    let mut seen = BTreeSet::new();
    let mut texts = BTreeMap::<String, usize>::new();
    let mut failures = BTreeMap::<String, usize>::new();
    for (path, file, _) in load_all() {
        for (id, value) in file.config.iter().filter(|(id, _)| id.is_setting()) {
            let slots = value.list_len().filter(|_| id.def().holds() == Holds::One);
            let values =
                slots.map_or_else(|| vec![value.clone()], |n| (0..n).map(|i| value.select([i])).collect());
            for value in values.into_iter().filter(|value| !value.has_nil()) {
                if !seen.insert((id, text::format_value(&value))) {
                    continue;
                }
                let toml = encode(id, &value).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                if id.def().form != Form::Plain && toml.is_str() {
                    *texts.entry(format!("{id} = {toml}")).or_default() += 1;
                }
                let toml = toml.to_string().parse().unwrap();
                match decode_value(id, &toml) {
                    Ok(back) if id.def().form != Form::Plain => {
                        assert_eq!(encode(id, &back).unwrap().to_string(), toml.to_string().trim());
                    }
                    Ok(back) if text::format_value(&back) == text::format_value(&value) => {}
                    Ok(back) => *failures.entry(format!("{id}: {value:?} became {back:?}")).or_default() += 1,
                    Err(e) => *failures.entry(e.to_string()).or_default() += 1,
                }
            }
        }
    }
    println!("{} different values", seen.len());
    println!("kept as text: {texts:#?}");
    println!("failures: {failures:#?}");
    // Misprints that validation corrects in Orca's profiles: three fans beyond 100 %, and a shrinkage to 0.22 %.
    assert_eq!(failures.len(), 4);
    assert!(failures.keys().all(|failure| failure.contains("must be from")));
}
