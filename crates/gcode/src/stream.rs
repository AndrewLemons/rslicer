//! The typed move stream: what the printer does, before it is text.
//!
//! A print is a sequence of [`Layer`]s, each an array of 16-byte [`Op`]s. An `Op` packs one [`Cmd`]: a move with its
//! end point, height change and filament length, or a change of the machine's state (speed, line, tool, fan, ...) that
//! holds until the next change. State changes are rare next to moves, so storing them in line costs less than a
//! column per property (real prints take 21 to 31 bytes for each move all told, a third of what the reference keeps), keeps the order of commands exact, and lets a stage
//! change the speed of a whole path by editing one op.
//!
//! Positions are plate coordinates of the nozzle in 10 nm units. Heights are stored as differences, which are exact in
//! integers. Everything that depends on the firmware (tool offsets, absolute E, number formats) is left to
//! [`crate::emit`].

use std::f64::consts::TAU;
use std::fmt;

use rslicer_geometry::{Arc, MM_PER_UNIT, Point, units_to_mm};

use crate::Feature;

/// How a [`Cmd::Move`] is meant. What it does follows from its fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MoveKind {
    Travel = 1,
    Extrude = 2,
    /// Runs back over printed lines, usually while retracting.
    Wipe = 3,
}

/// The line being printed. Applies to all following extrusions.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Line {
    pub feature: Feature,
    /// mm
    pub width: f32,
    /// mm
    pub height: f32,
    pub flags: LineFlags,
}

/// Properties of a [`Line`] that stages act on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineFlags(u8);

impl LineFlags {
    pub const NONE: Self = Self(0);
    /// Hangs over by more than the filament's `overhang_fan_threshold`. Bridges and overhang walls need no flag.
    pub const OVERHANG_FAN: Self = Self(1);
    /// Within the first layers above a belt printer's belt, where the fan stays off.
    pub const BELT_BAND: Self = Self(2);
    /// Solid infill whose short lines get less flow, by `small_area_infill_flow_compensation_model`.
    pub const EASE_SHORT: Self = Self(4);

    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn has(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Fan {
    Part,
    Auxiliary,
    Exhaust,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Heater {
    Nozzle,
    Bed,
    Chamber,
}

/// A limit of the machine that G-code can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Limit {
    MaxSpeedX,
    MaxSpeedY,
    MaxSpeedZ,
    MaxSpeedE,
    MaxAccelerationX,
    MaxAccelerationY,
    MaxAccelerationZ,
    MaxAccelerationE,
    JerkZ,
    JerkE,
    MinExtrudeSpeed,
    MinTravelSpeed,
    JunctionDeviation,
    /// Klipper's `MINIMUM_CRUISE_RATIO`.
    CruiseRatio,
    /// Klipper's older `ACCEL_TO_DECEL`.
    AccelToDecel,
}

const LIMITS: [Limit; 15] = [
    Limit::MaxSpeedX,
    Limit::MaxSpeedY,
    Limit::MaxSpeedZ,
    Limit::MaxSpeedE,
    Limit::MaxAccelerationX,
    Limit::MaxAccelerationY,
    Limit::MaxAccelerationZ,
    Limit::MaxAccelerationE,
    Limit::JerkZ,
    Limit::JerkE,
    Limit::MinExtrudeSpeed,
    Limit::MinTravelSpeed,
    Limit::JunctionDeviation,
    Limit::CruiseRatio,
    Limit::AccelToDecel,
];

/// A point in the print that statistics or previews show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Mark {
    ColorChange,
    Pause,
    CustomGcode,
    /// From here to [`Mark::FlushEnd`], filament pushed out in place is purged material.
    FlushStart,
    FlushEnd,
    TowerStart,
    TowerEnd,
    /// The printer unloads its filament (`M702 C`).
    Unload,
    /// The extruder coordinate restarts at zero.
    ResetE,
    /// Custom G-code may have changed the speed of the part cooling fan. Cooling sets it again.
    ResumeFan,
    /// The printer may not know the speed, as it may have left out an object. The next move names it.
    RestateSpeed,
    /// The same for the height.
    RestateHeight,
    /// The same for X and Y. The nozzle goes where it should be already.
    RestatePlace,
}

const MARKS: [Mark; 13] = [
    Mark::ColorChange,
    Mark::Pause,
    Mark::CustomGcode,
    Mark::FlushStart,
    Mark::FlushEnd,
    Mark::TowerStart,
    Mark::TowerEnd,
    Mark::Unload,
    Mark::ResetE,
    Mark::ResumeFan,
    Mark::RestateSpeed,
    Mark::RestateHeight,
    Mark::RestatePlace,
];

/// One step of the stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    /// A straight move, or the arc announced by the [`Cmd::Arc`] right before it.
    Move {
        kind: MoveKind,
        to: Point,
        /// Height change in units.
        dz: i32,
        /// Filament in mm.
        e: f32,
    },
    /// Filament moved with the nozzle at rest, in mm: retraction, its undoing, purging.
    Filament {
        e: f32,
    },
    /// The firmware pushes out this many mm of filament on its own, in time that other ops account for.
    Purge(f32),
    /// The next op is a move that runs around this center.
    Arc {
        center: Point,
        ccw: bool,
    },
    /// mm/min, for all following moves. `F` words use this unit, and `f32` holds their values exactly.
    Feedrate(f32),
    Line(Line),
    /// The firmware retracts (`G10`) or undoes it (`G11`) by lengths of its own.
    FirmwareRetract(bool),
    /// Switches to a filament.
    Tool(u16),
    /// mm/s², zero where unchanged.
    Acceleration {
        print: f32,
        travel: f32,
        retract: f32,
    },
    /// mm/s in X and Y; Klipper's square corner velocity.
    Jerk {
        x: f32,
        y: f32,
    },
    Limit(Limit, f32),
    PressureAdvance(f32),
    /// Percent.
    Fan(Fan, f32),
    /// `tool` is a filament, or [`Cmd::CURRENT_TOOL`].
    Temperature {
        heater: Heater,
        tool: u16,
        celsius: f32,
        wait: bool,
    },
    /// Finishes all moves, then waits this many seconds.
    Dwell(f32),
    /// Factor on all following filament lengths (`M221`).
    FlowFactor(f32),
    /// Starts or stops printing the object with this label.
    Object {
        id: u32,
        start: bool,
    },
    Mark(Mark),
    /// Text for the file, `len` bytes from `start` of [`Layer::text`]. The next `effects` ops are what the text does:
    /// they count for time, preview and state, and are neither written nor changed by any stage.
    Raw {
        start: u32,
        len: u32,
        effects: u32,
    },
}

