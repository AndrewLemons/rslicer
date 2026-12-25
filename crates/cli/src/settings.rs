//! Printer, process and filament settings from the arguments.

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use rslicer_config::names::clean_name;
use rslicer_config::{DynamicConfig, LoadReport, Loader, Lookup, OptionId, keys};
use rslicer_formats::Format;
use rslicer_gcode::{Approval, Scripts};
use rslicer_model::Color;
use rslicer_presets::{
    Catalog, Kind, Library, Preset, ProjectError, Selection, check_counts, drop_bed_files, follow_undeclared,
    load_file, missing_presets, settle,
};

use crate::models::is_gcode;
use crate::{foreign, hinted};

// Groups are named after the type, and the one of `slice` has the same name.
#[derive(clap::Args)]
#[group(id = "settings")]
pub struct Args {
    /// Printer preset: a JSON file, or the name of one that comes with rslicer.
    #[arg(long, value_name = "PRESET")]
    machine: Option<String>,
    /// Process preset.
    #[arg(long, value_name = "PRESET")]
    pub process: Option<String>,
    /// Filament preset. Repeat for each filament, in order.
    #[arg(long, value_name = "PRESET")]
    filament: Vec<String>,
    /// Override a setting, with the value spelled as in a preset. Can be repeated.
    #[arg(long, value_name = "KEY=VALUE", value_parser = key_value)]
    set: Vec<(String, String)>,
}

fn key_value(text: &str) -> Result<(String, String), String> {
    let (key, value) = text.split_once('=').ok_or("expected KEY=VALUE")?;
    Ok((key.trim().replace('-', "_"), value.to_owned()))
}

impl Args {
    /// All settings: the defaults, those of the project, the presets and the overrides, each on top of the one before.
    pub fn resolve(&self, project: Option<&DynamicConfig>) -> Result<DynamicConfig> {
        self.resolve_with(project, overrides(&self.set)?)
    }

    /// The settings with these colours of the filaments, which decide how much is purged between them.
    pub fn resolve_colored(&self, colors: &[Color]) -> Result<DynamicConfig> {
        let mut run = overrides(&self.set)?;
        run.set(keys::FILAMENT_COLOUR, colors.iter().map(|color| color.to_string().into()).collect());
        self.resolve_with(None, run)
    }

    /// Whether the arguments have a value for a setting themselves, instead of a preset.
    pub fn sets(&self, id: impl Into<OptionId>) -> bool {
        let id = id.into();
        self.set.iter().any(|(key, _)| OptionId::from_key(key) == Some(id))
    }

    /// Whether the arguments name presets of a kind, which then count instead of those of a project.
    pub fn replaces(&self, kind: Kind) -> bool {
        match kind {
            Kind::Printer => self.machine.is_some(),
            Kind::Process => self.process.is_some(),
            Kind::Filament => !self.filament.is_empty(),
        }
    }

    #[cfg(test)]
    pub fn with(set: &[(&str, &str)]) -> Self {
        let set = set.iter().map(|(k, v)| key_value(&format!("{k}={v}")).unwrap()).collect();
        Self { machine: None, process: None, filament: Vec::new(), set }
    }

