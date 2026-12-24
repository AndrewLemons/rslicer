//! Printers on the network. [`MockPrinters`] simulates two of them until `rslicer-device` is connected here.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::jobs::{Cancelled, JobCtx};

/// The connection to the user's printers. Every method returns at once except [`PrinterApi::send`], which runs in a job.
pub trait PrinterApi: Send + Sync {
    /// The latest known state of every printer.
    fn list(&self) -> Vec<PrinterState>;
    fn command(&self, id: u32, command: PrinterCommand);
    fn send(&self, job: PrintJob, ctx: &JobCtx) -> Result<(), SendError>;
    /// How long until [`PrinterApi::list`] is worth asking again, or `None` if nothing is going on.
    fn refresh_after(&self) -> Option<Duration>;
}

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error(transparent)]
    Cancelled(#[from] Cancelled),
    #[error("{0} cannot take a print right now")]
    Busy(String),
    #[error("This printer is no longer available")]
    Gone,
}

#[derive(Clone, PartialEq, Debug)]
pub struct PrinterState {
    pub id: u32,
    pub name: String,
    pub model: String,
    pub address: String,
    pub activity: Activity,
    /// Current and target, °C.
    pub nozzle: [f32; 2],
    pub bed: [f32; 2],
}

#[derive(Clone, PartialEq, Debug)]
pub enum Activity {
    Offline,
    Idle,
    Printing { file: String, fraction: f32, remaining: Duration, paused: bool },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PrinterCommand {
    Pause,
    Resume,
    Stop,
}

#[derive(Clone, PartialEq, Debug)]
pub struct PrintJob {
    pub printer: u32,
    pub file: String,
    pub duration: Duration,
    pub nozzle: f32,
    pub bed: f32,
    pub level_bed: bool,
    pub timelapse: bool,
    pub start: bool,
}

/// Printers that pretend. They accept jobs, count down and cool off; nothing leaves this computer.
pub struct MockPrinters {
    printers: Mutex<Vec<Simulated>>,
}

struct Simulated {
    state: PrinterState,
    total: Duration,
    /// Progress up to `since`.
    done: Duration,
    since: Instant,
}

impl Default for MockPrinters {
    fn default() -> Self {
        let printer = |id, name: &str, model: &str, address: &str, activity| Simulated {
            state: PrinterState {
                id,
                name: name.into(),
                model: model.into(),
                address: address.into(),
                activity,
                nozzle: [24.0, 0.0],
                bed: [23.0, 0.0],
            },
            total: Duration::ZERO,
            done: Duration::ZERO,
            since: Instant::now(),
        };
        Self {
            printers: Mutex::new(vec![
                printer(1, "Workshop", "Bambu Lab X1 Carbon", "demo-1.local", Activity::Idle),
                printer(2, "Voron", "Voron 2.4 350", "demo-2.local", Activity::Offline),
            ]),
        }
    }
}

impl MockPrinters {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Simulated>> {
        self.printers.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Simulated {
    fn advance(&mut self) {
        let elapsed = std::mem::replace(&mut self.since, Instant::now()).elapsed();
        let Activity::Printing { fraction, remaining, paused, .. } = &mut self.state.activity else { return };
        if !*paused {
            self.done += elapsed;
        }
        *remaining = self.total.saturating_sub(self.done);
        *fraction = (self.done.as_secs_f32() / self.total.as_secs_f32().max(1.0)).min(1.0);
        if remaining.is_zero() {
            self.stop();
        }
    }

    fn stop(&mut self) {
        self.state.activity = Activity::Idle;
        self.state.nozzle[1] = 0.0;
        self.state.bed[1] = 0.0;
    }
}

impl PrinterApi for MockPrinters {
    fn list(&self) -> Vec<PrinterState> {
        let mut printers = self.lock();
        printers.iter_mut().for_each(Simulated::advance);
        printers.iter().map(|p| p.state.clone()).collect()
    }

    fn command(&self, id: u32, command: PrinterCommand) {
        let mut printers = self.lock();
        let Some(printer) = printers.iter_mut().find(|p| p.state.id == id) else { return };
        printer.advance();
        match (command, &mut printer.state.activity) {
            (PrinterCommand::Stop, Activity::Printing { .. }) => printer.stop(),
            (PrinterCommand::Pause, Activity::Printing { paused, .. }) => *paused = true,
            (PrinterCommand::Resume, Activity::Printing { paused, .. }) => *paused = false,
            _ => {}
        }
    }

    fn send(&self, job: PrintJob, ctx: &JobCtx) -> Result<(), SendError> {
        for step in 0..20 {
            ctx.check()?;
            ctx.progress(step as f32 / 20.0, "Sending");
            std::thread::sleep(Duration::from_millis(40));
        }
        let mut printers = self.lock();
        let printer = printers.iter_mut().find(|p| p.state.id == job.printer).ok_or(SendError::Gone)?;
        if printer.state.activity != Activity::Idle {
            return Err(SendError::Busy(printer.state.name.clone()));
        }
        if job.start {
            (printer.total, printer.done, printer.since) = (job.duration, Duration::ZERO, Instant::now());
            printer.state.nozzle = [job.nozzle, job.nozzle];
            printer.state.bed = [job.bed, job.bed];
            printer.state.activity =
                Activity::Printing { file: job.file, fraction: 0.0, remaining: job.duration, paused: false };
        }
        Ok(())
    }

    fn refresh_after(&self) -> Option<Duration> {
        let busy = |p: &Simulated| matches!(p.state.activity, Activity::Printing { paused: false, .. });
        self.lock().iter().any(busy).then_some(Duration::from_secs(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_printer_takes_one_job_at_a_time() {
        let printers = MockPrinters::default();
        let job = PrintJob {
            printer: 1,
            file: "a.gcode".into(),
            duration: Duration::from_secs(3600),
            nozzle: 220.0,
            bed: 55.0,
            level_bed: true,
            timelapse: false,
            start: true,
        };
        let ctx = JobCtx::detached();
        printers.send(job.clone(), &ctx).unwrap();
        assert!(matches!(printers.send(job.clone(), &ctx), Err(SendError::Busy(_))));
        assert!(matches!(printers.send(PrintJob { printer: 9, ..job }, &ctx), Err(SendError::Gone)));
        printers.command(1, PrinterCommand::Pause);
        assert!(printers.refresh_after().is_none());
        printers.command(1, PrinterCommand::Stop);
        assert_eq!(printers.list()[0].activity, Activity::Idle);
    }
}
