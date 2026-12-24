//! Uploads in the background: one at a time per printer, different printers in parallel.
//!
//! Orca: PrintHost.cpp::PrintHostJobQueue, which sends everything one after the other.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use crate::error::Error;
use crate::printer::{Printer, UploadJob, Uploaded};
use crate::transfer::{Progress, Transfer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(u64);

#[derive(Debug, Clone)]
pub enum JobState {
    Waiting,
    Sending,
    Done(Uploaded),
    Failed(Arc<Error>),
    Cancelled,
}

impl JobState {
    pub fn is_over(&self) -> bool {
        matches!(self, Self::Done(_) | Self::Failed(_) | Self::Cancelled)
    }
}

/// One line of the upload list.
#[derive(Debug, Clone)]
pub struct QueuedJob {
    pub id: JobId,
    /// The id given to [`UploadQueue::add`].
    pub printer: String,
    pub name: String,
    pub state: JobState,
    pub progress: Progress,
}

struct Entry {
    id: JobId,
    printer_id: String,
    printer: Arc<dyn Printer>,
    job: Arc<UploadJob>,
    state: JobState,
    transfer: Transfer,
}

#[derive(Default)]
struct Jobs {
    entries: Vec<Entry>,
    /// Printers with a running worker.
    busy: HashSet<String>,
    next: u64,
}

struct Shared {
    jobs: Mutex<Jobs>,
    changes: watch::Sender<u64>,
}

/// Dropping the queue cancels what is still running.
pub struct UploadQueue(Arc<Shared>);

impl Default for UploadQueue {
    fn default() -> Self {
        Self(Arc::new(Shared { jobs: Mutex::default(), changes: watch::Sender::new(0) }))
    }
}

impl Drop for UploadQueue {
    fn drop(&mut self) {
        for entry in &crate::lock(&self.0.jobs).entries {
            entry.transfer.cancel();
        }
    }
}

impl UploadQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Must be called inside a tokio runtime.
    pub fn add(&self, printer_id: impl Into<String>, printer: Arc<dyn Printer>, job: UploadJob) -> JobId {
        let printer_id = printer_id.into();
        let mut jobs = crate::lock(&self.0.jobs);
        let id = JobId(jobs.next);
        jobs.next += 1;
        jobs.entries.push(Entry {
            id,
            printer_id: printer_id.clone(),
            printer,
            job: Arc::new(job),
            state: JobState::Waiting,
            transfer: Transfer::new(),
        });
        self.wake(&mut jobs, printer_id);
        id
    }

    /// Puts a failed or cancelled job back into the queue. Must be called inside a tokio runtime.
    pub fn retry(&self, id: JobId) {
        let mut jobs = crate::lock(&self.0.jobs);
        let entry = jobs.entries.iter_mut().find(|entry| entry.id == id);
        let Some(entry) =
            entry.filter(|entry| matches!(entry.state, JobState::Failed(_) | JobState::Cancelled))
        else {
            return;
        };
        (entry.state, entry.transfer) = (JobState::Waiting, Transfer::new());
        let printer = entry.printer_id.clone();
        self.wake(&mut jobs, printer);
    }

    pub fn cancel(&self, id: JobId) {
        let mut jobs = crate::lock(&self.0.jobs);
        if let Some(entry) = jobs.entries.iter_mut().find(|entry| entry.id == id && !entry.state.is_over()) {
            entry.transfer.cancel();
            if matches!(entry.state, JobState::Waiting) {
                entry.state = JobState::Cancelled;
            }
        }
        drop(jobs);
        self.0.bump();
    }

    /// Forgets one job that is over.
    pub fn remove(&self, id: JobId) {
        crate::lock(&self.0.jobs).entries.retain(|entry| entry.id != id || !entry.state.is_over());
        self.0.bump();
    }

    /// Forgets all jobs that are over.
    pub fn clear(&self) {
        crate::lock(&self.0.jobs).entries.retain(|entry| !entry.state.is_over());
        self.0.bump();
    }

    /// All jobs in the order they were added.
    pub fn jobs(&self) -> Vec<QueuedJob> {
        let jobs = crate::lock(&self.0.jobs);
        let line = |entry: &Entry| QueuedJob {
            id: entry.id,
            printer: entry.printer_id.clone(),
            name: entry.job.remote_name.clone(),
            state: entry.state.clone(),
            progress: *entry.transfer.progress().borrow(),
        };
        jobs.entries.iter().map(line).collect()
    }

    /// Wakes when jobs are added, removed or change their state, but not for progress.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.0.changes.subscribe()
    }

    pub fn progress(&self, id: JobId) -> Option<watch::Receiver<Progress>> {
        crate::lock(&self.0.jobs)
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.transfer.progress())
    }

    fn wake(&self, jobs: &mut Jobs, printer: String) {
        if jobs.busy.insert(printer.clone()) {
            tokio::spawn(work(self.0.clone(), printer));
        }
        self.0.bump();
    }
}

