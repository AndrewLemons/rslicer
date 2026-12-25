//! Whether a command is written so that every printer reads the same.
//!
//! Firmwares differ in spaces after letters, repeated letters, exponents, expressions, line lengths and much else. To know what a
//! line does, one would have to know all of them. So only the plainest spelling counts, which is also what slicers write.

use rslicer_config::enums::GcodeFlavor;

use crate::changes::change;

/// Longer commands are cut off by many boards.
const MOST_BYTES: usize = 96;

/// Commands that only carry a text, or that mean nothing for moves and heat.
const TEXTS: [u32; 7] = [115, 117, 118, 300, 486, 862, 1002];
/// Commands for heat, of which every argument matters.
const HEAT: [u32; 6] = [104, 109, 140, 141, 190, 191];
/// Commands for places that everybody understands. Others go to places that are not known here, or change what numbers mean.
const PLACES: [u32; 20] = [0, 1, 2, 3, 4, 10, 11, 17, 21, 22, 23, 28, 29, 30, 31, 32, 90, 91, 92, 93];
/// Commands with moves of their own, stored commands and the way back to a stored state.
const MOVERS: [u32; 5] = [48, 125, 402, 422, 808];
/// Commands with moves of their own only if they are told where.
const MAYBE_MOVERS: [u32; 6] = [600, 601, 603, 701, 702, 425];

/// Nothing in it is invisible but means something to some.
pub(crate) fn has_control(line: &[u8]) -> bool {
    line.iter().fold(false, |any, b| any | ((*b < b' ') & (*b != b'\t')) | (*b == 0x7f))
}

/// A number as everybody reads it: `-1.5`, `.5`, but no `1e5` or `0x10`.
pub fn is_number(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text).as_bytes();
    let points = digits.iter().filter(|b| **b == b'.').count();
    let whole = digits.iter().position(|b| *b == b'.').unwrap_or(digits.len());
    points <= 1
        && digits.len() > points
        && whole <= 9
        && digits.len() < 24
        && digits.iter().all(|b| b.is_ascii_digit() || *b == b'.')
}

/// Splits `N7 G1 X5*33` into the command and whether the rest is as it should be.
pub(crate) fn without_number(code: &str) -> (&str, bool) {
    let Some(rest) =
        code.strip_prefix(['N', 'n']).filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    else {
        return (code, !code.contains('*'));
    };
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    let is_apart = rest.is_empty() || rest.starts_with(' ');
    match rest.split_once('*') {
        Some((code, sum)) => (
            code.trim(),
            is_apart && !sum.is_empty() && sum.len() < 4 && sum.bytes().all(|b| b.is_ascii_digit()),
        ),
        None => (rest.trim(), is_apart),
    }
}

/// Where a command has small letters. Not all firmwares take them for capitals.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Letters {
    Usual,
    SmallName,
    SmallArgs,
}

/// Commands with names of their own and texts have small letters like everything that is written.
pub(crate) fn letters(code: &str) -> Letters {
    let bytes = code.as_bytes();
    if !bytes.get(1).is_some_and(u8::is_ascii_digit) || !matches!(bytes[0] | 0x20, b'g' | b'm' | b't') {
        return Letters::Usual;
    }
    if bytes[0].is_ascii_lowercase() {
        return Letters::SmallName;
    }
    let digits = 1 + bytes[1..].iter().take_while(|b| b.is_ascii_digit()).count();
    let has_text = bytes[0] == b'M' && code[1..digits].parse().is_ok_and(|number| TEXTS.contains(&number));
    match !has_text && bytes[digits..].iter().any(u8::is_ascii_lowercase) {
        true => Letters::SmallArgs,
        false => Letters::Usual,
    }
}

/// Whether a single command, without comment and line number, is plain. Small letters are taken for capitals.
pub(crate) fn is_plain(code: &str, flavor: GcodeFlavor) -> bool {
    match letters(code) {
        Letters::Usual => is_plain_in_capitals(code, flavor),
        _ => is_plain_in_capitals(&code.to_ascii_uppercase(), flavor),
    }
}

