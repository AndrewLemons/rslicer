//! Parsing that forgives what people and other slicers write: surrounding blanks, a leading `+`, trailing text.

/// Length of a run of ASCII digits.
fn digits(s: &[u8]) -> usize {
    s.iter().take_while(|b| b.is_ascii_digit()).count()
}

/// Skips blanks and one `+`. `+-1` is not a number.
fn number_start(s: &str) -> usize {
    let blanks = s.len() - s.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b').len();
    let rest = &s.as_bytes()[blanks..];
    if rest.first() == Some(&b'+') && rest.get(1) != Some(&b'-') { blanks + 1 } else { blanks }
}

/// Reads a decimal number at the start of `s`, like C's `strtod`; returns it with the number of bytes consumed.
///
/// The point is always `.`. Hexadecimal, `inf` and `nan` are not numbers here: no file or G-code we read means them, and
/// they would poison later arithmetic. Values beyond the range of `f64` are rejected for the same reason.
pub fn parse_f64_prefix(s: &str) -> Option<(f64, usize)> {
    let start = number_start(s);
    let text = &s.as_bytes()[start..];
    let mut end = usize::from(text.first() == Some(&b'-'));
    let whole = digits(&text[end..]);
    end += whole;
    let mut fraction = 0;
    if text.get(end) == Some(&b'.') {
        fraction = digits(&text[end + 1..]);
        if whole + fraction > 0 {
            end += 1 + fraction;
        }
    }
    if whole + fraction == 0 {
        return None;
    }
    if matches!(text.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(text.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits(&text[end + 1 + sign..]);
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    let value: f64 = s[start..start + end].parse().ok()?;
    value.is_finite().then_some((value, start + end))
}

/// Reads an integer at the start of `s`, like C's `strtol` in base 10; returns it with the number of bytes consumed.
pub fn parse_i64_prefix(s: &str) -> Option<(i64, usize)> {
    let start = number_start(s);
    let text = &s.as_bytes()[start..];
    let sign = usize::from(text.first() == Some(&b'-'));
    let end = start + sign + digits(&text[sign..]);
    Some((s[start..end].parse().ok()?, end))
}

/// The whole of `s` as a number, ignoring surrounding blanks.
pub fn parse_f64(s: &str) -> Option<f64> {
    let (value, used) = parse_f64_prefix(s)?;
    s[used..].trim().is_empty().then_some(value)
}

/// The whole of `s` as an integer, ignoring surrounding blanks.
pub fn parse_i64(s: &str) -> Option<i64> {
    let (value, used) = parse_i64_prefix(s)?;
    s[used..].trim().is_empty().then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_number_prefixes() {
        for (text, expected) in [
            ("1.5", Some((1.5, 3))),
            (" \t+2 rest", Some((2.0, 4))),
            ("-.5mm", Some((-0.5, 3))),
            ("5.", Some((5.0, 2))),
            ("50%", Some((50.0, 2))),
            ("1e3x", Some((1000.0, 3))),
            ("1e", Some((1.0, 1))),
            ("1e+", Some((1.0, 1))),
            ("2.E-1", Some((0.2, 5))),
            ("1,5", Some((1.0, 1))),
            ("", None),
            (".", None),
            ("-", None),
            ("+-1", None),
            ("e5", None),
            ("nan", None),
            ("1e999", None),
            ("é1", None),
        ] {
            assert_eq!(parse_f64_prefix(text), expected, "{text:?}");
        }
    }

    #[test]
    fn whole_strings() {
        assert_eq!(parse_f64(" 1.25\n"), Some(1.25));
        assert_eq!(parse_f64("1.25 mm"), None);
        assert_eq!(parse_i64("+42 "), Some(42));
        assert_eq!(parse_i64("4.2"), None);
        assert_eq!(parse_i64_prefix("-7;"), Some((-7, 2)));
        assert_eq!(parse_i64("99999999999999999999"), None);
        assert_eq!(parse_i64("-"), None);
    }
}
