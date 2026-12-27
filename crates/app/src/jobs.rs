//! Background work with progress and cancellation.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("Canceled")]
pub struct Canceled;

/// A job panicked. The rest of the application carries on.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{label} stopped because of an internal error")]
pub struct Crashed {
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// `None` while the end is not in sight.
    pub fraction: Option<f32>,
    pub text: String,
}

/// What a job uses to talk to the interface.
#[derive(Clone)]
pub struct JobCtx {
    canceled: Arc<AtomicBool>,
    /// The same for a part of the job. See [`stoppable`](Self::stoppable).
    stopped: Option<Arc<AtomicBool>>,
    progress: Arc<Mutex<Progress>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl JobCtx {
    /// A context nobody watches, for tests and calls that are quick enough to wait for.
    pub fn detached() -> Self {
        Self::new(Arc::new(|| {}))
    }

    fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self { canceled: Default::default(), stopped: None, progress: Default::default(), wake }
    }

    /// A context for a part of the job, and what stops only that part.
    pub fn stoppable(&self) -> (Self, impl FnOnce() + Send + 'static) {
        let flag = Arc::new(AtomicBool::new(false));
        let part = Self { stopped: Some(flag.clone()), ..self.clone() };
        (part, move || flag.store(true, Ordering::Relaxed))
    }

    /// Call this often. Returns an error to pass on once the user has canceled.
    pub fn check(&self) -> Result<(), Canceled> {
        let is_set = |flag: &Arc<AtomicBool>| flag.load(Ordering::Relaxed);
        if is_set(&self.canceled) || self.stopped.as_ref().is_some_and(is_set) {
            Err(Canceled)
        } else {
            Ok(())
        }
    }

    /// Reports how far the job is, 0 to 1.
    pub fn progress(&self, fraction: f32, text: &str) {
        let percent = |f: Option<f32>| f.map(|f| (f * 100.0) as i32);
        let mut progress = lock(&self.progress);
        // Waking the interface for changes nobody can see would keep it redrawing.
        let visible = percent(progress.fraction) != percent(Some(fraction)) || progress.text != text;
        progress.fraction = Some(fraction.clamp(0.0, 1.0));
        if progress.text != text {
            progress.text = text.to_owned();
        }
        drop(progress);
        if visible {
            (self.wake)();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Jobs with the same key replace each other: starting one cancels its predecessor.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum JobKey {
    Load,
    Check,
    Arrange,
    Orient,
    /// Shapes the text or drawing being changed.
    Letter,
    /// Looks through a file that is to be sent.
    Inspect,
    /// Changes meshes.
    Shape,
    Slice(u32),
    /// Writes a copy for after a crash.
    Keep,
    /// Writes a file that the user asked for. Never replaced, and not to be cut short.
    Write,
    /// Changes or fetches libraries of presets. One comes after the other.
    Libraries,
    /// Looks for mistakes in the user's presets.
    Mistakes,
    /// Writes down what was marked or used. One comes after the other.
    Favorites,
    /// Looks for a newer version of the app.
    Updates,
    /// Never replaced.
    Independent,
}

pub struct Job {
    id: u64,
    pub key: JobKey,
    pub label: String,
    pub started: Instant,
    ctx: JobCtx,
}

impl Job {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn progress(&self) -> Progress {
        lock(&self.ctx.progress).clone()
    }
}

/// Runs jobs and hands their results of type `T` back to the thread that polls.
pub struct Jobs<T> {
    running: Vec<Job>,
    next: u64,
    sender: Sender<(u64, Option<T>)>,
    receiver: Receiver<(u64, Option<T>)>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl<T: Send + 'static> Jobs<T> {
    /// `wake` is called from workers when there is something to show.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (sender, receiver) = channel();
        Self { running: Vec::new(), next: 0, sender, receiver, wake: Arc::new(wake) }
    }

    pub fn start(
        &mut self,
        key: JobKey,
        label: impl Into<String>,
        work: impl FnOnce(&JobCtx) -> T + Send + 'static,
    ) {
        if !matches!(key, JobKey::Independent | JobKey::Write) {
            self.cancel(key);
        }
        let id = self.next;
        self.next += 1;
        let ctx = JobCtx::new(self.wake.clone());
        self.running.push(Job { id, key, label: label.into(), started: Instant::now(), ctx: ctx.clone() });
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| work(&ctx))).ok();
            _ = sender.send((id, result));
            (ctx.wake)();
        });
    }

    /// Asks jobs to stop. Their results are discarded even if they finish first.
    pub fn cancel(&mut self, key: JobKey) {
        self.stop(|job| job.key == key);
    }

    pub fn stop(&mut self, which: impl Fn(&Job) -> bool) {
        self.running.retain(|job| {
            let stop = which(job);
            if stop {
                job.ctx.canceled.store(true, Ordering::Relaxed);
            }
            !stop
        });
    }

    /// The next result of a job that was not canceled, in the order they ended. One at a time, because what one job
    /// brings can make another one pointless.
    pub fn take(&mut self) -> Option<Result<T, Crashed>> {
        while let Ok((id, result)) = self.receiver.try_recv() {
            if let Some(at) = self.running.iter().position(|job| job.id == id) {
                let job = self.running.remove(at);
                return Some(result.ok_or(Crashed { label: job.label }));
            }
        }
        None
    }

    pub fn running(&self) -> &[Job] {
        &self.running
    }

    pub fn get(&self, key: JobKey) -> Option<&Job> {
        self.running.iter().find(|job| job.key == key)
    }
}

impl<T> Drop for Jobs<T> {
    fn drop(&mut self) {
        for job in &self.running {
            job.ctx.canceled.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn wait<T: Send + 'static>(jobs: &mut Jobs<T>) -> Result<T, Crashed> {
        for _ in 0..500 {
            if let Some(result) = jobs.take() {
                return result;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("no result");
    }

    #[test]
    fn results_arrive_and_wake_the_interface() {
        let woken = Arc::new(AtomicBool::new(false));
        let mut jobs = Jobs::new({
            let woken = woken.clone();
            move || woken.store(true, Ordering::Relaxed)
        });
        jobs.start(JobKey::Independent, "Add", |ctx| {
            ctx.progress(0.5, "Half");
            2 + 2
        });
        assert_eq!(wait(&mut jobs), Ok(4));
        assert!(jobs.running().is_empty() && woken.load(Ordering::Relaxed));
    }

    #[test]
    fn a_new_job_replaces_the_old_one_with_its_key() {
        let mut jobs = Jobs::new(|| {});
        jobs.start(JobKey::Slice(1), "First", |ctx| {
            while ctx.check().is_ok() {
                std::thread::yield_now();
            }
            1
        });
        jobs.start(JobKey::Slice(1), "Second", |_| 2);
        assert_eq!(wait(&mut jobs), Ok(2));
        std::thread::sleep(Duration::from_millis(20));
        assert!(jobs.take().is_none(), "a canceled job must stay silent");
    }

    #[test]
    fn a_panic_is_reported() {
        let mut jobs: Jobs<()> = Jobs::new(|| {});
        jobs.start(JobKey::Load, "Import", |_| panic!("on purpose"));
        assert_eq!(wait(&mut jobs), Err(Crashed { label: "Import".into() }));
    }
}
