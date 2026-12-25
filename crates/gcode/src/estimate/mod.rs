//! Print time, by simulating the firmware's motion planner on the stream.

mod limits;
mod planner;

use std::collections::VecDeque;

use rslicer_config::PrintConfig;
use rslicer_config::enums::GcodeFlavor;
use rslicer_geometry::MM_PER_UNIT;
use rslicer_geometry::glam::DVec2;

use limits::{Limits, X, Y};
use planner::{Motion, Origin, Planner, Purpose, SmoothArc};

use crate::elegoo;
use crate::interpreter::{Dialect, extruder_of};
use crate::{Cmd, Feature, Layer, Limit, Mark, MoveKind, Section, State};

/// How fast the machine may go. Some printers have a slower, silent mode with limits of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Silent,
}

/// What the estimate depends on besides the stream.
#[derive(Clone, Debug)]
pub struct EstimateConfig {
    dialect: Dialect,
    normal: Limits,
    silent: Option<Limits>,
    /// By filament.
    extruders: Vec<usize>,
    /// Firmware retraction by extruder: length in mm, extra length when undone, and both speeds in mm/s.
    retraction: Vec<[f64; 4]>,
    /// Seconds.
    load: f64,
    unload: f64,
    tool_change: f64,
}

impl EstimateConfig {
    /// `silent` asks for a second estimate with the limits of silent mode.
    pub fn new(config: &PrintConfig, silent: bool) -> Self {
        let filaments = config.filament.filament_diameter.len().max(1);
        let r = &config.retraction;
        let own_change = elegoo::changes_filament_itself(&config.output.printer_model);
        let time = |seconds: f64| if own_change { 0.0 } else { seconds };
        Self {
            dialect: Dialect::new(config),
            normal: Limits::new(config, 0),
            silent: silent.then(|| Limits::new(config, 1)),
            extruders: (0..filaments).map(|f| extruder_of(config, f)).collect(),
            retraction: (0..config.extruders.nozzle_diameter.len().max(1))
                .map(|e| {
                    [
                        r.retraction_length.at(e),
                        r.retract_restart_extra.at(e),
                        r.retraction_speed.at(e),
                        r.deretraction_speed.at(e),
                    ]
                })
                .collect(),
            load: time(config.filament_change.machine_load_filament_time),
            unload: time(config.filament_change.machine_unload_filament_time),
            tool_change: config.filament_change.machine_tool_change_time,
        }
    }
}

/// Seconds that each op of a layer takes, by index of the op. Only moves, waits and filament changes take time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerTimes {
    pub normal: Vec<f32>,
    /// Empty unless silent mode was asked for.
    pub silent: Vec<f32>,
}

impl LayerTimes {
    pub fn total(&self) -> f64 {
        self.normal.iter().map(|&t| f64::from(t)).sum()
    }
}

/// Seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub time: f64,
    /// Part of `time` that goes by before printing starts, in the start G-code.
    pub preparing: f64,
    /// Part of `time` up to the end of the first layer.
    pub first_layer: f64,
}

/// How often the printer changed filament, and what that took in seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Changes {
    pub filament_changes: u32,
    pub extruder_changes: u32,
    pub load_time: f64,
    pub unload_time: f64,
    pub tool_change_time: f64,
}

/// Estimates a stream layer by layer.
///
/// The planner looks ahead, so the times of a layer are only known a few layers later.
pub struct Estimator {
    config: EstimateConfig,
    modes: Vec<Planner>,
    totals: Vec<Totals>,
    changes: Changes,
    pending: VecDeque<LayerTimes>,
    /// Number of the first pending layer, and whether each pending one belongs to the first layer.
    first_pending: u32,
    is_first: VecDeque<bool>,
    state: State,
    /// Physical position in mm.
    position: [f64; 3],
    /// The filament and extruder in use, if any was chosen yet.
    tool: Option<u16>,
    loaded: Vec<Option<u16>>,
    unloaded: bool,
    /// Runs start G-code, before anything has moved.
    preparing: bool,
    moved: bool,
    motions: Vec<Motion>,
    /// Of all arcs so far.
    chords: u64,
}

/// Chords of one arc at most, which is enough for a circle as wide as the largest printers.
const ARC_CHORDS: u32 = 4000;

/// Chords of all arcs together before each is cut into a few. That is more than large real files have, but short
/// lines in a file must not take minutes.
const FILE_CHORDS: u64 = 50_000_000;
const COARSE_CHORDS: u32 = 4;

