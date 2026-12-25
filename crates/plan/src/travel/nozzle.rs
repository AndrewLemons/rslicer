use std::f64::consts::TAU;

use rslicer_config::PrintConfig;
use rslicer_config::enums::{ArcFitting, GcodeFlavor, LiftType};
use rslicer_gcode::variables::Tracked;
use rslicer_gcode::{Cmd, Dialect, Interpreter, Layer, Limit, Line, Mark, MoveKind, Section, State};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{EPSILON, Path, Point, UNITS_PER_MM, Vector, mm_to_units, units_to_mm};

use super::FilamentMotion;

/// Wiping slower than this only leaves a blob, in mm/s.
const MIN_WIPE_SPEED: f64 = 10.0;
/// Segments of a full circle written as straight lines.
const CIRCLE_SEGMENTS: (f64, f64) = (8.0, 128.0);
const EPS: i32 = EPSILON;

/// Why filament is retracted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Travel,
    FilamentChange,
}

/// How a retraction is done.
#[derive(Clone, Copy, Debug)]
pub struct Retraction {
    pub purpose: Purpose,
    /// How the next travel rises, if it may.
    pub lift: Option<LiftType>,
    /// Rise right here, because custom G-code follows.
    pub lift_now: bool,
    /// mm/s for wiping.
    pub wipe_speed: f64,
    /// Whether what a wipe leaves over is retracted in place.
    pub rest: bool,
}

/// How far a filament is pulled back.
#[derive(Clone, Copy, Debug, Default)]
struct Pulled {
    length: f64,
    /// mm to add when it is pushed forward again.
    extra: f64,
}

/// The nozzle: where it is, how far filament is pulled back and what the machine was told last.
///
/// Everything that moves goes through here and ends up in the current [`Layer`]. Commands that change nothing are
/// left out.
// Orca: GCodeWriter.cpp::GCodeWriter
pub struct Nozzle {
    layer: Layer,
    /// After the last op of `layer`.
    state: State,
    interpreter: Interpreter,
    filaments: Vec<FilamentMotion>,
    /// By [`FilamentMotion::feed`].
    // Orca: Extruder.cpp::Extruder::m_share_retracted
    pulled: Vec<Pulled>,
    filament: Option<usize>,

    /// Custom G-code may have left the nozzle anywhere.
    lost: bool,
    /// Height that lifts count from. It is the layer's as soon as the layer starts, although the nozzle gets there only
    /// with the next travel. Where the nozzle really is, `state` says: whether a travel sinks depends on that alone.
    z: i32,
    /// Highest point printed so far, on any object.
    printed_top: Option<i32>,
    /// Print height of the layer.
    layer_z: i32,
    /// The nozzle has not yet gone to the layer's height.
    has_to_rise: bool,
    /// How much of `z` is lift.
    lifted: i32,
    /// A lift that the next travel does.
    lift: Option<(i32, LiftType)>,
    first_layer: bool,
    /// Lines printed last, for wiping. Starts where the nozzle was when they ended.
    wipe: Vec<Point>,
    /// Highest point of the last lines without a travel between them. Lines that follow a surface rise and fall.
    wipe_top: i32,

    flavor: GcodeFlavor,
    cruise_ratio: Option<f32>,
    firmware_retraction: bool,
    absolute_e: bool,
    arcs: bool,
    /// Units.
    resolution: f64,
}

