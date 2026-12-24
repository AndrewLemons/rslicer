//! Puts the progress of steps that run at the same time together.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rslicer_config::{Step, Steps};
use rslicer_print::{Listener, ObjectId, Warning};

use super::{Observer, lock};

/// How long a step takes for a layer, compared with the others.
fn weight(step: Step) -> f64 {
    match step {
        Step::Slice => 1.0,
        Step::Walls => 4.0,
        Step::Shells => 3.0,
        Step::Infill => 3.0,
        Step::Support => 4.0,
        Step::Tools | Step::SkirtBrim => 0.2,
        Step::Gcode => 4.0,
    }
}

pub struct Tracker {
    observer: Arc<dyn Observer>,
    /// The part done of each step that has to run, and its weight.
    steps: Mutex<Vec<Entry>>,
}

struct Entry {
    /// `None` for steps for the whole plate.
    object: Option<ObjectId>,
    step: Step,
    weight: f64,
    done: f64,
}

impl Tracker {
    pub fn new(
        observer: Arc<dyn Observer>,
        work: impl Iterator<Item = (Option<ObjectId>, Steps, usize)>,
    ) -> Self {
        let mut entries = Vec::new();
        for (object, steps, layers) in work {
            entries.extend(steps.iter().map(|step| Entry {
                object,
                step,
                weight: weight(step) * layers as f64,
                done: 0.0,
            }));
        }
        Self { observer, steps: Mutex::new(entries) }
    }

    /// The listener for a step of an object, or of the plate.
    pub fn of(self: &Arc<Self>, object: Option<ObjectId>, step: Step) -> StepListener {
        StepListener {
            tracker: self.clone(),
            object,
            step,
            warnings: Mutex::default(),
            over: AtomicBool::new(false),
        }
    }

    fn report(&self, object: Option<ObjectId>, step: Step, part: f64) {
        let mut steps = lock(&self.steps);
        let Some(entry) = steps.iter_mut().find(|e| (e.object, e.step) == (object, step)) else { return };
        if part <= entry.done {
            return;
        }
        entry.done = part;
        let whole: f64 = steps.iter().map(|e| e.weight).sum();
        let done: f64 = steps.iter().map(|e| e.weight * e.done).sum();
        // Under the lock, so that reports do not overtake each other.
        self.observer.progress(step, (done / whole).min(1.0) as f32);
    }
}

pub struct StepListener {
    tracker: Arc<Tracker>,
    object: Option<ObjectId>,
    step: Step,
    warnings: Mutex<Vec<Warning>>,
    over: AtomicBool,
}

impl StepListener {
    /// Ends the step and gives out its warnings.
    pub fn finish(&self) -> Vec<Warning> {
        self.over.store(true, Ordering::Relaxed);
        self.tracker.report(self.object, self.step, 1.0);
        std::mem::take(&mut lock(&self.warnings))
    }
}

impl Listener for StepListener {
    fn progress(&self, _: Step, done: usize, total: usize) {
        if total > 0 && !self.over.load(Ordering::Relaxed) {
            self.tracker.report(self.object, self.step, done as f64 / total as f64);
        }
    }

    fn warning(&self, warning: Warning) {
        self.tracker.observer.warning(&warning);
        lock(&self.warnings).push(warning);
    }
}
