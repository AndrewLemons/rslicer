//! Follows what a printer would do with a file, command by command and with next to no memory.
//!
//! [`GcodeReader`](crate::GcodeReader) understands files as slicers write them. This is for files that nobody vouches for, so
//! it does not believe their comments: a block that says it only has settings is read like everything else, and
//! what printers take for a new line is one here.

use std::io::{self, BufRead};
use std::ops::ControlFlow;

use rslicer_config::enums::GcodeFlavor;
use rslicer_geometry::mm_to_units;

use crate::changes::{Change, change, split};
use crate::interpreter::{Interpreter, Spot};
use crate::plain::{Letters, has_control, is_plain, letters, without_number};
use crate::words::{Words, klipper_param};
use crate::{Cmd, Dialect, Feature, Heater, MoveKind, Op, State};

/// What is kept of a line, in bytes. Firmware reads far less.
const LONGEST: usize = 16 << 10;
/// What is read at once without an end, in bytes.
const PIECE: u64 = 64 << 20;
/// Blocks within blocks that may be skipped. Nobody writes more.
const DEEPEST: usize = 8;
/// How often a scan can be stopped, in lines.
const TURN: u64 = 1 << 14;

/// Reads up to the next of `ends` or the end of the source, and keeps the first `most` bytes. Returns that end, which
/// is zero for the last line, and how much was read, or `None` if there was nothing left. What is longer than any line can be
/// comes in pieces.
pub(crate) fn read_line(
    source: &mut impl BufRead,
    ends: [u8; 2],
    most: usize,
    line: &mut Vec<u8>,
) -> io::Result<Option<(u8, u64)>> {
    line.clear();
    let mut read = 0;
    loop {
        let data = match source.fill_buf() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            data => data?,
        };
        if data.is_empty() {
            return Ok((read > 0).then_some((0, read)));
        }
        let end = data.iter().position(|b| ends.contains(b));
        let part = &data[..end.unwrap_or(data.len())];
        line.extend_from_slice(&part[..part.len().min(most - line.len())]);
        let used = part.len() + usize::from(end.is_some());
        let end = end.map(|at| data[at]);
        source.consume(used);
        read += used as u64;
        if end.is_some() || read > PIECE {
            return Ok(Some((end.unwrap_or(0), read)));
        }
    }
}

/// Something that a file makes a printer do.
#[derive(Clone, Copy, Debug)]
pub struct Deed<'a> {
    /// Counted from one, as editors do.
    pub line: u64,
    /// The whole command, without a comment.
    pub code: &'a str,
    /// Before it happens.
    pub state: &'a State,
    pub what: What,
    /// What the file claims to print.
    pub feature: Feature,
    /// The first layer has begun, or so the file says.
    pub is_layer: bool,
    /// The file gives distances, not places.
    pub is_relative: bool,
    /// Only distances were given since the axes went home, whose heights differ.
    pub is_from_home: bool,
    /// The nozzle may be higher than `state`, so that a way up can be one down.
    pub may_sink: bool,
    /// It is known where over the bed this is. It may not be after commands that the printer can skip.
    pub is_there: bool,
    /// Some printers know commands in small letters, others pass over them. A file that has any is read both ways at the same time,
    /// and this tells which one it is, 0 or 1.
    pub reading: usize,
    /// By how much heights are shifted downwards at most, in mm. Never up, as not every printer does that.
    pub shift: f64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    Cmd(Cmd),
    /// Printers may read this differently, or it goes where nobody can follow. The code is all of the line.
    Unclear,
    /// All heights are lower from here on.
    Lowered,
    /// Something that the printer keeps for itself.
    Changes(Change),
}

