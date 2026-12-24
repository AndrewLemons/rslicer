//! Getting from one line to the next without scarring or stringing.

mod filament;
mod nozzle;

pub use filament::FilamentMotion;
pub use nozzle::{Nozzle, Purpose, Retraction};
