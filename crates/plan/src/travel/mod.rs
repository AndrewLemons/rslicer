//! Getting from one line to the next without scarring or stringing.

mod detour;
mod filament;
mod nozzle;

pub use detour::{Interior, Obstacles};
pub use filament::FilamentMotion;
pub use nozzle::{Nozzle, Purpose, Retraction};
