//! `rslicer slice`: from models to G-code.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{Datelike, Timelike};
use rslicer_config::{Lookup, Step, keys};
use rslicer_engine::package::{PackedPlate, save_package};
use rslicer_engine::{
    Failure, Keep, Moment, Print, Problem, Reason, Session, Slicing, Snapshot, gcode_pictures,
};
use rslicer_gcode::emit::duration;
use rslicer_gcode::{Approval, Destination, Scripts, post_process};
use rslicer_geometry::glam::DVec2;
use rslicer_model::{Color, Document, Object, PlateId};
use rslicer_print::Warning;
use serde_json::{Value, json};

use crate::colors::{self, Filaments};
use crate::models::{self, Model, Models, Reading};
use crate::progress::{self, Bar};
use crate::settings::{self, Chosen, Given};
use crate::{Hinted, guard, hinted, place, print_json, styled, visible, warn};

/// Between the prime tower and objects, in mm: room for brims.
const TOWER_GAP: f64 = 5.0;
const GENERATOR: &str = concat!("rslicer ", env!("CARGO_PKG_VERSION"));

/// What to put on plates.
#[derive(clap::Args)]
pub struct Input {
    /// Model files (STL, OBJ, 3MF, AMF, PLY, glTF, Draco, SVG or STEP), or a 3MF project, which brings its own settings and placement.
    #[arg(required = true)]
    models: Vec<PathBuf>,
    #[command(flatten)]
    reading: Reading,
    #[command(flatten)]
    pub settings: settings::Args,
    /// Print models with colors like others, instead of finding the filament that looks most like each color.
    #[arg(long)]
    ignore_colors: bool,
    /// Filament for each model, counted from 1. Colors are ignored.
    #[arg(long, value_name = "1,2,...", value_delimiter = ',')]
    filament_ids: Vec<u32>,
    /// Where the middle of a model goes on the plate, in mm. Repeat for each model.
    #[arg(long, value_name = "X,Y", value_parser = point, allow_hyphen_values = true)]
    position: Vec<DVec2>,
}

#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    input: Input,
    /// Slice only this plate of a project, counted from 1.
    #[arg(long, value_name = "NUMBER")]
    plate: Option<usize>,
    /// Folder for the G-code, which is created if needed. Plates become `plate_1.gcode` and so on.
    #[arg(long, value_name = "FOLDER")]
    output_dir: PathBuf,
    /// Also write a package with each plate, `plate_1.gcode.3mf` and so on: the file that printers of Bambu Lab take.
    #[arg(long, conflicts_with = "until")]
    package: bool,
    /// Run the post-processing scripts of the project or the process preset, which can do anything on this computer. Those
    /// that --set names need no permission.
    #[arg(long)]
    allow_scripts: bool,
    /// Stop after a step, without writing anything. For measuring.
    #[arg(long, hide = true, value_parser = step)]
    until: Option<Step>,
}

fn point(text: &str) -> Result<DVec2, String> {
    let numbers = text.split_once(',').map(|(x, y)| (x.trim().parse(), y.trim().parse()));
    match numbers {
        Some((Ok(x), Ok(y))) => Ok(DVec2::new(x, y)),
        _ => Err("expected X,Y".into()),
    }
}

fn step(text: &str) -> Result<Step, String> {
    let known = |step: &Step| format!("{step:?}").eq_ignore_ascii_case(text);
    Step::ALL.into_iter().find(known).ok_or_else(|| format!("the steps are {:?}", Step::ALL))
}

pub fn run(args: Args, as_json: bool) -> Result<()> {
    let mut started = Instant::now();
    let given = args.input.settings.read()?;
    let (mut room, mut tries) = (0.0, 0);
    loop {
        let mut loaded = load(&args.input, &given, room)?;
        loaded.chosen.limit(&given);
        tries += 1;
        match slice(&args, &given, &loaded, started, as_json) {
            // Only slicing tells how wide some brims get and where support stands.
            Err(error)
                if loaded.is_arranged
                    && tries < 4
                    && let Some(missing) = missing_room(&error) =>
            {
                room += missing + 0.5;
                started = Instant::now();
            }
            result => return result,
        }
    }
}

/// How much further apart objects have to be so that they can be printed one after another, if that is all there is
/// against printing them.
fn missing_room(error: &anyhow::Error) -> Option<f64> {
    let Failure::Problems(problems) = error.downcast_ref()? else { return None };
    let missing = problems.iter().filter(|p| p.is_error()).map(|p| match p.reason {
        Reason::TooCloseInTurn { missing, .. } => Some(missing),
        _ => None,
    });
    missing.collect::<Option<Vec<_>>>()?.into_iter().reduce(f64::max)
}