impl Shared {
    fn bump(&self) {
        self.changes.send_modify(|count| *count += 1);
    }

    /// The next job of a printer. Without one the worker counts as gone, all under one lock.
    fn take(&self, printer: &str) -> Option<(JobId, Arc<dyn Printer>, Arc<UploadJob>, Transfer)> {
        let mut jobs = crate::lock(&self.jobs);
        let waiting =
            |entry: &&mut Entry| entry.printer_id == printer && matches!(entry.state, JobState::Waiting);
        let Some(entry) = jobs.entries.iter_mut().find(waiting) else {
            jobs.busy.remove(printer);
            return None;
        };
        entry.state = JobState::Sending;
        Some((entry.id, entry.printer.clone(), entry.job.clone(), entry.transfer.clone()))
    }
}

async fn work(shared: Arc<Shared>, printer_id: String) {
    while let Some((id, printer, job, transfer)) = shared.take(&printer_id) {
        shared.bump();
        // Uploads end by themselves when cancelled, after removing the incomplete file from the printer.
        let state = match printer.upload(&job, &transfer).await {
            Ok(uploaded) => JobState::Done(uploaded),
            Err(Error::Cancelled) => JobState::Cancelled,
            Err(error) => JobState::Failed(Arc::new(error)),
        };
        if let Some(entry) = crate::lock(&shared.jobs).entries.iter_mut().find(|entry| entry.id == id) {
            entry.state = state;
        }
        shared.bump();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::error::Result;
    use crate::printer::{Capabilities, DeviceInfo, HostKind};

    /// Takes a second per upload and notes the order.
    #[derive(Default)]
    struct Slow {
        log: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl Printer for Slow {
        fn kind(&self) -> HostKind {
            HostKind::Simulated
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }
        async fn test(&self) -> Result<DeviceInfo> {
            Ok(DeviceInfo::default())
        }
        async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
            crate::lock(&self.log).push(format!("+{}", job.remote_name));
            transfer.begin(10);
            let slow = async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                Ok(())
            };
            transfer.guard(slow).await?;
            transfer.advance(10);
            crate::lock(&self.log).push(format!("-{}", job.remote_name));
            if job.remote_name == "bad" {
                Err(Error::Busy("printing".into()))
            } else {
                Ok(Uploaded::default())
            }
        }
    }

    fn job(name: &str) -> UploadJob {
        UploadJob { remote_name: name.into(), ..UploadJob::default() }
    }

    async fn finished(queue: &UploadQueue) {
        let mut changes = queue.changes();
        while queue.jobs().iter().any(|job| !job.state.is_over()) {
            changes.changed().await.unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn each_printer_works_through_its_own_jobs() {
        let (queue, printer) = (UploadQueue::new(), Arc::new(Slow::default()));
        let start = tokio::time::Instant::now();
        for (id, name) in [("a", "1"), ("a", "2"), ("b", "3"), ("a", "4")] {
            queue.add(id, printer.clone(), job(name));
        }
        finished(&queue).await;
        assert_eq!(start.elapsed().as_secs(), 3);
        let log = crate::lock(&printer.log).clone();
        let of_a: Vec<_> = log.iter().filter(|line| !line.ends_with('3')).collect();
        assert_eq!(of_a, ["+1", "-1", "+2", "-2", "+4", "-4"]);
        assert!(queue.jobs().iter().all(|job| job.progress.percent() == 100));
    }

    #[tokio::test(start_paused = true)]
    async fn jobs_can_be_cancelled_and_repeated() {
        let (queue, printer) = (UploadQueue::new(), Arc::new(Slow::default()));
        let ids = ["1", "2", "bad", "4"].map(|name| queue.add("a", printer.clone(), job(name)));
        tokio::time::sleep(Duration::from_millis(500)).await;
        queue.cancel(ids[0]);
        queue.cancel(ids[1]);
        finished(&queue).await;
        assert_eq!(*crate::lock(&printer.log), ["+1", "+bad", "-bad", "+4", "-4"]);
        let states: Vec<_> = queue.jobs().into_iter().map(|job| job.state).collect();
        assert!(matches!(
            states[..],
            [JobState::Cancelled, JobState::Cancelled, JobState::Failed(_), JobState::Done(_)]
        ));
        queue.retry(ids[1]);
        queue.retry(ids[3]);
        finished(&queue).await;
        assert_eq!(crate::lock(&printer.log).last().unwrap(), "-2");
        queue.remove(ids[2]);
        assert_eq!(queue.jobs().iter().map(|job| job.id).collect::<Vec<_>>(), [ids[0], ids[1], ids[3]]);
        queue.clear();
        assert!(queue.jobs().is_empty());
    }
}
