use std::fmt::{self, Write as _};

const POW10: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18,
    1e19, 1e20, 1e21, 1e22,
];

/// Below this, a scaled value still has at least ten bits of fraction, so its distance from a rounding tie is visible.
const FAST_LIMIT: f64 = (1u64 << 43) as f64;

/// Rounds to an integer, or `None` when scaling errors could have moved `scaled` across a tie.
#[inline]
fn round_unambiguous(scaled: f64) -> Option<u64> {
    if scaled >= FAST_LIMIT {
        return None;
    }
    let floor = scaled as u64;
    let fraction = scaled - floor as f64;
    ((fraction - 0.5).abs() > 1.0 / 256.0).then_some(floor + u64::from(fraction > 0.5))
}

/// Digits of an integer, right-aligned in a stack buffer.
struct Digits {
    buf: [u8; 20],
    start: usize,
}

impl Digits {
    /// Pads with leading zeros up to `min_len` (at most 20).
    fn new(mut n: u64, min_len: usize) -> Self {
        let mut buf = [b'0'; 20];
        let mut start = buf.len();
        while n != 0 {
            start -= 1;
            buf[start] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        Self { buf, start: start.min(buf.len() - min_len) }
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[self.start..]).expect("ASCII digits")
    }
}

fn push_non_finite(out: &mut String, v: f64) {
    out.push_str(match (v.is_nan(), v < 0.0) {
        (true, _) => "nan",
        (false, true) => "-inf",
        (false, false) => "inf",
    });
}

/// Appends `v` as a G-code number: at most `decimals` decimals, no trailing zeros, no zero before the point.
///
/// `-0.00004` at three decimals is `0`, never `-0`.
// Orca: GCodeWriter.cpp::GCodeFormatter::emit_axis
#[inline]
pub fn push_gcode(out: &mut String, v: f64, decimals: usize) {
    let scaled = v.abs() * POW10[decimals.min(9)];
    // Rounding a scaled double may resolve a tie differently from `push_fixed`. A last digit does not matter here.
    if scaled < FAST_LIMIT && decimals <= 9 {
        let n = (scaled + 0.5) as u64;
        if v < 0.0 && n != 0 {
            out.push('-');
        }
        push_trimmed(out, n, decimals);
    } else {
        let start = out.len();
        push_fixed(out, v, decimals);
        trim_fraction(out, start);
    }
}

/// Appends `n / 10^decimals` in the G-code style.
fn push_trimmed(out: &mut String, n: u64, decimals: usize) {
    if n == 0 {
        out.push('0');
        return;
    }
    let digits = Digits::new(n, decimals);
    let digits = digits.as_str();
    let (whole, fraction) = digits.split_at(digits.len() - decimals);
    out.push_str(whole);
    let fraction = fraction.trim_end_matches('0');
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(fraction);
    }
}

fn trim_fraction(out: &mut String, start: usize) {
    if out[start..].contains('.') {
        let keep = out.trim_end_matches('0').trim_end_matches('.').len();
        out.truncate(keep);
    }
}

/// Appends `v` with exactly `decimals` decimals, like `%.*f`.
pub fn push_fixed(out: &mut String, v: f64, decimals: usize) {
    if !v.is_finite() {
        return push_non_finite(out, v);
    }
    let fast = POW10.get(decimals).filter(|_| decimals <= 15).and_then(|p| round_unambiguous(v.abs() * p));
    let Some(n) = fast else {
        write!(out, "{v:.decimals$}").expect("writing to a String");
        return;
    };
    if v.is_sign_negative() {
        out.push('-');
    }
    let digits = Digits::new(n, decimals + 1);
    let digits = digits.as_str();
    let (whole, fraction) = digits.split_at(digits.len() - decimals);
    out.push_str(whole);
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(fraction);
    }
}