impl Estimator {
    pub fn new(config: EstimateConfig) -> Self {
        let flavor = config.dialect.flavor;
        let modes: Vec<_> = std::iter::once(&config.normal)
            .chain(&config.silent)
            .map(|limits| Planner::new(flavor, limits.clone()))
            .collect();
        let extruders = config.extruders.iter().copied().max().unwrap_or(0) + 1;
        Self {
            totals: vec![Totals::default(); modes.len()],
            modes,
            changes: Changes::default(),
            pending: VecDeque::new(),
            first_pending: 0,
            is_first: VecDeque::new(),
            state: State::default(),
            position: [0.0; 3],
            tool: None,
            loaded: vec![None; extruders],
            unloaded: true,
            preparing: false,
            moved: false,
            motions: Vec::new(),
            chords: 0,
            config,
        }
    }

    /// Adds a layer. Returns the times of the layers that are complete now, in order.
    pub fn push(&mut self, layer: &Layer) -> Vec<LayerTimes> {
        let silent = if self.modes.len() > 1 { layer.ops.len() } else { 0 };
        self.pending.push_back(LayerTimes { normal: vec![0.0; layer.ops.len()], silent: vec![0.0; silent] });
        self.is_first.push_back(
            layer.section == Section::Start || (layer.section == Section::Layer && layer.index == 0),
        );
        let number = self.first_pending + self.pending.len() as u32 - 1;
        for (i, op) in layer.ops.iter().enumerate() {
            let origin = Origin { layer: number, op: i as u32, preparing: self.preparing };
            self.step(op.cmd(), origin);
            self.state.apply(*op);
        }
        let done = self.modes.iter().filter_map(Planner::oldest_layer).min().unwrap_or(number);
        self.take(done)
    }

    fn take(&mut self, before: u32) -> Vec<LayerTimes> {
        let count = (before - self.first_pending) as usize;
        self.first_pending = before;
        self.is_first.drain(..count);
        self.pending.drain(..count).collect()
    }

    /// Ends the print and returns the times of the remaining layers.
    pub fn finish(mut self) -> (Vec<LayerTimes>, Estimate) {
        self.plan(false);
        let end = self.first_pending + self.pending.len() as u32;
        let times = self.take(end);
        let silent = self.totals.get(1).copied();
        (times, Estimate { normal: self.totals[0], silent, changes: self.changes })
    }

    /// Estimates a whole print. The times are in the order of the layers.
    pub fn run(config: EstimateConfig, layers: &[Layer]) -> (Vec<LayerTimes>, Estimate) {
        let mut estimator = Self::new(config);
        let mut times = Vec::with_capacity(layers.len());
        for layer in layers {
            times.extend(estimator.push(layer));
        }
        let (rest, estimate) = estimator.finish();
        times.extend(rest);
        (times, estimate)
    }

    fn step(&mut self, cmd: Cmd, origin: Origin) {
        match cmd {
            Cmd::Move { kind, to, dz, e } => self.travel(kind, to, dz, e, origin),
            Cmd::Filament { e } => {
                self.filament(f64::from(e), f64::from(self.state.feedrate) / 60.0, origin);
            }
            Cmd::FirmwareRetract(on) => {
                let extruder = self.extruder(self.state.tool);
                let r = &self.config.retraction;
                let [length, extra, retract, unretract] = r.get(extruder).copied().unwrap_or(r[0]);
                if on {
                    self.filament(-length, retract, origin);
                } else {
                    self.filament(length + extra, if unretract > 0.0 { unretract } else { retract }, origin);
                }
            }
            Cmd::Line(line) => {
                // The time to prepare ends where printing begins.
                self.preparing = line.feature == Feature::Custom && (!self.moved || self.preparing);
            }
            Cmd::Tool(tool) => self.change_filament(tool, origin),
            Cmd::Acceleration { print, travel, retract } => {
                let flavor = self.config.dialect.flavor;
                for m in &mut self.modes {
                    m.limits.accelerate(flavor, print.into(), travel.into(), retract.into());
                }
            }
            Cmd::Jerk { x, y } => {
                for m in &mut self.modes {
                    m.limits.jerk[X] = x.into();
                    m.limits.jerk[Y] = y.into();
                }
            }
            Cmd::Limit(limit, value) => self.set_limit(limit, value.into()),
            Cmd::FlowFactor(factor) => self.modes.iter_mut().for_each(|m| m.flow_factor = factor.into()),
            Cmd::Dwell(seconds) => self.wait(seconds.into(), origin),
            // Klipper's macros for heating wait for all moves.
            Cmd::Temperature { wait: true, .. } if self.config.dialect.flavor == GcodeFlavor::Klipper => {
                self.wait(0.0, origin);
            }
            Cmd::Mark(Mark::Unload) => {
                self.unloaded = true;
                self.wait(0.0, origin);
            }
            _ => {}
        }
    }

