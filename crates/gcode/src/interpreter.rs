//! Turns G-code commands into [`Cmd`]s, for files and for the custom G-code that a print contains.

use std::collections::BTreeMap;
use std::sync::Arc;

use rslicer_config::PrintConfig;
use rslicer_config::enums::GcodeFlavor;
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{MM_PER_UNIT, Point, mm_to_units};

use crate::elegoo;
use crate::stream::MAX_EFFECTS;
use crate::words::{Words, klipper_param};
use crate::{Cmd, Fan, Heater, Layer, Limit, Line, Mark, MoveKind, Op, State};

/// Time that bed leveling is assumed to take, in seconds.
const BED_LEVELING_TIME: f32 = 260.0;
/// Time to heat a chamber to a temperature above [`WARM_CHAMBER`], in seconds.
const CHAMBER_HEATING_TIME: f32 = 720.0;
const WARM_CHAMBER: f64 = 40.0;
const MM_PER_INCH: f64 = 25.4;
/// Heights that are told apart, up and down, in mm.
const FARTHEST: f64 = 2600.0;

/// Whether the ops that a command produced can stand for its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Meaning {
    /// The ops say all there is to say.
    Complete,
    /// The text has to be kept: the ops are at most a part of its effects.
    Partial,
}

/// What the machine is, as far as reading G-code depends on it.
#[derive(Clone, Debug)]
pub struct Dialect {
    pub flavor: GcodeFlavor,
    /// A Bambu Lab printer, whose templates use conditional blocks and pseudo tools.
    pub bambu: bool,
    /// Number of filaments, or 0 if any tool number is fine.
    pub filaments: usize,
    /// Offset of the nozzle that prints each filament, in mm.
    pub offsets: Vec<DVec2>,
    /// Comments ask the user to change filament by hand, and there is no command for it.
    pub manual_change: bool,
    /// Name of the printer model.
    pub model: Arc<str>,
}

impl Default for Dialect {
    fn default() -> Self {
        Self {
            flavor: GcodeFlavor::MarlinLegacy,
            bambu: false,
            filaments: 0,
            offsets: vec![],
            manual_change: false,
            model: "".into(),
        }
    }
}

impl Dialect {
    pub fn new(config: &PrintConfig) -> Self {
        let filaments = config.filament.filament_diameter.len().max(1);
        let extruder = |f: usize| extruder_of(config, f);
        Self {
            flavor: config.output.gcode_flavor,
            bambu: is_bambu(config),
            filaments,
            offsets: (0..filaments).map(|f| config.bed.extruder_offset.at(extruder(f))).collect(),
            manual_change: config.filament_change.manual_filament_change,
            model: config.output.printer_model.clone(),
        }
    }

    pub(crate) fn offset(&self, tool: u16) -> DVec2 {
        self.offsets.get(usize::from(tool)).copied().unwrap_or(DVec2::ZERO)
    }
}

/// Bambu Lab printers are told apart by their model name.
pub(crate) fn is_bambu(config: &PrintConfig) -> bool {
    config.output.printer_model.starts_with("Bambu Lab")
}

/// The extruder that prints a filament, counting from 0.
pub(crate) fn extruder_of(config: &PrintConfig, filament: usize) -> usize {
    let map = &config.sequence.filament_map;
    let extruder = map.get(filament).copied().unwrap_or(config.extruders.master_extruder_id);
    usize::try_from(extruder - 1).unwrap_or(0)
}

/// How much memory the custom G-code of a print may take, in bytes. The later stages need some more for the same: times,
/// moves to look at, and the finished text.
pub const MAX_CUSTOM: usize = 128 << 20;

/// Names under which macros may save the state. They use a few.
const MAX_SAVED: usize = 1000;

#[derive(Clone)]
struct Saved {
    origin: [f64; 3],
    e_origin: f64,
    position: [f64; 3],
    e: f64,
    relative: bool,
    relative_e: bool,
    feedrate: f32,
}

/// Follows a sequence of commands and says what each does.
///
/// It keeps the modes of the G-code language (units, relative coordinates, `G92` offsets), which the stream does not
/// have. Unknown commands do nothing; malformed ones do what can be made out.
#[derive(Clone)]
pub struct Interpreter {
    pub(crate) dialect: Dialect,
    state: State,
    /// Physical position in mm, without tool offset.
    position: [f64; 3],
    origin: [f64; 3],
    e: f64,
    e_origin: f64,
    relative: bool,
    relative_e: bool,
    scale: f64,
    /// Whether a move said how high the nozzle is since the last homing, which leaves it at a height of its own.
    knows_height: bool,
    pub(crate) wiping: bool,
    leveled: bool,
    /// Inside a block that Bambu firmware runs if bed leveling was asked for.
    leveling_block: bool,
    /// Past the end of the print proper: waiting there is not printing.
    pub(crate) finished: bool,
    saved: BTreeMap<String, Saved>,
    words: Words,
    /// See [`custom_size`](Self::custom_size).
    custom_size: usize,
}

