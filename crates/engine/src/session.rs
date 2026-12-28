//! Runs the steps for a whole plate on a thread of its own, and only those that something changed for.

mod cache;
mod progress;

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use rslicer_config::enums::InfillPattern;
use rslicer_config::{RegionConfig, Step, Steps};
use rslicer_fill::Model;
use rslicer_gcode::{Section, height_shift};
use rslicer_mesh::Mesh;
use rslicer_plan::seam::Visibility;
use rslicer_plan::tools::ToolPlan;
use rslicer_plan::tower::Tower;
use rslicer_print::{
    CancelToken, Job, Layered, ObjectContext, ObjectId, ObjectLayers, SliceError, Toolpaths, Warning,
};
use rslicer_support::SupportInput;

use crate::memory::{Budget, OutOfMemory, Watch, release};
use crate::outside::find_outside;
use crate::plate::{Plate, PrintObject};
use crate::print::{Finished, Print, make_adhesion, plan_tools, plan_tower, sequence_input};
use crate::problem::{Problem, Reason};
use crate::room::check_room;
use crate::seams::find_visibility;
use crate::slice::{self, Sliced};
use crate::snapshot::Snapshot;
use crate::validate::{check, low_first_layer};
use cache::{Made, steps_to_run};
use progress::Tracker;

/// Hears what happens while slicing. Called from worker threads, so return quickly.
pub trait Observer: Send + Sync {
    /// `total` is the part of the whole job that is done, from 0 to 1. It never goes down.
    fn progress(&self, step: Step, total: f32) {
        let _ = (step, total);
    }

    /// Something that came up while slicing. Those found again in results that were kept are reported again.
    fn warning(&self, warning: &Warning) {
        let _ = warning;
    }

    /// A step is done with an object. Its results are in `layers`, with those of earlier steps that are still there.
    fn output(&self, object: &ObjectContext, step: Step, layers: &ObjectLayers) {
        let _ = (object, step, layers);
    }
}

impl Observer for () {}

/// What to do with results that no later step needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Free them at once, which needs the least memory.
    Nothing,
    /// Keep all results of the latest plate, so that slicing after a change only redoes what the change affects.
    Latest,
}

/// Slices versions of a plate, one after the other.
#[derive(Debug)]
pub struct Session {
    keep: Keep,
    /// `None` to ask the system before each job.
    budget: Option<Budget>,
    /// The results of the last job. A job holds the lock while it runs, so the next one waits for it to give up.
    made: Arc<Mutex<Vec<Made>>>,
    running: Mutex<CancelToken>,
}

/// A job. Dropping it cancels the job.
#[derive(Debug)]
pub struct Handle {
    cancel: CancelToken,
    outcome: Receiver<Result<Slicing, Failure>>,
}

/// A plate that is sliced as far as was asked for.
#[derive(Clone, Debug)]
pub struct Slicing {
    pub plate: Arc<Plate>,
    /// By [`ObjectId`].
    pub objects: Vec<SlicedObject>,
    /// What the user should look at in the settings and the arrangement.
    pub problems: Vec<Problem>,
    /// Which filament prints what, if the job went that far.
    pub tools: Option<Arc<ToolPlan>>,
    /// The prime tower, if the job went that far and there is one.
    pub tower: Option<Arc<Tower>>,
    /// The finished print, if the job went that far.
    pub print: Option<Arc<Print>>,
    /// What came up while slicing.
    pub warnings: Vec<Warning>,
    /// The steps that ran and how long they took. Steps of different objects run at the same time.
    pub timings: Vec<Timing>,
}

#[derive(Clone, Debug)]
pub struct SlicedObject {
    pub context: ObjectContext,
    pub layers: ObjectLayers,
    pub(crate) visibility: Option<Arc<Visibility>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    /// `None` for steps for the whole plate.
    pub object: Option<ObjectId>,
    pub step: Step,
    pub time: Duration,
}