fn slice(args: &Args, given: &Given, loaded: &Loaded, started: Instant, as_json: bool) -> Result<()> {
    let Loaded { document, chosen, colors, is_project, .. } = loaded;
    let (config, is_project) = (&chosen.config, *is_project);
    let loaded = started.elapsed();
    let scripts = Scripts::of(config);
    let approval = if args.allow_scripts { scripts.approve() } else { given.approval(&scripts) };
    if !approval.covers(&scripts) {
        let error = anyhow!("the settings want to run commands on this computer:{scripts}");
        return Err(hinted(
            error,
            "add --allow-scripts to run them, or --set post_process= to leave them out",
        ));
    }

    let wanted: Vec<(usize, PlateId)> = match args.plate {
        Some(number) => {
            let plate = number.checked_sub(1).and_then(|i| document.plates.iter().nth(i));
            let plate = plate.ok_or_else(|| {
                hinted(anyhow!("there is no plate {number}"), format!("there are {}", document.plates.len()))
            })?;
            vec![(number, plate.id)]
        }
        None => {
            let is_used = |id| document.on_plate(id).any(|(_, i)| i.printable);
            let used = document.plates.iter().enumerate().filter(|(_, p)| is_used(p.id));
            used.map(|(i, p)| (i + 1, p.id)).collect()
        }
    };
    if wanted.is_empty() {
        bail!("there is nothing to print");
    }
    std::fs::create_dir_all(&args.output_dir)
        .with_context(|| format!("cannot create {}", args.output_dir.display()))?;

    let session = Session::new(Keep::Nothing).with_budget(guard::allowed());
    let mut plates = Vec::new();
    for (number, plate) in wanted {
        let mut snapshot = Snapshot::of_plate(document, plate, config.clone());
        snapshot.about.created = now();
        if let Some(at) = rslicer_engine::make_room_for_tower(&mut snapshot, TOWER_GAP) {
            warn(&format!("The prime tower had no room, so it is now at {:.1}, {:.1} mm.", at.x, at.y));
        }
        let names: Vec<Arc<str>> = snapshot.objects.iter().map(|o| o.name.clone()).collect();
        let bar = Arc::new(Bar::new());
        let until = args.until.unwrap_or(Step::Gcode);
        let result = session.start(snapshot, until, bar.clone()).wait();
        bar.clear();
        let slicing = match result {
            Ok(slicing) => slicing,
            Err(Failure::Problems(problems)) => {
                // The reasons come last, where scripts look for them.
                let (errors, warnings): (Vec<_>, Vec<_>) = problems.iter().partition(|p| p.is_error());
                warnings.into_iter().for_each(|p| warn(&describe(p, &names)));
                for error in errors.iter().skip(1) {
                    eprintln!("{} {}", styled("error:", "1;31"), visible(&describe(error, &names)));
                }
                let text = errors.first().map(|p| describe(p, &names)).unwrap_or_default();
                let is_outside = problems.iter().any(|p| p.reason == Reason::OutsideBed);
                let error = anyhow!(Failure::Problems(problems));
                if is_outside && is_project {
                    let hint = "the project is arranged for its own printer: leave out --printer, or arrange it again \
                                in the app";
                    return Err(error.context(Hinted { error: anyhow!(text), hint: hint.into() }));
                }
                return Err(error.context(text));
            }
            Err(failure @ Failure::Memory(_)) => return Err(hinted(failure, guard::HINT)),
            Err(failure) => return Err(failure.into()),
        };
        slicing.problems.iter().for_each(|p| warn(&describe(p, &names)));
        slicing.warnings.iter().for_each(|w| warn(&describe_warning(w, &slicing, &names)));
        let file = match &slicing.print {
            Some(print) => {
                let path = args.output_dir.join(format!("plate_{number}.gcode"));
                let pictures = gcode_pictures(document, plate, &print.settings).unwrap_or_else(|error| {
                    warn(&format!("the file has no pictures: {error}"));
                    String::new()
                });
                let path = write(print, &pictures, &approval, &path)
                    .with_context(|| format!("cannot write {}", path.display()))?;
                if !as_json {
                    summarize(print, &path);
                }
                faults(print).iter().for_each(|fault| warn(fault));
                let package = args.package.then(|| pack(document, plate, print, &path)).transpose()?;
                if let Some(package) = package.as_ref().filter(|_| !as_json) {
                    println!("{}", package.display());
                }
                Some((path, package))
            }
            None => None,
        };
        plates.push(report(number, &slicing, &names, file));
    }
    let colors =
        colors.iter().map(|(color, slot)| json!({ "color": color.to_string(), "filament": slot + 1 }));
    let colors: Vec<Value> = colors.collect();
    let times = json!({ "load": loaded.as_secs_f64(), "total": started.elapsed().as_secs_f64() });
    if as_json {
        let presets = json!({
            "printer": chosen.setup.printer.preset.to_string(),
            "process": chosen.setup.process.preset.to_string(),
            "filaments": chosen.setup.filaments.iter().map(|one| one.preset.to_string()).collect::<Vec<_>>(),
        });
        let result = json!({ "presets": presets, "plates": plates, "colors": colors, "seconds": times });
        return print_json(&result);
    }
    eprintln!("done in {:.1} s", started.elapsed().as_secs_f64());
    Ok(())
}

/// Writes the package that belongs to a finished G-code file, next to it.
fn pack(document: &Document, plate: PlateId, print: &Print, gcode: &Path) -> Result<PathBuf> {
    let path = gcode.with_extension("gcode.3mf");
    let cannot = || format!("cannot write {}", path.display());
    let gcode = Box::new(File::open(gcode).with_context(cannot)?);
    let packed = PackedPlate { plate, print, gcode, pictures: None };
    save_package(document, vec![packed], &path, guard::monitor()).with_context(cannot)?;
    Ok(path)
}

