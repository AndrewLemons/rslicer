//! The motion planner of the firmware: how fast each move enters, cruises and leaves, and how long it takes.
//!
//! Marlin and its relatives plan with trapezoids over a queue of moves, limited at corners by a jerk per axis or by
//! junction deviation. Klipper looks ahead without a fixed queue, limits corners by a square corner velocity, and
//! reserves a part of each acceleration for cruising.

use rslicer_config::enums::GcodeFlavor;

use super::limits::{E, Limits, X, Y, Z};

/// Moves that Marlin's queue holds.
const QUEUE: usize = 64;
/// The queue is planned when this many moves have gathered, not after each one as firmware does.
const REFRESH: usize = QUEUE * 4;
/// Slower than this, the last move counts as standing still, in mm/s.
const STILL: f64 = 1e-4;

/// Which op of which layer a move belongs to.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Origin {
    pub layer: u32,
    pub op: u32,
    pub preparing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    Print,
    Travel,
}

/// One chord of an arc that the firmware runs without treating the chords as corners.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SmoothArc {
    pub radius: f64,
    pub enter: [f64; 2],
    pub exit: [f64; 2],
    pub first: bool,
    pub last: bool,
}

/// A straight move to plan.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Motion {
    /// mm along X, Y, Z and E
    pub delta: [f64; 4],
    /// mm/s
    pub feedrate: f64,
    pub purpose: Purpose,
    pub arc: Option<SmoothArc>,
    pub origin: Origin,
}

#[derive(Clone, Copy, Debug, Default)]
struct Block {
    distance: f64,
    acceleration: f64,
    /// Speeds in mm/s. While Klipper's backward pass runs, `entry` and `exit` hold squares.
    entry: f64,
    cruise: f64,
    exit: f64,
    max_entry: f64,
    /// Speed from which the machine can stop at once.
    safe: f64,
    /// Can reach its cruise speed from standstill.
    nominal: bool,
    changed: bool,
    /// Planned cruise speed, below `cruise` if the move is too short.
    peak: f64,
    klipper: Klipper,
    origin: Origin,
}

/// What only Klipper's planner needs.
#[derive(Clone, Copy, Debug, Default)]
struct Klipper {
    junction_deviation: f64,
    /// Change of v² over the move that leaves room for cruising.
    smooth_delta: f64,
    max_smooth_entry: f64,
    peak_cruise: f64,
}

/// The last move that was planned.
#[derive(Clone, Copy, Debug, Default)]
struct Last {
    feedrate: f64,
    safe: f64,
    axes: [f64; 4],
    exit: [f64; 3],
    unit: [f64; 4],
}

pub(crate) struct Planner {
    flavor: GcodeFlavor,
    pub limits: Limits,
    /// Which of the machine's nozzle slots is active.
    pub slot: usize,
    pub flow_factor: f64,
    queue: Vec<Block>,
    last: Last,
    /// Seconds of motion left before Klipper plans its queue.
    klipper_flush: f64,
    /// Klipper's queue is filling up after a stop.
    klipper_priming: bool,
}

fn sqr(v: f64) -> f64 {
    v * v
}

fn dot<const N: usize>(a: [f64; N], b: [f64; N]) -> f64 {
    let mut sum = 0.0;
    for i in 0..N {
        sum += a[i] * b[i];
    }
    sum
}

fn normalized<const N: usize>(v: [f64; N]) -> [f64; N] {
    let length = dot(v, v).sqrt();
    if length > 0.0 { v.map(|c| c / length) } else { v }
}

/// Highest speed from which `target` can be reached within `distance`.
fn max_speed(acceleration: f64, target: f64, distance: f64) -> f64 {
    (sqr(target) + 2.0 * acceleration * distance).max(0.0).sqrt()
}

impl Planner {
    pub fn new(flavor: GcodeFlavor, limits: Limits) -> Self {
        Self {
            flavor,
            limits,
            slot: 0,
            flow_factor: 1.0,
            queue: Vec::with_capacity(REFRESH + 1),
            last: Last::default(),
            klipper_flush: 1.0,
            klipper_priming: true,
        }
    }

    fn is_klipper(&self) -> bool {
        self.flavor == GcodeFlavor::Klipper
    }

