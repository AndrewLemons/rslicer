use std::fmt;

pub(crate) const HEADER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";

struct Escaped<'a>(&'a str);

/// Text for between tags or in the quotes of a value.
pub(crate) fn escape(text: &str) -> impl fmt::Display + '_ {
    Escaped(text)
}

impl fmt::Display for Escaped<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut rest = self.0;
        while let Some(at) =
            rest.find(|c: char| matches!(c, '<' | '>' | '&' | '"' | '\'') || !(' '..='\u{fffd}').contains(&c))
        {
            f.write_str(&rest[..at])?;
            let c = rest[at..].chars().next().unwrap_or(' ');
            match c {
                '<' => f.write_str("&lt;")?,
                '>' => f.write_str("&gt;")?,
                '&' => f.write_str("&amp;")?,
                '"' => f.write_str("&quot;")?,
                '\'' => f.write_str("&apos;")?,
                '\n' => f.write_str("&#10;")?,
                '\r' => f.write_str("&#13;")?,
                '\t' => f.write_str("&#9;")?,
                // Other control characters cannot be in XML, not even escaped.
                c if c < ' ' || c == '\u{fffe}' || c == '\u{ffff}' => {}
                c => write!(f, "{c}")?,
            }
            rest = &rest[at + c.len_utf8()..];
        }
        f.write_str(rest)
    }
}
