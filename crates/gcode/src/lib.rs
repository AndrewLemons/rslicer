//! G-code: from ordered moves to a file, and back.
//!
//! The front end of the pipeline produces a stream of [`Layer`]s. Stages transform it, an [`Estimator`] works out how
//! long each op takes, and only then is it written as text. Statistics and the preview read the same stream.

mod conflict;
mod elegoo;
mod estimate;
mod feature;
mod interpreter;
mod objects;
mod pchip;
mod reader;
pub mod stages;
mod statistics;
mod stream;
mod words;

pub use conflict::{Conflict, Owner, find_conflict};
pub use estimate::{Changes, Estimate, EstimateConfig, Estimator, LayerTimes, Mode, Totals};
pub use feature::Feature;
pub use interpreter::{Dialect, Interpreter};
pub use objects::ObjectLabel;
pub use reader::{GcodeFile, GcodeReader, Probe, Producer};
pub use statistics::{Counter, FilamentUse, LayerUse, Statistics, Usage, Warning};
pub use stream::{
    Cmd, Fan, Heater, Layer, Limit, Line, LineFlags, Mark, MoveKind, Op, Section, Span, State, Step,
};