impl Cmd {
    pub const CURRENT_TOOL: u16 = u16::MAX;
}

mod tag {
    pub const FILAMENT: u32 = 0;
    pub const ARC: u32 = 1;
    pub const FEEDRATE: u32 = 2;
    pub const LINE: u32 = 3;
    pub const FIRMWARE_RETRACT: u32 = 4;
    pub const TOOL: u32 = 5;
    pub const ACCELERATION: u32 = 6;
    pub const JERK: u32 = 7;
    pub const LIMIT: u32 = 8;
    pub const PRESSURE_ADVANCE: u32 = 9;
    pub const FAN: u32 = 10;
    pub const TEMPERATURE: u32 = 11;
    pub const DWELL: u32 = 12;
    pub const FLOW_FACTOR: u32 = 13;
    pub const OBJECT: u32 = 14;
    pub const MARK: u32 = 15;
    pub const RAW: u32 = 16;
    pub const PURGE: u32 = 17;
}

/// A packed [`Cmd`].
///
/// The top two bits of the last word are the [`MoveKind`], followed by the height change in 30 bits (±5.3 m). For
/// other commands they are zero, followed by a 6-bit tag and 24 bits of payload.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Op {
    data: [u32; 3],
    word: u32,
}

const _: () = assert!(size_of::<Op>() == 16);

/// The most effects one [`Cmd::Raw`] can have.
pub(crate) const MAX_EFFECTS: u32 = (1 << 24) - 1;

impl Op {
    /// Whether this is a [`Cmd::Move`], without decoding it.
    pub const fn is_move(self) -> bool {
        self.word >> 30 != 0
    }

    pub const fn is_feedrate(self) -> bool {
        self.word >> 24 == tag::FEEDRATE
    }

    const fn is_raw(self) -> bool {
        self.word >> 24 == tag::RAW
    }

    fn other(tag: u32, payload: u32, data: [u32; 3]) -> Self {
        debug_assert!(payload <= MAX_EFFECTS);
        Self { data, word: tag << 24 | payload }
    }