/// Writes a file so that it is either complete or not there. Returns where it is, which scripts may change.
fn write(print: &Print, pictures: &str, approval: &Approval, path: &Path) -> Result<PathBuf> {
    let partial = path.with_extension("gcode.part");
    let mut out = BufWriter::with_capacity(1 << 20, File::create(&partial)?);
    print.write(pictures, &mut out)?;
    out.into_inner().map_err(|e| e.into_error())?;
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let destination = Destination::File(std::path::absolute(path)?.with_file_name(name));
    let destination = post_process(&partial, &print.settings, approval, destination);
    let destination = destination.inspect_err(|_| {
        let _ = std::fs::remove_file(&partial);
    })?;
    let path = match destination {
        Destination::File(path) => path,
        Destination::Host { .. } => path.to_owned(),
    };
    std::fs::rename(&partial, &path)?;
    Ok(path)
}

fn summarize(print: &Print, path: &Path) {
    let (weight, _) = print.statistics.weight_and_cost();
    println!(
        "{}: {} layers, {}, {weight:.2} g",
        path.display(),
        print.statistics.layers.len(),
        duration(print.estimate.normal.time)
    );
}

/// What is wrong with the finished G-code.
fn faults(print: &Print) -> Vec<String> {
    let conflict = print.conflict.iter();
    let conflict = conflict.map(|c| format!("objects print in the same place at a height of {:.2} mm", c.z));
    conflict.chain(print.statistics.warnings.iter().map(ToString::to_string)).collect()
}

fn now() -> Moment {
    let now = chrono::Local::now();
    Moment {
        year: now.year(),
        month: now.month(),
        day: now.day(),
        hour: now.hour(),
        minute: now.minute(),
        second: now.second(),
    }
}

/// What to slice.
pub struct Loaded {
    pub document: Document,
    pub chosen: Chosen,
    /// The colors of the models with the filament for each, counted from zero.
    pub colors: Vec<(Color, usize)>,
    /// The objects are where [`place`] thought best.
    pub is_arranged: bool,
    /// The objects are where a project has them.
    pub is_project: bool,
}

/// Reads models and settings, and puts models on plates, `room` mm further apart than seems necessary.
pub fn load(args: &Input, given: &Given, room: f64) -> Result<Loaded> {
    // Nothing is told again when objects only get more room.
    let is_first = room == 0.0;
    let mut files: Vec<Models> = Vec::new();
    for path in &args.models {
        match models::read(path, &args.reading)? {
            Model::Objects(read) => {
                if is_first {
                    models::tell(path, &read.scene.problems);
                }
                files.push(read);
            }
            // Somebody took the settings out to share just the models, so that they do not belong to a certain bed.
            Model::Project(project) if project.presets.is_none() && project.config.is_empty() => {
                if is_first {
                    settings::warn_about(&project.report, &path.display().to_string());
                    models::tell(path, &project.problems);
                }
                files.push((*project).into());
            }
            Model::Project(mut project) => {
                if args.models.len() > 1 {
                    let error = anyhow!(
                        "{} is a project, which cannot be sliced together with other models",
                        path.display()
                    );
                    return Err(hinted(error, "slice it on its own"));
                }
                if !args.position.is_empty() || !args.filament_ids.is_empty() {
                    bail!("--position and --filament-ids are for models, not for projects");
                }
                settings::warn_about(&project.report, &path.display().to_string());
                models::tell(path, &project.problems);
                let chosen = given.for_project(&mut project)?;
                let colors = Vec::new();
                return Ok(Loaded {
                    document: project.document,
                    chosen,
                    colors,
                    is_arranged: false,
                    is_project: true,
                });
            }
        }
    }
    let mut chosen = given.for_models(is_first)?;
    let filaments = chosen.setup.filaments.len();
    let (mut objects, colors) = if args.ignore_colors || !args.filament_ids.is_empty() {
        (colors::ignore(files), Vec::new())
    } else {
        let known: Vec<Color> = chosen
            .config
            .get_or_default(keys::PROJECT_FILAMENT_COLORS)
            .iter()
            .map(|color| Color::parse(color).unwrap_or(Color::rgb(255, 255, 255)))
            .collect();
        // Presets do not say which color is loaded. If nobody does, filaments get the colors of the models.
        let is_chosen =
            given.sets(keys::PROJECT_FILAMENT_COLORS) || known.windows(2).any(|pair| pair[0] != pair[1]);
        let filaments = if is_chosen { Filaments::Colored(&known) } else { Filaments::Any(filaments) };
        let found = colors::assign(files, filaments)?;
        if let Some(colors) = &found.chosen {
            chosen.recolor(colors)?;
        }
        if is_first {
            colors::tell(&found);
        }
        (found.objects, found.colors)
    };
    if !args.filament_ids.is_empty() {
        if args.filament_ids.len() != objects.len() {
            bail!("there are {} models, but {} filament ids", objects.len(), args.filament_ids.len());
        }
        for (object, id) in objects.iter_mut().zip(&args.filament_ids) {
            if *id == 0 || *id as usize > filaments {
                bail!("--filament-ids: there is no filament {id}, only {filaments} are given");
            }
            object.set_filament(*id as usize - 1);
        }
    }
    let wanted = objects.iter().flat_map(filaments_of).max().map_or(0, |last| last + 1);
    if wanted > filaments && is_first {
        warn(&format!(
            "the models are for {wanted} filaments, but there {}. Repeat --filament, or the first one prints the rest",
            if filaments == 1 { "is only one".to_owned() } else { format!("are only {filaments}") }
        ));
    }
    let mut document = Document::default();
    place::place(&mut document, objects, &chosen.config, &args.position, room)?;
    document.set_setup(chosen.setup.clone());
    Ok(Loaded { document, chosen, colors, is_arranged: args.position.is_empty(), is_project: false })
}