/// Appends `v` with up to `significant` digits and no trailing zeros, like `%.*g`.
pub fn push_general(out: &mut String, v: f64, significant: usize) {
    if !v.is_finite() {
        return push_non_finite(out, v);
    }
    if v.is_sign_negative() {
        out.push('-');
    }
    let v = v.abs();
    if v == 0.0 {
        out.push('0');
        return;
    }
    let significant = significant.max(1);
    match general_fast(v, significant) {
        Some((digits, exponent)) => {
            push_significant(out, Digits::new(digits, 0).as_str(), exponent, significant)
        }
        None => {
            let text = format!("{v:.*e}", significant - 1);
            let (mantissa, exponent) = text.split_once('e').expect("exponent form");
            let exponent = exponent.parse().expect("decimal exponent");
            push_significant(out, &mantissa.replacen('.', "", 1), exponent, significant);
        }
    }
}

/// The first `significant` digits as an integer, with the decimal exponent of the leading one.
fn general_fast(v: f64, significant: usize) -> Option<(u64, i32)> {
    // Outside this range both the scaling and the output (exponent form) take the slow path.
    if significant > 12 || !(1e-5..1e15).contains(&v) {
        return None;
    }
    let mut exponent = (v.log10().floor() as i32).clamp(-5, 15);
    for _ in 0..3 {
        let shift = significant as i32 - 1 - exponent;
        let scaled = if shift >= 0 { v * POW10[shift as usize] } else { v / POW10[-shift as usize] };
        // A tie is tested before the range, so a wrong exponent guess is never accepted by rounding.
        let n = round_unambiguous(scaled)?;
        let (low, high) = (POW10[significant - 1], POW10[significant]);
        if scaled < low {
            exponent -= 1;
        } else if n as f64 >= high {
            exponent += 1;
        } else {
            return Some((n, exponent));
        }
    }
    None
}