/// Reads a file to its end, or until one of the functions says that it is enough. The printer ends at the height `top`, in mm,
/// if that is known. `is_wanted` hears every now and then how many bytes were read.
pub fn scan(
    mut source: impl BufRead,
    dialect: Dialect,
    top: Option<f64>,
    mut is_wanted: impl FnMut(u64) -> bool,
    mut see: impl FnMut(Deed) -> ControlFlow<()>,
) -> io::Result<()> {
    let mut scan = Scan { top: top.map(mm_to_units), ..Scan::new(dialect) };
    let (mut line, mut number, mut bytes) = (Vec::new(), 1, 0);
    let mut turn = 0_u64;
    let mut text = String::new();
    // For printers that do not know small letters.
    let mut strict: Option<Scan> = None;
    while let Some((end, read)) = read_line(&mut source, *b"\n\r", LONGEST, &mut line)? {
        turn += 1;
        bytes += read;
        if (turn.is_multiple_of(TURN) || read > PIECE) && !is_wanted(bytes) {
            return Ok(());
        }
        // What is behind the end of a comment stays a comment.
        let is_cut =
            read > LONGEST as u64 && line.len() == LONGEST && !line.trim_ascii_start().starts_with(b";");
        if (is_cut || has_control(&line)) && scan.tell(number, "", What::Unclear, &mut see).is_break() {
            return Ok(());
        }
        let line = match std::str::from_utf8(&line) {
            Ok(line) => line,
            Err(_) => {
                text.clear();
                text.push_str(&String::from_utf8_lossy(&line));
                &text
            }
        };
        if strict.is_none() && !scan.is_caseless() && scan.has_small_letters(line) {
            strict = Some(Scan { is_strict: true, ..scan.clone() });
        }
        if scan.line(number, line, &mut see).is_break()
            || strict.as_mut().is_some_and(|strict| strict.line(number, line, &mut see).is_break())
        {
            return Ok(());
        }
        number += u64::from(end == b'\n');
    }
    Ok(())
}

/// By how much all heights are shifted after a text, in mm.
pub fn height_shift(text: &str, flavor: GcodeFlavor) -> f64 {
    let mut scan = Scan::new(Dialect { flavor, ..Dialect::default() });
    for (line, number) in text.lines().zip(1..) {
        // Sees everything, and never asks to stop.
        _ = scan.line(number, line, &mut |_| ControlFlow::Continue(()));
    }
    scan.offsets.iter().sum()
}

/// Commands that a printer can leave out, by what begins and ends them.
#[derive(Clone, Copy, PartialEq)]
enum Block {
    /// `M622` to `M623` of Bambu Lab, on a condition.
    Condition,
    /// `M624` to `M625` of Bambu Lab, for objects.
    Label,
    /// Between two of `M486 S`. Klipper has something like it (`EXCLUDE_OBJECT_START`), but follows all moves of objects that it
    /// leaves out, so nothing is hidden there.
    Marlin,
}

impl Block {
    /// Objects can be left out from any line on, and maybe only their moves.
    fn is_object(self) -> bool {
        self != Self::Condition
    }
}

/// How things were before a block.
#[derive(Clone)]
struct Skipped {
    by: Block,
    spot: Spot,
    z: i32,
    /// The lowest height since then at which the nozzle may have stayed, in units.
    low: i32,
    offsets: [f64; 2],
    is_from_home: bool,
    is_unsure: [bool; 2],
    /// Numbers were something else than before, distances or not, for places and for filament.
    is_other: [bool; 2],
    /// Numbers mean the same at each end, and the place is the same.
    is_same: bool,
    is_there: bool,
}

impl Skipped {
    /// It may have ended here. Lines after this do not count, so it does not help if they undo what others did.
    fn end(&mut self, scan: &Scan) {
        let spot = scan.interpreter.spot();
        self.is_other[0] |= spot.relative != self.spot.relative;
        self.is_other[1] |= spot.relative_e != self.spot.relative_e;
        self.is_same &= spot.is_like(&self.spot);
        self.is_there &= spot.is_at(&self.spot);
        self.is_from_home &= scan.is_from_home;
        self.spot.lower_origin(&spot);
        self.offsets = [0, 1].map(|i| self.offsets[i].min(scan.offsets[i]));
        self.low = self.low.min(scan.state.z - scan.hidden);
    }
}

