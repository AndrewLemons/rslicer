//! From a plate to its toolpaths, with the engine's session.

use std::sync::{Arc, TryLockError};
use std::time::Duration;

use chrono::{Datelike, Timelike};
use rslicer_config::{Step, keys};
use rslicer_engine::{Failure, Moment, Observer, Slicing, Snapshot};
use rslicer_gcode::Owner;
use rslicer_model::ObjectId;

use super::gcode::{Gcode, Source, Viewed};
use super::toolpath::Built;
use super::{
    Cancelled, Engine, EngineError, FilamentUse, JobCtx, Problem, ProblemKind, Severity, SliceRequest,
    Sliced, check, open, toolpath,
};

/// How often a waiting job looks whether it was cancelled.
const PATIENCE: Duration = Duration::from_millis(4);

struct Watcher(JobCtx);

impl Observer for Watcher {
    fn progress(&self, step: Step, total: f32) {
        // The rest is for turning the result into something to look at.
        self.0.progress(total * 0.95, title(step));
    }
}

/// What the slicer does one after the other, in the words that [`JobCtx::progress`] gets.
pub const STEPS: [(Step, &str); 8] = [
    (Step::Slice, "Cutting layers"),
    (Step::Walls, "Walls"),
    (Step::Shells, "Top and bottom"),
    (Step::Infill, "Infill"),
    (Step::Support, "Supports"),
    (Step::Tools, "Filaments"),
    (Step::SkirtBrim, "Skirt and brim"),
    (Step::Gcode, "G-code"),
];

/// The last thing: something to look at.
pub const PREVIEW: &str = "Preview";

fn title(step: Step) -> &'static str {
    STEPS.iter().find(|(known, _)| *known == step).map_or("", |(_, title)| title)
}

pub(super) fn slice(engine: &Engine, job: &SliceRequest, ctx: &JobCtx) -> Result<Sliced, EngineError> {
    // Plates take turns: each uses all cores by itself.
    let session = loop {
        ctx.check()?;
        match engine.session.try_lock() {
            Ok(session) => break session,
            Err(TryLockError::Poisoned(poisoned)) => break poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => std::thread::sleep(PATIENCE),
        }
    };
    let mut snapshot = snapshot(job);
    // Templates can ask for the names of presets, and printers of Bambu Lab want to know the spools.
    Arc::make_mut(&mut snapshot.config).apply(&open::described(&job.document, &job.presets).options);
    let objects = snapshot_objects(job);
    let handle = session.start(snapshot, Step::Gcode, Arc::new(Watcher(ctx.clone())));
    let outcome = loop {
        ctx.check()?;
        match handle.poll() {
            Some(outcome) => break outcome,
            None => std::thread::sleep(PATIENCE),
        }
    };
    let slicing = outcome.map_err(|failure| match failure {
        Failure::Cancelled => Cancelled.into(),
        Failure::Problems(problems) => {
            let error = problems.iter().find(|p| p.is_error());
            let text = error.map(|p| check::problem(job, &objects, p).text);
            EngineError::Other(text.unwrap_or_else(|| "This plate cannot be sliced.".into()))
        }
        Failure::Object { name, error, .. } => EngineError::Other(format!("“{name}”: {error}")),
        failure => EngineError::Other(failure.to_string()),
    })?;
    let Some(print) = slicing.print.clone() else {
        return Err(EngineError::Other("The slicer stopped before the G-code was done.".into()));
    };
    ctx.progress(0.95, PREVIEW);
    let problems = problems(job, &slicing, &objects);
    let shown = engine.guarded(ctx, |ctx| Ok(toolpath::build(&print.layers, &print.times, ctx)?));
    if matches!(shown, Err(EngineError::Memory(_))) {
        // What is kept would leave less for the next time.
        session.clear();
    }
    let Built { toolpath, parts, changing, changing_moves, infill } = shown?;
    Ok(Sliced {
        toolpath: Arc::new(toolpath),
        changing,
        changing_moves,
        infill,
        seconds: print.estimate.normal.time as f32,
        changes: print.estimate.changes.filament_changes + print.estimate.changes.extruder_changes,
        filaments: filaments(&print.statistics),
        problems,
        softened: softened(&print.statistics),
        gcode: Arc::new(Gcode::new(Source::Print(print), parts)),
    })
}

