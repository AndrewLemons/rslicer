//! Text forms of values: the spellings used by presets, project files, G-code headers and the command line.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::Arc;

use rslicer_compat::parse_f64_prefix;

use crate::MAX_FILAMENTS;
use crate::option::{Kind, OptionDef};
use crate::template;
use crate::value::{DVec2, EnumValue, FloatOrPercent, List, Percent, Value};

/// How an unset slot of a list is written.
pub const NIL: &str = "nil";

/// Writes a number in the fewest decimals that read back as the same value, never with an exponent.
///
/// Results of arithmetic such as 0.1 + 0.2 are rounded to 12 significant digits first.
pub fn number(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let text = format!("{v}");
    let digits = text.trim_start_matches(['-', '0', '.']).bytes().filter(u8::is_ascii_digit).count();
    if digits <= 15 || !v.is_finite() {
        return text;
    }
    let rounded: f64 = format!("{v:.11e}").parse().unwrap_or(v);
    format!("{rounded}")
}

/// Parses a number, ignoring whatever follows it, as Orca does ("0.4mm" is 0.4).
fn parse_number(text: &str) -> Option<f64> {
    parse_f64_prefix(text).map(|(v, _)| v)
}

fn parse_int(text: &str) -> Option<i32> {
    let v = parse_number(text)?;
    (v >= i32::MIN as f64 && v <= i32::MAX as f64).then_some(v as i32)
}

fn parse_float_or_percent(text: &str) -> Option<FloatOrPercent> {
    let v = parse_number(text)?;
    Some(if text.contains('%') { FloatOrPercent::Percent(v) } else { FloatOrPercent::Value(v) })
}

fn parse_bool(text: &str) -> Option<bool> {
    match text.trim() {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

fn parse_point(text: &str, separators: &[char]) -> Option<DVec2> {
    let (x, y) = text.split_once(separators)?;
    Some(DVec2::new(parse_number(x)?, parse_number(y.trim_start_matches(separators))?))
}

fn parse_points(text: &str) -> Option<Vec<DVec2>> {
    // Exclusion volumes were once stored in point lists; never read them as truncated points.
    if text.contains(['|', ';']) || text.contains("..") {
        return None;
    }
    if text.trim().is_empty() {
        return Some(Vec::new());
    }
    // Outlines are compared with everything on the plate. That of a round bed has up to 240 points.
    const MOST: usize = 1000;
    let is_short = text.bytes().filter(|b| *b == b',').count() < MOST;
    is_short.then(|| text.split(',').map(|p| parse_point(p, &['x'])).collect())?
}

/// Escapes line breaks, quotes and backslashes the way C does.
pub fn escape(text: &str) -> Cow<'_, str> {
    if !text.contains(['\r', '\n', '\\', '"']) {
        return text.into();
    }
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\\' | '"' => out.extend(['\\', c]),
            _ => out.push(c),
        }
    }
    out.into()
}

/// Reverses [`escape`]. `None` if the text ends inside an escape sequence.
pub fn unescape(text: &str) -> Option<Cow<'_, str>> {
    if !text.contains('\\') {
        return Some(text.into());
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' { unescape_char(chars.next()?) } else { c });
    }
    Some(out.into())
}

fn unescape_char(c: char) -> char {
    match c {
        'r' => '\r',
        'n' => '\n',
        c => c,
    }
}

/// Joins strings with semicolons, quoting those that would be ambiguous.
pub fn join_strings<S: AsRef<str>>(items: &[S]) -> String {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(';');
        }
        let item = item.as_ref();
        if item.contains([' ', '\t', ';', '\\', '"', '\r', '\n']) || (items.len() == 1 && item.is_empty()) {
            out.push('"');
            out.push_str(&escape(item));
            out.push('"');
        } else {
            out.push_str(item);
        }
    }
    out
}

