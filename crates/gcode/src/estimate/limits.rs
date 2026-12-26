use rslicer_config::enums::GcodeFlavor;
use rslicer_config::{List, PrintConfig};

use crate::Limit;

pub(crate) const X: usize = 0;
pub(crate) const Y: usize = 1;
pub(crate) const Z: usize = 2;
pub(crate) const E: usize = 3;

const DEFAULT_ACCELERATION: f64 = 1500.0;
const DEFAULT_TRAVEL_ACCELERATION: f64 = 1250.0;

/// Whether the firmware has an acceleration for travel moves that differs from the one for printing.
pub(crate) fn has_travel_acceleration(flavor: GcodeFlavor) -> bool {
    matches!(flavor, GcodeFlavor::Repetier | GcodeFlavor::Marlin2 | GcodeFlavor::RepRapFirmware)
}

/// What the machine can do, in mm and seconds, as set up now. Zero mostly stands for "no limit".
#[derive(Clone, Debug, Default)]
pub(crate) struct Limits {
    /// By axis, then by nozzle slot. The first slot stands in for missing ones.
    pub speeds: [Vec<f64>; 4],
    pub accelerations: [Vec<f64>; 4],
    /// Klipper's square corner velocity is the first one.
    pub jerk: [f64; 4],
    pub junction_deviation: f64,
    pub min_extrude: f64,
    pub min_travel: f64,
    pub acceleration: f64,
    pub travel_acceleration: f64,
    pub retract_acceleration: f64,
    max_acceleration: f64,
    max_travel_acceleration: f64,
    max_retract_acceleration: f64,
    /// Share of each move that Klipper wants to cruise.
    pub cruise_ratio: f64,
    /// Klipper's older parameter for the same.
    pub accel_to_decel: Option<f64>,
}

impl Limits {
    /// The configured limits, for normal mode (0) or silent mode (1).
    // Orca: GCodeProcessor.cpp::GCodeProcessor::apply_config
    pub fn new(config: &PrintConfig, mode: usize) -> Self {
        use GcodeFlavor as F;
        let flavor = config.gcode.flavor;
        // Configured limits are for firmware that reports them. The estimate for others uses the defaults.
        let configured = matches!(flavor, F::MarlinLegacy | F::Marlin2 | F::Klipper | F::RepRapFirmware);
        let defaults = rslicer_config::print::Limits::default();
        let l = if configured { &config.limits } else { &defaults };
        // Lists hold a normal and a silent value for each nozzle slot.
        let slots = |list: &List<f64>| {
            (0..list.len().div_ceil(2).max(1)).map(|slot| list.at(2 * slot + mode)).collect()
        };
        let mut limits = Self {
            cruise_ratio: 0.5,
            speeds: [
                slots(&l.max_speed.x),
                slots(&l.max_speed.y),
                slots(&l.max_speed.z),
                slots(&l.max_speed.e),
            ],
            accelerations: [
                slots(&l.max_acceleration.x),
                slots(&l.max_acceleration.y),
                slots(&l.max_acceleration.z),
                slots(&l.max_acceleration.e),
            ],
            jerk: [
                l.max_jerk.x.at(mode),
                l.max_jerk.y.at(mode),
                l.max_jerk.z.at(mode),
                l.max_jerk.e.at(mode),
            ],
            junction_deviation: l.max_junction_deviation.at(mode),
            max_acceleration: l.max_acceleration.extruding.at(mode),
            max_retract_acceleration: l.max_acceleration.retracting.at(mode),
            ..Self::default()
        };
        if flavor != F::RepRapFirmware {
            limits.min_extrude = l.min_extruding_speed.at(mode);
            limits.min_travel = l.min_travel_speed.at(mode);
        }
        if has_travel_acceleration(flavor) {
            limits.max_travel_acceleration = l.max_acceleration.travel.at(mode);
        }
        let or = |v: f64, default| if v > 0.0 { v } else { default };
        limits.acceleration = or(limits.max_acceleration, DEFAULT_ACCELERATION);
        limits.retract_acceleration = or(limits.max_retract_acceleration, DEFAULT_ACCELERATION);
        limits.travel_acceleration = or(limits.max_travel_acceleration, DEFAULT_TRAVEL_ACCELERATION);
        limits
    }

    pub fn speed(&self, slot: usize, axis: usize) -> f64 {
        let slots = &self.speeds[axis];
        slots.get(slot).or(slots.first()).copied().unwrap_or(0.0)
    }

    pub fn max_acceleration(&self, slot: usize, axis: usize) -> f64 {
        let slots = &self.accelerations[axis];
        slots.get(slot).or(slots.first()).copied().unwrap_or(0.0)
    }

    /// Sets the accelerations that are not zero. Most firmware caps them at its maximum.
    pub fn accelerate(&mut self, flavor: GcodeFlavor, print: f64, travel: f64, retract: f64) {
        let cap = |v: f64, max: f64| if max > 0.0 && flavor != GcodeFlavor::Klipper { v.min(max) } else { v };
        if print > 0.0 {
            self.acceleration = cap(print, self.max_acceleration);
        }
        if travel > 0.0 {
            self.travel_acceleration = cap(travel, self.max_travel_acceleration);
        }
        if retract > 0.0 {
            self.retract_acceleration = cap(retract, self.max_retract_acceleration);
        }
    }

    /// Changes a limit for all slots.
    pub fn set(&mut self, limit: Limit, value: f64) {
        let set = |slots: &mut Vec<f64>| {
            if slots.is_empty() {
                slots.push(value);
            }
            slots.fill(value);
        };
        match limit {
            Limit::MaxSpeedX => set(&mut self.speeds[X]),
            Limit::MaxSpeedY => set(&mut self.speeds[Y]),
            Limit::MaxSpeedZ => set(&mut self.speeds[Z]),
            Limit::MaxSpeedE => set(&mut self.speeds[E]),
            Limit::MaxAccelerationX => set(&mut self.accelerations[X]),
            Limit::MaxAccelerationY => set(&mut self.accelerations[Y]),
            Limit::MaxAccelerationZ => set(&mut self.accelerations[Z]),
            Limit::MaxAccelerationE => set(&mut self.accelerations[E]),
            Limit::JerkZ => self.jerk[Z] = value,
            Limit::JerkE => self.jerk[E] = value,
            Limit::MinExtrudeSpeed => self.min_extrude = value,
            Limit::MinTravelSpeed => self.min_travel = value,
            Limit::JunctionDeviation => self.junction_deviation = value,
            Limit::CruiseRatio => {
                self.cruise_ratio = value;
                self.accel_to_decel = None;
            }
            Limit::AccelToDecel => self.accel_to_decel = Some(value),
        }
    }
}