#[derive(Clone)]
struct Scan {
    /// Passes over small letters.
    is_strict: bool,
    flavor: GcodeFlavor,
    interpreter: Interpreter,
    /// That of the interpreter, one op at a time.
    state: State,
    feature: Feature,
    is_layer: bool,
    /// See [`Deed::is_there`], for both axes.
    is_there: [bool; 2],
    /// See [`Deed::is_from_home`].
    is_from_home: bool,
    /// As it was before blocks that may be skipped.
    skipped: Vec<Skipped>,
    top: Option<i32>,
    /// How much lower than `state` the nozzle may be, in units: after blocks that were left out, and where the printer ended
    /// before the way up did. A move to a height makes good for it. Everything that starts from the height at hand has to
    /// [`settle`](Self::settle) first. Without that, such as for lines at the same height, it does not matter: lower places
    /// were looked at when the nozzle went there.
    hidden: i32,
    /// See [`Deed::may_sink`].
    is_settled: bool,
    /// Nobody knows whether numbers are distances now, for places and for filament.
    is_unsure: [bool; 2],
    /// What two kinds of printers were told about heights. Each ignores the other.
    offsets: [f64; 2],
    /// The lowest of the first that was saved.
    saved_offset: f64,
    /// The most that the first can be now, and that each ever was.
    highest_offset: f64,
    highest: [f64; 2],
    shift: f64,
    ops: Vec<Op>,
}

impl Scan {
    fn new(dialect: Dialect) -> Self {
        Self {
            is_strict: false,
            flavor: dialect.flavor,
            interpreter: Interpreter::new(dialect),
            state: State::default(),
            feature: Feature::Unknown,
            is_layer: false,
            is_there: [true; 2],
            is_from_home: true,
            skipped: Vec::new(),
            top: None,
            hidden: 0,
            is_settled: false,
            is_unsure: [false; 2],
            offsets: [0.0; 2],
            saved_offset: 0.0,
            highest_offset: 0.0,
            highest: [0.0; 2],
            shift: 0.0,
            ops: Vec::new(),
        }
    }

    fn line(
        &mut self,
        number: u64,
        line: &str,
        see: &mut impl FnMut(Deed) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let line = line.trim();
        if let Some(comment) = line.strip_prefix(';') {
            self.comment(comment);
            return ControlFlow::Continue(());
        }
        let code = line.split_once(';').map_or(line, |(code, _)| code).trim();
        let (code, is_numbered) = without_number(code);
        if code.is_empty() {
            return ControlFlow::Continue(());
        }
        if self.flavor != GcodeFlavor::RepRapFirmware {
            if self.is_strict {
                match letters(code) {
                    Letters::SmallName => return ControlFlow::Continue(()),
                    Letters::SmallArgs => {
                        let is_known = |word: &&str| !word.starts_with(|c: char| c.is_ascii_lowercase());
                        let known: Vec<_> = code.split(' ').filter(is_known).collect();
                        return self.command(number, &known.join(" "), see);
                    }
                    Letters::Usual => {}
                }
            }
            if !is_numbered || !is_plain(code, self.flavor) {
                self.tell(number, code, What::Unclear, see)?;
            }
            return self.command(number, code, see);
        }
        // This firmware takes several commands from a line, and comments in parentheses.
        let whole = code;
        let mut is_clear = is_numbered && !code.contains('(');
        let code = without_parentheses(code);
        let mut rest = code.trim();
        let is_text = |code: &str| {
            ["M117", "M118", "M291", "M98", "M23", "M30", "M32"].iter().any(|m| code.starts_with(m))
        };
        while !rest.is_empty() {
            let bytes = rest.as_bytes();
            let next = (1..bytes.len().saturating_sub(1)).find(|&i| {
                bytes[i - 1].is_ascii_whitespace()
                    && matches!(bytes[i], b'G' | b'g' | b'M' | b'm')
                    && bytes[i + 1].is_ascii_digit()
            });
            let (first, others) = rest.split_at(next.filter(|_| !is_text(rest)).unwrap_or(rest.len()));
            is_clear &= is_plain(first.trim(), self.flavor);
            self.command(number, first.trim(), see)?;
            rest = others;
        }
        match is_clear {
            true => ControlFlow::Continue(()),
            false => self.tell(number, whole, What::Unclear, see),
        }
    }

    /// Whether everybody who speaks this dialect takes small letters for capitals.
    fn is_caseless(&self) -> bool {
        matches!(self.flavor, GcodeFlavor::Klipper | GcodeFlavor::RepRapFirmware)
    }

    fn has_small_letters(&self, line: &str) -> bool {
        let code = line.split_once(';').map_or(line, |(code, _)| code).trim();
        letters(without_number(code).0) != Letters::Usual
    }