/// The slots of all filaments that an object asks for.
fn filaments_of(object: &Object) -> impl Iterator<Item = usize> {
    object.solids().flat_map(|part| {
        let painted = part.paint.color.states().filter(|state| *state > 0).map(|state| state as usize - 1);
        painted.chain([object.filament_of(part)])
    })
}

fn describe(problem: &Problem, names: &[Arc<str>]) -> String {
    if let (Some(later), &Reason::TooCloseInTurn { earlier, missing }) = (problem.object, &problem.reason)
        && later != earlier
        && let (Some(a), Some(b)) = (names.get(later), names.get(earlier))
    {
        let number = |name: &str, index| if a == b { format!("{name} ({})", index + 1) } else { name.into() };
        let (later, earlier) = (number(a, later), number(b, earlier));
        return format!(
            "{later} is too close to {earlier}, which is printed before it, so the toolhead may hit that one. \
             They need {missing:.1} mm more between them."
        );
    }
    let object = problem.object.and_then(|i| names.get(i)).map(|n| format!("{n}: ")).unwrap_or_default();
    let setting = problem.setting.map(|s| format!(" (setting `{s}`)")).unwrap_or_default();
    format!("{object}{}{setting}", problem.reason)
}

fn describe_warning(warning: &Warning, slicing: &Slicing, names: &[Arc<str>]) -> String {
    let name = |id: rslicer_print::ObjectId| {
        let source = slicing.plate.objects.get(id.index()).map(|o| o.source);
        source.and_then(|s| names.get(s)).map(|n| format!("{n}: ")).unwrap_or_default()
    };
    match warning {
        Warning::EmptyLayers { object, .. }
        | Warning::SupportRecommended { object, .. }
        | Warning::CompensationIgnored { object, .. }
        | Warning::SeamZone { object, .. } => format!("{}{warning}", name(*object)),
        _ => warning.to_string(),
    }
}