    /// The first layer that moves in the queue belong to.
    pub fn oldest_layer(&self) -> Option<u32> {
        self.queue.first().map(|b| b.origin.layer)
    }

    pub fn needs_planning(&self) -> bool {
        if self.is_klipper() { self.klipper_flush <= 0.0 } else { self.queue.len() > REFRESH }
    }

    /// Klipper estimates how much it must queue from the older cruising parameter, too.
    pub fn set_accel_to_decel(&mut self, value: Option<f64>) {
        if self.klipper_priming {
            match (self.limits.accel_to_decel, value) {
                (Some(_), None) => self.klipper_flush -= 1.0,
                (None, Some(_)) => self.klipper_flush += 1.0,
                _ => {}
            }
        }
        self.limits.accel_to_decel = value;
    }

    /// Adds a move, which has some length.
    // Orca: GCodeProcessor.cpp::GCodeProcessor::process_G1
    pub fn add(&mut self, motion: &Motion) {
        let klipper = self.is_klipper();
        let limits = &self.limits;
        let d = motion.delta;
        let xyz = [d[X], d[Y], d[Z]];
        let length_sq = dot(xyz, xyz);
        let filament_only = length_sq == 0.0;
        let distance = if filament_only { d[E].abs() } else { length_sq.sqrt() };
        let inv = 1.0 / distance;
        let still_xy = d[X] == 0.0 && d[Y] == 0.0;

        let min_feedrate = if d[E] == 0.0 { limits.min_travel } else { limits.min_extrude };
        let mut cruise = motion.feedrate.max(min_feedrate);
        let mut enter = if filament_only { [0.0; 3] } else { xyz.map(|c| c * inv) };
        let mut exit = enter;
        let last = self.last;
        if let Some(arc) = &motion.arc {
            if arc.first {
                enter = [arc.enter[0], arc.enter[1], 0.0];
            }
            if arc.last {
                exit = [arc.exit[0], arc.exit[1], 0.0];
            }
            cruise = cruise.min((limits.acceleration * arc.radius).sqrt());
        } else if !klipper && !still_xy && (last.exit[X] != 0.0 || last.exit[Y] != 0.0) {
            // A shallow corner is taken for a piece of a curve, and centripetal acceleration limits the speed.
            let v1 = normalized([last.exit[X], last.exit[Y]]);
            let v2 = normalized([enter[X], enter[Y]]);
            let turn = (v2[0] - v1[0]).hypot(v2[1] - v1[1]);
            if turn > 1e-5 && turn < 0.5 {
                // The chord between two unit vectors is twice the sine of half their angle.
                let radius = d[X].hypot(d[Y]) / turn;
                cruise = cruise.min((limits.acceleration * radius).sqrt());
            }
        }
        if klipper && !filament_only {
            let max = limits.speed(self.slot, X);
            if max > 0.0 {
                cruise = cruise.min(max);
            }
        }

        // Klipper limits the extruder where it moves on its own, not while printing.
        let limit_extruder = !klipper || d[E] < 0.0 || still_xy;
        let is_limited = |axis: usize| (axis != E || limit_extruder) && (!klipper || axis == Z || axis == E);
        let mut axes = d.map(|c| cruise * c * inv);
        axes[E] *= self.flow_factor;
        let mut factor = 1.0_f64;
        for (axis, v) in axes.iter().enumerate() {
            let max = limits.speed(self.slot, axis);
            if *v != 0.0 && max != 0.0 && is_limited(axis) {
                factor = factor.min(max / v.abs());
            }
        }
        cruise *= factor;
        axes = axes.map(|v| v * factor);

        let mut acceleration = match (klipper, motion.purpose) {
            (true, _) if filament_only => {
                let max = limits.max_acceleration(self.slot, E);
                if max > 0.0 { max } else { limits.retract_acceleration }
            }
            (true, _) => limits.acceleration,
            (false, Purpose::Travel) => limits.travel_acceleration,
            (false, Purpose::Print) if filament_only => limits.retract_acceleration,
            (false, Purpose::Print) => limits.acceleration,
        };
        for (axis, delta) in d.iter().enumerate() {
            let share = delta.abs() * inv;
            let max = limits.max_acceleration(self.slot, axis);
            if is_limited(axis) && !(klipper && max <= 0.0) && acceleration * share > max {
                acceleration = max / share;
            }
        }

        let mut block = Block { distance, acceleration, cruise, origin: motion.origin, ..Block::default() };
        let unit = normalized(d);
        let has_last = !self.queue.is_empty() && last.feedrate > STILL;
        let safe;
        let junction;
        if klipper {
            let smooth = match limits.accel_to_decel {
                Some(a) => limits.acceleration.min(a),
                None => limits.acceleration * (1.0 - limits.cruise_ratio),
            };
            block.klipper.smooth_delta = 2.0 * distance * acceleration.min(smooth);
            if limits.jerk[X] > 0.0 && limits.acceleration > 0.0 {
                block.klipper.junction_deviation =
                    sqr(limits.jerk[X]) * (std::f64::consts::SQRT_2 - 1.0) / limits.acceleration;
            }
            safe = 0.0;
            junction = match self.queue.last() {
                Some(previous) if has_last && !filament_only && last.exit != [0.0; 3] => {
                    klipper_corner(&block, axes, previous, &last)
                }
                _ => 0.0,
            };
        } else if self.flavor == GcodeFlavor::Marlin2 && limits.junction_deviation > 0.0 {
            safe = 0.0;
            junction = if has_last { self.junction_deviation_corner(&block, unit, &last) } else { 0.0 };
        } else {
            let jerk = self.limits.jerk;
            safe = axes
                .iter()
                .zip(jerk)
                .filter(|(v, max)| v.abs() > *max)
                .fold(cruise, |safe, (_, max)| safe.min(max));
            junction = match &motion.arc {
                _ if !has_last => safe,
                Some(arc) if !arc.first => last.feedrate.min(cruise),
                _ => jerk_corner(cruise, safe, enter, axes[E], &last, jerk),
            };
        }

        let allowable = max_speed(acceleration, safe, distance);
        block.entry = junction.min(allowable);
        block.exit = safe;
        block.safe = safe;
        block.max_entry = junction;
        if klipper
            && has_last
            && let Some(previous) = self.queue.last()
        {
            block.max_entry =
                junction.min(max_speed(previous.acceleration, previous.max_entry, previous.distance));
            block.klipper.max_smooth_entry =
                sqr(block.max_entry).min(previous.klipper.max_smooth_entry + previous.klipper.smooth_delta);
        }
        block.nominal = cruise <= allowable;
        block.changed = true;
        self.last = Last { feedrate: cruise, safe, axes, exit, unit };
        self.queue.push(block);
        if klipper && self.queue.len() > 1 && cruise > 0.0 {
            self.klipper_flush -= distance / cruise;
        }
    }

