//! G-code: from ordered moves to a file, and back.
//!
//! The front end of the pipeline produces a stream of [`Layer`]s. Stages transform it, an [`Estimator`] works out how
//! long each op takes, and only then is it written as text. Statistics and the preview read the same stream.
//!
//! # Making a stream
//!
//! A print is a [`Section::Start`] layer with the start G-code, one layer for each print height, and a
//! [`Section::End`] layer. A layer starts with what happens between two layers: custom G-code, then the move upwards.
//! Some rules:
//!
//! * [`Cmd::Feedrate`] sets the wanted speed of all moves after it. Stages slow lines down, so give the speed that the
//!   settings ask for. [`Cmd::Line`] comes before the first line of its kind: features, width and flags decide what
//!   stages do.
//! * An arc is a [`Cmd::Arc`] right before its [`Cmd::Move`].
//! * Retraction is a [`Cmd::Filament`] or part of a [`MoveKind::Wipe`]; lifting is `dz` of a travel.
//! * Do not add what stages take care of: fan speeds while printing (set the fan only where custom G-code or a tower
//!   asks for it), slowing down for cooling, adaptive pressure advance, smooth rising in vase mode, fitted arcs.
//! * Comments for line types, layers, widths and objects are written later and need no op. Custom G-code goes through
//!   [`Interpreter::custom`], which finds out what it does to position, filament and temperatures. Commands that have
//!   an op of their own must not be added as text, or the estimate misses them.
//! * After custom G-code that may have set the fan, push [`Mark::ResumeFan`]. It may also have changed the
//!   acceleration or jerk: [`Interpreter::state`] tells, so set again what differs.
//! * Accelerations and jerk are written as they are. Keep them within the limits of the machine.
//! * With `ooze_prevention.enabled`, set the standby temperature of a nozzle with a [`Cmd::Temperature`] once another
//!   took over.
//!   [`preheat`] heats it again in time.
//!
//! # After the stages
//!
//! 1. [`Estimator`] gives the time of each op.
//! 2. [`preheat`] and [`rest_idle`] let idle nozzles heat up before their turn, the latter also cool.
//! 3. [`Counter`] sums up time and filament, and [`find_conflict`] looks for objects in each other's way.
//! 4. [`preview`] turns layers into moves to draw.
//! 5. [`emit::Emitter`] writes the file, and [`post_process`] runs the user's scripts on it.
//!
//! ```
//! use rslicer_config::{DynamicConfig, PrintConfig, Settings, TemplateCache, keys};
//! use rslicer_gcode::variables::{LayerChange, MachineVariables, PrintVariables, Templates, Tracked};
//! use rslicer_gcode::{
//!     Cmd, Counter, Dialect, EstimateConfig, Estimator, Feature, Interpreter, Layer, Line, LineFlags, MoveKind,
//!     Section, stages::Pipeline,
//! };
//! use rslicer_geometry::{Point, glam::DVec2, mm_to_units};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let settings = DynamicConfig::defaults();
//! let config = PrintConfig::from_lookup(&settings);
//! let cache = TemplateCache::default();
//! let print = PrintVariables { total_layer_count: 1, ..Default::default() };
//! let mut templates = Templates::new(&settings, &cache, &print, 0);
//! let mut interpreter = Interpreter::new(Dialect::new(&config));
//!
//! // Each layer starts in the state in which the one before ended.
//! let mut layer = Layer::new(Section::Layer, 0, 0.2, 0.2, interpreter.state().clone());
//!
//! // Custom G-code: fill in the template, then let the interpreter add the text and what it does.
//! let event = LayerChange { layer_num: 0, layer_z: 0.2, ..Default::default() };
//! let machine = MachineVariables::default();
//! let mut tracked = Tracked { e_retracted: vec![0.0], ..Default::default() };
//! let text = templates.render(keys::GCODE_LAYER_CHANGE.id, "; layer {layer_num}", &event, &machine, &mut tracked, 0)?;
//! interpreter.custom(&mut layer, &text);
//!
//! // To the start of a wall, at the height of the layer.
//! let at = |x, y| Point::from_mm(DVec2::new(x, y));
//! let travel = |to, dz| Cmd::Move { kind: MoveKind::Travel, to, dz, e: 0.0 };
//! let extrude = |to, e| Cmd::Move { kind: MoveKind::Extrude, to, dz: 0, e };
//! layer.push(Cmd::Feedrate(200.0 * 60.0));
//! layer.push(travel(at(10.0, 10.0), mm_to_units(0.2)));
//! // The wall itself: undo the retraction, then print. Lengths of filament are in mm.
//! layer.push(Cmd::Feedrate(30.0 * 60.0));
//! layer.push(Cmd::Filament { e: 0.8 });
//! layer.push(Cmd::Line(Line { feature: Feature::OuterWall, width: 0.42, height: 0.2, flags: LineFlags::NONE }));
//! layer.push(Cmd::Feedrate(60.0 * 60.0));
//! for corner in [at(30.0, 10.0), at(30.0, 30.0), at(10.0, 30.0), at(10.0, 10.0)] {
//!     layer.push(extrude(corner, 0.665));
//! }
//! layer.push(Cmd::Filament { e: -0.8 });
//! // Before the next custom G-code, tell the interpreter what happened in between.
//! interpreter.sync(&layer.end());
//!
//! // Layers go in by the batch, and come out when the stages are done with them.
//! let mut pipeline = Pipeline::new(&config)?;
//! let mut layers = pipeline.push(vec![layer]);
//! layers.extend(pipeline.finish());
//!
//! let (times, estimate) = Estimator::run(EstimateConfig::new(&config, false), &layers);
//! let mut counter = Counter::new(&config);
//! for (layer, times) in layers.iter().zip(&times) {
//!     counter.add(layer, times);
//! }
//! let statistics = counter.finish();
//! assert!(estimate.normal.time > 1.3);
//! assert!((statistics.filaments[0].length(statistics.filaments[0].model) - 2.66).abs() < 1e-3);
//! # Ok(())
//! # }
//! ```

mod changes;
mod collision;
mod conflict;
mod elegoo;
pub mod emit;
mod estimate;
mod feature;
mod idle;
mod interpreter;
mod objects;
mod pchip;
mod plain;
mod post_process;
mod preheat;
mod preview;
mod reader;
mod scan;
pub mod stages;
mod statistics;
mod stream;
mod thumbnails;
pub mod variables;
mod words;

pub use changes::{Change, Effect};
pub use conflict::{Conflict, Owner, find_conflict};
pub use estimate::{Changes, Estimate, EstimateConfig, Estimator, LayerTimes, Mode, Totals};
pub use feature::Feature;
pub use idle::rest_idle;
pub use interpreter::{Dialect, Interpreter, MAX_CUSTOM};
pub use objects::ObjectLabel;
pub use plain::is_number;
pub use post_process::{Approval, Destination, PostProcessError, Scripts, post_process};
pub use preheat::preheat;
pub use preview::{Detail, PreviewKind, PreviewMove, preview};
pub use reader::{GcodeFile, GcodeReader, Probe, Producer, TooLong};
pub use scan::{Deed, What, height_shift, scan};
pub use statistics::{Counter, FilamentUse, LayerUse, Statistics, Usage, Warning};
pub use stream::{
    Cmd, Fan, Heater, Layer, Limit, Line, LineFlags, Mark, MoveKind, Op, Section, Span, State, Step,
};
pub use thumbnails::write_thumbnails;
