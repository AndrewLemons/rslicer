//! Fast and exact reading of decimal numbers, which is most of the work in text formats.

/// Powers of ten that `f64` holds exactly.
const POWERS: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18,
    1e19, 1e20, 1e21, 1e22,
];

/// Reads the number at the start of `text`. Returns it with its length.
pub(crate) fn f32_prefix(text: &[u8]) -> Option<(f32, usize)> {
    let (value, length) = decimal(text)?;
    if let Some(value) = value {
        // Rounding twice gives the wrong result only if the first one ended (nearly) between two f32.
        let below = value.to_bits() & 0x1fff_ffff;
        if !(0x0fff_ffff..=0x1000_0001).contains(&below)
            && value.abs() < 1e38
            && (value == 0.0 || value.abs() > 1e-37)
        {
            return Some((value as f32, length));
        }
    }
    std::str::from_utf8(&text[..length]).ok()?.parse().ok().map(|value| (value, length))
}

pub(crate) fn f64_prefix(text: &[u8]) -> Option<(f64, usize)> {
    match decimal(text)? {
        (Some(value), length) => Some((value, length)),
        (None, length) => {
            std::str::from_utf8(&text[..length]).ok()?.parse().ok().map(|value| (value, length))
        }
    }
}

/// The value if it could be computed exactly, and the length of the number.
fn decimal(text: &[u8]) -> Option<(Option<f64>, usize)> {
    let is_negative = text.first() == Some(&b'-');
    let mut at = matches!(text.first(), Some(b'-' | b'+')) as usize;
    let (mut mantissa, mut digits, mut exponent) = (0u64, 0u32, 0i32);
    let start = at;
    while let Some(digit) = digit(text, at) {
        mantissa = mantissa.wrapping_mul(10).wrapping_add(digit as u64);
        digits += (mantissa != 0) as u32;
        at += 1;
    }
    let mut count = at - start;
    if text.get(at) == Some(&b'.') {
        let point = at + 1;
        at = point;
        while let Some(digit) = digit(text, at) {
            mantissa = mantissa.wrapping_mul(10).wrapping_add(digit as u64);
            digits += (mantissa != 0) as u32;
            at += 1;
        }
        count += at - point;
        exponent = -((at - point).min(1 << 20) as i32);
    }
    if count == 0 {
        return None;
    }
    if let Some(b'e' | b'E') = text.get(at) {
        let mut end = at + 1;
        let is_small = text.get(end) == Some(&b'-');
        if is_small || text.get(end) == Some(&b'+') {
            end += 1;
        }
        if digit(text, end).is_some() {
            let mut value = 0i32;
            while let Some(digit) = digit(text, end) {
                value = (value * 10 + digit as i32).min(100_000);
                end += 1;
            }
            exponent += if is_small { -value } else { value };
            at = end;
        }
    }
    let is_exact = digits <= 19 && mantissa < 1 << 53 && exponent.unsigned_abs() < POWERS.len() as u32;
    let value = is_exact.then(|| {
        let power = POWERS[exponent.unsigned_abs() as usize];
        let value = if exponent < 0 { mantissa as f64 / power } else { mantissa as f64 * power };
        if is_negative { -value } else { value }
    });
    Some((value, at))
}

fn digit(text: &[u8], at: usize) -> Option<u8> {
    text.get(at).map(|c| c.wrapping_sub(b'0')).filter(|d| *d < 10)
}

/// Reads a whole number that takes all of `text`.
pub(crate) fn u32(text: &[u8]) -> Option<u32> {
    if text.is_empty() || text.len() > 10 {
        return None;
    }
    let value = text.iter().try_fold(0u64, |sum, c| {
        let digit = c.wrapping_sub(b'0');
        (digit < 10).then_some(sum * 10 + digit as u64)
    })?;
    value.try_into().ok()
}

/// Reads a number that takes all of `text`, apart from space around it.
pub(crate) fn f32(text: &[u8]) -> Option<f32> {
    let text = text.trim_ascii();
    f32_prefix(text).filter(|(_, length)| *length == text.len()).map(|(value, _)| value)
}

pub(crate) fn f64(text: &[u8]) -> Option<f64> {
    let text = text.trim_ascii();
    f64_prefix(text).filter(|(_, length)| *length == text.len()).map(|(value, _)| value)
}

/// Appends the shortest text that reads as the same number again.
pub(crate) fn push_f32(out: &mut String, value: f32) {
    use std::fmt::Write;
    let value = value + 0.0;
    if value == 0.0 || (1e-5..1e9).contains(&value.abs()) {
        let _ = write!(out, "{value}");
    } else {
        let _ = write!(out, "{value:e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_like_the_standard_library_reads_them() {
        let mut state = 1u64;
        let mut random = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            state >> 20
        };
        for _ in 0..200_000 {
            let digits = random() % 12;
            let text = match random() % 4 {
                0 => format!("{:.*}", digits as usize, random() as f64 / 1e9 - 3000.0),
                1 => format!("{}", f32::from_bits(random() as u32)),
                2 => format!("{:e}", f32::from_bits(random() as u32)),
                _ => {
                    format!("{}e{}", random() % 100_000_000, random() % 60)
                        + if random() % 2 == 0 { "" } else { " x" }
                }
            };
            let number = text.trim_end_matches(" x");
            if number.contains('N') || number.contains('i') {
                continue;
            }
            assert_eq!(f32_prefix(text.as_bytes()), Some((number.parse().unwrap(), number.len())), "{text}");
            assert_eq!(f64_prefix(text.as_bytes()), Some((number.parse().unwrap(), number.len())), "{text}");
        }
    }

    #[test]
    fn what_is_not_a_number_is_refused() {
        for text in ["", "-", ".", "e5", "+.e1", "nan", "inf", "x1"] {
            assert_eq!(f32(text.as_bytes()), None, "{text}");
        }
        assert_eq!(f32(b" 1. "), Some(1.0));
        assert_eq!(f32(b".5"), Some(0.5));
        assert_eq!(f32(b"1e"), None);
        assert_eq!(f32_prefix(b"1e"), Some((1.0, 1)));
        assert_eq!(f32(b"1,5"), None);
        assert_eq!(u32(b"4294967295"), Some(u32::MAX));
        assert_eq!(u32(b"4294967296"), None);
        assert_eq!(u32(b"-1"), None);
    }

    #[test]
    fn written_numbers_read_back() {
        for bits in (0..u32::MAX).step_by(65_537) {
            let value = f32::from_bits(bits);
            if value.is_finite() {
                let mut text = String::new();
                push_f32(&mut text, value);
                assert_eq!(text.parse::<f32>().unwrap(), value);
            }
        }
    }
}