    /// Corner speed with Marlin's junction deviation.
    // Orca: GCodeProcessor.cpp::GCodeProcessor::calc_vmax_junction_deviation
    fn junction_deviation_corner(&self, block: &Block, unit: [f64; 4], last: &Last) -> f64 {
        // Counts from the reversed direction: -1 goes straight on, 1 doubles back.
        let cos = -dot(last.unit, unit);
        if cos > 0.999_999 {
            return 0.0;
        }
        let cos = cos.max(-0.999_999);
        let sin_half = (0.5 * (1.0 - cos)).sqrt();
        let change = normalized([0, 1, 2, 3].map(|i| unit[i] - last.unit[i]));
        let mut acceleration = block.acceleration;
        for (axis, share) in change.iter().enumerate() {
            let max = self.limits.max_acceleration(self.slot, axis);
            if *share != 0.0 && max > 0.0 {
                acceleration = acceleration.min(max / share.abs());
            }
        }
        let mut v2 = acceleration * self.limits.junction_deviation * sin_half / (1.0 - sin_half);
        if block.distance < 1.0 && cos < -std::f64::consts::FRAC_1_SQRT_2 {
            // Short moves around a shallow corner count as an arc. This is Marlin's approximation of the arc cosine,
            // which is off by up to 0.03 rad and never below that.
            let t = -cos;
            let asin =
                [84.314_662_02, -242.719_962_7, 262.813_056_2, -131.112_347_7, 29.661_539_56, -1.451_838_349]
                    .iter()
                    .fold(0.0, |sum, c| sum * t + c)
                    * t
                    + 0.032_843_707;
            let theta = std::f64::consts::FRAC_PI_2 - asin;
            v2 = v2.min(block.distance * acceleration / theta);
        }
        v2.min(sqr(block.cruise)).min(sqr(last.feedrate)).sqrt()
    }