/// Reverses [`join_strings`]. `None` if quotes are unbalanced or followed by anything but a semicolon.
pub fn split_strings(text: &str) -> Option<Vec<String>> {
    const BLANK: [char; 2] = [' ', '\t'];
    let mut out = Vec::new();
    if text.is_empty() {
        return Some(out);
    }
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(BLANK);
        if rest.is_empty() {
            return Some(out);
        }
        if let Some(quoted) = rest.strip_prefix('"') {
            let mut item = String::new();
            let mut chars = quoted.chars();
            loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => item.push(unescape_char(chars.next()?)),
                    c => item.push(c),
                }
            }
            out.push(item);
            rest = chars.as_str().trim_start_matches(BLANK);
        } else {
            let end = rest.find(';').unwrap_or(rest.len());
            out.push(rest[..end].to_owned());
            rest = &rest[end..];
        }
        if rest.is_empty() {
            return Some(out);
        }
        rest = rest.strip_prefix(';')?;
        if rest.is_empty() {
            out.push(String::new());
            return Some(out);
        }
    }
}

/// Splits a comma-separated list and parses each element, with `nil` for unset slots.
fn parse_list<T>(text: &str, nullable: bool, parse: impl Fn(&str) -> Option<T>) -> Option<List<Option<T>>> {
    text.strip_suffix(',')
        .unwrap_or(text)
        .split(',')
        .map(|item| match item.trim() {
            NIL if nullable => Some(None),
            item => parse(item).map(Some),
        })
        .collect::<Option<Vec<_>>>()
        .map(Into::into)
}

/// Parses the text form of an option's value. `None` if it is malformed.
pub fn parse_value(def: &OptionDef, text: &str) -> Option<Value> {
    parse_own(def.kind, def.is_list, def.nullable, text)
}

/// As [`parse_value`] for text of Orca, which has other words for choices and, in templates, for settings.
pub fn parse_orca(def: &OptionDef, text: &str) -> Option<Value> {
    parse_typed(def.kind, def.is_list, def.nullable, text).map(|value| template::value_from_orca(def, value))
}

/// A list of strings from a file of Orca that has them one by one.
pub fn parse_orca_items(def: &OptionDef, items: impl IntoIterator<Item = Arc<str>>) -> Value {
    template::value_from_orca(def, Value::Strs(items.into_iter().collect()))
}

/// As [`parse_typed`], with choices in our spelling.
pub(crate) fn parse_own(kind: Kind, is_list: bool, nullable: bool, text: &str) -> Option<Value> {
    let Kind::Enum(info) = kind else { return parse_typed(kind, is_list, nullable, text) };
    let choice = |text: &str| EnumValue::from_name(info, text.trim());
    match is_list {
        true if text.trim().is_empty() => Some(Value::Enums(List::Empty)),
        true => parse_list(text, nullable, choice).map(Value::Enums),
        false => choice(text).map(Value::Enum),
    }
}