    fn set_limit(&mut self, limit: Limit, value: f64) {
        // Start G-code sets the limits of normal mode; silent mode keeps its own.
        let modes = if self.moved { self.modes.len() } else { 1 };
        for m in &mut self.modes[..modes] {
            match limit {
                Limit::CruiseRatio => m.set_accel_to_decel(None),
                Limit::AccelToDecel => m.set_accel_to_decel(Some(value)),
                _ => {}
            }
            m.limits.set(limit, value);
        }
    }

    fn extruder(&self, tool: u16) -> usize {
        self.config.extruders.get(usize::from(tool)).copied().unwrap_or(0)
    }

    fn filament(&mut self, e: f64, feedrate: f64, origin: Origin) {
        if e != 0.0 && feedrate > 0.0 {
            let delta = [0.0, 0.0, 0.0, e];
            self.add(Motion { delta, feedrate, purpose: Purpose::Print, arc: None, origin });
        }
        self.moved = true;
    }

    fn travel(&mut self, kind: MoveKind, to: rslicer_geometry::Point, dz: i32, e: f32, origin: Origin) {
        self.moved = true;
        let end = to.to_mm() - self.config.dialect.offset(self.state.tool);
        let start = DVec2::new(self.position[X], self.position[Y]);
        let dz = f64::from(dz) * MM_PER_UNIT;
        self.position = [end.x, end.y, self.position[2] + dz];
        let feedrate = f64::from(self.state.feedrate) / 60.0;
        let motion = Motion {
            delta: [end.x - start.x, end.y - start.y, dz, e.into()],
            feedrate,
            purpose: if kind == MoveKind::Travel { Purpose::Travel } else { Purpose::Print },
            arc: None,
            origin,
        };
        if feedrate <= 0.0 {
            return;
        }
        match self.state.arc_to(to) {
            Some(arc) => {
                self.split_arc(&motion, arc.sweep, (start, end), arc.center.to_mm() - arc.start.to_mm());
                let mut motions = std::mem::take(&mut self.motions);
                motions.drain(..).for_each(|m| self.add(m));
                self.motions = motions;
            }
            None if motion.delta != [0.0; 4] => self.add(motion),
            None => {}
        }
    }

    /// Cuts an arc into the chords that the firmware runs.
    // Orca: GCodeProcessor.cpp::GCodeProcessor::process_G2_G3
    fn split_arc(&mut self, whole: &Motion, sweep: f64, (start, end): (DVec2, DVec2), center: DVec2) {
        let spoke = -center;
        let radius = spoke.length();
        let flat = radius * sweep.abs();
        let segments = if self.config.dialect.flavor == GcodeFlavor::Marlin2 {
            const DEVIATION: f64 = 0.02;
            const PER_SECOND: f64 = 50.0;
            let length = (8.0 * radius * DEVIATION).sqrt().min(whole.feedrate / PER_SECOND).clamp(0.1, 2.0);
            (flat / length + 0.8).floor()
        } else {
            const DEVIATION: f64 = 0.0125;
            let cos = 1.0 - DEVIATION / radius;
            if cos > 0.0 { (sweep.abs() / (2.0 * cos.acos())).ceil() } else { 1.0 }
        }
        .max(1.0) as u32;
        let segments = segments.min(if self.chords < FILE_CHORDS { ARC_CHORDS } else { COARSE_CHORDS });
        self.chords += u64::from(segments);
        // Bambu's firmware does not slow down between the chords.
        let smooth = self.config.dialect.bambu && self.config.dialect.flavor != GcodeFlavor::Klipper;
        let tangent = |spoke: DVec2| (spoke.perp() * sweep.signum()).normalize_or_zero().to_array();
        let share = 1.0 / f64::from(segments);
        let mut at = start;
        self.motions.clear();
        for i in 1..=segments {
            let next = if i == segments {
                end
            } else {
                start + center + DVec2::from_angle(sweep * share * f64::from(i)).rotate(spoke)
            };
            let arc = smooth.then(|| SmoothArc {
                radius,
                enter: tangent(spoke),
                exit: tangent(end - start - center),
                first: i == 1,
                last: i == segments,
            });
            let delta = [next.x - at.x, next.y - at.y, whole.delta[2] * share, whole.delta[3] * share];
            if delta != [0.0; 4] {
                self.motions.push(Motion { delta, arc, ..*whole });
            }
            at = next;
        }
    }