    /// Stops the machine: plans all queued moves up to a standstill. Reports the time of each.
    // Orca: GCodeProcessor.cpp::GCodeProcessor::simulate_st_synchronize
    pub fn synchronize(&mut self, report: impl FnMut(Origin, f64)) {
        // Marlin's estimate leaves a lone move in the queue.
        if self.is_klipper() || self.queue.len() > 1 {
            self.plan(false, report);
        }
        self.restart_klipper();
    }

    fn restart_klipper(&mut self) {
        self.klipper_flush = if self.limits.accel_to_decel.is_some() { 2.0 } else { 1.0 };
        self.klipper_priming = true;
    }

    /// Plans the queue and takes out the moves whose speeds are final: all of them unless `lazy`.
    // Orca: GCodeProcessor.cpp::GCodeProcessor::TimeMachine::calculate_time
    pub fn plan(&mut self, lazy: bool, mut report: impl FnMut(Origin, f64)) {
        let done = if self.is_klipper() {
            self.klipper_flush = if self.limits.accel_to_decel.is_some() { 0.25 } else { 0.15 };
            self.klipper_priming = false;
            plan_klipper(&mut self.queue, lazy)
        } else {
            plan_marlin(&mut self.queue);
            if lazy { self.queue.len().saturating_sub(QUEUE) } else { self.queue.len() }
        };
        for block in self.queue.drain(..done) {
            report(block.origin, block.time());
        }
        if !self.is_klipper()
            && let Some(first) = self.queue.first_mut()
        {
            first.max_entry = first.entry;
        }
    }
}

/// Corner speed within the jerk that each axis allows.
// Orca: GCodeProcessor.cpp::GCodeProcessor::process_G1
fn jerk_corner(cruise: f64, safe: f64, enter: [f64; 3], e: f64, last: &Last, max: [f64; 4]) -> f64 {
    let slower = last.feedrate.min(cruise);
    let exit_speed = if last.feedrate > cruise { cruise } else { last.feedrate };
    let mut jerk = [0, 1, 2].map(|i| (cruise * enter[i] - exit_speed * last.exit[i]).abs());
    let mut factor = 1.0;
    let mut limited = false;
    for axis in 0..3 {
        if jerk[axis] > max[axis] {
            factor *= max[axis] / jerk[axis];
            jerk = jerk.map(|j| j * factor);
            limited = true;
        }
    }
    let scale = if limited { factor } else { 1.0 };
    let exit_e =
        if last.feedrate > cruise { last.axes[E] * cruise / last.feedrate } else { last.axes[E] } * scale;
    let entry_e = e * scale;
    // In the same direction the speeds differ by their difference; in a reversal, the axis stops in between.
    let jerk_e =
        if exit_e * entry_e > 0.0 { (exit_e - entry_e).abs() } else { exit_e.abs().max(entry_e.abs()) };
    if jerk_e > max[E] {
        factor *= max[E] / jerk_e;
        limited = true;
    }
    let junction = if limited { slower * factor } else { slower };
    // Where the machine can stop and start faster than it can go round the corner, it does.
    let threshold = junction * 0.99;
    if last.safe > threshold && safe > threshold { safe } else { junction }
}

/// Corner speed with Klipper's square corner velocity.
// Orca: GCodeProcessor.cpp::GCodeProcessor::calc_vmax_junction_deviation
fn klipper_corner(block: &Block, axes: [f64; 4], previous: &Block, last: &Last) -> f64 {
    let mut limit = sqr(block.cruise.min(last.feedrate));
    let ratio_change = (axes[E] / block.cruise - last.axes[E] / last.feedrate).abs();
    if ratio_change > 0.0 {
        // Klipper's instantaneous corner velocity of the extruder defaults to 1 mm/s.
        limit = limit.min(sqr(1.0 / ratio_change));
    }
    let direction = |a: [f64; 4]| normalized([a[X], a[Y], a[Z]]);
    let cos = (-dot(direction(last.axes), direction(axes))).clamp(-1.0, 1.0);
    let sin_half = (0.5 * (1.0 - cos)).sqrt();
    let cos_half = (0.5 * (1.0 + cos)).sqrt();
    if sin_half < 1.0 && cos_half > 0.0 {
        let radius = sin_half / (1.0 - sin_half);
        let half_tan = 0.5 * sin_half / cos_half;
        for b in [block, previous] {
            limit = limit
                .min(radius * b.klipper.junction_deviation * b.acceleration)
                .min(half_tan * b.distance * b.acceleration);
        }
    }
    limit.sqrt()
}