    pub fn cmd(self) -> Cmd {
        let [a, b, c] = self.data;
        let f = f32::from_bits;
        let point = || Point::new(a as i32, b as i32);
        let kind = match self.word >> 30 {
            1 => MoveKind::Travel,
            2 => MoveKind::Extrude,
            3 => MoveKind::Wipe,
            _ => {
                let payload = self.word & MAX_EFFECTS;
                return match self.word >> 24 {
                    tag::FILAMENT => Cmd::Filament { e: f(a) },
                    tag::ARC => Cmd::Arc { center: point(), ccw: payload != 0 },
                    tag::FEEDRATE => Cmd::Feedrate(f(a)),
                    tag::LINE => Cmd::Line(Line {
                        feature: Feature::from_u8(payload as u8),
                        width: f(a),
                        height: f(b),
                        flags: LineFlags((payload >> 8) as u8),
                    }),
                    tag::FIRMWARE_RETRACT => Cmd::FirmwareRetract(payload != 0),
                    tag::TOOL => Cmd::Tool(payload as u16),
                    tag::ACCELERATION => Cmd::Acceleration { print: f(a), travel: f(b), retract: f(c) },
                    tag::JERK => Cmd::Jerk { x: f(a), y: f(b) },
                    tag::LIMIT => Cmd::Limit(LIMITS[payload as usize % LIMITS.len()], f(a)),
                    tag::PRESSURE_ADVANCE => Cmd::PressureAdvance(f(a)),
                    tag::FAN => Cmd::Fan(
                        match payload {
                            0 => Fan::Part,
                            1 => Fan::Auxiliary,
                            _ => Fan::Exhaust,
                        },
                        f(a),
                    ),
                    tag::TEMPERATURE => Cmd::Temperature {
                        heater: match payload >> 1 {
                            0 => Heater::Nozzle,
                            1 => Heater::Bed,
                            _ => Heater::Chamber,
                        },
                        tool: b as u16,
                        celsius: f(a),
                        wait: payload & 1 != 0,
                    },
                    tag::DWELL => Cmd::Dwell(f(a)),
                    tag::FLOW_FACTOR => Cmd::FlowFactor(f(a)),
                    tag::OBJECT => Cmd::Object { id: a, start: payload != 0 },
                    tag::MARK => Cmd::Mark(MARKS[payload as usize % MARKS.len()]),
                    tag::PURGE => Cmd::Purge(f(a)),
                    _ => Cmd::Raw { start: a, len: b, effects: payload },
                };
            }
        };
        // Shifting the tag out and back in extends the sign.
        Cmd::Move { kind, to: point(), dz: (self.word << 2) as i32 >> 2, e: f(c) }
    }
}

impl From<Cmd> for Op {
    fn from(cmd: Cmd) -> Self {
        let f = f32::to_bits;
        let xy = |p: Point| (p.x as u32, p.y as u32);
        match cmd {
            Cmd::Move { kind, to, dz, e } => {
                debug_assert!(dz << 2 >> 2 == dz, "height change of {dz} units");
                Self {
                    data: [xy(to).0, xy(to).1, f(e)],
                    word: (kind as u32) << 30 | (dz as u32 & 0x3FFF_FFFF),
                }
            }
            Cmd::Filament { e } => Self::other(tag::FILAMENT, 0, [f(e), 0, 0]),
            Cmd::Arc { center, ccw } => Self::other(tag::ARC, ccw.into(), [xy(center).0, xy(center).1, 0]),
            Cmd::Feedrate(v) => Self::other(tag::FEEDRATE, 0, [f(v), 0, 0]),
            Cmd::Line(l) => Self::other(
                tag::LINE,
                l.feature as u32 | u32::from(l.flags.0) << 8,
                [f(l.width), f(l.height), 0],
            ),
            Cmd::Purge(e) => Self::other(tag::PURGE, 0, [f(e), 0, 0]),
            Cmd::FirmwareRetract(on) => Self::other(tag::FIRMWARE_RETRACT, on.into(), [0; 3]),
            Cmd::Tool(t) => Self::other(tag::TOOL, t.into(), [0; 3]),
            Cmd::Acceleration { print, travel, retract } => {
                Self::other(tag::ACCELERATION, 0, [f(print), f(travel), f(retract)])
            }
            Cmd::Jerk { x, y } => Self::other(tag::JERK, 0, [f(x), f(y), 0]),
            Cmd::Limit(limit, v) => Self::other(tag::LIMIT, limit as u32, [f(v), 0, 0]),
            Cmd::PressureAdvance(v) => Self::other(tag::PRESSURE_ADVANCE, 0, [f(v), 0, 0]),
            Cmd::Fan(fan, v) => Self::other(tag::FAN, fan as u32, [f(v), 0, 0]),
            Cmd::Temperature { heater, tool, celsius, wait } => Self::other(
                tag::TEMPERATURE,
                (heater as u32) << 1 | u32::from(wait),
                [f(celsius), tool.into(), 0],
            ),
            Cmd::Dwell(s) => Self::other(tag::DWELL, 0, [f(s), 0, 0]),
            Cmd::FlowFactor(v) => Self::other(tag::FLOW_FACTOR, 0, [f(v), 0, 0]),
            Cmd::Object { id, start } => Self::other(tag::OBJECT, start.into(), [id, 0, 0]),
            Cmd::Mark(m) => Self::other(tag::MARK, m as u32, [0; 3]),
            Cmd::Raw { start, len, effects } => Self::other(tag::RAW, effects, [start, len, 0]),
        }
    }
}