pub(crate) fn parse_typed(kind: Kind, is_list: bool, nullable: bool, text: &str) -> Option<Value> {
    if !is_list {
        // Orca reads scalars from lists too, for settings that used to be per extruder.
        return Some(match kind {
            Kind::Bool => Value::Bool(parse_bool(text.split(',').next()?)?),
            Kind::Int => Value::Int(parse_int(text)?),
            Kind::Float => Value::Float(parse_number(text)?),
            Kind::Percent => Value::Percent(Percent(parse_number(text)?)),
            Kind::FloatOrPercent => Value::FloatOrPercent(parse_float_or_percent(text)?),
            Kind::Point => Value::Point(parse_point(text.trim(), &[',', 'x', ' '])?),
            Kind::String => Value::Str(unescape(text)?.into()),
            Kind::Enum(info) => Value::Enum(EnumValue::from_orca_name(info, text.trim())?),
            Kind::Points => return None,
        });
    }
    match kind {
        Kind::String => return Some(Value::Strs(split_strings(text)?.into_iter().map(Arc::from).collect())),
        Kind::Point => return Some(Value::Points(parse_points(text)?.into())),
        Kind::Points => {
            if text.is_empty() {
                return Some(Value::PointGroups(List::Empty));
            }
            if text.split('#').count() > MAX_FILAMENTS {
                return None;
            }
            let groups =
                text.split('#').map(|g| parse_points(g).map(Arc::from)).collect::<Option<Vec<_>>>()?;
            return Some(Value::PointGroups(groups.into()));
        }
        _ => {}
    }
    if text.trim().is_empty() {
        // Orca reads an empty list of numbers as a single zero, and of anything else as empty.
        return Some(match kind {
            Kind::Float => Value::Floats(List::One(Some(0.0))),
            Kind::Int => Value::Ints(List::One(Some(0))),
            Kind::Percent => Value::Percents(List::One(Some(Percent(0.0)))),
            Kind::FloatOrPercent => Value::FloatsOrPercents(List::One(Some(FloatOrPercent::Value(0.0)))),
            Kind::Enum(_) => Value::Enums(List::Empty),
            _ => Value::Bools(List::Empty),
        });
    }
    Some(match kind {
        Kind::Bool => Value::Bools(parse_list(text, nullable, parse_bool)?),
        Kind::Int => Value::Ints(parse_list(text, nullable, parse_int)?),
        Kind::Float => Value::Floats(parse_list(text, nullable, parse_number)?),
        Kind::Percent => Value::Percents(parse_list(text, nullable, |t| parse_number(t).map(Percent))?),
        Kind::FloatOrPercent => Value::FloatsOrPercents(parse_list(text, nullable, parse_float_or_percent)?),
        Kind::Enum(info) => Value::Enums(parse_list(text, nullable, |t| EnumValue::from_orca_name(info, t))?),
        Kind::Point | Kind::Points | Kind::String => unreachable!("handled above"),
    })
}

fn bool_text(v: bool) -> &'static str {
    if v { "1" } else { "0" }
}

fn percent_text(v: f64) -> String {
    let mut text = number(v);
    text.push('%');
    text
}

fn amount_text(v: FloatOrPercent) -> String {
    match v {
        FloatOrPercent::Value(v) => number(v),
        FloatOrPercent::Percent(v) => percent_text(v),
    }
}

fn point_text(p: &DVec2, separator: char) -> String {
    let mut text = number(p.x);
    text.push(separator);
    text.push_str(&number(p.y));
    text
}

fn nullable_items<T: Copy, S: Into<String>>(list: &[Option<T>], text: impl Fn(T) -> S) -> Vec<String> {
    list.iter().map(|v| v.map_or_else(|| NIL.to_owned(), |v| text(v).into())).collect()
}

/// The text of every element of a list, unquoted. `None` for scalars.
pub fn list_items(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::Enums(list) => Some(nullable_items(list, EnumValue::name)),
        value => typed_items(value),
    }
}

/// As [`list_items`], in the words of Orca.
pub fn orca_items(def: &OptionDef, value: &Value) -> Option<Vec<String>> {
    typed_items(&template::value_for_orca(def, value))
}

/// As [`list_items`], with the choices of Orca, but any templates as they are.
pub(crate) fn typed_items(value: &Value) -> Option<Vec<String>> {
    Some(match value {
        Value::Bools(v) => nullable_items(v, bool_text),
        Value::Ints(v) => nullable_items(v, |v| v.to_string()),
        Value::Floats(v) => nullable_items(v, number),
        Value::Percents(v) => nullable_items(v, |v| percent_text(v.0)),
        Value::FloatsOrPercents(v) => nullable_items(v, amount_text),
        Value::Enums(v) => nullable_items(v, EnumValue::orca_name),
        Value::Points(v) => v.iter().map(|p| point_text(p, 'x')).collect(),
        Value::Strs(v) => v.iter().map(|s| s.to_string()).collect(),
        Value::PointGroups(v) => v.iter().map(|g| join_points(g)).collect(),
        _ => return None,
    })
}

