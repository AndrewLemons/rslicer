//! Line numbers, for firmware that wants them.

use std::fmt::Write as _;
use std::io::{self, Write};

/// Puts `N1 `, `N2 `, … in front of commands. Takes whole lines.
///
/// The reference numbers comments as well, which hides facts, thumbnails and settings from all that read the file.
// Orca: PostProcessor.cpp::gcode_add_line_number
pub struct Numbered<W> {
    out: W,
    /// The number of the last command, if they have any.
    last: Option<u64>,
    text: String,
}

impl<W: Write> Numbered<W> {
    pub fn new(out: W, is_on: bool) -> Self {
        Self { out, last: is_on.then_some(0), text: String::new() }
    }

    pub fn write(&mut self, lines: &str) -> io::Result<()> {
        let Some(last) = &mut self.last else {
            return self.out.write_all(lines.as_bytes());
        };
        self.text.clear();
        for line in lines.split_inclusive('\n') {
            if !line.trim_start().is_empty() && !line.trim_start().starts_with(';') {
                *last += 1;
                let _ = write!(self.text, "N{last} ");
            }
            self.text.push_str(line);
        }
        self.out.write_all(self.text.as_bytes())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
