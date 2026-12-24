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
    let text = text.trim().replace(',', ".");
    let end = text
        .char_indices()
        .find(|(_, c)| c.is_alphabetic() || matches!(c, '°' | '∆' | '℃'))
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
            std::str::from_utf8(&self.bytes[start..self.at]).ok()?.parse().ok()?
        };
        self.depth -= 1;
        Some(value)
    }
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
        for bad in ["", "abc", "1+", "1/0", "2 2", "(1", "1.2.3"] {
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
    }
}
