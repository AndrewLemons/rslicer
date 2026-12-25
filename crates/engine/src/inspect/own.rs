//! The lines of a printer's own G-code, to know them again in a file.

use std::collections::{HashMap, HashSet};

use rslicer_gcode::is_number;

/// Stands for a value that the template works out.
const HOLE: char = '\u{1}';
/// Stands for a condition.
const SWITCH: char = '\u{2}';
/// Lines with values are never longer.
const MOST: usize = 512;
const LONGEST_VALUE: usize = 40;

#[derive(Default)]
pub(super) struct OwnLines {
    whole: HashSet<String>,
    /// Those with values, by what is before the first one.
    open: HashMap<String, Vec<String>>,
}

impl OwnLines {
    pub fn add(&mut self, template: &str) {
        for line in marked(template).lines() {
            let code = line.split_once(';').map_or(line, |(code, _)| code).trim();
            // Either a condition chooses between values, or between commands.
            if let (Some(first), Some(last)) = (code.find(SWITCH), code.rfind(SWITCH))
                && !code[..first].trim().is_empty()
            {
                let last = &code[last + SWITCH.len_utf8()..];
                self.add_line(format!("{}{HOLE}{last}", &code[..first]).trim());
                continue;
            }
            code.split(SWITCH).for_each(|part| self.add_line(part.trim()));
        }
    }

    fn add_line(&mut self, code: &str) {
        match code.split_once(HOLE) {
            None if code.is_empty() => {}
            None => _ = self.whole.insert(code.to_owned()),
            // It would be like everything.
            Some((start, _)) if start.trim().is_empty() => {}
            Some((start, _)) => {
                let name = start.split(' ').next().unwrap_or_default();
                let same = self.open.entry(name.to_owned()).or_default();
                if !same.iter().any(|known| known == code) {
                    same.push(code.to_owned());
                }
            }
        }
    }

    /// Whether a command is exactly one of these, which has no values.
    pub fn has_whole(&self, code: &str) -> bool {
        self.whole.contains(code)
    }

    /// Whether a command is one of these. A value can be any plain number or word.
    pub fn has(&self, code: &str) -> bool {
        if self.has_whole(code) {
            return true;
        }
        let same_start = |(name, lines): (&String, &Vec<String>)| {
            // `T{tool}` has no space after the name.
            code.starts_with(name.as_str()) && lines.iter().any(|line| fits(line, code))
        };
        code.len() <= MOST && self.open.iter().any(same_start)
    }
}

fn fits(template: &str, code: &str) -> bool {
    let Some((start, rest)) = template.split_once(HOLE) else { return template == code };
    let Some(code) = code.strip_prefix(start) else { return false };
    let is_of_value = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
    let longest = code.bytes().take(LONGEST_VALUE).take_while(is_of_value).count();
    // A word can be the value of a name, but not more arguments.
    let is_named = start.ends_with(['=', '"']);
    let is_value =
        |text: &str| is_number(text) || is_named && text.starts_with(|c: char| c.is_ascii_alphabetic());
    (1..=longest).rev().any(|end| is_value(&code[..end]) && fits(rest, &code[end..]))
}

/// A template with marks in place of its expressions.
fn marked(template: &str) -> String {
    const SWITCHES: [&str; 4] = ["if", "elsif", "else", "endif"];
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find(['{', '[']) {
        out.push_str(&rest[..at]);
        let is_code = rest.as_bytes()[at] == b'{';
        let inside = &rest[at + 1..];
        // `[temperature[tool]]` is one value.
        let mut depth = 1;
        let is_end = |c: char| {
            depth += i32::from(!is_code && c == '[') - i32::from(c == if is_code { '}' } else { ']' });
            depth == 0
        };
        let Some((inside, after)) = inside.split_once(is_end) else { return out };
        let word = inside.trim_start().split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or_default();
        let mark = if is_code && SWITCHES.contains(&word) { SWITCH } else { HOLE };
        if !(mark == HOLE && out.ends_with(HOLE)) {
            out.push(mark);
        }
        rest = after;
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_known_again_with_other_values() {
        let mut own = OwnLines::default();
        own.add(
            "G29 A1 X{min[0]} Y[y] ; probe\nM620 S{next}A\nM572 S{if a}0.02{elsif b}0.036{else}0{endif} ; pa\n\
             {if hot}M104 S{t} N0{else}G1 H2 Z-5{endif}\nT{tool}\nG9111 bedTemp=[b] extruderTemp=[e[tool]]\nG1 {place}\nSTART TOOL={tool} MATERIAL={kind}\nfoo bar\n",
        );
        for code in [
            "G29 A1 X12.5 Y-3",
            "M620 S3A",
            "M572 S0.036",
            "M104 S200 N0",
            "G1 H2 Z-5",
            "T4",
            "START TOOL=1 MATERIAL=PLA-CF",
            "foo bar",
            "G9111 bedTemp=60 extruderTemp=220",
        ] {
            assert!(own.has(code), "{code}");
        }
        for code in [
            "G29 A1 X12.5",
            "G29 A1 X12.5 Y-3 Z-9",
            "G29 A1 X1e5 Y3",
            "M620 S3A Z-9",
            "M104 S0x190 N0",
            "M104 S{400} N0",
            "M104 S N0",
            "G1 H2 Z-59",
            "G1 H2  Z-5",
            "FOO bar",
            "M572 S",
            "G1 Z-9",
            "G29 A1 XaZ-9 Y-3",
            "START TOOL=1 MATERIAL=PLA X=5",
        ] {
            assert!(!own.has(code), "{code}");
        }
    }
}