/// Why there is no result.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Failure {
    #[error("canceled")]
    Canceled,
    /// Settings or objects that cannot be printed. At least one is an error.
    #[error("{}", first_error(.0))]
    Problems(Vec<Problem>),
    #[error("{}: {error}", .name)]
    Object { object: usize, name: Arc<str>, error: SliceError },
    /// A step for the whole plate.
    #[error("{0}")]
    Plate(SliceError),
    /// The job was stopped, and what it had made is gone.
    #[error("{0} Fewer copies, thicker layers or a simpler model need less.")]
    Memory(OutOfMemory),
    /// A bug in the engine.
    #[error("the slicing engine crashed: {0}")]
    Crashed(String),
}

impl From<SliceError> for Failure {
    fn from(error: SliceError) -> Self {
        match error {
            SliceError::Canceled => Self::Canceled,
            error => Self::Plate(error),
        }
    }
}

fn first_error(problems: &[Problem]) -> String {
    problems.iter().find(|p| p.is_error()).map(|p| p.reason.to_string()).unwrap_or_default()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    pub fn new(keep: Keep) -> Self {
        Self { keep, budget: None, made: Arc::default(), running: Mutex::default() }
    }

    /// Lets jobs use a certain amount of memory instead of a share of what the computer has.
    pub fn with_budget(self, budget: Budget) -> Self {
        Self { budget: Some(budget), ..self }
    }

    /// Slices a plate up to and including a step. Returns at once, and cancels the session's previous job.
    pub fn start(&self, snapshot: Snapshot, until: Step, observer: Arc<dyn Observer>) -> Handle {
        let cancel = CancelToken::default();
        std::mem::replace(&mut *lock(&self.running), cancel.clone()).cancel();
        let (sender, outcome) = channel();
        let (made, keep, token) = (self.made.clone(), self.keep, cancel.clone());
        let budget = self.budget;
        let run = move || {
            let mut made = lock(&made);
            let old = std::mem::take(&mut *made);
            let stop = token.clone();
            let watch = Watch::new(budget.unwrap_or_else(Budget::of_machine), move || stop.cancel());
            let run = Run { keep, until, cancel: token, observer, watch, needs: AtomicU64::new(0) };
            let result = catch_unwind(AssertUnwindSafe(|| run.plate(&snapshot, old, &mut made)));
            let mut result = result.unwrap_or_else(|panic| {
                made.clear();
                Err(Failure::Crashed(panic_text(&*panic)))
            });
            if let (Err(Failure::Canceled), Some(reason)) = (&result, run.watch.exceeded()) {
                // Kept results would leave less for the next job.
                made.clear();
                release();
                result = Err(Failure::Memory(reason));
            }
            drop(made);
            // Nobody may be waiting any more.
            let _ = sender.send(result);
        };
        if let Err(error) = std::thread::Builder::new().name("slicing".into()).spawn(run) {
            // The sender is gone with the closure, so `wait` reports it.
            tracing::error!(%error, "no thread for slicing");
        }
        Handle { cancel, outcome }
    }

    /// Frees all results that are kept. Waits for a running job to give up.
    pub fn clear(&self) {
        lock(&self.running).cancel();
        lock(&self.made).clear();
    }
}

fn panic_text(panic: &(dyn Any + Send)) -> String {
    let text = panic.downcast_ref::<&str>().map(|s| s.to_string());
    text.or_else(|| panic.downcast_ref::<String>().cloned()).unwrap_or_else(|| "unknown reason".into())
}

impl Handle {
    /// Asks the job to stop, which takes some ten milliseconds.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// The outcome, once there is one. It is given out only once.
    pub fn poll(&self) -> Option<Result<Slicing, Failure>> {
        self.outcome.try_recv().ok()
    }