    fn add(&mut self, motion: Motion) {
        for m in &mut self.modes {
            m.add(&motion);
        }
        if self.modes[0].needs_planning() {
            self.plan(true);
        }
    }

    fn plan(&mut self, lazy: bool) {
        let (pending, first) = (&mut self.pending, self.first_pending);
        for (i, (planner, totals)) in self.modes.iter_mut().zip(&mut self.totals).enumerate() {
            let is_first = &self.is_first;
            planner.plan(lazy, |origin, time| {
                record(pending, first, is_first, i, totals, origin, time);
            });
        }
    }

    /// Lets the machine come to rest, then waits.
    fn wait(&mut self, seconds: f64, origin: Origin) {
        let (pending, first) = (&mut self.pending, self.first_pending);
        for (i, (planner, totals)) in self.modes.iter_mut().zip(&mut self.totals).enumerate() {
            let is_first = &self.is_first;
            planner.synchronize(|origin, time| {
                record(pending, first, is_first, i, totals, origin, time);
            });
            record(pending, first, is_first, i, totals, origin, seconds);
        }
    }

    // Orca: GCodeProcessor.cpp::GCodeProcessor::process_filament_change
    fn change_filament(&mut self, tool: u16, origin: Origin) {
        if self.tool == Some(tool) {
            return;
        }
        let next = self.extruder(tool);
        let (mut load, mut unload, mut change) = (false, false, false);
        match self.tool.map(|t| self.extruder(t)) {
            None => load = true,
            Some(previous) if previous == next => {
                (load, unload) = (true, true);
                self.changes.filament_changes += 1;
            }
            Some(_) => {
                change = true;
                self.changes.extruder_changes += 1;
                match self.loaded[next] {
                    None => load = true,
                    Some(t) if t != tool => {
                        (load, unload) = (true, true);
                        self.changes.filament_changes += 1;
                    }
                    Some(_) => {}
                }
            }
        }
        // Unloading a printer that holds nothing takes no time.
        let time = |on: bool, seconds: f64| if on { seconds } else { 0.0 };
        let unload = time(unload && !self.unloaded, self.config.unload);
        let load = time(load, self.config.load);
        let change = time(change, self.config.tool_change);
        self.unloaded = false;
        self.tool = Some(tool);
        self.loaded[next] = Some(tool);
        self.changes.load_time += load;
        self.changes.unload_time += unload;
        self.changes.tool_change_time += change;
        self.wait(load + unload + change, origin);
        for m in &mut self.modes {
            m.slot = next;
        }
    }
}

fn record(
    pending: &mut VecDeque<LayerTimes>,
    first: u32,
    is_first: &VecDeque<bool>,
    mode: usize,
    totals: &mut Totals,
    origin: Origin,
    time: f64,
) {
    let layer = (origin.layer - first) as usize;
    let times = &mut pending[layer];
    let times = if mode == 0 { &mut times.normal } else { &mut times.silent };
    times[origin.op as usize] += time as f32;
    totals.time += time;
    if origin.preparing {
        totals.preparing += time;
    }
    if is_first[layer] {
        totals.first_layer += time;
    }
}

/// Times of a whole print.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Estimate {
    pub normal: Totals,
    pub silent: Option<Totals>,
    pub changes: Changes,
}

#[cfg(test)]
mod tests {
    use rslicer_config::{DynamicConfig, PrintConfig, Settings};

    use super::*;

    #[test]
    fn arcs_have_a_limited_number_of_chords() {
        let config = PrintConfig::from_lookup(&DynamicConfig::defaults());
        let mut estimator = Estimator::new(EstimateConfig::new(&config, false));
        let mut chords = |radius: f64, feedrate: f64| {
            let circle = Motion {
                delta: [0.0, 0.0, 0.0, 1.0],
                feedrate,
                purpose: Purpose::Print,
                arc: None,
                origin: Origin::default(),
            };
            let sweep = std::f64::consts::TAU;
            estimator.split_arc(&circle, sweep, (DVec2::ZERO, DVec2::ZERO), DVec2::new(radius, 0.0));
            estimator.motions.len()
        };
        assert!((40..400).contains(&chords(10.0, 50.0)));
        assert_eq!(chords(1e7, 1.0), ARC_CHORDS as usize);
        while chords(1e7, 1.0) > COARSE_CHORDS as usize {}
        assert_eq!(chords(10.0, 50.0), COARSE_CHORDS as usize);
    }
}