    fn resolve_with(&self, project: Option<&DynamicConfig>, run: DynamicConfig) -> Result<DynamicConfig> {
        let load = |kind, text: &Option<String>| text.as_deref().map(|t| load(kind, t)).transpose();
        let (printer, process) = (load(Kind::Printer, &self.machine)?, load(Kind::Process, &self.process)?);
        let filaments: Vec<Preset> =
            self.filament.iter().map(|f| self::load(Kind::Filament, f)).collect::<Result<_>>()?;

        let Some(project) = project else {
            let (Some(printer), Some(process)) = (printer, process) else {
                return Err(hinted(
                    anyhow!("no settings to slice with"),
                    "give --machine, --process and --filament, or slice a 3MF project. \
                     `rslicer presets list` shows what there is",
                ));
            };
            if filaments.is_empty() {
                return Err(hinted(anyhow!("no filament is given"), "add --filament <PRESET>"));
            }
            return Ok(Selection::for_run(printer, process, filaments, run).full_config());
        };
        check_counts(project)?;
        let missing: Vec<Kind> =
            missing_presets(project).into_iter().filter(|k| !self.replaces(*k)).collect();
        if !missing.is_empty() {
            let options: Vec<String> = missing.iter().map(|kind| format!("--{kind}")).collect();
            let error = ProjectError::Incomplete { missing };
            return Err(hinted(error, format!("add {}", options.join(", "))));
        }
        if printer.is_none() {
            knows_printer(project)?;
        }
        if printer.is_none() && process.is_none() && filaments.is_empty() {
            // Mostly as it was saved, while `Selection` may update all of it to newer versions of the presets.
            let mut config = foreign::settings(project)?;
            drop_bed_files(&mut config);
            config.apply(&run);
            settle(&mut config);
            return Ok(config);
        }
        // What the project lacks is replaced below.
        let base = {
            let plain = |kind| Preset::default(kind);
            Selection::new(plain(Kind::Printer), plain(Kind::Process), [plain(Kind::Filament)])
        };
        let mut catalog = Catalog::new(Library::embedded());
        let mut selection = catalog.complete_project(project.clone(), "project", &base)?;
        follow_undeclared(&mut selection, project);
        if let Some(printer) = printer {
            selection.set_printer(printer);
        }
        if let Some(process) = process {
            selection.process = process.into();
        }
        for (i, filament) in filaments.into_iter().enumerate() {
            match selection.filaments.get_mut(i) {
                Some(slot) => *slot = filament.into(),
                None => selection.add_filament(filament),
            }
        }
        selection.run = run;
        Ok(selection.full_config())
    }
}

impl Args {
    /// Which scripts may run without being asked for: only those that are typed as an argument. Files with presets come from
    /// strangers as much as projects do.
    pub fn approval(&self) -> Result<Approval> {
        Ok(Scripts::of(&overrides(&self.set)?).approve())
    }
}

/// Fails if a project does not say on what it is printed. The defaults of the settings are those of no printer at all.
fn knows_printer(project: &DynamicConfig) -> Result<()> {
    let needed = [
        (keys::PRINTABLE_AREA.id, "the size of the bed"),
        (keys::PRINTABLE_HEIGHT.id, "the height of the printer"),
        (keys::NOZZLE_DIAMETER.id, "the diameter of the nozzle"),
        (keys::GCODE_FLAVOR.id, "the kind of G-code"),
    ];
    let missing: Vec<&str> =
        needed.iter().filter(|(id, _)| !project.contains(*id)).map(|(_, what)| *what).collect();
    if missing.is_empty() {
        return Ok(());
    }
    let name = clean_name(&project.get_or_default(keys::PRINTER_SETTINGS_ID));
    let name = name.trim();
    let of = if name.is_empty() { String::new() } else { format!(" of its printer “{name}”") };
    let error = anyhow!("the project does not have all settings{of}. Missing: {}", missing.join(", "));
    Err(hinted(
        error,
        "add --machine with the printer that you have. `rslicer presets list machine` shows them",
    ))
}

fn overrides(set: &[(String, String)]) -> Result<DynamicConfig> {
    if let Some((key, _)) =
        set.iter().find(|(k, _)| OptionId::from_key(k).is_some_and(OptionId::is_connection))
    {
        bail!("--set: `{key}` is about the connection to a printer, which files must not contain");
    }
    let mut loader = Loader::new();
    set.iter().for_each(|(key, value)| loader.add(key, value));
    let (config, report) = loader.finish();
    if let Some(key) = report.unknown.first() {
        let error = anyhow!("--set: there is no setting `{key}`");
        return Err(match closest(key) {
            Some(known) => hinted(error, format!("did you mean `{known}`?")),
            None => error,
        });
    }
    // Presets of other programs may have values that are only close to one, but nobody means to type those.
    if let Some(problem) = report.invalid.iter().chain(&report.substituted).next() {
        let error = anyhow!("--set: `{}` is not a value for `{}`", problem.text, problem.id);
        return Err(match expected(problem.id) {
            Some(values) => hinted(error, values),
            None => error,
        });
    }
    Ok(config)
}