fn is_plain_in_capitals(code: &str, flavor: GcodeFlavor) -> bool {
    let (name, args) = code.split_once(' ').unwrap_or((code, ""));
    let mut letters = name.chars();
    let first = letters.next().unwrap_or(' ');
    let rest = letters.as_str();
    if !rest.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.')) {
        return rest.len() > 1 && is_macro(name, args, flavor);
    }
    let (number, part) = rest.split_once('.').map_or((rest, None), |(number, part)| (number, Some(part)));
    let is_count = |text: &str| {
        (1..=5).contains(&text.len())
            && text.bytes().all(|b| b.is_ascii_digit())
            && (text == "0" || !text.starts_with('0'))
    };
    if !is_count(number) || part.is_some_and(|part| !is_count(part)) {
        return false;
    }
    // Those that do not know such parts leave them out, and do what the rest says.
    let is_other = |name: &str| change(name, args, flavor).is_some();
    if part == Some("0") || part.is_some() && !is_other(name) && is_other(&format!("{first}{number}")) {
        return false;
    }
    let number: u32 = number.parse().unwrap_or(u32::MAX);
    if first == 'M' && TEXTS.contains(&number) {
        return is_text(args, flavor) && !hides_command(code);
    }
    if code.len() > MOST_BYTES && flavor != GcodeFlavor::Klipper {
        return false;
    }
    let words = |allowed: &[u8], needs_number: bool| is_words(args, allowed, needs_number);
    const ANY: &[u8] = b"ABCDEFHIJKLNOPQRSTUVWXYZ";
    match (first, number, part) {
        ('T', _, None) => args.trim().is_empty(),
        ('G', 0 | 1, None) => words(b"XYZEF", true) && !args.is_empty(),
        ('G', 2 | 3, None) => words(b"XYZIJEFP", true) && !args.is_empty(),
        ('G', 92, None) => words(b"XYZE", true) && !args.is_empty(),
        ('G', 0..=3 | 92, Some(_)) => false,
        // Where to probe, or a height that the bed is said to have.
        ('G', 29 | 30, None) => words(b"ABCDEFHIJKLOPQRSTUVW", false),
        ('G', _, _) => PLACES.contains(&number) && words(ANY, false),
        ('M', _, _) if HEAT.contains(&number) => {
            matches!((number, part), (_, None) | (104, Some("1")))
                && words(b"SRTPHN", true)
                && !(args.contains('S') && args.contains('R'))
        }
        // Pressure advance and sounds of Bambu Lab have an M that is not a command. It has two digits, as no command with
        // moves or heat has.
        ('M', 900 | 1006, None) => {
            let is_short = |word: &str| !word.starts_with('M') || word.len() <= 3;
            is_words(args, b"ABCDEFHIJKLMNOPQRSTUVW", false) && args.split(' ').all(is_short)
        }
        // The name of an input shaper, which RepRapFirmware wants in quotes.
        ('M', 593, None) if args.starts_with("P\"") => {
            let name = args[2..].split_once('"');
            name.is_some_and(|(name, rest)| {
                let is_name = name.bytes().all(|b| b.is_ascii_alphanumeric());
                is_name && (rest.is_empty() || rest.starts_with(' ')) && is_words(rest, b"FSXYDC", true)
            })
        }
        // Which objects follow, as bits.
        ('M', 624 | 625, None) => is_base64(args),
        ('M', _, _) if MOVERS.contains(&number) || (810..820).contains(&number) => false,
        // Stores and brings back what numbers mean.
        ('M', 120 | 121, _) if flavor == GcodeFlavor::RepRapFirmware => false,
        ('M', _, _) if MAYBE_MOVERS.contains(&number) => words(b"ABCDEFHIJKLOPQRSTUVW", false),
        ('M', _, _) => words(ANY, false),
        _ => false,
    }
}

fn is_base64(text: &str) -> bool {
    text.trim().bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}

/// Letters, each at most once and directly followed by a number.
fn is_words(args: &str, allowed: &[u8], needs_number: bool) -> bool {
    let mut seen = 0_u32;
    args.split(' ').filter(|word| !word.is_empty()).all(|word| {
        let letter = word.as_bytes()[0];
        let bit = 1 << (letter.wrapping_sub(b'A') & 31);
        let is_new = seen & bit == 0;
        seen |= bit;
        let value = word.get(1..).unwrap_or("?");
        is_new && allowed.contains(&letter) && (is_number(value) || value.is_empty() && !needs_number)
    })
}

/// A text ends with its line, but for some printers with its quotes.
fn is_text(args: &str, flavor: GcodeFlavor) -> bool {
    if flavor != GcodeFlavor::RepRapFirmware || !args.contains('"') {
        return true;
    }
    let text = args.trim();
    text.matches('"').count() == 2 && text.ends_with('"')
}

/// Whether some printers find a command in a text: in the part behind a colon or a hash, or in what is too long for them.
fn hides_command(code: &str) -> bool {
    let Some(start) = code.find([':', '#']).or((code.len() > MOST_BYTES).then_some(0)) else { return false };
    let bytes = code.as_bytes();
    (start + 1..bytes.len()).any(|i| {
        let is_start = !bytes[i - 1].is_ascii_alphanumeric() || code.len() > MOST_BYTES;
        let digits = bytes[i + 1..].iter().find(|b| **b != b' ');
        is_start && matches!(bytes[i] | 0x20, b'g' | b'm' | b't') && digits.is_some_and(u8::is_ascii_digit)
    })
}