impl Block {
    fn time(&self) -> f64 {
        if self.peak <= 0.0 {
            return 0.0;
        }
        let mut time = self.distance / self.peak;
        if self.acceleration > 0.0 {
            let ramps = sqr(self.peak - self.entry) + sqr(self.peak - self.exit);
            time += ramps / (2.0 * self.acceleration * self.peak);
        }
        time
    }

    // Orca: GCodeProcessor.cpp::GCodeProcessor::TimeBlock::calculate_trapezoid
    fn set_peak(&mut self) {
        self.peak = self.cruise;
        if self.acceleration > 0.0 {
            let ramps =
                (2.0 * sqr(self.cruise) - sqr(self.entry) - sqr(self.exit)) / (2.0 * self.acceleration);
            if ramps > self.distance {
                let peak_sq = self.acceleration * self.distance + 0.5 * (sqr(self.entry) + sqr(self.exit));
                self.peak = peak_sq.sqrt().max(self.entry.max(self.exit));
            }
        }
    }
}

fn plan_marlin(queue: &mut [Block]) {
    for i in (1..queue.len()).rev() {
        let [current, next] = &mut queue[i - 1..=i] else { unreachable!() };
        if current.entry != current.max_entry || next.changed {
            let entry = if current.nominal {
                current.max_entry
            } else {
                current.max_entry.min(max_speed(current.acceleration, next.entry, current.distance))
            };
            if current.entry != entry {
                current.entry = entry;
                current.changed = true;
            }
        }
    }
    for i in 1..queue.len() {
        let [previous, current] = &mut queue[i - 1..=i] else { unreachable!() };
        if !previous.nominal && previous.entry < current.entry {
            let entry = max_speed(previous.acceleration, previous.entry, previous.distance);
            if entry < current.entry {
                current.entry = entry;
                current.changed = true;
            }
        }
    }
    for i in 0..queue.len() {
        let next = queue.get(i + 1).map(|b| (b.entry, b.changed));
        let block = &mut queue[i];
        let (exit, next_changed) = next.unwrap_or((block.safe, true));
        if block.changed || next_changed {
            block.exit = exit;
            block.set_peak();
            block.changed = false;
        }
    }
}

