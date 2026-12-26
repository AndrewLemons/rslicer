//! Stages change the stream between the front end and the file: they smooth paths, set speeds and fans, and so on.
//!
//! Stages work on batches of layers. Where a layer can be handled on its own, a batch runs in parallel. A stage that
//! needs to see what comes next holds a layer back, so only a few batches are in memory besides the finished stream.

mod advance;
mod cooling;
mod fan;
mod paths;
mod pressure;
mod skips;
mod spiral;

use rslicer_config::PrintConfig;

pub use advance::{AdaptiveAdvance, AdvanceModel, AdvanceModelError};
pub use cooling::Cooling;
pub use fan::FanLead;
pub use paths::{FlowModel, FlowModelError, Paths};
pub use pressure::PressureEqualizer;
pub use skips::Skips;
pub use spiral::SpiralVase;

use crate::{Cmd, Layer, Op, State};

/// A change to the stream.
pub trait Stage: Send {
    /// Takes the next layers in order and returns those that are done. With `last` set none follow, and all layers that
    /// were held back have to be returned.
    ///
    /// [`Layer::start`] is right in what comes in, and need not be in what goes out.
    fn run(&mut self, layers: Vec<Layer>, last: bool) -> Vec<Layer>;
}

/// A setting of a stage is malformed.
#[derive(Clone, Debug, thiserror::Error)]
pub enum StageError {
    #[error("adaptive pressure advance model of filament {filament}: {source}")]
    Advance { filament: usize, source: AdvanceModelError },
    #[error("small area flow compensation model: {0}")]
    Flow(#[from] FlowModelError),
}

/// All stages that a print needs, in order.
pub struct Pipeline {
    /// Each with the state at the end of the layers that it returned.
    stages: Vec<(Box<dyn Stage>, State)>,
}

impl Pipeline {
    // Orca: GCode.cpp::GCode::process_layers
    pub fn new(config: &PrintConfig) -> Result<Self, StageError> {
        let mut stages: Vec<Box<dyn Stage>> = vec![Box::new(Paths::new(config)?)];
        let spiral = config.spiral_vase.enabled;
        if spiral {
            stages.push(Box::new(SpiralVase::new(config)));
        }
        if let Some(stage) = PressureEqualizer::new(config) {
            stages.push(Box::new(stage));
        }
        stages.push(Box::new(Cooling::new(config)));
        if let Some(stage) = FanLead::new(config) {
            stages.push(Box::new(stage));
        }
        // A vase is one long line, in which a change of pressure advance would leave a mark.
        if !spiral && let Some(stage) = AdaptiveAdvance::new(config)? {
            stages.push(Box::new(stage));
        }
        Ok(Self::with_stages(stages))
    }

    pub fn with_stages(stages: Vec<Box<dyn Stage>>) -> Self {
        Self { stages: stages.into_iter().map(|s| (s, State::default())).collect() }
    }

    /// Adds what printers need that can leave out any of several objects.
    pub fn with_skips(mut self) -> Self {
        self.stages.push((Box::<Skips>::default(), State::default()));
        self
    }

    /// Adds layers in order, some dozens at a time for parallelism. Returns layers that are done.
    pub fn push(&mut self, layers: Vec<Layer>) -> Vec<Layer> {
        self.run(layers, false)
    }

    /// Returns the layers that are left.
    pub fn finish(mut self) -> Vec<Layer> {
        self.run(vec![], true)
    }

    fn run(&mut self, mut layers: Vec<Layer>, last: bool) -> Vec<Layer> {
        for (stage, end) in &mut self.stages {
            layers = stage.run(layers, last);
            for layer in &mut layers {
                layer.start.clone_from(end);
                *end = layer.end();
            }
        }
        layers
    }
}

/// Copies ops while speeds change. Sets the speed only where a move needs another one than the last.
struct Rewriter {
    ops: Vec<Op>,
    /// Speed that the original ops ask for, and the one in effect, in mm/min.
    wanted: f32,
    current: f32,
    /// Has to stay right in front of its move.
    arc: Option<Op>,
}

impl Rewriter {
    fn new(layer: &Layer, current: f32) -> Self {
        Self {
            ops: Vec::with_capacity(layer.ops.len() + 16),
            wanted: layer.start.feedrate,
            current,
            arc: None,
        }
    }

    fn set_speed(&mut self, speed: f32) {
        if speed != self.current {
            self.current = speed;
            self.ops.push(Cmd::Feedrate(speed).into());
        }
    }

    /// Adds an op that is an effect of raw text.
    fn copy_effect(&mut self, op: Op) {
        if op.is_feedrate()
            && let Cmd::Feedrate(v) = op.cmd()
        {
            (self.wanted, self.current) = (v, v);
        }
        self.ops.push(op);
    }

    /// Adds an op, with a move running at `speed` or else as it was meant.
    fn copy(&mut self, op: Op, speed: Option<f32>) {
        if op.is_move() {
            self.set_speed(speed.unwrap_or(self.wanted));
            self.ops.extend(self.arc.take());
            self.ops.push(op);
            return;
        }
        match op.cmd() {
            Cmd::Feedrate(v) => self.wanted = v,
            Cmd::Arc { .. } => self.arc = Some(op),
            Cmd::Filament { .. } => {
                self.set_speed(self.wanted);
                self.ops.push(op);
            }
            // Raw text may move at the last speed.
            Cmd::Raw { .. } => {
                self.set_speed(self.wanted);
                self.ops.push(op);
            }
            _ => self.ops.push(op),
        }
    }

    /// The layers after this one rely on the speed they were made for.
    fn finish(mut self) -> (Vec<Op>, f32) {
        self.set_speed(self.wanted);
        (self.ops, self.current)
    }
}