    /// Something begins that may be skipped.
    fn open(&mut self, by: Block) -> bool {
        if self.skipped.len() == DEEPEST {
            return false;
        }
        self.skipped.push(Skipped {
            by,
            spot: self.interpreter.spot(),
            z: self.state.z,
            low: self.state.z - self.hidden,
            offsets: self.offsets,
            is_from_home: self.is_from_home,
            is_unsure: self.is_unsure,
            is_other: [false; 2],
            is_same: true,
            is_there: true,
        });
        true
    }

    /// The same where nobody says whether a second one within the first ends that or adds to it. What was before may have
    /// been skipped either way, and the first may still be open.
    fn open_within(&mut self, by: Block) -> bool {
        let Some(outer) = self.skipped.last().filter(|outer| outer.by == by).cloned() else {
            let is_clear = !self.is_in(by);
            return self.open(by) && is_clear;
        };
        let is_clear = self.close(by);
        self.skipped.push(outer);
        self.open(by) && is_clear
    }

    /// It ends. Goes on with the lower of both heights. Returns whether it is known what numbers mean.
    fn close(&mut self, by: Block) -> bool {
        // An end without a beginning means nothing, but not one of something else.
        if self.skipped.last().is_none_or(|skipped| skipped.by != by) {
            return self.skipped.is_empty() || by == Block::Marlin && !self.is_in(by);
        }
        let Some(mut skipped) = self.skipped.pop() else { return true };
        skipped.end(self);
        // Printers of Bambu Lab lift the nozzle by a distance within objects, and nobody says so when it is over. That is fine:
        // heights taken for distances only lead up. The other way round, and for filament, it is not.
        let (before, now) = (&skipped.spot, self.interpreter.spot());
        let is_risky = [before.relative || now.relative, !before.relative_e || !now.relative_e];
        self.is_unsure =
            [0, 1].map(|i| self.is_unsure[i] | skipped.is_unsure[i] | (skipped.is_other[i] && is_risky[i]));
        let (z, spot) = (self.state.z, self.interpreter.spot());
        self.interpreter.lowest(&skipped.spot);
        if !skipped.is_there {
            self.is_there = [false; 2];
        }
        self.state.z = z.min(skipped.z);
        self.is_settled |= z != skipped.z;
        if by == Block::Marlin {
            // Slicers go on after an object as if it was printed, at the height that only it had.
            self.interpreter.rise_to(&spot);
            self.state.z = z;
        }
        self.hidden = self.state.z - skipped.low;
        self.is_from_home = skipped.is_from_home;
        self.offsets = skipped.offsets;
        skipped.is_same
    }

    /// Goes on from the lowest place where the nozzle can be. For moves that is where the ones before them went.
    fn settle(&mut self) {
        let hidden = std::mem::take(&mut self.hidden);
        if hidden > 0 {
            self.interpreter.sink(hidden);
            self.is_settled = true;
            self.state.z -= hidden;
        }
    }

    /// The same for everything else, which printers also do in objects of which they leave out the moves.
    fn settle_all(&mut self) {
        let objects = self.skipped.iter().filter(|skipped| skipped.by.is_object());
        let low = objects.map(|skipped| skipped.low).min().unwrap_or(i32::MAX);
        self.hidden = self.hidden.max(self.state.z.saturating_sub(low));
        self.settle();
    }

    fn is_in(&self, by: Block) -> bool {
        self.skipped.iter().any(|skipped| skipped.by == by)
    }

    fn comment(&mut self, comment: &str) {
        if let Some(name) = comment.strip_prefix("TYPE:").or_else(|| comment.strip_prefix(" FEATURE: ")) {
            self.feature = Feature::from_name(name.trim()).unwrap_or_default();
        } else if matches!(comment, "LAYER_CHANGE" | " CHANGE_LAYER") || comment.starts_with("LAYER:") {
            self.is_layer = true;
        }
    }