/// `NAME KEY=VALUE`.
fn is_macro(name: &str, args: &str, flavor: GcodeFlavor) -> bool {
    const CONTROL: [&str; 13] = [
        "if", "elif", "else", "while", "break", "continue", "set", "var", "global", "abort", "echo", "skip",
        "param",
    ];
    const NUMBERS: [&str; 7] = ["TARGET", "X", "Y", "Z", "X_ADJUST", "Y_ADJUST", "Z_ADJUST"];
    let is = |other: &&str| name.eq_ignore_ascii_case(other);
    let is_name = name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    if !is_name || CONTROL.iter().any(is) {
        return false;
    }
    // Only one kind of printer goes back to what it stored. Others go on as if nothing was said.
    if flavor != GcodeFlavor::Klipper && is(&"RESTORE_GCODE_STATE") {
        return false;
    }
    let mut keys: Vec<&str> = Vec::new();
    let mut rest = args.trim_start();
    while !rest.is_empty() {
        let Some((key, after)) = rest.split_once('=') else { return false };
        let is_key = !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !is_key || keys.iter().any(|known| known.eq_ignore_ascii_case(key)) {
            return false;
        }
        keys.push(key);
        let (value, tail) = match after.strip_prefix('"') {
            Some(quoted) => match quoted.split_once('"') {
                Some((value, tail)) if tail.is_empty() || tail.starts_with(' ') => (value, tail),
                _ => return false,
            },
            None => after.split_once(' ').unwrap_or((after, "")),
        };
        if value.contains(['{', '}', '#', '\\', '\'', '"', '='])
            || NUMBERS.iter().any(|number| key.eq_ignore_ascii_case(number)) && !is_number(value)
        {
            return false;
        }
        rest = tail.trim_start();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_plainest_spelling_counts() {
        use GcodeFlavor::{Klipper, Marlin2, RepRapFirmware};
        for code in [
            "G1 X10 Y-.5 Z0.2 E1. F1800",
            "G28",
            "G28 X Y",
            "G92 E0",
            "M104 S200 T1",
            "M104.1 T1 P41 S215",
            "M624 AQAAAAAAAAA=",
            "M83",
            "T0",
            "T1000",
            "M106 P1 S255",
            "M73 P0 R5",
            "M117 hi M104 S400 {x}",
            "M117 Layer: 5 of 10",
            "M1002 gcode_claim_action : 14",
            "M486 Acube_id_1_copy_0",
            "g1 z-9",
            "M104 s400",
            "M593 P\"ZV\" S0.100",
            "M900 K0.02 L1000 M10",
            "M1006 A0 B10 L100 C37 D10 M60 E37 F10 N60",
            "G2 Z0.6 I1.2 J0 P1 F60000",
        ] {
            assert!(is_plain(code, Marlin2), "{code}");
        }
        for code in [
            "G1 Z -9",
            "G1",
            "G 1 Z-9",
            "M 104 S400",
            "M104 S 400",
            "M104 S200 S400",
            "G92 Z5 Z14",
            "M104 S{400}",
            "M104 S4e2",
            "M104 S0x190",
            "G28 #M104 S400",
            "M117 hi: M104 S400",
            "M117 #G1 Z-9",
            "M118 a:g92 Z50",
            "M900 K0 M104 S400",
            "M1006 M104",
            "M593 P\"ZV\"M104 S400",
            "M593 P\"M104 S400",
            "G01 Z5",
            "G1.0 Z5",
            "G92.1",
            "M997.0",
            "M206.1 Z-9",
            "G1X5Y5",
            "G1 X5Y5",
            "G1\tX5",
            "G1 X50 G1 Z-9",
            "G53 G1 Z-9",
            "G20",
            "G18",
            "G5 X1 Y1",
            "G38.2 Z-9",
            "G81 Z-9",
            "M810 G1 Z-9",
            "M104 S200 F B400",
            "M104 S+400",
            "M104 S200 R400",
            "G1 X5 H2",
            "G29 Z-5",
            "M600 Z-90",
            "D3 A1",
            "if true",
            "N-1 M104 S400",
            "M104 S400*5",
            "\u{feff}M104 S400",
            "RESTORE_GCODE_STATE",
            "PRINT A",
            "M624 AQ G1",
            "@pause",
            "G",
            "-",
            "",
        ] {
            assert!(!is_plain(code, Marlin2) || !without_number(code).1, "{code}");
        }
        for (code, is) in [
            ("SET_HEATER_TEMPERATURE HEATER=extruder TARGET=200", true),
            ("SET_HEATER_TEMPERATURE HEATER=extruder TARGET=4e2", false),
            ("SET_HEATER_TEMPERATURE HEATER=extruder TARGET=200 TARGET=400", false),
            ("SET_HEATER_TEMPERATURE HEATER=extruder TARGET = 400", false),
            ("EXCLUDE_OBJECT_DEFINE NAME=a CENTER=1,2 POLYGON=[[1,2],[3,4]]", true),
            ("RESPOND MSG=\"a b\"", true),
            ("RESPOND MSG=\"a b\"x", false),
            ("RESTORE_GCODE_STATE NAME=a", true),
        ] {
            assert_eq!(is_plain(code, Klipper), is, "{code}");
        }
        assert!(!is_plain("M117 \"a\" G1 Z-9", RepRapFirmware) && is_plain("M117 \"a\"", RepRapFirmware));
        assert_eq!(without_number("N7 M104 S400*12"), ("M104 S400", true));
        assert_eq!(without_number("N7M104 S400"), ("M104 S400", false));
    }
}
