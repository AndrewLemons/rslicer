//! Slices plates: works out what has to be computed, runs the steps, and keeps their results for the next time.

pub mod inspect;
pub mod memory;
mod outside;
pub mod package;
mod pictures;
mod plate;
mod print;
mod problem;
mod regions;
mod relay;
mod room;
mod seams;
mod session;
pub mod slice;
mod snapshot;
#[cfg(test)]
mod testing;
mod tower;
mod validate;

pub use pictures::{PictureError, gcode_pictures, package_pictures};
pub use plate::{Plate, PrintObject};
pub use print::Print;
pub use problem::{Problem, Reason};
pub use rslicer_model::{BrimEar, PartKind};
pub use session::{Failure, Handle, Keep, Observer, Session, SlicedObject, Slicing, Timing};
pub use snapshot::{About, BLOCKED, ENFORCED, Moment, Object, Part, Range, Snapshot};
pub use tower::{Overlap, make_room_for_tower};
pub use validate::{bed_temperatures, check};