impl fmt::Debug for Op {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.cmd().fmt(f)
    }
}

/// How many filaments have their temperature tracked.
const TEMPERATURES: usize = 32;

/// The machine's state between two ops, as far as the stream sets it.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub pos: Point,
    /// Units.
    pub z: i32,
    /// mm/min
    pub feedrate: f32,
    pub line: Line,
    pub tool: u16,
    pub print_acceleration: f32,
    pub travel_acceleration: f32,
    pub jerk: f32,
    pub pressure_advance: f32,
    /// Percent, by [`Fan`].
    pub fans: [f32; 3],
    pub bed: f32,
    nozzles: [f32; TEMPERATURES],
    arc: Option<(Point, bool)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            pos: Point::ZERO,
            z: 0,
            feedrate: 0.0,
            line: Line::default(),
            tool: 0,
            print_acceleration: 0.0,
            travel_acceleration: 0.0,
            jerk: 0.0,
            pressure_advance: 0.0,
            fans: [0.0; 3],
            bed: 0.0,
            nozzles: [0.0; TEMPERATURES],
            arc: None,
        }
    }
}

impl State {
    #[inline]
    pub fn apply(&mut self, op: Op) {
        match op.cmd() {
            Cmd::Move { to, dz, .. } => {
                self.pos = to;
                self.z += dz;
                self.arc = None;
            }
            Cmd::Arc { center, ccw } => self.arc = Some((center, ccw)),
            Cmd::Feedrate(v) => self.feedrate = v,
            Cmd::Line(l) => self.line = l,
            Cmd::Tool(t) => self.tool = t,
            Cmd::Acceleration { print, travel, .. } => {
                if print > 0.0 {
                    self.print_acceleration = print;
                }
                if travel > 0.0 {
                    self.travel_acceleration = travel;
                }
            }
            Cmd::Jerk { x, y } => self.jerk = x.min(y),
            Cmd::PressureAdvance(v) => self.pressure_advance = v,
            Cmd::Fan(fan, v) => self.fans[fan as usize] = v,
            Cmd::Temperature { heater: Heater::Nozzle, tool, celsius, .. } => {
                let tool = if tool == Cmd::CURRENT_TOOL { self.tool } else { tool };
                if let Some(t) = self.nozzles.get_mut(usize::from(tool)) {
                    *t = celsius;
                }
            }
            Cmd::Temperature { heater: Heater::Bed, celsius, .. } => self.bed = celsius,
            _ => {}
        }
    }

    /// Temperature set for the current tool.
    pub fn nozzle(&self) -> f32 {
        self.nozzles.get(usize::from(self.tool)).copied().unwrap_or(0.0)
    }

    /// The way that a move takes.
    #[inline]
    pub fn span(&self, to: Point, dz: i32) -> Span {
        Span { from: self.pos, to, dz, arc: self.arc_to(to) }
    }

    /// Whether the next move runs along an arc.
    pub const fn is_arc_next(&self) -> bool {
        self.arc.is_some()
    }