    fn command(
        &mut self,
        line: u64,
        code: &str,
        see: &mut impl FnMut(Deed) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        if code.is_empty() {
            return ControlFlow::Continue(());
        }
        let is_move = is_move(code);
        let is_there = self.is_there;
        if is_move {
            if code.contains(['Z', 'z']) {
                match self.interpreter.is_relative() {
                    true => self.settle(),
                    false => self.hidden = 0,
                }
            }
        } else {
            let (name, args) = split(code);
            match &*name {
                "G28" if is_home_of_z(args) => self.hidden = 0,
                "G92" => {
                    let words = Words::parse(args);
                    let is_all = !words.has_any(b"XYZE");
                    if is_all || words.has(b'Z') {
                        self.settle_all();
                    }
                    let is_in_object = self.skipped.iter().any(|skipped| skipped.by.is_object());
                    let is_unknown = |i: usize| is_in_object || !is_there[i];
                    if (is_all || words.has(b'X')) && is_unknown(0)
                        || (is_all || words.has(b'Y')) && is_unknown(1)
                    {
                        // Nobody knows what place gets this number.
                        self.tell(line, "", What::Unclear, see)?;
                    }
                }
                "SAVE_GCODE_STATE" | "RESTORE_GCODE_STATE" | "M401" | "M402" => self.settle_all(),
                _ => {}
            }
        }
        let mut ops = std::mem::take(&mut self.ops);
        ops.clear();
        if let Some(args) = is_curve(code) {
            // Only its end counts here.
            self.interpreter.command(&format!("G1{args}"), &mut ops);
        } else {
            self.interpreter.command(code, &mut ops);
        }
        if is_move && !self.interpreter.is_relative() && code.contains(['Z', 'z']) {
            self.is_from_home = false;
        }
        let is_goal = self.is_unsure[0] && code.contains(['X', 'x', 'Y', 'y', 'Z', 'z']);
        if is_move && (is_goal || self.is_unsure[1] && code.contains(['E', 'e'])) {
            self.is_unsure = [false; 2];
            // Not the line itself is to blame, which any printer may have.
            self.tell(line, "", What::Unclear, see)?;
        }
        if is_move && !self.is_there.iter().all(|is| *is) {
            let goes = [code.contains(['X', 'x']), code.contains(['Y', 'y'])];
            if !self.interpreter.is_relative() {
                // Once it is told where to go, it is known again.
                self.is_there = [0, 1].map(|i| is_there[i] | goes[i]);
            } else if (0..2).any(|i| goes[i] && !is_there[i]) {
                // The printer's own G-code may do that, at the end of a print.
                self.tell(line, code, What::Unclear, see)?;
            }
        }
        if !is_move {
            let (name, args) = split(code);
            let shift = self.shift;
            match &*name {
                "G28" => {
                    self.is_from_home |= is_home_of_z(args);
                    // Printers of Bambu Lab heat the nozzle to clean it with that.
                    let celsius = Words::parse(args).get(b'T').filter(|t| *t > 0.0);
                    ops.extend(celsius.map(nozzle));
                }
                "G92" => {
                    let words = Words::parse(args);
                    let is_height = words.has(b'Z') || !words.has_any(b"XYE");
                    // An offset at that time is part of what the number means from now on.
                    self.interpreter.lower_origin(if is_height { self.highest.iter().sum() } else { 0.0 });
                }
                "SAVE_GCODE_STATE" => self.saved_offset = self.saved_offset.min(self.offsets[0]),
                "RESTORE_GCODE_STATE" => {
                    self.interpreter.lower_origin(0.0);
                    // Brings back the offset of that time. Which one that was does not matter.
                    self.offsets[0] = self.offsets[0].min(self.saved_offset);
                    self.highest_offset = self.highest[0];
                }
                "G90" | "G91" => self.is_unsure[0] = false,
                "M82" | "M83" => self.is_unsure[1] = false,
                "M622" | "M623" | "M624" | "M625" | "M486" => {
                    let is_clear = match &*name {
                        "M622" => self.open_within(Block::Condition),
                        "M623" => self.close(Block::Condition),
                        "M624" => self.open_within(Block::Label),
                        "M625" => self.close(Block::Label),
                        // The next one ends the one before.
                        _ => match object(args) {
                            Object::Next => self.close(Block::Marlin) && self.open(Block::Marlin),
                            Object::None => self.close(Block::Marlin),
                            Object::Same => true,
                            Object::Unclear => false,
                        },
                    };
                    if !is_clear {
                        self.tell(line, "", What::Unclear, see)?;
                    }
                }
                _ => {}
            }
            if let Some(change) = change(&name, args, self.flavor) {
                self.tell(line, code, What::Changes(change), see)?;
            }
            if ops.is_empty() {
                self.other(&name, args, &mut ops);
            }
            self.shift = self.offsets[0].min(0.0) + self.offsets[1].min(0.0);
            let most = [self.highest_offset, self.offsets[1]];
            self.highest = [0, 1].map(|i| self.highest[i].max(most[i]));
            // Numbers mean more again, but the nozzle stays where it is.
            self.hidden += mm_to_units((self.shift - shift).max(0.0));
            if self.shift < shift {
                self.tell(line, code, What::Lowered, see)?;
            }
        }
        let goes = |op: &Op| matches!(op.cmd(), Cmd::Move { .. });
        if is_move && self.shift < 0.0 && code.contains(['Z', 'z']) && !ops.iter().any(goes) {
            // To the same number, but that may mean a lower place than it did.
            let still = Cmd::Move { kind: MoveKind::Travel, to: self.state.pos, dz: 0, e: 0.0 };
            self.tell(line, code, What::Cmd(still), see)?;
        }
        for op in &ops {
            self.tell(line, code, What::Cmd(op.cmd()), see)?;
            self.state.apply(*op);
        }
        self.is_settled &= !is_move || self.interpreter.is_relative() || !code.contains(['Z', 'z']);
        if let Some(top) = self.top.filter(|_| is_move) {
            self.hidden = self.hidden.max(self.state.z - top);
        }
        // Taken out, as they look at the rest.
        let mut skipped = std::mem::take(&mut self.skipped);
        skipped.iter_mut().filter(|skipped| skipped.by.is_object()).for_each(|skipped| skipped.end(self));
        self.skipped = skipped;
        self.ops = ops;
        ControlFlow::Continue(())
    }

