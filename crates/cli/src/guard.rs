//! Ends the program before it takes all memory of the computer.

use std::process::exit;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::anyhow;
use rslicer_engine::memory::{Budget, OutOfMemory, Watch};
use rslicer_mesh::Monitor;

use crate::{hinted, report};

/// Work that asks nobody whether to stop is ended after this time. Nothing here is lost with it.
const PATIENCE: Duration = Duration::from_secs(3);

static BUDGET: OnceLock<Budget> = OnceLock::new();
static IS_OVER: AtomicBool = AtomicBool::new(false);

/// Reads an amount in GB.
pub fn budget(text: &str) -> Result<Budget, String> {
    let gb = text.parse().ok().filter(|gb: &f64| *gb > 0.0 && gb.is_finite());
    gb.map(|gb| Budget::new((gb * 1e9) as u64)).ok_or("expected a number of GB above 0".into())
}

/// Watches the whole program from now on, with a share of the computer's memory unless `budget` is given.
pub fn start(budget: Option<Budget>, as_json: bool) {
    let budget = *BUDGET.get_or_init(|| budget.unwrap_or_else(Budget::of_machine));
    let watch = Watch::new(budget, move || {
        IS_OVER.store(true, Ordering::Relaxed);
        // The caller goes on meanwhile, and may see for itself that it is over.
        std::thread::spawn(move || {
            std::thread::sleep(PATIENCE);
            let _ = report(&too_much(), as_json);
            exit(1);
        });
    });
    // Until the program ends. Waiting for it would let it report as well.
    std::mem::forget(watch);
}

/// What slicing may use.
pub fn allowed() -> Budget {
    *BUDGET.get_or_init(Budget::of_machine)
}

/// For all that can take long.
pub fn monitor() -> Monitor<'static> {
    Monitor { cancelled: Some(&|| IS_OVER.load(Ordering::Relaxed)), progress: None }
}

/// Why something was cancelled, as nobody else cancels here.
pub fn explained(error: anyhow::Error) -> anyhow::Error {
    if IS_OVER.load(Ordering::Relaxed) { too_much() } else { error }
}

fn too_much() -> anyhow::Error {
    let reason = OutOfMemory { budget: allowed(), foreseen: None };
    hinted(anyhow!("{reason} A simpler model or fewer copies need less."), HINT)
}

pub const HINT: &str = "--max-memory allows more";