    /// The arc that a move to `to` runs along, if one was announced: a full circle if the ends are equal.
    pub fn arc_to(&self, to: Point) -> Option<Arc> {
        self.arc.map(|(center, ccw)| {
            let mut arc = Arc::new(center, self.pos, to, ccw);
            if self.pos == to {
                arc.sweep = if ccw { TAU } else { -TAU };
            }
            arc
        })
    }

    /// Length of a move in the XY plane, in mm.
    #[inline]
    pub fn length_to(&self, to: Point) -> f64 {
        match self.arc_to(to) {
            Some(arc) => units_to_mm(arc.length()),
            None => units_to_mm(self.pos.distance(to)),
        }
    }
}

/// Where a move leads: straight on, or around an arc.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub from: Point,
    pub to: Point,
    /// Units.
    pub dz: i32,
    pub arc: Option<Arc>,
}

impl Span {
    /// Length in the XY plane, in mm.
    #[inline]
    pub fn flat_length(&self) -> f64 {
        units_to_mm(match &self.arc {
            Some(arc) => arc.length(),
            None => self.from.distance(self.to),
        })
    }

    /// Length in space, in mm.
    #[inline]
    pub fn length(&self) -> f64 {
        let flat = self.flat_length();
        if self.dz == 0 { flat } else { flat.hypot(f64::from(self.dz) * MM_PER_UNIT) }
    }

    /// The point at a share of the length, and the height change up to there.
    pub fn at(&self, share: f64) -> (Point, i32) {
        if share >= 1.0 {
            return (self.to, self.dz);
        }
        let point = match &self.arc {
            Some(arc) => arc.point_at(share),
            None => Point::from_f64(self.from.as_f64().lerp(self.to.as_f64(), share)),
        };
        (point, (f64::from(self.dz) * share).round() as i32)
    }
}

/// An op of a layer, as [`Layer::steps`] finds it.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub index: usize,
    pub op: Op,
    /// The op is an effect of the [`Cmd::Raw`] before it: it happens, but cannot be changed.
    pub is_effect: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    /// Everything before the first layer.
    Start,
    #[default]
    Layer,
    /// Everything after the last layer.
    End,
}

/// One layer of the stream: the unit in which stages work and pass data on.
#[derive(Clone, Debug, Default)]
pub struct Layer {
    pub section: Section,
    /// Counts from 0. With objects printed one after another it goes on counting.
    pub index: u32,
    /// Layers below in the same object, or on the plate if all objects are printed at once. Cooling goes by it.
    pub below: u32,
    /// Print height in mm.
    pub z: f64,
    /// mm
    pub height: f32,
    /// Cooled together with the next layer, like a layer that only prints support. Layers of a raft are cooled alone.
    pub joins_next: bool,
    /// Smoothly rising, as in vase mode.
    pub spiral: bool,
    /// State before the first op, so that layers can be worked on independently.
    pub start: State,
    pub ops: Vec<Op>,
    /// What [`Cmd::Raw`] ops refer to.
    pub text: String,
}

impl Layer {
    pub fn new(section: Section, index: u32, z: f64, height: f32, start: State) -> Self {
        Self { section, index, below: index, z, height, start, ..Self::default() }
    }

    pub fn push(&mut self, cmd: Cmd) {
        self.ops.push(cmd.into());
    }

    /// Adds text without effects on the machine, such as a comment. It ends with a line break.
    pub fn push_text(&mut self, text: &str) {
        let start = self.text.len() as u32;
        self.text.push_str(text);
        if !text.ends_with('\n') {
            self.text.push('\n');
        }
        self.push(Cmd::Raw { start, len: self.text.len() as u32 - start, effects: 0 });
    }

    pub fn raw_text(&self, start: u32, len: u32) -> &str {
        self.text.get(start as usize..(start + len) as usize).unwrap_or("")
    }

    /// State after the last op.
    pub fn end(&self) -> State {
        let mut state = self.start.clone();
        for &op in &self.ops {
            state.apply(op);
        }
        state
    }