fn join_points(points: &[DVec2]) -> String {
    let mut out = String::new();
    for (i, p) in points.iter().enumerate() {
        let _ = write!(out, "{}{}", if i > 0 { "," } else { "" }, point_text(p, 'x'));
    }
    out
}

/// The text form of a value, on one line.
pub fn format_value(value: &Value) -> String {
    match value {
        Value::Enum(choice) => choice.name().into(),
        Value::Enums(list) => nullable_items(list, EnumValue::name).join(","),
        value => format_typed(value),
    }
}

/// As [`format_value`], in the words of Orca.
pub fn format_orca(def: &OptionDef, value: &Value) -> String {
    format_typed(&template::value_for_orca(def, value))
}

/// As [`format_value`], with the choices of Orca, but any templates as they are.
pub(crate) fn format_typed(value: &Value) -> String {
    match value {
        Value::Bool(v) => bool_text(*v).into(),
        Value::Int(v) => v.to_string(),
        Value::Float(v) => number(*v),
        Value::Percent(v) => percent_text(v.0),
        Value::FloatOrPercent(v) => amount_text(*v),
        Value::Point(v) => point_text(v, ','),
        Value::Str(v) => escape(v).into_owned(),
        Value::Enum(v) => v.orca_name().into(),
        Value::Strs(v) => join_strings(v),
        Value::PointGroups(_) => typed_items(value).unwrap_or_default().join("#"),
        _ => typed_items(value).unwrap_or_default().join(","),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_have_a_limited_number_of_points() {
        let points =
            |count: usize| (0..count).map(|i| format!("{i}x{}", i % 7)).collect::<Vec<_>>().join(",");
        for id in [crate::keys::BED_PRINTABLE_AREA.id, crate::keys::BED_EXCLUDED_AREA.id] {
            assert!(parse_orca(id.def(), &points(1000)).is_some());
            assert!(parse_orca(id.def(), &points(1001)).is_none());
        }
        let own = crate::keys::EXTRUDER_PRINTABLE_AREA.id;
        assert!(parse_orca(own.def(), &[points(1000), points(4)].join("#")).is_some());
        assert!(parse_orca(own.def(), &[points(1001), points(4)].join("#")).is_none());
        assert!(parse_orca(own.def(), &vec!["0x0,1x1,1x0"; 65].join("#")).is_none());
    }

    #[test]
    fn numbers_are_short_and_never_exponential() {
        for (v, text) in [
            (0.2, "0.2"),
            (-0.0, "0"),
            (1.0, "1"),
            (0.1 + 0.2, "0.3"),
            (1e-7, "0.0000001"),
            (1234567.0, "1234567"),
            (1.0 / 3.0, "0.333333333333"),
            (1e20, "100000000000000000000"),
        ] {
            assert_eq!(number(v), text);
        }
    }

    #[test]
    fn string_lists_round_trip() {
        for list in [
            vec![],
            vec![""],
            vec!["", ""],
            vec!["a", "b c", "d;e", "f\"g\\h", "i\nj\r"],
            vec!["G28 ; home\n", ""],
            vec!["ä", " ü "],
        ] {
            let text = join_strings(&list);
            assert_eq!(split_strings(&text).unwrap(), list, "{text}");
        }
        assert_eq!(split_strings("\"open"), None);
        assert_eq!(split_strings("\"a\"b"), None);
        assert_eq!(split_strings("a b;  c").unwrap(), ["a b", "c"]);
    }

    #[test]
    fn escapes_round_trip() {
        assert_eq!(escape("a\n\"b\\"), "a\\n\\\"b\\\\");
        assert_eq!(unescape("a\\n\\\"b\\\\").unwrap(), "a\n\"b\\");
        assert_eq!(unescape("a\\"), None);
    }
}