impl Nozzle {
    pub fn new(config: &PrintConfig, filaments: Vec<FilamentMotion>) -> Self {
        let interpreter = Interpreter::new(Dialect::new(config));
        let state = interpreter.state().clone();
        let flavor = config.output.gcode_flavor;
        let decel = config.travel.accel_to_decel_factor.fraction();
        Self {
            layer: Layer::new(Section::Start, 0, 0.0, 0.0, state.clone()),
            state,
            interpreter,
            pulled: vec![Pulled::default(); filaments.iter().map(|f| f.feed + 1).max().unwrap_or(0)],
            filaments,
            filament: None,
            lost: true,
            z: 0,
            printed_top: None,
            layer_z: 0,
            has_to_rise: false,
            lifted: 0,
            lift: None,
            first_layer: true,
            wipe: Vec::new(),
            wipe_top: 0,
            flavor,
            cruise_ratio: (flavor == GcodeFlavor::Klipper && config.travel.accel_to_decel_enable)
                .then_some((1.0 - decel) as f32),
            firmware_retraction: config.retraction.use_firmware_retraction,
            absolute_e: !config.output.use_relative_e_distances,
            arcs: config.output.enable_arc_fitting != ArcFitting::Disabled,
            resolution: config.output.resolution * UNITS_PER_MM,
        }
    }

    /// Starts the next layer of the stream and returns the finished one.
    pub fn next_layer(&mut self, section: Section, index: u32, z: f64, height: f32) -> Layer {
        std::mem::replace(&mut self.layer, Layer::new(section, index, z, height, self.state.clone()))
    }

    pub fn layer_mut(&mut self) -> &mut Layer {
        &mut self.layer
    }

    pub fn into_layer(self) -> Layer {
        self.layer
    }

