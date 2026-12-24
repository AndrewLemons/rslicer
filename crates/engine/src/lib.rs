//! Slices plates: works out what has to be computed, runs the steps, and keeps their results for the next time.

mod plate;
mod problem;
mod regions;
pub mod slice;
mod snapshot;

pub use plate::{Plate, PrintObject};
pub use problem::{Problem, Reason};
pub use snapshot::{BLOCKED, ENFORCED, Object, Part, PartKind, Range, Snapshot};