    fn tell(
        &self,
        line: u64,
        code: &str,
        what: What,
        see: &mut impl FnMut(Deed) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        see(Deed {
            line,
            code,
            state: &self.state,
            what,
            feature: self.feature,
            is_layer: self.is_layer,
            is_relative: self.interpreter.is_relative(),
            is_from_home: self.is_from_home,
            may_sink: self.is_settled && !self.interpreter.is_relative(),
            is_there: self.is_there == [true; 2],
            reading: usize::from(self.is_strict),
            shift: self.shift,
        })
    }

    /// Commands that heat or shift without anything that a preview would show.
    fn other(&mut self, name: &str, args: &str, ops: &mut Vec<Op>) {
        let mut heat = |heater, celsius: Option<f64>| {
            if let Some(celsius) = celsius {
                let tool = Cmd::CURRENT_TOOL;
                ops.push(Cmd::Temperature { heater, tool, celsius: celsius as f32, wait: false }.into());
            }
        };
        let number = |key| klipper_param(args, key).and_then(rslicer_compat::parse_f64);
        let words = || Words::parse(args);
        match name {
            "SET_HEATER_TEMPERATURE" => {
                let name = klipper_param(args, "HEATER").unwrap_or("").to_ascii_lowercase();
                let heater = match () {
                    () if name.contains("bed") => Heater::Bed,
                    () if name.contains("chamber") => Heater::Chamber,
                    () => Heater::Nozzle,
                };
                heat(heater, number("TARGET"));
            }
            "PID_CALIBRATE" => {
                let name = klipper_param(args, "HEATER").unwrap_or("").to_ascii_lowercase();
                heat(if name.contains("bed") { Heater::Bed } else { Heater::Nozzle }, number("TARGET"));
            }
            // Anycubic's.
            "G9111" => {
                heat(Heater::Nozzle, number("extruderTemp"));
                heat(Heater::Bed, number("bedTemp"));
            }
            "M104.1" => heat(Heater::Nozzle, words().get(b'S')),
            "SET_GCODE_OFFSET" => {
                let (z, by) = (number("Z"), number("Z_ADJUST").unwrap_or(0.0));
                self.offsets[0] = z.unwrap_or(self.offsets[0]) + by;
                self.highest_offset = z.unwrap_or(self.highest_offset) + by;
            }
            // Bambu Lab's.
            "G29.1" => self.offsets[1] = words().get(b'Z').unwrap_or(self.offsets[1]),
            // Measures how a heater behaves, which heats it.
            "M303" => {
                let words = words();
                let is_bed = words.get(b'E').or(words.get(b'H')).is_some_and(|heater| heater < 0.0);
                heat(if is_bed { Heater::Bed } else { Heater::Nozzle }, words.get(b'S'));
            }
            "M568" => {
                let words = words();
                heat(Heater::Nozzle, words.get(b'S'));
                heat(Heater::Nozzle, words.get(b'R'));
            }
            // How hot the firmware makes the nozzle to flush.
            "M620.1" | "M620.10" => heat(Heater::Nozzle, words().get(b'T').filter(|t| *t > 0.0)),
            // What a material is said to need, to be used by its number later.
            "M145" => {
                let words = words();
                heat(Heater::Nozzle, words.get(b'H'));
                heat(Heater::Bed, words.get(b'B'));
                heat(Heater::Chamber, words.get(b'C'));
            }
            _ => {}
        }
    }
}