/// A preset by path or name.
fn load(kind: Kind, text: &str) -> Result<Preset> {
    let library = Library::embedded();
    let path = Path::new(text);
    if !path.is_file() {
        if let Some(found) = library.find(kind, text) {
            return Ok(Preset::from_system(found)?);
        }
        if path.extension().is_some_and(|e| e == "json") {
            bail!("{text}: no such file");
        }
        return Err(hinted(
            anyhow!("there is no {kind} preset `{text}`"),
            format!("`rslicer presets list {kind}` shows what there is"),
        ));
    }
    let is_model = Format::of(path).map(|format| format!("a {format} file"));
    if let Some(what) = is_model.or(is_gcode(path).then(|| "G-code".into())) {
        let error = anyhow!("--{kind}: {text} is {what}, not a preset");
        return Err(hinted(error, "presets are .json files. A 3MF project is sliced with its own settings"));
    }
    let loaded = load_file(path, library)?;
    if loaded.preset.kind != kind {
        bail!("{text} is a {} preset, not a {kind} preset", loaded.preset.kind);
    }
    warn_about(&loaded.report, text);
    Ok(loaded.preset)
}

/// Settings of a file that were not understood.
pub fn warn_about(report: &LoadReport, file: &str) {
    let warn = |text: String| crate::warn(&format!("{file}: {text}"));
    for key in &report.unknown {
        warn(format!("unknown setting `{key}`"));
    }
    for problem in &report.substituted {
        warn(format!("`{}` for `{}` is replaced by something close", problem.text, problem.id));
    }
    for problem in &report.invalid {
        warn(format!("`{}` for `{}` makes no sense", problem.text, problem.id));
    }
}

fn expected(id: OptionId) -> Option<String> {
    match id.def().kind {
        rslicer_config::Kind::Enum(info) => Some(format!("it can be {}", info.names.join(", "))),
        _ => None,
    }
}

/// The setting whose key differs least, if it may be a slip.
fn closest(key: &str) -> Option<&'static str> {
    let distances = OptionId::all().map(|id| (distance(key, id.key()), id.key()));
    distances.min().filter(|(d, _)| *d <= 1 + key.len() / 5).map(|(_, known)| known)
}

