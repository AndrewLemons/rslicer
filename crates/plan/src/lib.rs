//! Turns the toolpaths of all objects into one ordered stream of moves.
//!
//! * [`tools`]: which filament and nozzle prints what on each layer, and in which order;
//! * [`tower`]: the prime tower and purging into infill, supports or objects;
//! * [`seam`]: where loops start and end;
//! * [`travel`]: getting from one line to the next without scarring or stringing;
//! * [`sequence`]: the order of objects, islands and lines, and the moves that result.

mod overhang;
pub mod seam;
pub mod sequence;
pub mod tools;
pub mod tower;
pub mod travel;
