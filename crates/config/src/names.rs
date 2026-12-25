//! Text of strangers that people read: names, which are short, and commands, in which nothing may hide.

use std::fmt::Write as _;
use std::sync::Arc;

use unicode_general_category::get_general_category;

use crate::keys;
use crate::option::OptionId;
use crate::value::Value;

/// The most characters in a name from a file: of a preset, an object, a filament and the like. Longer ones only cost
/// memory and time, over and over, wherever they are shown.
pub const MAX_NAME: usize = 256;

/// More blanks than this next to each other are counted instead of shown.
const MAX_BLANKS: usize = 8;

/// Options that hold names, or words as short as names.
const NAMES: &[OptionId] = &[
    keys::PRINTER_SETTINGS_ID.id,
    keys::PRINT_SETTINGS_ID.id,
    keys::FILAMENT_SETTINGS_ID.id,
    keys::PRESET_NAME.id,
    keys::PRESET_NAMES.id,
    keys::INHERITS.id,
    keys::INHERITS_GROUP.id,
    keys::COMPATIBLE_PRINTERS.id,
    keys::COMPATIBLE_PRINTS.id,
    keys::PRINT_COMPATIBLE_PRINTERS.id,
    keys::UPWARD_COMPATIBLE_MACHINE.id,
    keys::DEFAULT_PRINT_PROFILE.id,
    keys::DEFAULT_FILAMENT_PROFILE.id,
    keys::PRINTER_MODEL.id,
    keys::PRINTER_VARIANT.id,
    keys::PRINTER_EXTRUDER_VARIANT.id,
    keys::PRINT_EXTRUDER_VARIANT.id,
    keys::FILAMENT_EXTRUDER_VARIANT.id,
    keys::FILAMENT_TYPE.id,
    keys::FILAMENT_VENDOR.id,
    keys::FILAMENT_IDS.id,
    keys::FILAMENT_COLOUR.id,
    keys::DEFAULT_FILAMENT_COLOUR.id,
    keys::EXTRUDER_COLOUR.id,
    keys::CURR_BED_TYPE.id,
    keys::DEFAULT_BED_TYPE.id,
    keys::IMEX_MODE_NAMES.id,
];

fn is_line_break(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// A name out of a file: not longer than [`MAX_NAME`], and on one line.
pub fn clean_name(name: &str) -> String {
    name.chars().take(MAX_NAME).map(|c| if is_line_break(c) { ' ' } else { c }).collect()
}

pub(crate) fn is_clean(name: &str) -> bool {
    // Most names need no counting.
    (name.len() <= MAX_NAME || name.chars().nth(MAX_NAME).is_none()) && !name.contains(is_line_break)
}

/// Cleans the names in the value of an option, if it holds any.
pub(crate) fn clean_value(id: OptionId, value: &mut Value) {
    if !NAMES.contains(&id) {
        return;
    }
    match value {
        Value::Str(name) if !is_clean(name) => *name = clean_name(name).into(),
        Value::Strs(names) if !names.iter().all(|name| is_clean(name)) => {
            let clean = |name: &Arc<str>| if is_clean(name) { name.clone() } else { clean_name(name).into() };
            *names = names.iter().map(clean).collect();
        }
        _ => {}
    }
}

/// Whether a character shows nothing, only a blank, or changes how others are shown: blanks beyond ASCII, controls, formats,
/// what Unicode calls ignorable by default, and those that every font may draw as it likes.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{890}'..='\u{891}'
            | '\u{8e2}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}'
            | '\u{e000}'..='\u{f8ff}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
            | '\u{fffe}'..='\u{ffff}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}'
            | '\u{f0000}'..='\u{10ffff}')
}

/// Marks on one letter. No writing needs more; piled up they cover the lines above and below.
const MAX_MARKS: usize = 4;

fn is_mark(c: char) -> bool {
    use unicode_general_category::GeneralCategory::{EnclosingMark, NonspacingMark};
    !c.is_ascii() && matches!(get_general_category(c), EnclosingMark | NonspacingMark)
}