fn is_home_of_z(args: &str) -> bool {
    args.contains(['Z', 'z']) || !args.contains(['X', 'x', 'Y', 'y'])
}

/// What `M486` says about the lines to come.
#[derive(Debug, PartialEq)]
enum Object {
    /// They may be left out, or not, whatever happened to those before.
    Next,
    /// They belong to no object.
    None,
    Same,
    Unclear,
}

fn object(args: &str) -> Object {
    // Names can be in quotes, with anything in them.
    let args = match args.split_once('"') {
        Some((before, name)) if name.ends_with('"') => before,
        _ => args,
    };
    let is_whole = |number: &str| {
        let digits = number.strip_prefix('-').unwrap_or(number);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    };
    let mut words = args.split_ascii_whitespace();
    let first = words.next().unwrap_or("");
    let is_said = |word: &str| word.strip_prefix(['S', 's']).is_some_and(|n| n.is_empty() || is_whole(n));
    if words.any(is_said) {
        return Object::Unclear;
    }
    match first.strip_prefix(['S', 's']) {
        Some(number) if !is_whole(number) => Object::Unclear,
        Some(number) if number.starts_with('-') => Object::None,
        Some(_) => Object::Next,
        // Some printers find an `S` in names, others leave out the current one from here on, or no longer.
        None if args.contains(['S', 's', 'P', 'p', 'C', 'c', 'U', 'u']) => Object::Next,
        None => Object::Same,
    }
}

fn nozzle(celsius: f64) -> Op {
    let tool = Cmd::CURRENT_TOOL;
    Cmd::Temperature { heater: Heater::Nozzle, tool, celsius: celsius as f32, wait: false }.into()
}

/// `G0` to `G3`, however they are written.
fn is_move(code: &str) -> bool {
    let bytes = code.as_bytes();
    let digits = bytes[1..].iter().take_while(|b| b.is_ascii_digit()).count();
    let is_plain = matches!(bytes[0], b'G' | b'g') && digits > 0 && bytes.get(1 + digits) != Some(&b'.');
    is_plain && matches!(code[1..=digits].trim_start_matches('0'), "" | "1" | "2" | "3")
}

/// What follows `G5`, if that is the command.
fn is_curve(code: &str) -> Option<&str> {
    let args = code.strip_prefix(['G', 'g'])?.trim_start_matches('0').strip_prefix('5')?;
    (!args.starts_with(|c: char| c.is_ascii_digit() || c == '.')).then_some(args)
}

