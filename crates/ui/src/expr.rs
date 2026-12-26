//! Arithmetic in number fields: `0.4*1.1`, `(12+3)/2`, `50%`, `1,5`, `0.2 mm`.

/// A parsed entry. `percent` is true when it ended in `%`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Quantity {
    pub value: f64,
    pub percent: bool,
}

/// Evaluates `text`, ignoring a trailing unit. Returns `None` if it is not a finite number.
pub fn evaluate(text: &str) -> Option<Quantity> {
    // The number ends where the unit begins; `°` and `µ` are not ASCII letters but never start an operand either.
    let text = plain_numbers(&text.trim().replace(MINUS, "-"))?;
    let is_exponent = |at: usize| {
        let bytes = text.as_bytes();
        let sign = usize::from(matches!(bytes.get(at + 1), Some(b'+' | b'-')));
        matches!(bytes[at], b'e' | b'E')
            && at.checked_sub(1).is_some_and(|before| bytes[before].is_ascii_digit() || bytes[before] == b'.')
            && bytes.get(at + 1 + sign).is_some_and(u8::is_ascii_digit)
    };
    let end = text
        .char_indices()
        .find(|(i, c)| (c.is_alphabetic() && !is_exponent(*i)) || matches!(c, '°' | '∆' | '℃'))
        .map_or(text.len(), |(i, _)| i);
    let body = text[..end].trim();
    let (body, percent) = match body.strip_suffix('%') {
        Some(body) => (body, true),
        None => (body, false),
    };
    let mut parser = Parser { bytes: body.as_bytes(), at: 0, depth: 0 };
    let value = parser.sum()?;
    parser.skip_spaces();
    (parser.at == parser.bytes.len() && value.is_finite()).then_some(Quantity { value, percent })
}

/// Writes numbers with a point and without separators, whether people use the comma for one or the other. `None` if it could
/// be either, as in `1,000`: a wrong guess would be off by a factor of a thousand.
fn plain_numbers(text: &str) -> Option<String> {
    let is_part = |c: char| c.is_ascii_digit() || matches!(c, '.' | ',');
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(is_part) {
        plain.push_str(&rest[..start]);
        let number = &rest[start..];
        let (number, after) = number.split_at(number.find(|c| !is_part(c)).unwrap_or(number.len()));
        plain.push_str(&plain_number(number)?);
        rest = after;
    }
    Some(plain + rest)
}

fn plain_number(number: &str) -> Option<String> {
    let commas = number.matches(',').count();
    if commas == 0 {
        // Several points are refused later.
        return Some(number.to_owned());
    }
    // Whether `whole` is grouped by thousands.
    let is_grouped = |whole: &str, separator| {
        let mut groups = whole.split(separator);
        let first = groups.next().unwrap_or_default();
        (1..=3).contains(&first.len()) && first != "0" && groups.all(|group| group.len() == 3)
    };
    let points = number.matches('.').count();
    match (number.rfind(','), number.rfind('.')) {
        (Some(comma), Some(point)) if comma < point && points == 1 => {
            is_grouped(&number[..point], ',').then(|| number.replace(',', ""))
        }
        (Some(comma), Some(point)) if point < comma && commas == 1 => {
            is_grouped(&number[..comma], '.').then(|| number.replace('.', "").replace(',', "."))
        }
        (Some(_), None) if commas == 1 => (!is_grouped(number, ',')).then(|| number.replace(',', ".")),
        (Some(_), None) => is_grouped(number, ',').then(|| number.replace(',', "")),
        _ => None,
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    depth: u8,
}

impl Parser<'_> {
    fn skip_spaces(&mut self) {
        while self.bytes.get(self.at) == Some(&b' ') {
            self.at += 1;
        }
    }

    fn take(&mut self, options: &[u8]) -> Option<u8> {
        self.skip_spaces();
        let c = *self.bytes.get(self.at)?;
        options.contains(&c).then(|| {
            self.at += 1;
            c
        })
    }

    fn sum(&mut self) -> Option<f64> {
        let mut value = self.product()?;
        while let Some(op) = self.take(b"+-") {
            let rhs = self.product()?;
            value = if op == b'+' { value + rhs } else { value - rhs };
        }
        Some(value)
    }

    fn product(&mut self) -> Option<f64> {
        let mut value = self.atom()?;
        while let Some(op) = self.take(b"*/") {
            let rhs = self.atom()?;
            value = if op == b'*' { value * rhs } else { value / rhs };
        }
        Some(value)
    }

    fn atom(&mut self) -> Option<f64> {
        self.depth = self.depth.checked_add(1).filter(|d| *d < 64)?;
        let value = if self.take(b"-").is_some() {
            -self.atom()?
        } else if self.take(b"(").is_some() {
            let value = self.sum()?;
            self.take(b")")?;
            value
        } else {
            self.skip_spaces();
            let start = self.at;
            while self.bytes.get(self.at).is_some_and(|c| c.is_ascii_digit() || *c == b'.') {
                self.at += 1;
            }
            if self.at > start && matches!(self.bytes.get(self.at), Some(b'e' | b'E')) {
                self.at += 1;
                if matches!(self.bytes.get(self.at), Some(b'+' | b'-')) {
                    self.at += 1;
                }
                while self.bytes.get(self.at).is_some_and(u8::is_ascii_digit) {
                    self.at += 1;
                }
            }
            std::str::from_utf8(&self.bytes[start..self.at]).ok()?.parse().ok()?
        };
        self.depth -= 1;
        Some(value)
    }
}