/// Shows a file as if it had just been sliced.
pub(super) fn view(file: Viewed, ctx: &JobCtx) -> Result<Sliced, EngineError> {
    let Built { toolpath, parts, changing, changing_moves, infill } =
        toolpath::build(&file.file.layers, &file.times, ctx)?;
    if toolpath.is_empty() {
        return Err(EngineError::Other("There are no moves in this file.".into()));
    }
    Ok(Sliced {
        toolpath: Arc::new(toolpath),
        changing,
        changing_moves,
        infill,
        seconds: file.estimate.normal.time as f32,
        changes: file.estimate.changes.filament_changes + file.estimate.changes.extruder_changes,
        filaments: filaments(&file.statistics),
        problems: Vec::new(),
        softened: softened(&file.statistics),
        gcode: Arc::new(Gcode::new(Source::File(Box::new(file)), parts)),
    })
}

fn softened(statistics: &rslicer_gcode::Statistics) -> Vec<usize> {
    let slots = statistics.warnings.iter().filter_map(|warning| match warning {
        rslicer_gcode::Warning::BedTooHot { filaments } => Some(filaments),
        _ => None,
    });
    slots.flatten().map(|slot| usize::from(*slot)).collect()
}

fn filaments(statistics: &rslicer_gcode::Statistics) -> Vec<FilamentUse> {
    let of = |(slot, used): (usize, &rslicer_gcode::FilamentUse)| {
        let total = used.total();
        FilamentUse {
            slot,
            grams: used.weight(total) as f32,
            meters: (used.length(total) / 1000.0) as f32,
            cost: used.cost(total) as f32,
            wasted_grams: used.weight(used.tower + used.flush) as f32,
        }
    };
    statistics.filaments.iter().enumerate().filter(|(_, used)| used.total() > 0.0).map(of).collect()
}

/// Filaments that ask for a nozzle this hard, in HRC, wear out one of brass. Many presets of plain filaments ask for 3, just
/// above brass, which is meant for no nozzle in particular.
const ABRASIVE: f64 = 10.0;

/// Between the prime tower and objects, in mm: room for brims.
const TOWER_GAP: f64 = 5.0;

pub(super) fn snapshot(job: &SliceRequest) -> Snapshot {
    let mut snapshot = Snapshot::of_plate(&job.document, job.plate, (*job.config).clone());
    let now = chrono::Local::now();
    snapshot.about.created = Moment {
        year: now.year(),
        month: now.month(),
        day: now.day(),
        hour: now.hour(),
        minute: now.minute(),
        second: now.second(),
    };
    // Nobody has chosen a place for the tower yet.
    if job.document.plate(job.plate).is_some_and(|plate| plate.tower.is_none()) {
        rslicer_engine::make_room_for_tower(&mut snapshot, TOWER_GAP);
    }
    snapshot
}

/// The document's objects behind those of [`Snapshot::of_plate`], which has one for each run of copies.
pub(super) fn snapshot_objects(job: &SliceRequest) -> Vec<ObjectId> {
    let copies = job.document.on_plate(job.plate).filter(|(_, copy)| copy.printable);
    let mut ids: Vec<ObjectId> = copies.map(|(object, _)| object.id).collect();
    ids.dedup();
    ids
}