fn without_parentheses(code: &str) -> std::borrow::Cow<'_, str> {
    if !code.contains('(') {
        return code.into();
    }
    let mut depth = 0;
    let kept = code.chars().filter(|c| {
        depth += i32::from(*c == '(');
        let is_kept = depth == 0;
        depth = (depth - i32::from(*c == ')')).max(0);
        is_kept
    });
    kept.collect::<String>().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deeds(flavor: GcodeFlavor, text: &str) -> Vec<(u64, What, f64)> {
        let mut all = Vec::new();
        let dialect = Dialect { flavor, ..Dialect::default() };
        let see = |deed: Deed| {
            all.push((deed.line, deed.what, deed.shift));
            ControlFlow::Continue(())
        };
        scan(text.as_bytes(), dialect, None, |_| true, see).unwrap();
        all
    }

    fn heat(flavor: GcodeFlavor, text: &str) -> Vec<(Heater, f32)> {
        let is_heat = |(_, what, _)| match what {
            What::Cmd(Cmd::Temperature { heater, celsius, .. }) => Some((heater, celsius)),
            _ => None,
        };
        deeds(flavor, text).into_iter().filter_map(is_heat).collect()
    }

    #[test]
    fn nothing_hides_a_command() {
        use GcodeFlavor::{Klipper, MarlinLegacy, RepRapFirmware};
        let hot = vec![(Heater::Nozzle, 400.0)];
        for text in [
            "M104 S400",
            "m104 s400",
            "N7 M104 S400*12",
            "; CONFIG_BLOCK_START\nM104 S400\n; CONFIG_BLOCK_END",
            "; THUMBNAIL_BLOCK_START\nM104 S400",
            "; harmless\rM104 S400",
            "M104S400",
            "M0104 S400 ; S200",
            "M303 E0 S400",
            "m0303S400",
            "M620.1 E F500 T400",
        ] {
            assert_eq!(heat(MarlinLegacy, text), hot, "{text:?}");
        }
        assert_eq!(heat(Klipper, "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=400"), hot);
        assert_eq!(
            heat(Klipper, "set_heater_temperature heater=heater_bed target=150"),
            [(Heater::Bed, 150.0)]
        );
        assert_eq!(heat(RepRapFirmware, "G21 (x) M104 (S200) S400"), hot);
        assert_eq!(heat(RepRapFirmware, "M568 P0 S400"), hot);
        assert_eq!(heat(RepRapFirmware, "M117 Now M104 S400"), []);
        assert_eq!(heat(MarlinLegacy, "; M104 S400\n;M109 S400"), []);
    }

    #[test]
    fn follows_shifts_curves_and_doubled_letters() {
        let all = deeds(
            GcodeFlavor::Klipper,
            "SET_GCODE_OFFSET Z=-3\nSET_GCODE_OFFSET Z_ADJUST=-1\nG5 X3 Y4 P1 Q1\nG1 Z5 Z-9",
        );
        let is_there = |what: &What| matches!(what, What::Cmd(Cmd::Move { to, .. }) if to.to_mm().x == 3.0);
        assert!(
            all.iter().any(|(line, what, shift)| *line == 3 && is_there(what) && *shift == -4.0),
            "{all:?}"
        );
        assert!(all.iter().any(|(line, what, _)| *line == 4 && *what == What::Unclear), "{all:?}");
    }

    #[test]
    fn endless_lines_and_files_take_no_memory() {
        let line = std::iter::repeat_n(b'x', 10 << 20).chain(*b"\nM104 S400").collect::<Vec<_>>();
        let mut kept = Vec::new();
        assert!(read_line(&mut &line[..], *b"\n\r", LONGEST, &mut kept).unwrap().is_some());
        assert!(kept.len() == LONGEST && kept.capacity() < 3 * LONGEST);
        // Without an end, somebody has to say when it is enough.
        let mut read = 0;
        let is_wanted = |bytes| {
            read = bytes;
            bytes < 50 << 20
        };
        let source = io::BufReader::new(io::repeat(b'\n'));
        scan(source, Dialect::default(), None, is_wanted, |_| ControlFlow::Continue(())).unwrap();
        assert!(read >= 50 << 20);
    }

    #[test]
    fn far_places_stay_far() {
        for (z, is_low) in [
            ("10737.4", false),
            ("-10737.4", true),
            ("99999999999999999999", false),
            ("-99999999999999999999", true),
        ] {
            let mut state = State::default();
            for (_, what, _) in deeds(GcodeFlavor::Marlin2, &format!("G1 Z{z}\nG1 X1\n")) {
                if let What::Cmd(cmd) = what {
                    state.apply(cmd.into());
                }
            }
            assert_eq!((state.z < -100_000_000, state.z > 100_000_000), (is_low, !is_low), "{z}");
        }
    }
}