const MINUS: char = '\u{2212}';

/// As people read it: like [`format`], with a real minus.
pub fn shown(value: f64, decimals: usize) -> String {
    format(value, decimals).replace('-', &MINUS.to_string())
}

/// A length in millimeters as people read it: fractions of one have two digits, so that 0.20 and 0.16 line up.
pub fn shown_length(value: f64, decimals: usize) -> String {
    let text = shown(value, decimals);
    let is_short = value.abs() < 1.0 && text.split_once('.').is_some_and(|(_, digits)| digits.len() == 1);
    if is_short && decimals > 1 { text + "0" } else { text }
}

/// Formats with at most `decimals` digits, without trailing zeros.
pub fn format(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    if text == "-0" { "0".into() } else { text.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates() {
        let value = |s| evaluate(s).map(|q| q.value);
        assert_eq!(value("0.4*1.5+1"), Some(1.6));
        assert_eq!(value(" (12 + 3) / 2 "), Some(7.5));
        assert_eq!(value("-(2-5)"), Some(3.0));
        assert_eq!(value("1,5"), Some(1.5));
        assert_eq!(value("0.2 mm"), Some(0.2));
        assert_eq!(value("250mm/s"), Some(250.0));
        assert_eq!(evaluate("50 %"), Some(Quantity { value: 50.0, percent: true }));
        for (text, number) in [
            ("1e3", 1000.0),
            ("2.5E-2 mm", 0.025),
            ("0,2", 0.2),
            ("0,125", 0.125),
            ("12,5*2", 25.0),
            ("1,000.5", 1000.5),
            ("1.000,5", 1000.5),
            ("1,000,000", 1e6),
            ("1000", 1000.0),
            ("1,2345", 1.2345),
            ("1 e", 1.0),
        ] {
            assert_eq!(value(text), Some(number), "{text}");
        }
        for bad in
            ["", "abc", "1+", "1/0", "2 2", "(1", "1.2.3", "1,000", "12,500 mm", "1,2,3", "1.2,3,4", "1e999"]
        {
            assert_eq!(value(bad), None, "{bad}");
        }
        assert_eq!(value(&"(".repeat(5000)), None);
    }

    #[test]
    fn formats() {
        assert_eq!(format(0.2, 3), "0.2");
        assert_eq!(format(100.0, 2), "100");
        assert_eq!(format(-0.0001, 2), "0");
        assert_eq!(format(1500.0, 0), "1500");
        assert_eq!(shown(-45.0, 1), "−45");
        assert_eq!(evaluate("−45"), evaluate("-45"), "what is shown can be typed");
        let lengths = [0.2, 0.125, 0.0, 1.5, -0.3, 0.9996].map(|value| shown_length(value, 3));
        assert_eq!(lengths, ["0.20", "0.125", "0", "1.5", "−0.30", "1"]);
        assert_eq!(shown_length(0.2, 1), "0.2");
    }
}