    /// The ops, and which of them belong to raw text.
    #[inline]
    pub fn steps(&self) -> impl Iterator<Item = Step> + '_ {
        let mut effects = 0;
        self.ops.iter().enumerate().map(move |(index, &op)| {
            let is_effect = effects > 0;
            if is_effect {
                effects -= 1;
            } else if op.is_raw()
                && let Cmd::Raw { effects: n, .. } = op.cmd()
            {
                effects = n;
            }
            Step { index, op, is_effect }
        })
    }

    /// The ops, each with the state before it.
    pub fn walk(&self, mut f: impl FnMut(&State, Cmd)) {
        let mut state = self.start.clone();
        for &op in &self.ops {
            f(&state, op.cmd());
            state.apply(op);
        }
    }

    pub fn moves(&self) -> usize {
        self.ops.iter().filter(|op| op.is_move()).count()
    }

    /// Memory that the ops and the text take.
    pub fn heap_bytes(&self) -> usize {
        self.ops.capacity() * size_of::<Op>() + self.text.capacity()
    }
}

/// A point given in mm.
#[cfg(test)]
pub(crate) fn at(x: f64, y: f64) -> Point {
    Point::from_mm(rslicer_geometry::glam::DVec2::new(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_survive_packing() {
        let line = Line {
            feature: Feature::OverhangWall,
            width: 0.42,
            height: 0.2,
            flags: LineFlags::OVERHANG_FAN.with(LineFlags::EASE_SHORT),
        };
        let mut cmds = vec![
            Cmd::Move { kind: MoveKind::Travel, to: Point::new(-5, 12_345_678), dz: -40_000_000, e: 0.0 },
            Cmd::Move {
                kind: MoveKind::Extrude,
                to: Point::new(i32::MAX, i32::MIN),
                dz: (1 << 29) - 1,
                e: 0.0312,
            },
            Cmd::Move { kind: MoveKind::Wipe, to: Point::ZERO, dz: -(1 << 29), e: -0.2 },
            Cmd::Filament { e: -0.8 },
            Cmd::Purge(30.0),
            Cmd::Arc { center: Point::new(1, -2), ccw: true },
            Cmd::Feedrate(123.4),
            Cmd::Line(line),
            Cmd::FirmwareRetract(true),
            Cmd::Tool(7),
            Cmd::Acceleration { print: 500.0, travel: 0.0, retract: 1.0 },
            Cmd::Jerk { x: 9.0, y: 8.0 },
            Cmd::PressureAdvance(0.02),
            Cmd::Dwell(1.5),
            Cmd::FlowFactor(0.95),
            Cmd::Object { id: u32::MAX, start: false },
            Cmd::Raw { start: 1, len: 2, effects: MAX_EFFECTS },
        ];
        cmds.extend(LIMITS.map(|l| Cmd::Limit(l, 3.0)));
        cmds.extend(MARKS.map(Cmd::Mark));
        cmds.extend([Fan::Part, Fan::Auxiliary, Fan::Exhaust].map(|f| Cmd::Fan(f, 40.0)));
        cmds.extend([Heater::Nozzle, Heater::Bed, Heater::Chamber].map(|heater| Cmd::Temperature {
            heater,
            tool: Cmd::CURRENT_TOOL,
            celsius: 215.0,
            wait: heater == Heater::Bed,
        }));
        for cmd in cmds {
            let op = Op::from(cmd);
            assert_eq!(op.cmd(), cmd);
            assert_eq!(op.is_move(), matches!(cmd, Cmd::Move { .. }));
            assert_eq!(op.is_feedrate(), matches!(cmd, Cmd::Feedrate(_)));
        }
    }

    #[test]
    fn state_follows_the_ops() {
        let mut layer = Layer::default();
        layer.push(Cmd::Temperature { heater: Heater::Nozzle, tool: 1, celsius: 230.0, wait: false });
        layer.push(Cmd::Arc { center: Point::new(100_000, 0), ccw: false });
        layer.push(Cmd::Move { kind: MoveKind::Extrude, to: Point::new(200_000, 0), dz: 20_000, e: 0.1 });
        layer.push(Cmd::Tool(1));
        let mut lengths = vec![];
        layer.walk(|state, cmd| {
            if let Cmd::Move { to, .. } = cmd {
                lengths.push(state.length_to(to));
            }
        });
        assert!((lengths[0] - std::f64::consts::PI).abs() < 1e-9);
        let end = layer.end();
        assert_eq!((end.pos, end.z, end.nozzle()), (Point::new(200_000, 0), 20_000, 230.0));
        assert!(end.arc_to(Point::ZERO).is_none());
    }
}