/// What came up while slicing.
fn problems(job: &SliceRequest, slicing: &Slicing, objects: &[ObjectId]) -> Vec<Problem> {
    let document = &job.document;
    let name = |id: ObjectId| document.object(id).map(|o| o.name.as_str()).unwrap_or_default();
    let mut problems: Vec<Problem> = Vec::new();
    for warning in &slicing.warnings {
        let source = warning.object().and_then(|id| slicing.plate.objects.get(id.index()));
        let object = source.and_then(|o| objects.get(o.source)).copied();
        let severity = match warning.severity() {
            rslicer_print::Severity::Notice => Severity::Note,
            rslicer_print::Severity::Critical => Severity::Warning,
        };
        let is_support = matches!(warning, rslicer_print::Warning::SupportRecommended { .. });
        if is_support && job.is_trial() {
            continue;
        }
        let text = match object.map(name) {
            Some(name) if is_support => format!("“{name}” {}", check::NEEDS_SUPPORTS),
            name => check::about(name, &warning.to_string()),
        };
        // Several copies of an object are one problem.
        if problems.iter().any(|p| p.text == text && p.object == object) {
            continue;
        }
        problems.push(Problem {
            kind: if is_support { ProblemKind::Overhang } else { ProblemKind::Other },
            severity: if is_support { Severity::Warning } else { severity },
            text,
            object,
            setting: is_support.then_some(keys::SUPPORT_ENABLED.id),
            fix: is_support.then_some(super::Fix::TurnOn(keys::SUPPORT_ENABLED.id)),
            is_passable: false,
        });
    }
    let Some(print) = &slicing.print else { return problems };
    let plain = |severity, text| Problem {
        kind: ProblemKind::Other,
        severity,
        text,
        object: None,
        setting: None,
        fix: None,
        is_passable: false,
    };
    if let Some(conflict) = &print.conflict {
        let owner = |owner: Owner| match owner {
            Owner::PrimeTower => "the prime tower".to_owned(),
            Owner::Object(label) => match print.labels.iter().find(|l| l.number == label) {
                Some(label) => format!("“{}”", label.name),
                None => "an object".to_owned(),
            },
        };
        let [a, b] = conflict.owners.map(owner);
        let text = format!("{a} and {b} print in the same place at a height of {:.2} mm.", conflict.z);
        problems.push(plain(Severity::Warning, crate::state::workspace::sentence(text)));
    }
    let filaments = |slots: &[u16]| {
        let mut names: Vec<String> =
            slots.iter().map(|slot| job.presets.filament_name(usize::from(*slot))).collect();
        names.dedup();
        names.join(", ")
    };
    for warning in &print.statistics.warnings {
        let (text, setting) = match warning {
            // See `Sliced::softened`.
            rslicer_gcode::Warning::BedTooHot { .. } => continue,
            rslicer_gcode::Warning::NozzleTooSoft { filaments: slots } => {
                let hardness = |slot: u16| job.filament(slot.into(), keys::MATERIAL_MIN_NOZZLE_HARDNESS.id);
                let abrasive: Vec<u16> =
                    slots.iter().copied().filter(|slot| hardness(*slot) >= ABRASIVE).collect();
                if abrasive.is_empty() {
                    continue;
                }
                let verb = if abrasive.len() == 1 { "wears" } else { "wear" };
                (
                    format!("{} {verb} out the nozzle. Use one of hardened steel.", filaments(&abrasive)),
                    Some(keys::NOZZLE_MATERIAL.id),
                )
            }
            rslicer_gcode::Warning::Collision { extruder, z } => (
                format!(
                    "Extruder {} moves through an excluded volume at a height of {z:.2} mm, so the toolhead may hit something.",
                    extruder + 1
                ),
                None,
            ),
            rslicer_gcode::Warning::TooHeavy { weight, limit } => (
                format!(
                    "The print weighs {weight:.0} g, but the plate carries {limit:.0} g at most. Print fewer objects at once."
                ),
                None,
            ),
        };
        problems.push(Problem { setting, ..plain(Severity::Warning, text) });
    }
    problems
}