    /// Waits for the outcome.
    pub fn wait(self) -> Result<Slicing, Failure> {
        self.outcome.recv().unwrap_or_else(|_| Err(Failure::Crashed("the job did not start".into())))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Whether the first layer is too low on the kind of plate that is used. Bambu Lab's printers know where the bed is, and
/// their G-code lowers all heights a little for textured plates. With the offsets of others, people correct where their
/// printers believe the bed to be.
fn low_on_plate(plate: &Plate, print: &Print) -> Option<Problem> {
    let start = print.layers.iter().filter(|layer| layer.section == Section::Start);
    let start: String = start.map(|layer| &*layer.text).collect();
    let shift = height_shift(&start, print.config.gcode.flavor);
    // Without it, the check before slicing has seen everything.
    low_first_layer(&plate.config, shift).filter(|_| plate.is_bambu && shift != 0.0)
}

/// Steps that are done for each object by itself.
const OBJECT_STEPS: [Step; 5] = [Step::Slice, Step::Walls, Step::Shells, Step::Infill, Step::Support];

/// What the steps for the whole plate make.
struct Whole {
    tools: Arc<ToolPlan>,
    tower: Option<Arc<Tower>>,
    notes: Vec<Problem>,
    print: Option<Arc<Print>>,
}

struct Run {
    keep: Keep,
    until: Step,
    cancel: CancelToken,
    observer: Arc<dyn Observer>,
    watch: Watch,
    /// Bytes that the objects cut so far are going to need.
    needs: AtomicU64,
}

impl Run {
    /// `made` gets everything that was finished, also if the job as a whole was not.
    fn plate(
        &self,
        snapshot: &Snapshot,
        mut old: Vec<Made>,
        made: &mut Vec<Made>,
    ) -> Result<Slicing, Failure> {
        let _span = tracing::info_span!("slicing", until = ?self.until).entered();
        let checked = check(snapshot);
        let (plate, mut problems) = match checked {
            Ok((plate, problems)) if !problems.iter().any(Problem::is_error) => (Arc::new(plate), problems),
            Ok((_, problems)) | Err(problems) => {
                // Nothing was wrong with the results so far.
                *made = old;
                return Err(Failure::Problems(problems));
            }
        };
        let wanted: Vec<Step> = Step::ALL.into_iter().filter(|s| *s <= self.until).collect();
        let plate_steps: Steps = wanted.iter().copied().filter(|s| !OBJECT_STEPS.contains(s)).collect();
        let object_steps: Steps = OBJECT_STEPS.into_iter().filter(|s| wanted.contains(s)).collect();

        // Equal objects share all results.
        let mut leaders: Vec<usize> = Vec::new();
        let leader_of: Vec<usize> = plate
            .objects
            .iter()
            .enumerate()
            .map(|(i, object)| {
                let twin = leaders.iter().position(|l| plate.objects[*l].is_twin(object, &plate.print));
                twin.unwrap_or_else(|| {
                    leaders.push(i);
                    leaders.len() - 1
                })
            })
            .collect();
        let mut work: Vec<(Made, &PrintObject)> = Vec::with_capacity(leaders.len());
        for object in leaders.iter().map(|i| &plate.objects[*i]) {
            let candidates = old.iter().enumerate().map(|(i, made)| (steps_to_run(made, &plate, object), i));
            let best = candidates.min_by_key(|(steps, i)| (steps.iter().count(), *i));
            let made = match best {
                Some((steps, i)) if !steps.contains(Step::Slice) => {
                    old.remove(i).updated(steps, &plate, object)
                }
                _ => Made::new(&plate, object),
            };
            work.push((made, object));
        }
        // Whatever fits nothing any more.
        drop(old);

        let tracker = Arc::new(Tracker::new(
            self.observer.clone(),
            work.iter()
                .map(|(made, o)| (Some(o.id), object_steps.without(made.done), o.plan.len()))
                .chain([(None, plate_steps, plate.objects.iter().map(|o| o.plan.len()).sum())]),
        ));
        let results: Vec<(Made, Result<(), SliceError>, Vec<Timing>)> = work
            .into_par_iter()
            .with_max_len(1)
            .map(|(mut made, object)| {
                for (_, warning) in &made.warnings {
                    self.observer.warning(warning);
                }
                let mut timings = Vec::new();
                let has_visibility = made.visibility.is_some();
                let mut run = |steps| self.object(&mut made, &plate, object, steps, &tracker, &mut timings);
                let sliced = run(Steps::of(&[Step::Slice]));
                // Seams need to know what can be seen of the object, and that takes long on one thread. It also copies the
                // mesh, but not beside the slicing, which needs the most memory of all steps for a large one.
                let looks = self.until == Step::Gcode && !has_visibility && sliced.is_ok();
                let job = Job::new(self.cancel.clone(), Arc::new(()));
                let (result, visibility) = rayon::join(
                    || sliced.and_then(|()| run(object_steps)),
                    || looks.then(|| find_visibility(&job, object).ok()).flatten(),
                );
                // An error comes up again where seams are placed.
                made.visibility = visibility.map(Arc::new).or(made.visibility);
                (made, result, timings)
            })
            .collect();

        let mut timings = Vec::new();
        let mut failure = None;
        for ((result_of, result, times), leader) in results.into_iter().zip(&leaders) {
            timings.extend(times);
            made.push(result_of);
            let Err(error) = result else { continue };
            let object = &plate.objects[*leader];
            failure.get_or_insert(match error {
                SliceError::Canceled => Failure::Canceled,
                error => Failure::Object { object: object.source, name: object.object.name.clone(), error },
            });
        }
        if let Some(failure) = failure {
            return Err(failure);
        }
        let mut objects = Vec::with_capacity(plate.objects.len());
        let mut warnings = Vec::new();
        for (object, leader) in plate.objects.iter().zip(leader_of) {
            let made = &made[leader];
            let Some(context) = &made.context else { continue };
            let context = ObjectContext { id: object.id, ..context.clone() };
            warnings.extend(made.warnings.iter().map(|(_, w)| of_object(w, object.id)));
            objects.push(SlicedObject {
                context,
                layers: made.layers.clone(),
                visibility: made.visibility.clone(),
            });
        }
        if self.keep == Keep::Nothing {
            made.clear();
        }
        let (mut tools, mut tower, mut print) = (None, None, None);
        if !plate_steps.is_empty() {
            // The place of the tower was only guessed.
            problems.retain(|p| {
                !matches!(
                    p.reason,
                    Reason::TowerOffBed | Reason::TowerInExcludedArea | Reason::TowerOverlap(_)
                )
            });
            let result = self.whole(snapshot, &plate, &mut objects, &tracker, &mut timings, &mut warnings);
            let whole = match result {
                Err(Failure::Problems(mut found)) => {
                    found.append(&mut problems);
                    return Err(Failure::Problems(found));
                }
                result => result?,
            };
            problems.extend(whole.notes);
            (tools, tower, print) = (Some(whole.tools), whole.tower, whole.print);
        }
        Ok(Slicing { plate, objects, problems, tools, tower, print, warnings, timings })
    }

    /// Runs the steps for the whole plate.
    fn whole(
        &self,
        snapshot: &Snapshot,
        plate: &Plate,
        objects: &mut [SlicedObject],
        tracker: &Arc<Tracker>,
        timings: &mut Vec<Timing>,
        warnings: &mut Vec<Warning>,
    ) -> Result<Whole, Failure> {
        let mut run = |step: Step, work: &mut dyn FnMut(&Job) -> Result<(), Failure>| {
            let listener = Arc::new(tracker.of(None, step));
            let job = Job::new(self.cancel.clone(), listener.clone());
            job.check()?;
            let started = Instant::now();
            work(&job)?;
            timings.push(Timing { object: None, step, time: started.elapsed() });
            warnings.extend(listener.finish());
            Ok::<_, Failure>(())
        };
        let mut finished = Vec::with_capacity(objects.len());
        for object in objects.iter_mut() {
            let (layers, visibility) = match self.keep {
                Keep::Nothing => (std::mem::take(&mut object.layers), object.visibility.take()),
                Keep::Latest => (object.layers.clone(), object.visibility.clone()),
            };
            finished.push(Finished { context: Arc::new(object.context.clone()), layers, visibility });
        }

        let (mut planned, mut remapped) = (None, None);
        run(Step::Tools, &mut |_| {
            let tools = plan_tools(snapshot, plate, &finished)?;
            remapped = plate.remapped(snapshot, tools.filament_map());
            if let Some(Plate { print, tools, .. }) = &remapped {
                for object in &mut finished {
                    let context = Arc::make_mut(&mut object.context);
                    (context.print, context.tools) = (print.clone(), tools.clone());
                }
            }
            let plate = remapped.as_ref().unwrap_or(plate);
            let (tower, notes) = plan_tower(snapshot, plate, &finished, &tools)?;
            let (tools, tower) = (Arc::new(tools), tower.map(Arc::new));
            planned = Some(Whole { tools, tower, notes, print: None });
            Ok(())
        })?;
        let plate = remapped.as_ref().unwrap_or(plate);
        let mut whole = planned.unwrap_or_else(|| unreachable!("the step has just made it"));
        if self.until < Step::SkirtBrim {
            return Ok(whole);
        }
        let mut adhesion = None;
        run(Step::SkirtBrim, &mut |job| {
            let made = make_adhesion(job, plate, &finished, whole.tower.as_deref())?;
            let problems = check_room(plate, &finished, &made);
            if !problems.is_empty() {
                return Err(Failure::Problems(problems));
            }
            adhesion = Some(made);
            Ok(())
        })?;
        if self.until < Step::Gcode {
            return Ok(whole);
        }
        if self.keep == Keep::Nothing {
            let done = Step::Slice.affected().without(Step::Gcode.affected());
            finished.iter_mut().for_each(|object| object.layers.release(done));
        }
        run(Step::Gcode, &mut |job| {
            let input = sequence_input(
                job,
                snapshot,
                plate,
                (whole.tools.clone(), whole.tower.clone()),
                std::mem::take(&mut finished),
                adhesion.take().unwrap_or_default(),
            )?;
            let print = Print::new(job, snapshot, plate, input)?;
            // Without a result there is nothing that somebody could print by mistake.
            if let Some(problem) = find_outside(plate, &print.layers) {
                return Err(Failure::Problems(vec![problem]));
            }
            let low = low_on_plate(plate, &print);
            if low.as_ref().is_some_and(Problem::is_error) {
                return Err(Failure::Problems(low.into_iter().collect()));
            }
            whole.notes.extend(low);
            whole.print = Some(Arc::new(print));
            Ok(())
        })?;
        Ok(whole)
    }

    /// Runs the steps that `made` lacks.
    fn object(
        &self,
        made: &mut Made,
        plate: &Plate,
        object: &PrintObject,
        steps: Steps,
        tracker: &Arc<Tracker>,
        timings: &mut Vec<Timing>,
    ) -> Result<(), SliceError> {
        for step in steps.without(made.done).iter() {
            let listener = Arc::new(tracker.of(Some(object.id), step));
            let job = Job::new(self.cancel.clone(), listener.clone());
            job.check()?;
            let started = Instant::now();
            self.step(&job, step, made, plate, object)?;
            timings.push(Timing { object: Some(object.id), step, time: started.elapsed() });
            made.warnings.extend(listener.finish().into_iter().map(|w| (step, w)));
            made.done |= Steps::of(&[step]);
            if let Some(context) = &made.context {
                self.observer.output(context, step, &made.layers);
            }
            if self.keep == Keep::Nothing {
                made.layers.release(made.done);
                if made.done.contains(Step::Infill) {
                    made.guides = None;
                }
            }
        }
        Ok(())
    }

    fn step(
        &self,
        job: &Job,
        step: Step,
        made: &mut Made,
        plate: &Plate,
        object: &PrintObject,
    ) -> Result<(), SliceError> {
        if step == Step::Slice {
            // Said twice, first as a guess from some of the layers.
            let known = AtomicU64::new(0);
            let foresee = |bytes: u64| {
                tracing::debug!(bytes, "needed at least");
                let more = bytes.saturating_sub(known.fetch_max(bytes, Ordering::Relaxed));
                self.watch.foresee(self.needs.fetch_add(more, Ordering::Relaxed) + more);
                if self.watch.exceeded().is_some() {
                    self.cancel.cancel();
                }
            };
            let whole = self.until == Step::Gcode;
            let foresee: &(dyn Fn(u64) + Sync) = if whole { &foresee } else { &|_| () };
            let Sliced { context, islands, outlines } = slice::slice(job, plate, object, foresee)?;
            made.layers.plan = Some(context.plan.clone());
            made.layers.islands = Some(Arc::new(islands));
            made.layers.outlines = Some(Arc::new(outlines));
            made.context = Some(context);
            return Ok(());
        }
        let layers = &mut made.layers;
        let missing =
            || SliceError::Step { step, layer: None, reason: "an earlier result is missing".into() };
        let context = made.context.as_ref().ok_or_else(missing)?;
        let islands = layers.islands.as_deref().ok_or_else(missing)?;
        match step {
            Step::Walls => {
                let outlines = layers.outlines.as_deref().ok_or_else(missing)?;
                let (walls, areas, hazards) =
                    rslicer_walls::walls(job, context, islands, outlines, object.rotation())?;
                let walls = contoured(job, step, context, object, walls)?;
                layers.walls = Some(Arc::new(walls));
                layers.wall_areas = Some(Arc::new(areas));
                layers.hazards = Some(Arc::new(hazards));
                Ok(())
            }
            Step::Shells => {
                let outlines = layers.outlines.as_deref().ok_or_else(missing)?;
                let areas = layers.wall_areas.as_deref().ok_or_else(missing)?;
                let mesh = infill_guide(object, step)?;
                let model = Model { rotation: object.rotation(), mesh: mesh.as_ref().map(Mesh::view) };
                let shells = rslicer_fill::shells(job, context, islands, outlines, areas, &model)?;
                layers.exposed = Some(Arc::new(shells.exposed));
                layers.fill_surfaces = Some(Arc::new(shells.fill));
                made.guides = Some(Arc::new(shells.guides));
                Ok(())
            }
            Step::Infill => {
                let exposed = layers.exposed.as_deref().ok_or_else(missing)?;
                let surfaces = layers.fill_surfaces.as_deref().ok_or_else(missing)?;
                let areas = layers.wall_areas.as_deref().ok_or_else(missing)?;
                let guides = made.guides.as_deref().ok_or_else(missing)?;
                let model = Model { rotation: object.rotation(), mesh: None };
                let fills =
                    rslicer_fill::infill(job, context, islands, exposed, surfaces, areas, guides, &model)?;
                let fills = contoured(job, step, context, object, fills)?;
                layers.fills = Some(Arc::new(fills));
                Ok(())
            }
            Step::Support => {
                let outlines = layers.outlines.as_deref().ok_or_else(missing)?;
                let marks = slice::support_marks(job, context, object)?;
                let room = object.room_for_branches(&plate.print);
                let input = SupportInput {
                    islands,
                    outlines,
                    enforcers: &marks.enforcers,
                    blockers: &marks.blockers,
                    enforced_points: &marks.enforced_points,
                    bed: room.as_ref(),
                };
                layers.support = Some(Arc::new(rslicer_support::support(job, context, &input)?));
                Ok(())
            }
            _ => unreachable!("this step is for the whole plate"),
        }
    }
}

/// The model, if an infill pattern follows its surface.
fn infill_guide(object: &PrintObject, step: Step) -> Result<Option<Mesh>, SliceError> {
    let follows = |region: &Arc<RegionConfig>| {
        matches!(region.sparse_infill.pattern, InfillPattern::AdaptiveCubic | InfillPattern::SupportCubic)
    };
    if !object.region_configs().iter().any(follows) {
        return Ok(None);
    }
    solid_mesh(object, step).map(Some)
}

fn solid_mesh(object: &PrintObject, step: Step) -> Result<Mesh, SliceError> {
    let mesh = object.solid_mesh();
    mesh.map_err(|error| SliceError::Step { step, layer: None, reason: error.to_string() })
}

/// Moves lines to the height of the model, if a region wants that.
fn contoured(
    job: &Job,
    step: Step,
    context: &ObjectContext,
    object: &PrintObject,
    paths: Layered<Toolpaths>,
) -> Result<Layered<Toolpaths>, SliceError> {
    if !object.region_configs().iter().any(|region| region.z_contouring.enabled) {
        return Ok(paths);
    }
    let mesh = solid_mesh(object, step)?;
    rslicer_fill::contour(job, step, context, &paths, mesh.view())
}

fn of_object(warning: &Warning, id: ObjectId) -> Warning {
    let mut warning = warning.clone();
    match &mut warning {
        Warning::EmptyLayers { object, .. }
        | Warning::SupportRecommended { object, .. }
        | Warning::CompensationIgnored { object, .. }
        | Warning::SeamZone { object, .. } => *object = id,
        _ => {}
    }
    warning
}

#[cfg(test)]
mod tests;