    pub fn push(&mut self, cmd: Cmd) {
        let op = cmd.into();
        self.state.apply(op);
        self.layer.ops.push(op);
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// The position in plate coordinates, unless custom G-code may have changed it.
    pub fn position(&self) -> Option<Point> {
        (!self.lost).then_some(self.state.pos)
    }

    /// The last known position in plate coordinates.
    pub fn last_position(&self) -> Point {
        self.state.pos
    }

    /// Height in units that moves count from.
    pub fn z(&self) -> i32 {
        self.z
    }

    /// The lowest and the highest that the nozzle can be during a travel to a height in units, in mm.
    pub fn travel_heights(&self, to: i32) -> [f64; 2] {
        let now = self.state.z;
        let top = self.z.max(to) + self.lift.map_or(0, |(height, _)| height);
        [self.z.min(to).min(now), top.max(now)].map(units_to_mm)
    }

    /// Height in units that clears everything printed so far, also when lifts are off: to slide over the top of a
    /// finished object, which may have warped or have blobs, could knock it off the bed.
    pub fn safe_z(&self) -> i32 {
        /// In mm. As much as presets usually lift.
        const LEAST: f64 = 0.4;
        self.printed_top.unwrap_or(0) + mm_to_units(self.motion().lift.max(LEAST))
    }

    pub fn layer_z(&self) -> i32 {
        self.layer_z
    }

    pub fn is_lifted(&self) -> bool {
        self.lifted > EPS && self.z > self.layer_z + EPS
    }

    /// Whether the nozzle will rise with the next travel.
    pub fn will_lift(&self) -> bool {
        self.lift.is_some()
    }

    pub fn has_to_rise(&self) -> bool {
        self.has_to_rise
    }

    pub fn filament(&self) -> Option<usize> {
        self.filament
    }

    /// Settings of the filament in use, or of the first one.
    pub fn motion(&self) -> &FilamentMotion {
        &self.filaments[self.filament.unwrap_or(0)]
    }

    pub fn motion_of(&self, filament: usize) -> &FilamentMotion {
        &self.filaments[filament]
    }

    pub fn pulled(&self, filament: usize) -> f64 {
        self.pulled[self.filaments[filament].feed].length
    }

    pub fn set_filament(&mut self, filament: usize) {
        self.filament = Some(filament);
    }

    /// No filament is loaded.
    pub fn unload(&mut self) {
        self.filament = None;
    }

    /// Sets the height that the first moves count from.
    pub fn start_at(&mut self, z: i32) {
        self.z = z;
    }

    /// Custom G-code may have moved the nozzle.
    pub fn lose_position(&mut self) {
        self.lost = true;
        // The nozzle is no longer where those lines ended.
        self.wipe.clear();
    }

    /// The lines that a wipe goes back over, starting at the nozzle, in plate coordinates.
    pub fn set_wipe(&mut self, path: impl IntoIterator<Item = Point>) {
        self.wipe.clear();
        self.wipe.extend(path);
    }

    /// Sets the print height in units. The nozzle goes there with its next travel.
    pub fn enter_layer(&mut self, z: i32, first: bool) {
        self.layer_z = z;
        self.z = z;
        self.has_to_rise = true;
        self.first_layer = first;
    }

    /// Prints at another height than the layer's from now on, for sublayers.
    pub fn set_layer_z(&mut self, z: i32) {
        self.layer_z = z;
    }

    pub fn would_move_to(&self, z: i32) -> bool {
        match self.lifted {
            0 => (self.z - z).abs() >= EPS,
            lifted => !(self.z - lifted..=self.z).contains(&z),
        }
    }

    /// Variables for templates.
    pub fn tracked(&self) -> Tracked {
        let at = self.state.pos.to_mm();
        let pulled = || self.filaments.iter().map(|f| self.pulled[f.feed]);
        Tracked {
            position: [at.x, at.y, units_to_mm(self.z)],
            e_position: self.absolute_e.then(|| vec![0.0; self.filaments.len()]),
            e_retracted: pulled().map(|p| p.length).collect(),
            e_restart_extra: pulled().map(|p| p.extra).collect(),
        }
    }

    pub fn lift_height(&self) -> f64 {
        units_to_mm(self.lifted)
    }

    /// Takes over what a template says it did with the filaments.
    pub fn set_tracked(&mut self, tracked: &Tracked) {
        let before = self.tracked();
        let now = tracked.e_retracted.iter().zip(&tracked.e_restart_extra);
        let before = before.e_retracted.iter().zip(&before.e_restart_extra);
        for ((filament, now), before) in self.filaments.iter().zip(now).zip(before) {
            // Filaments may share a feed, and a template sets only one of them.
            if now != before {
                self.pulled[filament.feed] = Pulled { length: *now.0, extra: *now.1 };
            }
        }
    }

    /// What [`custom`](Self::custom) took so far, in bytes.
    pub fn custom_size(&self) -> usize {
        self.interpreter.custom_size()
    }

    /// Adds custom G-code with its effects. If it moves the nozzle, the next travel starts from there, but does not rely
    /// on it.
    pub fn custom(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let before = (self.state.pos, self.state.z);
        self.interpreter.sync(&self.state);
        self.interpreter.custom(&mut self.layer, text);
        if self.absolute_e && self.interpreter.is_relative_e() && self.layer.section == Section::Layer {
            // What follows counts on absolute positions, whatever the template needed.
            self.interpreter.custom(&mut self.layer, "M82\nG92 E0");
        }
        self.state.clone_from(self.interpreter.state());
        if before != (self.state.pos, self.state.z) {
            self.lose_position();
        }
        if before.1 != self.state.z {
            // What the nozzle is now above the height it had without a lift.
            let base = self.z - self.lifted;
            self.z = self.state.z;
            self.lifted = if self.lifted > 0 { (self.z - base).max(0) } else { 0 };
        }
    }

    pub fn feedrate(&mut self, mm_per_min: f64) {
        let v = mm_per_min as f32;
        if self.state.feedrate != v {
            self.push(Cmd::Feedrate(v));
        }
    }

    pub fn line(&mut self, line: Line) {
        if self.state.line != line {
            self.push(Cmd::Line(line));
        }
    }

    /// Sets acceleration in mm/s² and jerk in mm/s for the following prints or travels, up to what the machine is said
    /// to manage. Zeros leave them as they are.
    // Orca: GCodeWriter.cpp::GCodeWriter::set_acceleration_internal, set_jerk_xy, set_accel_and_jerk
    pub fn set_dynamics(&mut self, acceleration: f64, jerk: f64, travel: bool) {
        let motion = self.motion();
        let cap = |v: f64, max: f64| if max > 0.0 { v.min(max) } else { v };
        // Some firmware has a setting of its own for travels.
        let has_own =
            matches!(self.flavor, GcodeFlavor::Repetier | GcodeFlavor::Marlin2 | GcodeFlavor::RepRapFirmware);
        let own = travel && has_own;
        let whole = (acceleration + 0.5).floor();
        let max = if own { motion.max_travel_acceleration } else { motion.max_print_acceleration };
        let whole = cap(whole, max) as f32;
        let [x, y] = motion.max_jerk.map(|max| cap(jerk, max) as f32);
        let now = if own { self.state.travel_acceleration } else { self.state.print_acceleration };
        if whole > 0.0 && whole != now {
            let print = if own { 0.0 } else { whole };
            let travel = if has_own && !own { 0.0 } else { whole };
            self.push(Cmd::Acceleration { print, travel, retract: 0.0 });
            if let Some(ratio) = self.cruise_ratio.take() {
                self.push(Cmd::Limit(Limit::CruiseRatio, ratio));
            }
        }
        if jerk > 0.01 && x.min(y) != self.state.jerk {
            self.push(Cmd::Jerk { x, y });
        }
    }

    fn move_to(&mut self, kind: MoveKind, to: Point, z: i32, e: f64) {
        let dz = z - self.state.z;
        if to == self.state.pos && dz == 0 && e == 0.0 {
            return;
        }
        self.push(Cmd::Move { kind, to, dz, e: e as f32 });
    }

    /// Extrudes `e` mm of filament on the way to a point `z` units high.
    pub fn extrude(&mut self, to: Point, z: i32, e: f64) {
        self.z = z;
        self.move_to(MoveKind::Extrude, to, z, e);
        self.printed_top = self.printed_top.max(Some(z));
        self.wipe_top = self.wipe_top.max(z);
        self.lost = false;
    }

    /// Goes to a point without extruding, as part of a line.
    pub fn move_dry(&mut self, to: Point, z: i32) {
        self.z = z;
        self.move_to(MoveKind::Travel, to, z, 0.0);
        self.lost = false;
    }

    fn travel_speed(&self) -> f64 {
        let motion = self.motion();
        60.0 * if self.first_layer { motion.first_travel_speed } else { motion.travel_speed }
    }

    /// Moves up or down in place.
    // Orca: GCodeWriter.cpp::GCodeWriter::_travel_to_z
    fn go_vertically(&mut self, z: i32) {
        self.z = z;
        self.wipe_top = z;
        if z != self.state.z {
            let speed = match self.motion().vertical_speed {
                0.0 => self.travel_speed(),
                v => 60.0 * v,
            };
            self.feedrate(speed);
            self.move_to(MoveKind::Travel, self.state.pos, z, 0.0);
        }
    }

    /// Goes to `z` units from any lift, unless the nozzle is there.
    // Orca: GCodeWriter.cpp::GCodeWriter::travel_to_z
    pub fn go_to_z(&mut self, z: i32) {
        self.has_to_rise = false;
        self.lifted = 0;
        self.lift = None;
        self.go_vertically(z);
    }

    /// Goes to X and Y at the height it has.
    fn go_across(&mut self, to: Point, z: i32) {
        self.feedrate(self.travel_speed());
        self.move_to(MoveKind::Travel, to, z, 0.0);
        self.z = z;
        self.wipe_top = z;
        self.lost = false;
    }

    /// Follows `path`, which starts at the next point, and ends `z` units high, or at the layer's height without.
    ///
    /// Whatever height the nozzle comes from, it never sinks on the way, only at the end.
    // Orca: GCode.cpp::GCode::travel_to
    pub fn travel(&mut self, path: &[Point], z: Option<i32>) {
        let end = z.unwrap_or(self.layer_z);
        if self.lost {
            self.rise_from_anywhere(end);
        }
        // Along a detour the nozzle first goes to the height of the layer, unless it is higher.
        let layer_first = path.len() > 1 && !self.lost && self.state.z <= end + EPS;
        for (i, &to) in path.iter().enumerate() {
            let rise = std::mem::take(&mut self.has_to_rise);
            if i == 0 && layer_first {
                self.travel_straight(to, self.layer_z, rise);
            } else if i + 1 == path.len() && (z.is_some() || !layer_first) {
                self.travel_straight(to, end, rise);
            } else {
                if i == 0 && self.lift.is_some() && !self.lost {
                    self.travel_lifted(to, end);
                    continue;
                }
                self.go_across(to, self.state.z);
            }
        }
    }

    /// Rises in place above all that is printed. Custom G-code can leave the nozzle low behind a finished object.
    fn rise_from_anywhere(&mut self, end: i32) {
        let Some(printed) = self.printed_top else {
            // Some start G-code ends on the bed or even below it. Otherwise there is nothing to run into yet, and homing
            // may have left the nozzle higher than we know.
            // Orca: GCode.cpp::GCode::process_layer, "Move to the first layer height"
            if self.interpreter.knows_height() && self.state.z < end {
                self.go_vertically(end);
            }
            return;
        };
        let is_among_taller = printed > end + EPS;
        let safe = if is_among_taller { self.safe_z() } else { end.max(printed) };
        if self.state.z < safe {
            self.go_vertically(safe);
        }
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::travel_to_xyz
    fn travel_straight(&mut self, to: Point, z: i32, force_z: bool) {
        if self.lost {
            let height = self.lift.take().map_or(0, |(height, _)| height);
            self.go_across(to, self.state.z);
            self.lifted = height;
            self.go_vertically(z + height);
        } else if self.lift.is_some() {
            self.travel_lifted(to, z);
        } else if !force_z && !self.would_move_to(z) {
            // Already up here thanks to a lift, of which less is left now.
            self.lifted = self.state.z - z;
            if self.lifted.abs() < EPS {
                self.lifted = 0;
            }
            self.go_across(to, self.state.z);
        } else {
            self.lifted = 0;
            self.cross_and_sink(to, z);
        }
    }

    /// Travels to a point above `z` with the lift that waits.
    fn travel_lifted(&mut self, to: Point, z: i32) {
        let Some((height, kind)) = self.lift.take() else { return };
        let moves = self.state.pos != to || self.z != z;
        let top = if moves { z.max(self.z + height) } else { z };
        if self.state.z > top {
            // Above the finished objects, which is higher than any lift.
            self.lifted = 0;
            return self.cross_and_sink(to, z);
        }
        self.lifted = top - z;
        if top > self.z && to != self.state.pos {
            self.rise(to, top, kind);
        }
        self.go_across(to, top);
    }

    /// Goes to a point and to `z`, but down only at the target, so as not to run into the print on the way.
    fn cross_and_sink(&mut self, to: Point, z: i32) {
        if self.state.z > z && to != self.state.pos {
            self.go_across(to, self.state.z);
            self.go_vertically(z);
        } else {
            self.go_across(to, z);
        }
    }

    /// Rises from where it is to `top` before or on the way to `to`.
    fn rise(&mut self, to: Point, top: i32, kind: LiftType) {
        let way = to - self.state.pos;
        let height = f64::from(top - self.z.max(self.state.z));
        let slope = self.motion().lift_slope;
        match kind {
            LiftType::Slope | LiftType::Auto => {
                // A travel too short to reach the height at that slope goes up all the way.
                if height.atan2(way.length()) < slope {
                    let part = way.normalized() * (height / slope.tan());
                    let at = self.state.pos + Vector::from_f64(part);
                    self.go_across(at, top);
                }
            }
            LiftType::Spiral => {
                let side = way.normalized().perp();
                self.spiral(top, side);
            }
            LiftType::Normal => self.go_vertically(top),
        }
    }

    /// Rises along a circle whose center lies in the direction `side`. It never leads down.
    // Orca: GCodeWriter.cpp::GCodeWriter::_spiral_travel_to_z
    fn spiral(&mut self, top: i32, side: DVec2) {
        let height = f64::from(top - self.z.max(self.state.z));
        if height <= 0.0 {
            return self.go_vertically(top);
        }
        let radius = height / (TAU * self.motion().lift_slope.atan());
        let from = self.state.pos;
        let center = from + Vector::from_f64(side * radius);
        if !self.motion().reaches_around(center, radius) {
            return self.go_vertically(top);
        }
        let speed = match self.motion().vertical_speed {
            0.0 => self.travel_speed(),
            v => 60.0 * v,
        };
        self.feedrate(speed);
        if self.arcs {
            self.push(Cmd::Arc { center, ccw: true });
            self.push(Cmd::Move { kind: MoveKind::Travel, to: from, dz: top - self.state.z, e: 0.0 });
        } else {
            let error = (self.resolution / radius).min(1.0);
            let wanted = if error > 0.0 { TAU / (2.0 * (1.0 - error).acos()) } else { f64::MAX };
            let count = wanted.ceil().clamp(CIRCLE_SEGMENTS.0, CIRCLE_SEGMENTS.1) as i32;
            let (start, bottom) = (from.as_f64() - center.as_f64(), self.state.z);
            for i in 1..=count {
                let t = f64::from(i) / f64::from(count);
                let to = center.as_f64() + DVec2::from_angle(TAU * t).rotate(start);
                let to = if i == count { from } else { Point::from_f64(to) };
                let z = bottom + (f64::from(top - bottom) * t).round() as i32;
                self.move_to(MoveKind::Travel, to, z, 0.0);
            }
        }
        self.z = top;
    }

    /// Pulls filament back until `length` mm are retracted.
    fn pull(&mut self, length: f64, extra: f64) {
        let Some(filament) = self.filament else { return };
        let length = if self.firmware_retraction { 1.0 } else { length };
        let pulled = &mut self.pulled[self.filaments[filament].feed];
        let by = (length - pulled.length).max(0.0);
        pulled.extra = extra;
        if by <= rslicer_geometry::EPSILON_MM {
            return;
        }
        pulled.length += by;
        if self.firmware_retraction {
            self.push(Cmd::FirmwareRetract(true));
        } else {
            self.feedrate(60.0 * self.filaments[filament].retract_speed);
            self.push(Cmd::Filament { e: -by as f32 });
        }
    }

    /// Pulls the filament back as far as for a travel, or pushes it forward to there.
    pub fn level_filament(&mut self) {
        let Some(filament) = self.filament else { return };
        let motion = &self.filaments[filament];
        let travel = Purpose::Travel as usize;
        let (length, extra) = (motion.retraction[travel], motion.restart_extra[travel]);
        // Firmware knows only one length.
        let length = if self.firmware_retraction { 1.0 } else { length };
        let (feed, speed) = (motion.feed, motion.unretract_speed);
        let pulled = self.pulled[feed];
        let surplus = pulled.length - length;
        if surplus.abs() <= rslicer_geometry::EPSILON_MM || self.firmware_retraction && surplus > 0.0 {
            return;
        }
        if surplus < 0.0 {
            self.pull(length, extra);
            // The nozzle does not wipe with what is left of it.
            self.wipe.clear();
            return;
        }
        self.pulled[feed] = Pulled { length, extra };
        self.feedrate(60.0 * speed);
        self.push(Cmd::Filament { e: (surplus + pulled.extra - extra) as f32 });
    }

    /// Undoes retraction and lift.
    // Orca: GCodeWriter.cpp::GCodeWriter::unretract
    pub fn unretract(&mut self) {
        if self.lifted > 0 {
            // Custom G-code may have gone where there is something below.
            if !self.lost {
                self.go_vertically(self.z - self.lifted);
            }
            self.lifted = 0;
        }
        self.lift = None;
        let Some(filament) = self.filament else { return };
        let Pulled { length, extra } = std::mem::take(&mut self.pulled[self.filaments[filament].feed]);
        if length + extra == 0.0 {
            return;
        }
        if self.firmware_retraction {
            self.push(Cmd::FirmwareRetract(false));
        } else {
            self.feedrate(60.0 * self.filaments[filament].unretract_speed);
            self.push(Cmd::Filament { e: (length + extra) as f32 });
        }
    }

    /// Pulls filament back, partly while wiping over the last lines, and prepares a lift.
    // Orca: GCode.cpp::GCode::retract
    pub fn retract(&mut self, how: Retraction) {
        let Some(filament) = self.filament else { return };
        let motion = self.filaments[filament].clone();
        let length = motion.retraction[how.purpose as usize];
        let extra = motion.restart_extra[how.purpose as usize];
        if motion.wipe_distance > 10.0 && self.wipe.len() > 1 {
            self.wipe_and_pull(&motion, length, extra, how.wipe_speed.max(MIN_WIPE_SPEED));
            // Custom G-code may move the nozzle before the next retraction, so never go back there.
            self.wipe.clear();
        }
        if how.rest {
            self.pull(length, extra);
        }
        if self.absolute_e {
            self.push(Cmd::Mark(Mark::ResetE));
        }
        if let Some(kind) = how.lift {
            self.prepare_lift(&motion, kind, how.lift_now);
        }
    }

    /// Prepares a lift, or lifts `now`, and leaves the filament where it is.
    pub fn lift(&mut self, kind: LiftType, now: bool) {
        let motion = self.motion().clone();
        self.prepare_lift(&motion, kind, now);
    }

    // Orca: GCode.cpp::Wipe::wipe, Wipe::calculateWipeRetractionLengths
    fn wipe_and_pull(&mut self, motion: &FilamentMotion, length: f64, extra: f64, speed: f64) {
        self.wipe[0] = self.state.pos;
        let mut path = Path::new(&self.wipe).to_polyline();
        let excess = path.length() - motion.wipe_distance;
        if excess > 0.0 {
            path.clip_end(excess);
        }
        let distance = path.length();
        let before = length * motion.before_wipe;
        let rest = length - before - length * motion.after_wipe;
        // The firmware pulls all of it at once. That goes first, so that nothing oozes while wiping.
        // Orca: Tab.cpp, which only allows firmware retraction with all of it before the wipe
        let (before, rest) = if self.firmware_retraction { (length.max(1.0), 0.0) } else { (before, rest) };
        let time = units_to_mm(distance) / speed;
        // Pull while wiping as much as there is time for, and the rest of it before.
        let during = rest.min(motion.retract_speed * time).max(0.0);
        let before = if during > rslicer_geometry::EPSILON_MM { before + rest - during } else { before };
        if before > 0.0 {
            self.pull(before, extra * motion.before_wipe);
        }
        if distance < 1.0 || path.len() < 2 {
            return;
        }
        // Back over a slope the nozzle would go through what it has just printed.
        if self.wipe_top > self.state.z + EPS {
            self.go_vertically(self.wipe_top);
        }
        self.feedrate(60.0 * speed);
        let share = during / distance;
        for s in path.segments() {
            let e = share * s.length();
            self.push(Cmd::Move { kind: MoveKind::Wipe, to: s.b, dz: 0, e: -e as f32 });
        }
        if let Some(pulled) = self.filament.map(|f| &mut self.pulled[self.filaments[f].feed]) {
            pulled.length += share * distance;
        }
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::lazy_lift, eager_lift
    fn prepare_lift(&mut self, motion: &FilamentMotion, kind: LiftType, now: bool) {
        let z = units_to_mm(self.z);
        let allowed = z >= motion.lift_above && (z <= motion.lift_below || motion.lift_below == 0.0);
        let height = mm_to_units(motion.lift);
        if !allowed || height <= 0 || self.lifted != 0 || (self.lift.is_some() && !now) {
            return;
        }
        if !now {
            self.lift = Some((height, kind));
            return;
        }
        self.lift = None;
        let top = self.z.max(self.state.z) + height;
        if kind == LiftType::Spiral && !self.lost {
            self.spiral(top, DVec2::X);
        } else {
            self.go_vertically(top);
        }
        self.lifted = height;
    }
}

#[cfg(test)]
mod tests {
    use rslicer_config::List;
    use rslicer_print::{FilamentId, Tools};

    use super::*;

    /// The firmware pulls at once, so it has to do so before the wipe.
    #[test]
    fn firmware_retracts_before_wiping() {
        let mut config = PrintConfig::default();
        config.retraction.wipe = List::from(vec![true]);
        config.retraction.wipe_distance = List::from(vec![2.0]);
        config.retraction.retract_before_wipe = List::from(vec![rslicer_config::Percent(80.0)]);
        config.retraction.use_firmware_retraction = true;
        let motion = FilamentMotion::new(&config, &Tools::new(&config, false), FilamentId(0));
        let mut nozzle = Nozzle::new(&config, vec![motion]);
        nozzle.set_filament(0);
        let at = |x: f64| Point::from_mm(DVec2::new(x, 0.0));
        nozzle.enter_layer(mm_to_units(0.2), false);
        nozzle.travel(&[at(0.0)], None);
        nozzle.extrude(at(5.0), mm_to_units(0.2), 0.1);
        nozzle.set_wipe([at(5.0), at(0.0)]);
        let purpose = Purpose::Travel;
        nozzle.retract(Retraction { purpose, lift: None, lift_now: false, wipe_speed: 50.0, rest: true });
        let ops = nozzle.into_layer().ops;
        let wipes: Vec<usize> = (0..ops.len())
            .filter(|&i| matches!(ops[i].cmd(), Cmd::Move { kind: MoveKind::Wipe, .. }))
            .collect();
        let pulls: Vec<usize> =
            (0..ops.len()).filter(|&i| ops[i].cmd() == Cmd::FirmwareRetract(true)).collect();
        assert_eq!(pulls.len(), 1, "{ops:?}");
        assert!(!wipes.is_empty() && pulls[0] < wipes[0]);
        assert!(wipes.iter().all(|&i| matches!(ops[i].cmd(), Cmd::Move { e, .. } if e == 0.0)));
    }

    /// What follows a template counts on the mode of the extruder.
    #[test]
    fn templates_do_not_change_the_mode_of_the_extruder() {
        for relative in [false, true] {
            let mut config = PrintConfig::default();
            config.output.use_relative_e_distances = relative;
            let motion = FilamentMotion::new(&config, &Tools::new(&config, false), FilamentId(0));
            let mut nozzle = Nozzle::new(&config, vec![motion]);
            nozzle.set_filament(0);
            nozzle.layer_mut().section = Section::Layer;
            nozzle.custom("M83\nG1 E3");
            nozzle.custom("G1 E5");
            let text = nozzle.into_layer().text;
            assert_eq!(text.matches("M82\nG92 E0").count(), usize::from(!relative), "{text}");
        }
    }

    /// A line that follows a falling surface must not be wiped at the height of its end.
    #[test]
    fn wipes_above_the_slope() {
        let mut config = PrintConfig::default();
        config.retraction.wipe = List::from(vec![true]);
        config.retraction.wipe_distance = List::from(vec![2.0]);
        let motion = FilamentMotion::new(&config, &Tools::new(&config, false), FilamentId(0));
        let mut nozzle = Nozzle::new(&config, vec![motion]);
        nozzle.set_filament(0);
        let at = |x: f64| Point::from_mm(DVec2::new(x, 0.0));
        let [low, high] = [1.0, 1.2].map(mm_to_units);
        nozzle.enter_layer(high, false);
        nozzle.travel(&[at(0.0)], None);
        nozzle.extrude(at(1.0), low, 0.1);
        nozzle.set_wipe([at(1.0), at(0.0)]);
        let purpose = Purpose::Travel;
        nozzle.retract(Retraction { purpose, lift: None, lift_now: false, wipe_speed: 50.0, rest: true });
        let (mut z, mut wiped_at) = (0, vec![]);
        for op in &nozzle.into_layer().ops {
            if let Cmd::Move { kind, dz, .. } = op.cmd() {
                z += dz;
                if kind == MoveKind::Wipe {
                    wiped_at.push(z);
                }
            }
        }
        assert_eq!(wiped_at, [high]);
    }
}
