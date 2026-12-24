//! Splits G-code lines into words, tolerating what real files contain.

use rslicer_compat::parse_f64_prefix;

/// The letters and numbers of a line, as in `G1 X10 Y-.5 F1800`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Words {
    present: u32,
    numeric: u32,
    values: [f64; 26],
}

const fn bit(letter: u8) -> u32 {
    1 << (letter.to_ascii_uppercase() - b'A')
}

impl Words {
    /// Reads the arguments that follow a command. The first of repeated letters counts.
    pub fn parse(args: &str) -> Self {
        let mut words = Self::default();
        words.read(args);
        words
    }

    /// Like [`Self::parse`] into existing storage, which spares clearing it for every line of a file.
    #[inline]
    pub fn read(&mut self, args: &str) {
        self.present = 0;
        self.numeric = 0;
        let bytes = args.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i];
            if !c.is_ascii_alphabetic() {
                if c == b'"' {
                    // Quoted text, as in `M117 "X10"`
                    i += 1 + bytes[i + 1..].iter().position(|&b| b == b'"').unwrap_or(bytes.len());
                }
                i += 1;
                continue;
            }
            let mask = bit(c);
            let first = self.present & mask == 0;
            self.present |= mask;
            i += 1;
            let (value, len) = number(&args[i..]);
            i += len;
            let ends =
                bytes.get(i).is_none_or(|b| b.is_ascii_whitespace() || b.is_ascii_alphabetic() || *b == b':');
            if len > 0 && ends && first {
                self.numeric |= mask;
                self.values[usize::from(c.to_ascii_uppercase() - b'A')] = value;
            }
            if len == 0 {
                // Not a number: skip the rest of the word, but take `XYZ` or `X Y` as separate letters.
                let word = bytes[i..].iter().take_while(|b| !b.is_ascii_whitespace()).count();
                if !bytes[i..i + word].iter().all(|b| b"xyzXYZ".contains(b)) {
                    i += word;
                }
            }
        }
    }

    #[inline]
    pub fn has(&self, letter: u8) -> bool {
        self.present & bit(letter) != 0
    }

    pub fn has_any(&self, letters: &[u8]) -> bool {
        letters.iter().any(|&l| self.has(l))
    }

    /// Whether other letters than these occur.
    #[inline]
    pub const fn only(&self, letters: &[u8]) -> bool {
        let (mut mask, mut i) = (0, 0);
        while i < letters.len() {
            mask |= bit(letters[i]);
            i += 1;
        }
        self.present & !mask == 0
    }

    pub const fn is_empty(&self) -> bool {
        self.present == 0
    }

    #[inline]
    pub fn get(&self, letter: u8) -> Option<f64> {
        (self.numeric & bit(letter) != 0).then(|| self.values[usize::from(letter - b'A')])
    }
}

/// A number and its length, 0 if there is none.
#[inline]
fn number(s: &str) -> (f64, usize) {
    const POWERS: [f64; 16] =
        [1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15];
    let bytes = s.as_bytes();
    let negative = bytes.first() == Some(&b'-');
    let mut i = usize::from(negative || bytes.first() == Some(&b'+'));
    let (mut mantissa, mut digits, mut decimals, mut dot) = (0_u64, 0, 0, false);
    while let Some(&b) = bytes.get(i) {
        match b {
            b'0'..=b'9' => {
                mantissa = mantissa.wrapping_mul(10).wrapping_add(u64::from(b - b'0'));
                digits += 1;
                decimals += usize::from(dot);
            }
            b'.' if !dot => dot = true,
            _ => break,
        }
        i += 1;
    }
    if digits == 0 {
        return (0.0, 0);
    }
    // Up to 15 digits, one correctly rounded division gives the exact result.
    if digits <= 15 {
        let v = mantissa as f64 / POWERS[decimals];
        return (if negative { -v } else { v }, i);
    }
    parse_f64_prefix(&s[..i]).unwrap_or((0.0, 0))
}

/// The value of `NAME=value` in a Klipper command, without quotes.
pub(crate) fn klipper_param<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = line;
    loop {
        let at = rest.find('=')?;
        let key = rest[..at].trim_end();
        let key = key.rsplit([' ', '\t']).next().unwrap_or(key);
        let after = rest[at + 1..].trim_start();
        let (value, tail) = match after.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => after.split_at(after.find([' ', '\t']).unwrap_or(after.len())),
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(value);
        }
        rest = tail;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_words() {
        let w = Words::parse("X10.5 Y-.25 E0 F1800.");
        assert_eq!(b"XYEF".map(|l| w.get(l)), [Some(10.5), Some(-0.25), Some(0.0), Some(1800.0)]);
        assert!(!w.has(b'Z') && w.only(b"XYEF") && !w.only(b"XYF"));
    }

    // Catch2: test_gcodereader.cpp, compact and malformed words
    #[test]
    fn tolerates_what_files_contain() {
        let w = Words::parse("x1y2Z3");
        assert_eq!(b"XYZ".map(|l| w.get(l)), [Some(1.0), Some(2.0), Some(3.0)]);
        let w = Words::parse("X Y0 Z1.2.3 E1e5");
        assert!(w.has(b'X') && w.get(b'X').is_none());
        assert_eq!(w.get(b'Y'), Some(0.0));
        assert_eq!(w.get(b'Z'), None);
        let w = Words::parse("XY");
        assert!(w.has(b'X') && w.has(b'Y') && !w.has(b'Z'));
        assert!(!Words::parse("P\"MK3S\" \"S7\"").has(b'S'));
        assert_eq!(Words::parse("X1 X2").get(b'X'), Some(1.0));
        assert_eq!(Words::parse("X123456789012345678.5").get(b'X'), Some(123_456_789_012_345_678.5));
        Words::parse("Xé Yß é\"");
    }

    #[test]
    fn reads_klipper_parameters() {
        let line = "SET_VELOCITY_LIMIT ACCEL=500 ACCEL_TO_DECEL = 250 NAME=\"a b\" X=";
        assert_eq!(klipper_param(line, "accel"), Some("500"));
        assert_eq!(klipper_param(line, "ACCEL_TO_DECEL"), Some("250"));
        assert_eq!(klipper_param(line, "NAME"), Some("a b"));
        assert_eq!(klipper_param(line, "X"), Some(""));
        assert_eq!(klipper_param(line, "Y"), None);
    }
}