/// Where an interpreter is, and what numbers mean to it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spot {
    position: [f64; 3],
    origin: [f64; 3],
    scale: f64,
    pub relative: bool,
    pub relative_e: bool,
    z: i32,
}

impl Spot {
    /// Whether numbers mean the same in both, apart from heights and from being distances or not.
    pub(crate) fn is_like(&self, other: &Self) -> bool {
        self.scale == other.scale && self.origin[..2] == other.origin[..2]
    }

    pub(crate) fn is_at(&self, other: &Self) -> bool {
        self.position[..2] == other.position[..2]
    }

    /// Takes over what numbers for heights mean if they mean less in the other.
    pub(crate) fn lower_origin(&mut self, other: &Self) {
        self.origin[2] = self.origin[2].min(other.origin[2]);
    }
}

impl Interpreter {
    pub fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            state: State::default(),
            position: [0.0; 3],
            origin: [0.0; 3],
            e: 0.0,
            e_origin: 0.0,
            relative: false,
            relative_e: false,
            scale: 1.0,
            knows_height: false,
            wiping: false,
            leveled: false,
            leveling_block: false,
            finished: false,
            saved: BTreeMap::new(),
            words: Words::default(),
            custom_size: 0,
        }
    }

    /// Counts no shift that lifts the nozzle: not every printer takes it for one.
    pub(crate) fn lower_origin(&mut self, by: f64) {
        self.origin[2] = (self.origin[2] - by).min(0.0);
    }

    pub(crate) fn spot(&self) -> Spot {
        let Self { position, origin, scale, relative, relative_e, .. } = *self;
        Spot { position, origin, scale, relative, relative_e, z: self.state.z }
    }

    /// Goes back to the height that it had.
    pub(crate) fn rise_to(&mut self, spot: &Spot) {
        self.position[2] = spot.position[2];
        self.state.z = spot.z;
    }

    /// Goes on from a lower place, in units.
    pub(crate) fn sink(&mut self, by: i32) {
        self.position[2] -= f64::from(by) * MM_PER_UNIT;
        self.state.z -= by;
    }

    /// Goes on as if either could have happened: with the lower of both heights.
    pub(crate) fn lowest(&mut self, other: &Spot) {
        self.position[2] = self.position[2].min(other.position[2]);
        self.origin[2] = self.origin[2].min(other.origin[2]);
        self.state.z = self.state.z.min(other.z);
    }

    pub(crate) fn is_relative(&self) -> bool {
        self.relative
    }

    /// Whether the extruder's coordinate is relative at the moment.
    pub fn is_relative_e(&self) -> bool {
        self.relative_e
    }

    /// Whether the nozzle was moved to a height, so that its height is not a guess after homing.
    pub fn knows_height(&self) -> bool {
        self.knows_height
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub(crate) fn set_line(&mut self, line: Line) {
        self.state.line = line;
    }

    /// Continues from `state`. Call this when the stream was extended by other means.
    pub fn sync(&mut self, state: &State) {
        if self.state != *state {
            let at = state.pos.to_mm() - self.dialect.offset(state.tool);
            self.position = [at.x, at.y, f64::from(state.z) * MM_PER_UNIT];
            self.state.clone_from(state);
        }
    }

    /// The memory that all [`custom`](Self::custom) G-code took so far, as text and as ops. It can be from strangers and is
    /// repeated on every layer, so whoever adds it must stop at [`MAX_CUSTOM`].
    pub fn custom_size(&self) -> usize {
        self.custom_size
    }

    /// Adds custom G-code to a layer: the text as it is, followed by its effects. `self` must be at the layer's end.
    pub fn custom(&mut self, layer: &mut Layer, text: &str) {
        if text.is_empty() {
            return;
        }
        let start = layer.text.len() as u32;
        layer.text.push_str(text);
        if !text.ends_with('\n') {
            layer.text.push('\n');
        }
        let len = layer.text.len() as u32 - start;
        let raw = layer.ops.len();
        layer.push(Cmd::Raw { start, len, effects: 0 });
        for line in text.lines() {
            self.line(line, &mut layer.ops);
        }
        self.custom_size += text.len() + (layer.ops.len() - raw) * size_of::<Op>();
        let effects = (layer.ops.len() - raw - 1) as u32;
        // More would be a file, not a template. They would be written as commands of their own.
        layer.ops[raw] = Cmd::Raw { start, len, effects: effects.min(MAX_EFFECTS) }.into();
    }

    /// Reads a whole line with its comment and appends its effects.
    pub(crate) fn line(&mut self, line: &str, out: &mut Vec<Op>) -> Meaning {
        let (code, comment) = match line.split_once(';') {
            Some((code, comment)) => (code, Some(comment)),
            None => (line, None),
        };
        let code = code.trim();
        if !code.is_empty() {
            return self.command(code, out);
        }
        if let Some(comment) = comment {
            self.comment(comment, out);
        }
        Meaning::Partial
    }

    /// Reads a comment that takes a line of its own.
    pub(crate) fn comment(&mut self, comment: &str, out: &mut Vec<Op>) {
        let tag = comment.trim();
        match tag {
            "FLUSH_START" | "VFLUSH_START" => self.push(Cmd::Mark(Mark::FlushStart), out),
            "FLUSH_END" | "VFLUSH_END" => self.push(Cmd::Mark(Mark::FlushEnd), out),
            "WIPE_TOWER_START" => self.push(Cmd::Mark(Mark::TowerStart), out),
            "WIPE_TOWER_END" => self.push(Cmd::Mark(Mark::TowerEnd), out),
            "PAUSE_PRINT" | "PAUSE_PRINTING" => self.push(Cmd::Mark(Mark::Pause), out),
            "CUSTOM_GCODE" => self.push(Cmd::Mark(Mark::CustomGcode), out),
            "MACHINE_END_GCODE_START" => self.finished = true,
            // Filament that a macro purges into a device of its own, as with Happy Hare
            _ if tag.starts_with("EXTERNAL_PURGE") => {
                let digits = tag.find(|c: char| c.is_ascii_digit()).unwrap_or(tag.len());
                if let Some((e, _)) = rslicer_compat::parse_f64_prefix(&tag[digits..]) {
                    self.push(Cmd::Purge(e as f32), out);
                }
            }
            _ if self.dialect.manual_change && tag.starts_with("MANUAL_TOOL_CHANGE T") => {
                if let Some(tool) = small_number(&tag.as_bytes()["MANUAL_TOOL_CHANGE T".len()..]) {
                    self.select(tool, out);
                }
            }
            _ if tag.starts_with("COLOR_CHANGE") => self.push(Cmd::Mark(Mark::ColorChange), out),
            // Commands that only the time estimate sees, for what the firmware does by itself
            _ if comment.starts_with('V') => {
                let end = comment.find([' ', '\t']).unwrap_or(comment.len());
                if matches!(&comment[1..end], "G1" | "M104" | "M109") {
                    self.command(comment[1..].trim(), out);
                }
            }
            _ => {}
        }
    }

    #[inline]
    fn push(&mut self, cmd: Cmd, out: &mut Vec<Op>) {
        let op = Op::from(cmd);
        self.state.apply(op);
        out.push(op);
    }

    /// Reads a command without its comment and appends its effects.
    // Orca: GCodeProcessor.cpp::GCodeProcessor::process_gcode_line
    pub(crate) fn command(&mut self, code: &str, out: &mut Vec<Op>) -> Meaning {
        let bytes = code.as_bytes();
        // `G1X10` has no space, so the number ends a G or M command.
        let end = match bytes[0] {
            b'G' | b'g' | b'M' | b'm' => {
                1 + bytes[1..].iter().take_while(|b| b.is_ascii_digit() || **b == b'.').count()
            }
            _ => bytes.iter().position(u8::is_ascii_whitespace).unwrap_or(bytes.len()),
        };
        let (name, args) = code.split_at(end);
        let args = args.split_once('*').map_or(args, |(args, _checksum)| args);
        if let [b'G' | b'g', digits @ ..] = name.as_bytes()
            && let Some(number) = small_number(digits)
        {
            let mut words = std::mem::take(&mut self.words);
            words.read(args);
            let meaning = self.g(number, &words, args, out);
            self.words = words;
            return meaning;
        }
        if let [b'M' | b'm', digits @ ..] = name.as_bytes()
            && let Some(number) = small_number(digits)
        {
            return self.m(number, &Words::parse(args), out);
        }
        if let [b'T' | b't', digits @ ..] = name.as_bytes()
            && let Some(tool) = small_number(digits)
        {
            return self.select(tool, out);
        }
        self.macro_call(name, args, out)
    }

    #[inline]
    fn g(&mut self, number: u32, words: &Words, args: &str, out: &mut Vec<Op>) -> Meaning {
        match number {
            0 | 1 => self.linear(words, out),
            2 | 3 => self.arc(words, number == 3, out),
            4 => self.dwell(words, out),
            10 if self.dialect.flavor == GcodeFlavor::RepRapFirmware && words.has_any(b"PRSLXYZ") => {
                // With parameters, this sets a tool's temperatures or offsets.
                if let Some(s) = words.get(b'S') {
                    self.nozzle(words.get(b'P'), s.max(0.0), false, out);
                }
                if words.only(b"PS") && words.has(b'S') { Meaning::Complete } else { Meaning::Partial }
            }
            10 | 22 => self.complete(Cmd::FirmwareRetract(true), out),
            11 | 23 => self.complete(Cmd::FirmwareRetract(false), out),
            20 => {
                self.scale = MM_PER_INCH;
                Meaning::Partial
            }
            21 => {
                self.scale = 1.0;
                Meaning::Partial
            }
            28 => {
                self.home(args, out);
                Meaning::Partial
            }
            29 => {
                // One leveling run may be split over several subcommands.
                if !self.leveled && (!self.dialect.bambu || self.leveling_block) {
                    self.leveled = true;
                    self.push(Cmd::Dwell(BED_LEVELING_TIME), out);
                }
                Meaning::Partial
            }
            90 => {
                self.relative = false;
                Meaning::Partial
            }
            91 => {
                self.relative = true;
                Meaning::Partial
            }
            92 => self.set_position(words, out),
            _ => Meaning::Partial,
        }
    }

    fn complete(&mut self, cmd: Cmd, out: &mut Vec<Op>) -> Meaning {
        self.push(cmd, out);
        Meaning::Complete
    }

    /// Whether coordinates in the text equal those of the stream.
    fn is_plain(&self) -> bool {
        !self.relative && self.scale == 1.0 && self.origin == [0.0; 3]
    }

    #[inline]
    fn target(&self, axis: usize, value: f64) -> f64 {
        let value = value * self.scale;
        if self.relative { self.position[axis] + value } else { self.origin[axis] + value }
    }

    #[inline]
    fn linear(&mut self, words: &Words, out: &mut Vec<Op>) -> Meaning {
        let mut to = self.position;
        for (axis, letter) in (*b"XYZ").into_iter().enumerate() {
            if let Some(v) = words.get(letter) {
                to[axis] = self.target(axis, v);
                self.knows_height |= axis == 2 && !self.relative;
            }
        }
        self.feedrate(words, out);
        self.travel_to(to, words, None, out)
    }

    fn feedrate(&mut self, words: &Words, out: &mut Vec<Op>) {
        if let Some(f) = words.get(b'F') {
            let f = (f * self.scale) as f32;
            if f != self.state.feedrate && f > 0.0 {
                self.push(Cmd::Feedrate(f), out);
            }
        }
    }

    /// Moves to a physical position, extruding as the `E` word says.
    #[inline]
    fn travel_to(
        &mut self,
        to: [f64; 3],
        words: &Words,
        arc: Option<(DVec2, bool)>,
        out: &mut Vec<Op>,
    ) -> Meaning {
        let e = words.get(b'E').map_or(0.0, |v| {
            let v = v * self.scale;
            if self.relative || self.relative_e { v } else { self.e_origin + v - self.e }
        });
        self.e += e;
        self.position = to;
        let offset = self.dialect.offset(self.state.tool);
        let point = Point::from_mm(DVec2::new(to[0], to[1]) + offset);
        // More does not fit into an op, and must not end up somewhere else.
        let dz = mm_to_units(to[2].clamp(-FARTHEST, FARTHEST)) - self.state.z;
        let e = e as f32;
        let moves_xy = point != self.state.pos || arc.is_some();
        if moves_xy || dz != 0 {
            let kind = if self.wiping {
                MoveKind::Wipe
            } else if moves_xy && e > 0.0 {
                MoveKind::Extrude
            } else {
                MoveKind::Travel
            };
            if let Some((center, ccw)) = arc {
                self.push(Cmd::Arc { center: Point::from_mm(center + offset), ccw }, out);
            }
            self.push(Cmd::Move { kind, to: point, dz, e }, out);
        } else if e != 0.0 {
            self.push(Cmd::Filament { e }, out);
        }
        if self.is_plain() { Meaning::Complete } else { Meaning::Partial }
    }

    // Orca: GCodeProcessor.cpp::GCodeProcessor::process_G2_G3
    fn arc(&mut self, words: &Words, ccw: bool, out: &mut Vec<Op>) -> Meaning {
        let from = DVec2::new(self.position[0], self.position[1]);
        let mut to = self.position;
        for (axis, letter) in (*b"XYZ").into_iter().enumerate() {
            if let Some(v) = words.get(letter) {
                to[axis] = self.target(axis, v);
                self.knows_height |= axis == 2 && !self.relative;
            }
        }
        let end = DVec2::new(to[0], to[1]);
        let center = if let Some(r) = words.get(b'R') {
            let r = r * self.scale;
            let chord = end - from;
            let half = 0.5 * chord.length();
            if r == 0.0 || half == 0.0 {
                return Meaning::Partial;
            }
            // A negative radius asks for the longer way round.
            let height = (r * r - half * half).max(0.0).sqrt();
            let side = if ccw == (r > 0.0) { 1.0 } else { -1.0 };
            from + chord * 0.5 + chord.perp().normalize() * height * side
        } else if words.has_any(b"IJ") {
            from + DVec2::new(words.get(b'I').unwrap_or(0.0), words.get(b'J').unwrap_or(0.0)) * self.scale
        } else {
            return Meaning::Partial;
        };
        self.feedrate(words, out);
        let meaning = self.travel_to(to, words, Some((center, ccw)), out);
        if words.has(b'R') { Meaning::Partial } else { meaning }
    }

    fn dwell(&mut self, words: &Words, out: &mut Vec<Op>) -> Meaning {
        let seconds = words.get(b'S').or_else(|| words.get(b'P').map(|ms| ms * 0.001));
        if let Some(s) = seconds {
            self.push(Cmd::Dwell(s.max(0.0) as f32), out);
        }
        Meaning::Partial
    }

    // Orca: GCodeProcessor.cpp::GCodeProcessor::process_G28
    fn home(&mut self, args: &str, out: &mut Vec<Op>) {
        let mut homed = [false; 3];
        for word in args.split_ascii_whitespace() {
            let axes = word.bytes().map(|b| b.to_ascii_uppercase());
            if axes.clone().all(|b| (b'X'..=b'Z').contains(&b)) {
                axes.for_each(|b| homed[usize::from(b - b'X')] = true);
            } else if let [axis, number, ..] = word.as_bytes()
                && (b'X'..=b'Z').contains(&axis.to_ascii_uppercase())
                && (number.is_ascii_digit() || b"+-.".contains(number))
            {
                homed[usize::from(axis.to_ascii_uppercase() - b'X')] = true;
            }
        }
        if homed == [false; 3] {
            homed = [true; 3];
        }
        self.knows_height &= !homed[2];
        let mut to = self.position;
        for axis in 0..3 {
            if homed[axis] {
                to[axis] = self.origin[axis];
            }
        }
        self.travel_to(to, &Words::default(), None, out);
    }

    // Orca: GCodeProcessor.cpp::GCodeProcessor::process_G92
    fn set_position(&mut self, words: &Words, out: &mut Vec<Op>) -> Meaning {
        for (axis, letter) in (*b"XYZ").into_iter().enumerate() {
            if let Some(v) = words.get(letter) {
                self.origin[axis] = self.position[axis] - v * self.scale;
            }
        }
        if words.is_empty() {
            self.origin = self.position;
            self.e_origin = self.e;
        }
        let Some(e) = words.get(b'E') else {
            self.push(Cmd::Dwell(0.0), out);
            return Meaning::Partial;
        };
        // Starting over near zero keeps the precision of absolute extruder positions.
        self.e = e * self.scale + self.e_origin;
        self.push(Cmd::Mark(Mark::ResetE), out);
        if words.only(b"E") && e == 0.0 { Meaning::Complete } else { Meaning::Partial }
    }

    fn select(&mut self, tool: u32, out: &mut Vec<Op>) -> Meaning {
        // 255 and up are commands to the firmware in disguise.
        let known = self.dialect.filaments == 0 || (tool as usize) < self.dialect.filaments;
        if tool > 254 || !known {
            return Meaning::Partial;
        }
        self.push(Cmd::Tool(tool as u16), out);
        Meaning::Complete
    }

    fn nozzle(&mut self, tool: Option<f64>, celsius: f64, wait: bool, out: &mut Vec<Op>) {
        let tool = tool.map_or(Cmd::CURRENT_TOOL, |t| t as u16);
        self.push(Cmd::Temperature { heater: Heater::Nozzle, tool, celsius: celsius as f32, wait }, out);
    }

    fn m(&mut self, number: u32, words: &Words, out: &mut Vec<Op>) -> Meaning {
        use GcodeFlavor as F;
        let flavor = self.dialect.flavor;
        let exact = |complete: bool| if complete { Meaning::Complete } else { Meaning::Partial };
        let get = |letter| words.get(letter).map(|v| v as f32);
        match number {
            1 => {
                self.push(Cmd::Dwell(0.0), out);
                Meaning::Partial
            }
            82 | 83 => {
                self.relative_e = number == 83;
                Meaning::Partial
            }
            104 | 109 => {
                let wait = number == 109;
                if let Some(s) = words.get(b'S') {
                    self.nozzle(words.get(b'T'), s, wait, out);
                    return exact(words.only(b"ST"));
                }
                if let Some(r) = words.get(b'R') {
                    self.nozzle(words.get(b'T'), r, wait, out);
                }
                Meaning::Partial
            }
            106 => {
                let fan = match words.get(b'P').map(|p| p as i32) {
                    None | Some(1) => Fan::Part,
                    Some(2) => Fan::Auxiliary,
                    Some(3) => Fan::Exhaust,
                    Some(_) => return Meaning::Partial,
                };
                self.push(Cmd::Fan(fan, get(b'S').map_or(100.0, |s| s * 100.0 / 255.0)), out);
                exact(words.has(b'S') && words.only(b"SP"))
            }
            107 => {
                self.push(Cmd::Fan(Fan::Part, 0.0), out);
                exact(words.is_empty())
            }
            108 | 135 if flavor == if number == 108 { F::Sailfish } else { F::MakerWare } => {
                words.get(b'T').map_or(Meaning::Partial, |t| self.select(t as u32, out))
            }
            140 | 190 | 141 | 191 => {
                let wait = number >= 190;
                let heater = if number.is_multiple_of(10) { Heater::Bed } else { Heater::Chamber };
                if let Some(s) = words.get(b'S').or(words.get(b'R')) {
                    self.push(
                        Cmd::Temperature { heater, tool: Cmd::CURRENT_TOOL, celsius: s as f32, wait },
                        out,
                    );
                    if number == 191 && s > WARM_CHAMBER {
                        self.push(Cmd::Dwell(CHAMBER_HEATING_TIME), out);
                    }
                }
                exact(words.has(b'S') && words.only(b"S"))
            }
            201 => self.limits(
                words,
                [
                    Limit::MaxAccelerationX,
                    Limit::MaxAccelerationY,
                    Limit::MaxAccelerationZ,
                    Limit::MaxAccelerationE,
                ],
                self.scale as f32,
                out,
            ),
            401 if flavor == F::Repetier => {
                self.save("");
                Meaning::Partial
            }
            402 if flavor == F::Repetier => {
                self.go_back(words, out);
                Meaning::Partial
            }
            203 if flavor != F::Repetier => {
                let per_second = matches!(flavor, F::MarlinLegacy | F::Marlin2 | F::Smoothie | F::Klipper);
                self.limits(
                    words,
                    [Limit::MaxSpeedX, Limit::MaxSpeedY, Limit::MaxSpeedZ, Limit::MaxSpeedE],
                    if per_second { 1.0 } else { 1.0 / 60.0 },
                    out,
                )
            }
            204 => {
                let zero = |letter| get(letter).unwrap_or(0.0);
                let (print, travel, retract) = match (flavor, get(b'S')) {
                    (F::Klipper, Some(s)) => (s, s, 0.0),
                    (F::Klipper, None) => {
                        let both = zero(b'P').min(zero(b'T'));
                        (both, both, 0.0)
                    }
                    (_, Some(s)) => (s, s, zero(b'T')),
                    (_, None) => (zero(b'P'), zero(b'T'), zero(b'R')),
                };
                self.push(Cmd::Acceleration { print, travel, retract }, out);
                let split = matches!(flavor, F::Marlin2 | F::RepRapFirmware);
                exact(if split { words.only(b"PT") } else { words.only(b"S") })
            }
            205 | 566 => {
                let scale = if number == 566 { 1.0 / 60.0 } else { 1.0 };
                let get = |letter| get(letter).map(|v| v * scale);
                if let Some(x) = get(b'X').or(get(b'Y')) {
                    self.push(Cmd::Jerk { x: get(b'X').unwrap_or(x), y: get(b'Y').unwrap_or(x) }, out);
                }
                let mut others = vec![(b'Z', Limit::JerkZ), (b'E', Limit::JerkE)];
                if number == 205 {
                    others.extend([
                        (b'S', Limit::MinExtrudeSpeed),
                        (b'T', Limit::MinTravelSpeed),
                        (b'J', Limit::JunctionDeviation),
                    ]);
                }
                for (letter, limit) in others {
                    if let Some(v) = get(letter) {
                        self.push(Cmd::Limit(limit, v), out);
                    }
                }
                exact(words.has(b'X') && words.has(b'Y') && words.only(b"XY"))
            }
            221 => {
                // Bambu's start G-code has `M221 S` to save the state of the soft end stops. The reference takes it
                // for a flow of zero, which lifts the limits on the filament's speed. Printed times rely on that.
                if let Some(s) = get(b'S').or(words.has(b'S').then_some(0.0))
                    && !words.has(b'T')
                {
                    self.push(Cmd::FlowFactor(s * 0.01), out);
                }
                Meaning::Partial
            }
            400 => {
                let seconds = words.get(b'S').or_else(|| words.get(b'P').map(|ms| ms * 0.001));
                let skip = if seconds.is_some() { self.finished } else { flavor != F::Klipper };
                if !skip {
                    self.push(Cmd::Dwell(seconds.unwrap_or(0.0) as f32), out);
                }
                Meaning::Partial
            }
            572 | 900 => {
                let value = if number == 900 { get(b'K') } else { get(b'S') };
                if let Some(v) = value {
                    self.push(Cmd::PressureAdvance(v), out);
                }
                exact(value.is_some() && words.only(if number == 900 { b"KLM" } else { b"DSS" }))
            }
            622 => {
                self.leveling_block |= words.get(b'J').is_some_and(|j| j.round() == 1.0);
                Meaning::Partial
            }
            623 => {
                self.leveling_block = false;
                Meaning::Partial
            }
            702 => {
                if words.has(b'C') {
                    self.push(Cmd::Mark(Mark::Unload), out);
                }
                Meaning::Partial
            }
            1020 => {
                if let Some(s) = words.get(b'S').filter(|s| (0.0..255.0).contains(s)) {
                    self.select(s as u32, out);
                }
                Meaning::Partial
            }
            6211 => {
                self.elegoo_filament_change(words, out);
                Meaning::Partial
            }
            _ => Meaning::Partial,
        }
    }

    /// Elegoo's firmware changes filament and flushes on its own.
    // Orca: ElegooGCodeProcessorHelper.cpp::process_elegoo_M6211
    fn elegoo_filament_change(&mut self, words: &Words, out: &mut Vec<Op>) {
        let Some(length) = words.get(b'L').filter(|l| *l > 0.0) else { return };
        let Some(tool) = words.get(b'T').filter(|t| (0.0..255.0).contains(t)) else { return };
        let at = [self.position[0], self.position[1]];
        let time = elegoo::filament_change_time(&self.dialect.model, words, length, at);
        self.select(tool as u32, out);
        if let Some(s) = words.get(b'S') {
            self.nozzle(None, s, false, out);
        }
        self.push(Cmd::Dwell(time as f32), out);
        self.push(Cmd::Purge(length as f32), out);
    }

    fn limits(&mut self, words: &Words, limits: [Limit; 4], scale: f32, out: &mut Vec<Op>) -> Meaning {
        for (letter, limit) in (*b"XYZE").into_iter().zip(limits) {
            if let Some(v) = words.get(letter) {
                self.push(Cmd::Limit(limit, v as f32 * scale), out);
            }
        }
        Meaning::Partial
    }

    fn macro_call(&mut self, name: &str, args: &str, out: &mut Vec<Op>) -> Meaning {
        let number = |key| klipper_param(args, key).and_then(rslicer_compat::parse_f64).map(|v| v as f32);
        let is = |other: &str| name.eq_ignore_ascii_case(other);
        if is("SET_VELOCITY_LIMIT") {
            return self.velocity_limit(args, out);
        }
        if is("SET_PRESSURE_ADVANCE") {
            let Some(v) = number("ADVANCE") else { return Meaning::Partial };
            self.push(Cmd::PressureAdvance(v), out);
            return if args.contains("SMOOTH_TIME") { Meaning::Partial } else { Meaning::Complete };
        }
        if is("SYNC") {
            if let Some(t) = Words::parse(args).get(b'T') {
                self.push(Cmd::Dwell(t.max(0.0) as f32), out);
            }
        } else if is("SAVE_GCODE_STATE") {
            self.save(klipper_param(args, "NAME").unwrap_or("default"));
        } else if is("RESTORE_GCODE_STATE") {
            self.restore(args, out);
        }
        Meaning::Partial
    }

    fn save(&mut self, name: &str) {
        let saved = Saved {
            origin: self.origin,
            e_origin: self.e_origin,
            position: self.position,
            e: self.e,
            relative: self.relative,
            relative_e: self.relative_e,
            feedrate: self.state.feedrate,
        };
        if self.saved.len() < MAX_SAVED || self.saved.contains_key(name) {
            self.saved.insert(name.to_owned(), saved);
        }
    }

    /// Repetier's way back to where `M401` was, in the axes given or in all.
    // Orca: GCodeProcessor.cpp::GCodeProcessor::process_M402
    fn go_back(&mut self, words: &Words, out: &mut Vec<Op>) {
        let Some(saved) = self.saved.get("").cloned() else { return };
        let all = !words.has_any(b"XYZ");
        let mut to = self.position;
        for (axis, letter) in (*b"XYZ").into_iter().enumerate() {
            if all || words.has(letter) {
                to[axis] = saved.position[axis];
            }
        }
        let speed = words.get(b'F').map_or(saved.feedrate, |f| f as f32);
        self.push(Cmd::Feedrate(speed), out);
        self.travel_to(to, &Words::default(), None, out);
        self.e = saved.e;
    }

    // Orca: GCodeProcessor.cpp::GCodeProcessor::process_RESTORE_GCODE_STATE
    fn restore(&mut self, args: &str, out: &mut Vec<Op>) {
        let Some(saved) = self.saved.get(klipper_param(args, "NAME").unwrap_or("default")).cloned() else {
            return;
        };
        self.origin = saved.origin;
        if klipper_param(args, "MOVE").is_some_and(|v| v != "0") {
            let speed = klipper_param(args, "MOVE_SPEED").and_then(rslicer_compat::parse_f64);
            let speed = speed.filter(|v| *v > 0.0).map_or(saved.feedrate, |v| (v * 60.0) as f32);
            self.push(Cmd::Feedrate(speed), out);
            self.travel_to(saved.position, &Words::default(), None, out);
        }
        if saved.feedrate != self.state.feedrate {
            self.push(Cmd::Feedrate(saved.feedrate), out);
        }
        self.relative = saved.relative;
        self.relative_e = saved.relative_e;
        // Klipper leaves the extruder where it is and shifts its coordinate.
        self.e_origin = saved.e_origin;
        self.e = saved.e;
    }

    // Orca: GCodeProcessor.cpp::GCodeProcessor::process_SET_VELOCITY_LIMIT
    fn velocity_limit(&mut self, args: &str, out: &mut Vec<Op>) -> Meaning {
        let get = |key| klipper_param(args, key).and_then(rslicer_compat::parse_f64).map(|v| v as f32);
        if let Some(v) = get("ACCEL").filter(|v| *v > 0.0) {
            self.push(Cmd::Acceleration { print: v, travel: v, retract: 0.0 }, out);
        }
        // Klipper only heeds the older ACCEL_TO_DECEL on lines without a cruise ratio.
        if let Some(v) = get("MINIMUM_CRUISE_RATIO").filter(|v| (0.0..1.0).contains(v)) {
            self.push(Cmd::Limit(Limit::CruiseRatio, v), out);
        } else if let Some(v) = get("ACCEL_TO_DECEL").filter(|v| *v > 0.0) {
            self.push(Cmd::Limit(Limit::AccelToDecel, v), out);
        }
        if let Some(v) = get("SQUARE_CORNER_VELOCITY").filter(|v| *v >= 0.0) {
            self.push(Cmd::Jerk { x: v, y: v }, out);
        }
        let Some(v) = get("VELOCITY").filter(|v| *v > 0.0) else { return Meaning::Complete };
        self.push(Cmd::Limit(Limit::MaxSpeedX, v), out);
        self.push(Cmd::Limit(Limit::MaxSpeedY, v), out);
        Meaning::Partial
    }
}

/// A command number. Subcommands such as `G29.1` are other commands, except that G28 and G29 pass for the whole.
fn small_number(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() || digits.len() > 6 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(digits.iter().fold(0, |n, d| n * 10 + u32::from(d - b'0')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_a_limited_number_of_states() {
        let mut interpreter = Interpreter::new(Dialect::new(&PrintConfig::default()));
        let text: String = (0..MAX_SAVED + 100).map(|i| format!("SAVE_GCODE_STATE NAME=s{i}\n")).collect();
        interpreter.custom(&mut Layer::default(), &text);
        assert_eq!(interpreter.saved.len(), MAX_SAVED);
    }
}