/// Plans backward from a standstill at the end of the queue. If `lazy`, returns the number of moves whose speed no
/// later move can change.
// Orca: GCodeProcessor.cpp::GCodeProcessor::TimeMachine::plan_klipper
fn plan_klipper(queue: &mut [Block], lazy: bool) -> usize {
    let mut done = queue.len();
    let mut searching = lazy;
    let (mut next_start, mut next_smooth_start, mut peak_cruise) = (0.0, 0.0, 0.0);
    // Moves that cannot accelerate wait for the speed of the one before.
    let mut pending = 0;
    for i in (0..queue.len()).rev() {
        let block = &mut queue[i];
        let reachable = next_start + 2.0 * block.distance * block.acceleration;
        let start = sqr(block.max_entry).min(reachable);
        let smooth_reachable = next_smooth_start + block.klipper.smooth_delta;
        let smooth_start = block.klipper.max_smooth_entry.min(smooth_reachable);
        let mut cruise = -1.0;
        pending += 1;
        if smooth_start < smooth_reachable {
            if smooth_start + block.klipper.smooth_delta > next_smooth_start || pending > 1 {
                if searching && peak_cruise > 0.0 {
                    done = i;
                    searching = false;
                }
                peak_cruise = sqr(block.cruise).min(0.5 * (smooth_start + smooth_reachable));
            }
            cruise = (0.5 * (start + reachable)).min(sqr(block.cruise)).min(peak_cruise);
            pending = 0;
        }
        block.entry = start;
        block.exit = next_start;
        block.peak = cruise;
        block.klipper.peak_cruise = peak_cruise;
        next_start = start;
        next_smooth_start = smooth_start;
    }
    if searching {
        return 0;
    }
    let mut previous_cruise = 0.0;
    for block in &mut queue[..done] {
        let mut cruise = block.peak;
        if cruise < 0.0 {
            cruise = f64::min(previous_cruise, block.entry);
            previous_cruise = cruise;
        } else {
            previous_cruise = block.klipper.peak_cruise;
        }
        block.entry = block.entry.min(cruise).sqrt();
        block.exit = block.exit.min(cruise).sqrt();
        block.peak = cruise.sqrt();
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planner(flavor: GcodeFlavor) -> Planner {
        let mut limits = Limits::default();
        for speeds in &mut limits.speeds {
            *speeds = vec![500.0];
        }
        for accelerations in &mut limits.accelerations {
            *accelerations = vec![1000.0];
        }
        limits.jerk = [10.0; 4];
        limits.acceleration = 1000.0;
        limits.travel_acceleration = 1000.0;
        limits.retract_acceleration = 1000.0;
        Planner::new(flavor, limits)
    }

    fn motion(x: f64, y: f64, feedrate: f64) -> Motion {
        Motion {
            delta: [x, y, 0.0, 0.0],
            feedrate,
            purpose: Purpose::Travel,
            arc: None,
            origin: Origin::default(),
        }
    }

    fn total(planner: &mut Planner) -> f64 {
        let mut time = 0.0;
        planner.plan(false, |_, t| time += t);
        time
    }

    #[test]
    fn single_move_is_a_trapezoid() {
        let mut p = planner(GcodeFlavor::MarlinLegacy);
        p.add(&motion(100.0, 0.0, 100.0));
        // From 10 to 100 mm/s and back in 0.09 s each, over 4.95 mm each
        let expected = 2.0 * 0.09 + (100.0 - 2.0 * 4.95) / 100.0;
        assert!((total(&mut p) - expected).abs() < 1e-9);
        let mut p = planner(GcodeFlavor::Klipper);
        p.limits.cruise_ratio = 0.0;
        p.add(&motion(100.0, 0.0, 100.0));
        assert!((total(&mut p) - (2.0 * 0.1 + 0.9)).abs() < 1e-9);
    }

    #[test]
    fn collinear_moves_take_as_long_as_one() {
        for flavor in [GcodeFlavor::MarlinLegacy, GcodeFlavor::Klipper, GcodeFlavor::Marlin2] {
            let (mut whole, mut parts) = (planner(flavor), planner(flavor));
            whole.limits.junction_deviation = 0.02;
            parts.limits.junction_deviation = 0.02;
            whole.add(&motion(50.0, 0.0, 120.0));
            for _ in 0..50 {
                parts.add(&motion(1.0, 0.0, 120.0));
            }
            let (whole, parts) = (total(&mut whole), total(&mut parts));
            assert!((whole - parts).abs() < 1e-3 * whole, "{flavor:?}: {whole} {parts}");
        }
    }

    #[test]
    fn corners_cost_time() {
        for flavor in [GcodeFlavor::MarlinLegacy, GcodeFlavor::Klipper, GcodeFlavor::Marlin2] {
            let time = |turn: f64| {
                let mut p = planner(flavor);
                p.limits.junction_deviation = 0.02;
                p.add(&motion(20.0, 0.0, 100.0));
                p.add(&motion(20.0 * turn.cos(), 20.0 * turn.sin(), 100.0));
                total(&mut p)
            };
            assert!(time(0.0) < time(1.0) && time(1.0) < time(2.0), "{flavor:?}");
        }
    }

    #[test]
    fn planning_in_parts_changes_little() {
        for flavor in [GcodeFlavor::MarlinLegacy, GcodeFlavor::Klipper] {
            let (mut parts, mut whole) = (planner(flavor), planner(flavor));
            let mut time = 0.0;
            for i in 0..5000 {
                let angle = f64::from(i) * 0.7;
                let m = motion(angle.cos() * 2.0, angle.sin() * 3.0, 150.0);
                whole.add(&m);
                parts.add(&m);
                if parts.needs_planning() {
                    parts.plan(true, |_, t| time += t);
                }
            }
            time += total(&mut parts);
            let whole = total(&mut whole);
            assert!((time - whole).abs() < 1e-3 * whole, "{flavor:?}: {time} {whole}");
        }
    }
}