fn push_significant(out: &mut String, digits: &str, exponent: i32, significant: usize) {
    let digits = digits.trim_end_matches('0');
    if exponent < -4 || exponent >= significant as i32 {
        let (first, rest) = digits.split_at(1);
        out.push_str(first);
        if !rest.is_empty() {
            out.push('.');
            out.push_str(rest);
        }
        let sign = if exponent < 0 { '-' } else { '+' };
        write!(out, "e{sign}{:02}", exponent.unsigned_abs()).expect("writing to a String");
    } else if exponent < 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-exponent - 1) as usize));
        out.push_str(digits);
    } else {
        let whole = exponent as usize + 1;
        if digits.len() <= whole {
            out.push_str(digits);
            out.extend(std::iter::repeat_n('0', whole - digits.len()));
        } else {
            out.push_str(&digits[..whole]);
            out.push('.');
            out.push_str(&digits[whole..]);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Style {
    Gcode,
    Fixed,
    General,
}

/// A number with its text form, for use in `format!` and `write!`. See the crate docs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Number {
    value: f64,
    digits: usize,
    style: Style,
}

/// At most `decimals` decimals, no trailing zeros, no zero before the point.
pub fn gcode(value: f64, decimals: usize) -> Number {
    Number { value, digits: decimals, style: Style::Gcode }
}

/// Exactly `decimals` decimals: `%.*f`.
pub fn fixed(value: f64, decimals: usize) -> Number {
    Number { value, digits: decimals, style: Style::Fixed }
}

/// Up to six significant digits: `%g`.
pub fn general(value: f64) -> Number {
    general_with(value, 6)
}

/// Up to `significant` significant digits: `%.*g`.
pub fn general_with(value: f64, significant: usize) -> Number {
    Number { value, digits: significant, style: Style::General }
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = String::with_capacity(24);
        match self.style {
            Style::Gcode => push_gcode(&mut text, self.value, self.digits),
            Style::Fixed => push_fixed(&mut text, self.value, self.digits),
            Style::General => push_general(&mut text, self.value, self.digits),
        }
        if f.width().is_none() && !f.sign_plus() {
            return f.write_str(&text);
        }
        match text.strip_prefix('-') {
            Some(magnitude) => f.pad_integral(false, "", magnitude),
            None => f.pad_integral(true, "", &text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gcode_is_shortest() {
        for (v, decimals, expected) in [
            (0.0, 3, "0"),
            (-0.0, 3, "0"),
            (-0.0004, 3, "0"),
            (0.5, 3, ".5"),
            (-0.5, 3, "-.5"),
            (0.05, 3, ".05"),
            (100.0, 3, "100"),
            (123.4567, 3, "123.457"),
            (1.9996, 3, "2"),
            (1500.0, 0, "1500"),
            (-7.0, 0, "-7"),
            (0.012345678, 5, ".01235"),
            (1e18, 3, "1000000000000000000"),
            (f64::NAN, 3, "nan"),
        ] {
            assert_eq!(gcode(v, decimals).to_string(), expected, "{v} at {decimals}");
        }
    }

    // Expected strings come from printf on macOS.
    #[test]
    fn matches_printf() {
        for (v, decimals, expected) in [
            (0.5, 0, "0"),
            (2.5, 0, "2"),
            (0.25, 1, "0.2"),
            (1.005, 2, "1.00"),
            (-0.0, 2, "-0.00"),
            (-0.001, 2, "-0.00"),
            (999.9996, 3, "1000.000"),
            (0.045, 2, "0.04"),
            (1e22, 1, "10000000000000000000000.0"),
            (0.1, 20, "0.10000000000000000555"),
            (f64::NEG_INFINITY, 2, "-inf"),
        ] {
            assert_eq!(fixed(v, decimals).to_string(), expected, "%.{decimals}f of {v}");
        }
        for (v, digits, expected) in [
            (0.0, 6, "0"),
            (-0.0, 6, "-0"),
            (0.2, 6, "0.2"),
            (100000.0, 6, "100000"),
            (1000000.0, 6, "1e+06"),
            (999999.5, 6, "1e+06"),
            (999999.4, 6, "999999"),
            (123456.5, 6, "123456"),
            (0.0001, 6, "0.0001"),
            (0.00001, 6, "1e-05"),
            (0.000099999999, 6, "0.0001"),
            (1.0 / 3.0, 6, "0.333333"),
            (1.0 / 3.0, 17, "0.33333333333333331"),
            (1e300, 6, "1e+300"),
            (5e-324, 6, "4.94066e-324"),
            (2.5, 0, "2"),
        ] {
            assert_eq!(general_with(v, digits).to_string(), expected, "%.{digits}g of {v}");
        }
    }

    #[test]
    fn honours_width_and_sign() {
        assert_eq!(format!("{:8}|", fixed(-1.5, 2)), "   -1.50|");
        assert_eq!(format!("{:08}", fixed(-1.5, 2)), "-0001.50");
        assert_eq!(format!("{:+}", general(1.5)), "+1.5");
        assert_eq!(format!("{:<6}|", gcode(0.25, 3)), ".25   |");
    }

    /// The fast paths must agree with Rust's exact formatter, ties included.
    #[test]
    fn fast_paths_are_exact() {
        let mut state = 1u64;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            state >> 11
        };
        for i in 0..200_000 {
            let decimals = (next() % 8) as usize;
            let v = match i % 4 {
                0 => next() as f64 / (1u64 << 40) as f64,
                1 => (next() % 100_000_000) as f64 / 1000.0 + 0.0005,
                2 => (next() % (1 << 24)) as f64 / 1024.0,
                _ => f64::from((next() % 1_000_000) as f32 / 977.0),
            };
            assert_eq!(fixed(v, decimals).to_string(), format!("{v:.decimals$}"));

            let digits = decimals + 1;
            if let Some((n, exponent)) = general_fast(v, digits) {
                let slow = format!("{v:.*e}", digits - 1);
                let (mantissa, e) = slow.split_once('e').unwrap();
                assert_eq!(
                    (n.to_string(), exponent.to_string()),
                    (mantissa.replace('.', ""), e.to_string()),
                    "{v}"
                );
            }
        }
    }
}