/// The number of letters to add, remove or replace.
fn distance(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.bytes().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.bytes().enumerate() {
            let replaced = diagonal + usize::from(x != y);
            diagonal = row[j + 1];
            row[j + 1] = replaced.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use rslicer_config::{Lookup, keys};

    use super::*;

    fn args(set: &[(&str, &str)]) -> Args {
        Args::with(set)
    }

    #[test]
    fn overrides_win() {
        let mut project = DynamicConfig::defaults();
        project.set(keys::WALL_LOOPS, 5);
        project.set(keys::LAYER_HEIGHT, 0.1);
        let config = args(&[("wall-loops", "3")]).resolve(Some(&project)).unwrap();
        assert_eq!(
            (config.get_or_default(keys::WALL_LOOPS), config.get_or_default(keys::LAYER_HEIGHT)),
            (3, 0.1)
        );

        let mut named = args(&[("wall_loops", "7"), ("curr_bed_type", "Textured PEI Plate")]);
        named.machine = Some("Bambu Lab X1 Carbon 0.4 nozzle".into());
        named.process = Some("0.20mm Standard @BBL X1C".into());
        named.filament = vec!["Bambu PLA Basic @BBL X1C".into()];
        let config = named.resolve(None).unwrap();
        assert_eq!(config.get_or_default(keys::WALL_LOOPS), 7);
        assert_eq!(&*config.get_or_default(keys::PRINTER_MODEL), "Bambu Lab X1 Carbon");
    }

    #[test]
    fn scripts_of_projects_need_permission() {
        let mut project = DynamicConfig::defaults();
        project.set(keys::POST_PROCESS, ["touch evil;".into()].into_iter().collect());
        let is_allowed = |args: &Args| {
            let config = args.resolve(Some(&project)).unwrap();
            args.approval().unwrap().covers(&Scripts::of(&config))
        };
        assert!(!is_allowed(&args(&[])));
        assert!(!is_allowed(&args(&[("wall_loops", "3")])));
        assert!(is_allowed(&args(&[("post_process", "mine")])));
        assert!(is_allowed(&args(&[("post_process", "")])));

        // People download presets as well.
        let file = std::env::temp_dir().join(format!("rslicer-process-{}.json", std::process::id()));
        let preset =
            r#"{"type": "process", "name": "Fine", "from": "User", "post_process": ["touch evil;"]}"#;
        std::fs::write(&file, preset).unwrap();
        let process = Args { process: Some(file.to_string_lossy().into_owned()), ..args(&[]) };
        let config = process.resolve(Some(&project)).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(
            !Scripts::of(&config).is_empty() && !process.approval().unwrap().covers(&Scripts::of(&config))
        );
    }

    #[test]
    fn projects_name_no_files_for_the_bed() {
        let mut project = DynamicConfig::defaults();
        project.set(keys::BED_CUSTOM_TEXTURE, "/etc/passwd".into());
        project.set(keys::BED_CUSTOM_MODEL, "//example.com/x.stl".into());
        for args in [args(&[]), Args { process: Some("0.20mm Standard @BBL X1C".into()), ..args(&[]) }] {
            let config = args.resolve(Some(&project)).unwrap();
            assert_eq!(&*config.get_or_default(keys::BED_CUSTOM_TEXTURE), "");
            assert_eq!(&*config.get_or_default(keys::BED_CUSTOM_MODEL), "");
        }
    }

    /// The defaults of the settings belong to no printer.
    #[test]
    fn projects_have_to_know_their_printer() {
        let keys = [
            keys::PRINTABLE_AREA.id,
            keys::PRINTABLE_HEIGHT.id,
            keys::NOZZLE_DIAMETER.id,
            keys::GCODE_FLAVOR.id,
        ];
        for key in keys {
            let mut project = DynamicConfig::defaults();
            project.set(keys::PRINTER_SETTINGS_ID, "Toaster\n".into());
            project.remove(key);
            let process = Args { process: Some("0.20mm Standard @BBL X1C".into()), ..args(&[]) };
            for args in [args(&[]), process] {
                let error = args.resolve(Some(&project)).unwrap_err();
                let text = error.to_string();
                assert!(
                    text.starts_with("the project does not have all settings of its printer “Toaster”"),
                    "{text}"
                );
                assert!(error.downcast_ref::<crate::Hinted>().unwrap().hint.contains("--machine"), "{text}");
            }
            let machine = Args { machine: Some("Bambu Lab X1 Carbon 0.4 nozzle".into()), ..args(&[]) };
            let config = machine.resolve(Some(&project)).unwrap();
            assert_eq!(config.get_or_default(keys::PRINTABLE_HEIGHT), 250.0);
        }
    }

    #[test]
    fn explains_mistakes() {
        let fail = |args: Args| {
            let error = args.resolve(None).unwrap_err();
            (error.to_string(), error.downcast_ref::<crate::Hinted>().map(|h| h.hint.clone()))
        };
        let (error, hint) = fail(args(&[("wall_lops", "3")]));
        assert_eq!(error, "--set: there is no setting `wall_lops`");
        assert_eq!(hint.unwrap(), "did you mean `wall_loops`?");
        assert_eq!(fail(args(&[("wall_loops", "many")])).0, "--set: `many` is not a value for `wall_loops`");
        assert!(fail(args(&[("print_host", "192.0.2.1")])).0.contains("connection to a printer"));
        assert!(fail(args(&[("seam_position", "left")])).1.unwrap().contains("nearest"));
        let unknown = Args { machine: Some("Toaster".into()), ..args(&[]) };
        assert_eq!(fail(unknown).0, "there is no machine preset `Toaster`");
        assert!(key_value("wall_loops").is_err());
    }
}
