//! Follows what a printer would do with a file, command by command and with next to no memory.
//!
//! [`GcodeReader`](crate::GcodeReader) understands files as slicers write them. This is for files that nobody vouches for, so
//! it does not believe their comments: a block that says it only has settings is read like everything else, and
//! what printers take for a new line is one here.

use std::io::{self, BufRead};
use std::ops::ControlFlow;

use rslicer_config::enums::GcodeFlavor;

use crate::changes::{Change, change, split};
use crate::interpreter::Interpreter;
use crate::words::{Words, klipper_param};
use crate::{Cmd, Dialect, Feature, Heater, Op, State};

/// What is kept of a line, in bytes. Firmware reads far less.
const LONGEST: usize = 4 << 10;
/// What is read at once without an end, in bytes.
const PIECE: u64 = 64 << 20;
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
    /// By how much heights are shifted, in mm.
    pub shift: f64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    Cmd(Cmd),
    /// The same letter has two values. Printers differ in which of them they take.
    Twice(char),
    /// Something that the printer keeps for itself.
    Changes(Change),
}

/// Reads a file to its end, or until one of the functions says that it is enough. `is_wanted` hears every now and then how
/// many bytes were read.
pub fn scan(
    mut source: impl BufRead,
    dialect: Dialect,
    mut is_wanted: impl FnMut(u64) -> bool,
    mut see: impl FnMut(Deed) -> ControlFlow<()>,
) -> io::Result<()> {
    let mut scan = Scan::new(dialect);
    let (mut line, mut number, mut bytes) = (Vec::new(), 1, 0);
    let mut turn = 0_u64;
    let mut text = String::new();
    while let Some((end, read)) = read_line(&mut source, *b"\n\r", LONGEST, &mut line)? {
        turn += 1;
        bytes += read;
        if (turn.is_multiple_of(TURN) || read > PIECE) && !is_wanted(bytes) {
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
        if scan.line(number, line, &mut see).is_break() {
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
    scan.shift
}

struct Scan {
    flavor: GcodeFlavor,
    interpreter: Interpreter,
    /// That of the interpreter, one op at a time.
    state: State,
    feature: Feature,
    is_layer: bool,
    shift: f64,
    ops: Vec<Op>,
}

impl Scan {
    fn new(dialect: Dialect) -> Self {
        Self {
            flavor: dialect.flavor,
            interpreter: Interpreter::new(dialect),
            state: State::default(),
            feature: Feature::Unknown,
            is_layer: false,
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
        let line = crate::reader::strip_number(line.trim());
        if let Some(comment) = line.strip_prefix(';') {
            self.comment(comment);
            return ControlFlow::Continue(());
        }
        let code = line.split_once(';').map_or(line, |(code, _)| code).trim();
        if self.flavor != GcodeFlavor::RepRapFirmware {
            return self.command(number, code, see);
        }
        // This firmware takes several commands from a line, and comments in parentheses.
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
            self.command(number, first.trim(), see)?;
            rest = others;
        }
        ControlFlow::Continue(())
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
        if is_move && let Some(letter) = twice(code) {
            self.tell(line, code, What::Twice(letter), see)?;
        }
        let mut ops = std::mem::take(&mut self.ops);
        ops.clear();
        if let Some(args) = is_curve(code) {
            // Only its end counts here.
            self.interpreter.command(&format!("G1{args}"), &mut ops);
        } else {
            self.interpreter.command(code, &mut ops);
        }
        if !is_move {
            let (name, args) = split(code);
            if let Some(change) = change(&name, args, self.flavor) {
                self.tell(line, code, What::Changes(change), see)?;
            }
            if ops.is_empty() {
                self.other(&name, args, &mut ops);
            }
        }
        for op in &ops {
            self.tell(line, code, What::Cmd(op.cmd()), see)?;
            self.state.apply(*op);
        }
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
            "SET_GCODE_OFFSET" => {
                self.shift = number("Z").unwrap_or(self.shift) + number("Z_ADJUST").unwrap_or(0.0);
            }
            // Bambu Lab's.
            "G29.1" => self.shift = words().get(b'Z').unwrap_or(self.shift),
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
            "M620.1" => heat(Heater::Nozzle, words().get(b'T').filter(|t| *t > 0.0)),
            _ => {}
        }
    }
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

/// The first letter that says where to go and is there twice.
fn twice(code: &str) -> Option<char> {
    let mut seen = 0_u32;
    code.bytes().skip(1).find_map(|b| {
        let bit = match b.to_ascii_uppercase() {
            b'X' => 1,
            b'Y' => 2,
            b'Z' => 4,
            _ => return None,
        };
        let is_known = seen & bit != 0;
        seen |= bit;
        is_known.then(|| b.to_ascii_uppercase().into())
    })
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
        scan(text.as_bytes(), dialect, |_| true, see).unwrap();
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
        assert!(all.iter().any(|(line, what, _)| *line == 4 && *what == What::Twice('Z')), "{all:?}");
        assert_eq!(twice("G1 X1 Y2 Z3 E4 F5"), None);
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
        scan(source, Dialect::default(), is_wanted, |_| ControlFlow::Continue(())).unwrap();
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