/// Text on one line in which nothing is hidden, for commands and for names in a terminal. Characters that cannot be seen or
/// that change others are written as `\u{202e}`, and long runs of blanks as their number.
pub fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    let mut marks = 0;
    while let Some(c) = rest.next() {
        marks = if is_mark(c) { marks + 1 } else { 0 };
        let hidden = is_hidden(c) || marks > MAX_MARKS;
        if c != ' ' && !hidden {
            out.push(c);
            continue;
        }
        let mut count = 1;
        while rest.next_if_eq(&c).is_some() {
            count += 1;
        }
        let shown = if hidden { c.escape_default().to_string() } else { c.to_string() };
        if count <= MAX_BLANKS {
            out.extend(std::iter::repeat_n(&*shown, count));
        } else {
            let what = if hidden { &shown } else { "blanks" };
            write!(out, "[{count} {what}]").expect("strings take everything");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short_and_on_one_line() {
        assert_eq!(clean_name(&"ä".repeat(1000)), "ä".repeat(MAX_NAME));
        assert_eq!(clean_name("a\nwarning: b\u{2028}c"), "a warning: b c");
        assert!(is_clean(&"ä".repeat(MAX_NAME)) && !is_clean(&"ä".repeat(MAX_NAME + 1)));
        let text = format!(
            r#"{{"name": "{0}", "printer_settings_id": "{0}", "filament_settings_id": ["PLA", "{0}"],
                "layer_height": "Q{0}", "x{0}": "1", "machine_start_gcode": "{0}"}}"#,
            "P".repeat(5000)
        );
        let (file, report) = crate::ConfigFile::from_json(&text).unwrap();
        use crate::Lookup;
        assert_eq!(file.meta.name.len(), MAX_NAME);
        assert_eq!(file.config.get(keys::PRINTER_SETTINGS_ID).unwrap().len(), MAX_NAME);
        let filaments = file.config.get(keys::FILAMENT_SETTINGS_ID).unwrap();
        assert_eq!((&*filaments[0], filaments[1].len()), ("PLA", MAX_NAME));
        assert_eq!((report.invalid[0].text.len(), report.unknown[0].len()), (MAX_NAME, MAX_NAME));
        assert_eq!(file.config.get(keys::MACHINE_START_GCODE).unwrap().len(), 5000);
    }

    #[test]
    fn marks_do_not_pile_up() {
        assert_eq!(visible("e\u{301}\u{323}t"), "e\u{301}\u{323}t");
        let pile = visible(&format!("a{}b", "\u{301}\u{302}".repeat(100)));
        assert_eq!(pile.chars().filter(|c| is_mark(*c)).count(), MAX_MARKS);
        assert!(pile.contains("\\u{301}") && pile.ends_with('b'));
    }

    #[test]
    fn nothing_hides_in_visible_text() {
        assert_eq!(visible("python 'my script.py'  # ä 漢 é"), "python 'my script.py'  # ä 漢 é");
        assert_eq!(visible(&format!("true{};rm x", " ".repeat(4000))), "true[4000 blanks];rm x");
        assert_eq!(visible(&format!("a{}b", "\u{3000}".repeat(4000))), "a[4000 \\u{3000}]b");
        assert_eq!(visible("a\nb\t\u{1b}[2J"), "a\\nb\\t\\u{1b}[2J");
        for c in "\u{61c}\u{ad}\u{3164}\u{180e}\u{e0000}\u{e0041}\u{e007f}\u{3000}\u{a0}\u{2003}\u{202e}\u{2066}\u{200b}\
                  \u{feff}\u{fe0f}\u{2028}\u{85}\u{115f}\u{ffa0}\u{2800}\u{34f}\u{fff9}"
            .chars()
        {
            assert_eq!(visible(&c.to_string()), format!("\\u{{{:x}}}", c as u32));
        }
    }
}