fn report(
    number: usize,
    slicing: &Slicing,
    names: &[Arc<str>],
    file: Option<(PathBuf, Option<PathBuf>)>,
) -> Value {
    let (gcode, package) = file.map_or((None, None), |(gcode, package)| (Some(gcode), package));
    let mut steps = serde_json::Map::new();
    for timing in &slicing.timings {
        let seconds = steps.entry(progress::name(timing.step)).or_insert(json!(0.0));
        *seconds = json!(seconds.as_f64().unwrap_or(0.0) + timing.time.as_secs_f64());
    }
    let warnings = slicing.warnings.iter().map(|w| describe_warning(w, slicing, names));
    json!({
        "plate": number,
        "problems": slicing.problems.iter().map(|p| describe(p, names)).collect::<Vec<_>>(),
        "warnings": warnings.chain(slicing.print.iter().flat_map(|p| faults(p))).collect::<Vec<_>>(),
        "step_seconds": steps,
        "file": gcode.map(|f| f.display().to_string()),
        "package": package.map(|f| f.display().to_string()),
        "print": slicing.print.as_ref().map(|p| p.statistics.json(&p.estimate, &p.labels, GENERATOR)),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use clap::Parser;
    use rslicer_config::{DynamicConfig, OptionId};
    use rslicer_formats::presets::Carried;
    use rslicer_formats::threemf::Export;
    use rslicer_geometry::glam::{DAffine3, DVec3};
    use rslicer_mesh::shapes;
    use rslicer_model::{Instance, Part};
    use rslicer_presets::{Installed, Kind, Libraries, PresetKey, PrinterInUse, Setup};

    use super::*;

    #[derive(Parser)]
    struct Command {
        #[command(flatten)]
        input: Input,
    }

    fn official() -> Libraries {
        let mut libraries = Libraries::new();
        libraries.insert(rslicer_library::official());
        libraries
    }

    fn key(id: &str) -> PresetKey {
        PresetKey { library: "rslicer".parse().unwrap(), id: id.parse().unwrap() }
    }

    /// Two copies of a cube off the bed, one of them twice as large.
    fn cubes() -> Document {
        let mut document = Document::default();
        let mut object = Object::new("Cube", [Part::new("Cube", shapes::cuboid(10.0, 10.0, 10.0))]);
        object.set_filament(2);
        let at = |x, scale| {
            let place = DAffine3::from_translation(DVec3::new(x, 500.0, 5.0 * scale));
            Instance::new(document.plates[0].id, place * DAffine3::from_scale(DVec3::splat(scale)))
        };
        object.instances.push(at(20.0, 1.0));
        object.instances.push(at(60.0, 2.0));
        document.append(object);
        document
    }

    fn save_and_load(document: &Document, settings: &DynamicConfig, args: &[&str]) -> Result<Loaded> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("project.3mf");
        let presets = Carried::of(document, &official(), &Default::default());
        let mut export = Export::new(document, Some(settings));
        export.presets = presets.as_ref();
        export.save(&path).unwrap();
        let args = ["test", path.to_str().unwrap()].into_iter().chain(args.iter().copied());
        let input = Command::parse_from(args).input;
        load(&input, &input.settings.read()?, 0.0)
    }

    const PRESETS: [&str; 6] =
        ["--printer", "bambu/p1s", "--process", "bambu/standard-0.20", "--filament", "bambu/pla-basic"];

    #[test]
    fn projects_without_settings_are_models() {
        let loaded = save_and_load(&cubes(), &DynamicConfig::new(), &PRESETS).unwrap();
        assert!(loaded.is_arranged && !loaded.is_project);
        // Both copies are there in their size, on the bed.
        let object = &loaded.document.objects[0];
        let mut sizes: Vec<f64> = object
            .instances
            .iter()
            .map(|copy| {
                let bounds = object.bounds(&copy.transform);
                assert!(bounds.min.min_element() > -1e-6 && bounds.max.max_element() < 256.0, "{bounds:?}");
                bounds.size().z.round()
            })
            .collect();
        sizes.sort_by(f64::total_cmp);
        assert_eq!(sizes, [10.0, 20.0]);
        assert!(save_and_load(&cubes(), &DynamicConfig::new(), &[]).is_err());
    }

    /// A project of ours keeps its presets and changes, apart from what the arguments replace.
    #[test]
    fn projects_have_their_own_presets() {
        let mut setup = Setup::new(key("bambu/p1s"), key("bambu/standard-0.20"), [key("bambu/pla-basic")]);
        setup.process.edits.set(keys::WALL_LOOPS, 5);
        setup.project.set(keys::SPARSE_INFILL_DENSITY, rslicer_config::Percent(33.0));
        let config = official().compose(&setup).unwrap().config;
        let mut document = cubes();
        document.set_setup(setup);
        let load = |args: &[&str]| save_and_load(&document, &config, args).unwrap();
        let walls = |loaded: &Loaded| {
            let config = &loaded.chosen.config;
            (config.get_or_default(keys::WALL_LOOPS), config.get_or_default(keys::SPARSE_INFILL_DENSITY).0)
        };

        let plain = load(&[]);
        assert!(plain.is_project);
        assert_eq!(walls(&plain), (5, 33.0));
        assert_eq!(walls(&load(&["--set", "wall.loops=7"])), (7, 33.0));
        let process = load(&["--process", "bambu/fine-0.12"]);
        assert_eq!((walls(&process).0 != 5, walls(&process).1 != 33.0), (true, true));
        let filaments = load(&["--filament", "bambu/pla-basic", "--filament", "bambu/petg-hf"]);
        assert_eq!((filaments.chosen.setup.filaments.len(), walls(&filaments)), (2, (5, 33.0)));

        // What another printer does not know is replaced, but not what is named.
        let voron = load(&["--printer", "voron/2.4-350", "--nozzle", "0.6"]);
        let setup = &voron.chosen.setup;
        assert_eq!(voron.chosen.config.get_or_default(keys::NOZZLE_DIAMETER).first(), Some(&0.6));
        assert!(!setup.process.preset.id.as_str().starts_with("bambu/"), "{:?}", setup.process.preset);
        let named = load(&["--printer", "voron/2.4-350", "--process", "bambu/standard-0.20"]);
        assert_eq!(named.chosen.setup.process.preset, key("bambu/standard-0.20"));
    }

    /// Every printer that we ship prints a small model in the middle of its bed, with one filament or with two. Belt printers
    /// are not supported, and have to say so.
    fn can_print(is_all: bool) {
        let libraries = official();
        let session = Session::new(Keep::Nothing);
        let (mut count, mut belts) = (0, 0);
        let mut failed = std::collections::BTreeMap::<String, Vec<String>>::new();
        let printers = libraries.all(Kind::Printer).filter(|one| !one.entry().is_abstract);
        for (number, found) in printers.enumerate() {
            let section = libraries.printer(found, &libraries.facts(&found.key(), None).unwrap()).unwrap();
            // The nozzle that a printer comes with, or all of them.
            let others = section.nozzles.iter().map(|nozzle| vec![*nozzle]).filter(|_| is_all);
            for (index, nozzle) in [Vec::new()].into_iter().filter(|_| !is_all).chain(others).enumerate() {
                // One and two filaments by turns.
                let colors = (number + index) % 2 + 1;
                let mut printer = PrinterInUse::from(found.key());
                printer.installed = Installed { nozzle: nozzle.clone(), ..Installed::default() };
                let what = format!("{} {nozzle:?}", found.key().id);
                let mut setup = match libraries.start(printer) {
                    Ok(setup) => setup,
                    Err(error) => {
                        failed.entry(error.to_string()).or_default().push(what);
                        continue;
                    }
                };
                while setup.filaments.len() < colors {
                    setup.filaments.push(setup.filaments[0].clone());
                }
                let mut config = Chosen::new(setup.clone(), libraries.clone(), Vec::new()).unwrap().config;
                // Looking for seams that nobody sees would take most of the time, and is the same for every printer.
                config.set_orca_text(OptionId::from_orca_name("seam_position").unwrap(), "back").unwrap();
                let is_belt = config.get_or_default(keys::BELT_ENABLED);
                let middle = rslicer_model::BuildVolume::of(&config).outline.bounds().center();
                let mut document = Document::default();
                for i in 0..colors {
                    let mut object =
                        Object::new("Cube", [Part::new("Cube", shapes::cuboid(10.0, 10.0, 1.0))]);
                    object.set_filament(i);
                    let at = middle.extend(0.0) + DVec3::new(30.0 * i as f64, 0.0, 0.0);
                    let at = Instance::new(document.plates[0].id, DAffine3::from_translation(at));
                    object.instances.push(at);
                    document.append(object);
                }
                let mut snapshot = Snapshot::of_plate(&document, document.plates[0].id, config);
                rslicer_engine::make_room_for_tower(&mut snapshot, TOWER_GAP);
                count += 1;
                match session.start(snapshot, Step::Gcode, Arc::new(())).wait() {
                    Err(Failure::Problems(found)) if is_belt && found[0].reason == Reason::BeltPrinter => {
                        belts += 1;
                    }
                    Ok(_) if !is_belt => {}
                    // Beads of 5 mm and more need a wider tower than the process of Ginger has, and we say how wide.
                    Err(failure)
                        if nozzle.first().is_some_and(|d| *d >= 5.0)
                            && failure.to_string().contains("mm wide is too narrow") => {}
                    result => {
                        let failure = result.err().map_or("is a belt printer".into(), |f| f.to_string());
                        failed.entry(failure).or_default().push(format!("{what} ({colors})"));
                    }
                }
            }
        }
        println!("{count} prints, {belts} for belt printers");
        assert!(count > 300 && failed.is_empty(), "{failed:#?}");
    }

    /// With the nozzle that each comes with, and one or two filaments by turns.
    #[test]
    fn shipped_printers_can_print() {
        can_print(false);
    }

    #[test]
    #[ignore = "slices for every printer with every nozzle, which takes 45 s"]
    fn shipped_printers_can_print_with_every_nozzle() {
        can_print(true);
    }

    /// Slices something small again and again with other settings. That may fail with a reason, but must neither crash nor
    /// take long, whatever a file says.
    struct Trials {
        plain: Snapshot,
        session: Session,
        count: usize,
        refused: usize,
        found: Vec<String>,
        times: Vec<(Duration, String)>,
    }

    impl Trials {
        const ENOUGH: Duration = Duration::from_secs(5);
        /// Commands. The model has some thousands.
        const BIG: usize = 1_000_000;

        fn new(extra: &[(&str, &str)]) -> Self {
            let libraries = official();
            let mut setup = libraries.start(key(PRESETS[1]).into()).unwrap();
            setup.filaments.push(setup.filaments[0].clone());
            let mut config = libraries.compose(&setup).unwrap().config;
            for (key, value) in extra {
                config.set_orca_text(OptionId::from_orca_name(key).unwrap(), value).unwrap();
            }
            let mut document = Document::default();
            for i in 0..2 {
                let mut top = Part::new("Top", shapes::cuboid(12.0, 12.0, 1.0));
                top.transform = DAffine3::from_translation(DVec3::new(0.0, 0.0, 2.0));
                let mut object = Object::new("Table", [Part::new("Leg", shapes::cuboid(4.0, 4.0, 2.0)), top]);
                object.set_filament(i);
                let at = DAffine3::from_translation(DVec3::new(100.0 + 40.0 * i as f64, 100.0, 0.0));
                object.instances.push(Instance::new(document.plates[0].id, at));
                document.append(object);
            }
            let mut plain = Snapshot::of_plate(&document, document.plates[0].id, config);
            rslicer_engine::make_room_for_tower(&mut plain, TOWER_GAP);
            let this = Self {
                plain,
                session: Session::new(Keep::Nothing),
                count: 0,
                refused: 0,
                found: Vec::new(),
                times: Vec::new(),
            };
            this.slice(this.plain.clone()).0.unwrap();
            this
        }

        fn slice(&self, snapshot: Snapshot) -> (Result<Slicing, Failure>, Duration) {
            let start = Instant::now();
            let job = self.session.start(snapshot, Step::Gcode, Arc::new(()));
            let mut is_late = false;
            loop {
                if let Some(result) = job.poll() {
                    return (result, start.elapsed());
                }
                if start.elapsed() > Self::ENOUGH && !std::mem::replace(&mut is_late, true) {
                    job.cancel();
                }
                assert!(start.elapsed() < 4 * Self::ENOUGH, "cannot be canceled");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        fn run(&mut self, settings: &[(OptionId, &str)]) {
            let mut snapshot = self.plain.clone();
            let config = Arc::make_mut(&mut snapshot.config);
            for (id, text) in settings {
                let length = config.value(*id).and_then(|value| value.list_len()).unwrap_or(1).max(1);
                config.set_text(*id, &vec![*text; length].join(",")).unwrap();
            }
            let name = settings.iter().map(|(id, text)| format!("{id} = {text}")).collect::<Vec<_>>();
            let name = name.join(", ");
            // Says what it was if this process is killed.
            eprintln!("{name}");
            self.count += 1;
            let (result, time) = self.slice(snapshot);
            let size =
                |s: &Slicing| s.print.as_ref().map_or(0, |p| p.layers.iter().map(|l| l.ops.len()).sum());
            let trouble = match &result {
                Err(failure @ (Failure::Crashed(_) | Failure::Canceled)) => Some(failure.to_string()),
                Err(_) => {
                    self.refused += 1;
                    None
                }
                Ok(slicing) if size(slicing) > Self::BIG => Some(format!("{} commands", size(slicing))),
                Ok(_) => None,
            };
            let slow = (time > Self::ENOUGH / 2).then(|| format!("{time:.1?}"));
            self.found.extend(trouble.into_iter().chain(slow).map(|what| format!("{name}: {what}")));
            self.times.push((time, name));
        }

        fn finish(mut self) {
            self.times.sort_unstable_by(|a, b| b.cmp(a));
            self.times.truncate(10);
            println!("the slowest: {:#?}", self.times);
            println!("{} runs, {} refused", self.count, self.refused);
            assert!(self.count > 1000 && self.found.is_empty(), "{:#?}", self.found);
        }
    }

    /// Numbers as texts that an option of a kind can have.
    fn texts(kind: rslicer_config::Kind, number: f64) -> Vec<String> {
        use rslicer_config::Kind;
        match kind {
            Kind::Int if number.fract() == 0.0 => vec![format!("{number:.0}")],
            Kind::Float => vec![number.to_string()],
            Kind::Percent => vec![format!("{number}%")],
            Kind::FloatOrPercent => vec![number.to_string(), format!("{number}%")],
            _ => Vec::new(),
        }
    }

    /// Sets every numeric option in turn to numbers that make no sense and to its own limits.
    fn try_numbers(extra: &[(&str, &str)]) {
        let mut trials = Trials::new(extra);
        for id in OptionId::all().filter(|id| id.def().scope != rslicer_config::Scope::None) {
            let def = id.def();
            let (low, high) = def.limits();
            let numbers = [low, high, 0.0, 1e-6, 0.01, 37.0, 1e9, -1e6];
            let texts: BTreeSet<String> = numbers.into_iter().flat_map(|n| texts(def.kind, n)).collect();
            for text in texts {
                trials.run(&[(id, &text)]);
            }
        }
        trials.finish();
    }

    /// Sizes that say how fine something is, and those that say how much of it there is. Work grows with their product.
    /// There are so many pairs that half of them fill a test.
    fn try_pairs(extra: &[(&str, &str)], is_second_half: bool) {
        const FINE: &str = "layer_height initial_layer_print_height line_width outer_wall_line_width inner_wall_line_width
            sparse_infill_line_width top_surface_line_width internal_solid_infill_line_width support_line_width
            initial_layer_line_width skin_infill_line_width skeleton_infill_line_width resolution
            fuzzy_skin_point_distance fuzzy_skin_scale ironing_spacing support_ironing_spacing
            support_base_pattern_spacing support_interface_spacing support_bottom_interface_spacing
            tree_support_branch_distance tree_support_branch_distance_organic tree_support_branch_diameter
            tree_support_branch_diameter_organic tree_support_tip_diameter interlocking_beam_width
            interlocking_beam_layer_count min_bead_width min_feature_size wall_transition_length prime_tower_width
            sparse_infill_density nozzle_diameter infill_combination_max_layer_height
            max_volumetric_extrusion_rate_slope_segment_length seam_slope_min_length wipe_tower_extra_spacing";
        const MUCH: &str = "wall_loops top_shell_layers top_shell_thickness bottom_shell_layers skirt_loops skirt_height
            skirt_distance min_skirt_length brim_width raft_layers raft_expansion raft_first_layer_expansion
            tree_support_brim_width support_expansion support_object_xy_distance prime_volume prime_tower_brim_width
            filament_prime_volume filament_minimal_purge_on_wipe_tower wipe_tower_rib_width
            wipe_tower_extra_rib_length wipe_tower_cone_angle elefant_foot_compensation
            elefant_foot_compensation_layers xy_contour_compensation xy_hole_compensation slice_closing_radius
            fuzzy_skin_thickness fuzzy_skin_ripples_per_layer fuzzy_skin_octaves interlocking_depth
            interlocking_boundary_avoidance fill_multiline sparse_infill_density tree_support_wall_count
            tree_support_branch_angle tree_support_branch_angle_organic tree_support_branch_diameter_angle
            support_interface_top_layers support_interface_bottom_layers wall_distribution_count infill_wall_overlap
            infill_lock_depth skin_infill_depth seam_slope_steps top_surface_expansion max_bridge_length
            mmu_segmented_region_max_width mmu_segmented_region_interlocking_depth flush_multiplier
            bridge_density top_surface_density nozzle_diameter layer_height";
        let ids = |keys: &str| -> Vec<OptionId> {
            let id = |key| OptionId::from_orca_name(key).unwrap_or_else(|| panic!("no option {key}"));
            keys.split_ascii_whitespace().map(id).collect()
        };
        let small = |id: OptionId| -> BTreeSet<String> {
            let low = id.def().limits().0;
            let numbers = [0.01, 0.05, 0.1, 1.0].into_iter().filter(|n| *n >= low);
            numbers.filter_map(|n| texts(id.def().kind, n).into_iter().next()).take(2).collect()
        };
        let large = |id: OptionId| -> BTreeSet<String> {
            let high = id.def().limits().1;
            let numbers = [high, (high / 10.0).ceil()].into_iter();
            numbers.filter_map(|n| texts(id.def().kind, n).into_iter().next()).collect()
        };
        let mut trials = Trials::new(extra);
        let (fine, much) = (ids(FINE), ids(MUCH));
        for (i, &much_id) in much.iter().enumerate().skip(is_second_half as usize).step_by(2) {
            let others = fine.iter().filter(|id| **id != much_id).map(|id| (*id, small(*id)));
            let others = others.chain(much[..i].iter().map(|id| (*id, large(*id))));
            for (id, texts) in others {
                for other in &texts {
                    for text in &large(much_id) {
                        trials.run(&[(much_id, text), (id, other)]);
                    }
                }
            }
        }
        trials.finish();
    }

    #[test]
    #[ignore = "slices some thousand times, which takes minutes"]
    fn no_number_is_too_much() {
        try_numbers(&[("enable_support", "1"), ("enable_prime_tower", "1")]);
    }

    #[test]
    #[ignore = "slices some thousand times, which takes minutes"]
    fn no_number_is_too_much_for_rare_features() {
        try_numbers(&[
            ("enable_support", "1"),
            ("support_type", "tree(auto)"),
            ("support_style", "organic"),
            ("wall_generator", "arachne"),
            ("wipe_tower_wall_type", "cone"),
            ("wipe_tower_type", "type2"),
            ("sparse_infill_pattern", "gyroid"),
            ("make_overhang_printable", "1"),
            ("raft_layers", "2"),
            ("ironing_type", "top"),
            ("fuzzy_skin", "external"),
            ("seam_slope_type", "all"),
            ("interlocking_beam", "1"),
            ("zaa_enabled", "1"),
            ("enable_arc_fitting", "enabled"),
            ("set_other_flow_ratios", "1"),
            ("small_perimeter_threshold", "5"),
        ]);
    }

    #[test]
    #[ignore = "slices some thousand times, which takes minutes"]
    fn no_number_is_too_much_for_skirts_and_patterns() {
        try_numbers(&[
            ("sparse_infill_pattern", "lightning"),
            ("draft_shield", "enabled"),
            ("skirt_type", "perobject"),
            ("skirt_loops", "2"),
            ("fuzzy_skin", "allwalls"),
            ("ironing_type", "solid"),
            ("seam_slope_type", "external"),
            ("brim_type", "outer_only"),
            ("enable_overhang_speed", "1"),
            ("detect_thin_wall", "1"),
        ]);
    }

    const COMMON: &[(&str, &str)] = &[
        ("enable_support", "1"),
        ("enable_prime_tower", "1"),
        ("interlocking_beam", "1"),
        ("fuzzy_skin", "external"),
        ("ironing_type", "top"),
        ("brim_type", "outer_only"),
        ("skirt_loops", "1"),
    ];
    const RARE: &[(&str, &str)] = &[
        ("enable_support", "1"),
        ("support_type", "tree(auto)"),
        ("support_style", "organic"),
        ("wall_generator", "arachne"),
        ("wipe_tower_wall_type", "rib"),
        ("sparse_infill_pattern", "lockedzag"),
        ("raft_layers", "2"),
        ("ironing_type", "solid"),
        ("fuzzy_skin", "allwalls"),
        ("seam_slope_type", "all"),
        ("interlocking_beam", "1"),
        ("enable_prime_tower", "1"),
        ("draft_shield", "enabled"),
    ];

    #[test]
    #[ignore = "slices some thousand times, which takes minutes"]
    fn no_pair_of_numbers_is_too_much() {
        try_pairs(COMMON, false);
    }

    #[test]
    #[ignore = "slices some thousand times, which takes minutes"]
    fn no_pair_of_the_other_numbers_is_too_much() {
        try_pairs(COMMON, true);
    }

    #[test]
    #[ignore = "slices some thousand times, which takes minutes"]
    fn no_pair_of_numbers_is_too_much_for_rare_features() {
        try_pairs(RARE, false);
    }

    #[test]
    #[ignore = "slices some thousand times, which takes minutes"]
    fn no_pair_of_the_other_numbers_is_too_much_for_rare_features() {
        try_pairs(RARE, true);
    }
}
