//! Reads as much of a damaged or differently shaped JSON file as possible.

use std::collections::VecDeque;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// As deep as the parser goes.
const MOST_LEVELS: usize = 127;
const MOST_ENDS: usize = 64;

#[derive(Debug)]
pub struct Salvaged<T> {
    pub value: T,
    /// The fields of which something is missing.
    pub lost: Vec<String>,
}

/// Takes over every field, and every entry of lists and maps, that fits. The rest is as in the default.
pub fn salvage<T: Serialize + DeserializeOwned + Default>(text: &str) -> Salvaged<T> {
    let mut lost = Vec::new();
    let found = serde_json::from_str(text).or_else(|error| {
        lost.push(format!("what follows line {}", error.line()));
        readable_part(text, &error).ok_or(error)
    });
    let found = match found {
        Ok(found) => found,
        Err(_) => return Salvaged { value: T::default(), lost: vec!["everything".into()] },
    };
    if let Ok(value) = T::deserialize(&found) {
        return Salvaged { value, lost };
    }
    let usual = serde_json::to_value(T::default()).unwrap_or_default();
    let mut whole = usual.clone();
    let Value::Object(fields) = found else {
        return Salvaged { value: T::default(), lost: vec!["everything".into()] };
    };
    for (field, value) in fields {
        // Each is tried without the others, or the time would grow with the square of what there is.
        let mut alone = usual.clone();
        if !put::<T>(&mut alone, &mut vec![Step::Field(field.clone())], value) {
            lost.push(field.replace('_', " "));
        }
        if let (Some(value), Some(whole)) = (alone.get_mut(&field), fields_of(&mut whole)) {
            whole.insert(field, value.take());
        }
    }
    Salvaged { value: T::deserialize(&whole).unwrap_or_default(), lost }
}

#[derive(Clone, Debug)]
enum Step {
    Field(String),
    /// The end of a list.
    Next,
}

fn list(whole: &mut Value) -> Option<&mut Vec<Value>> {
    whole.as_array_mut()
}

fn fields_of(whole: &mut Value) -> Option<&mut Map<String, Value>> {
    whole.as_object_mut()
}

/// What a path leads to; `Next` in the middle of a path is the last entry of a list.
fn at<'a>(mut whole: &'a mut Value, path: &[Step]) -> Option<&'a mut Value> {
    for step in path {
        whole = match step {
            Step::Field(name) => whole.get_mut(name)?,
            Step::Next => list(whole)?.last_mut()?,
        };
    }
    Some(whole)
}

/// Puts a value at a path as far as `T` accepts it. Returns whether all of it was taken.
fn put<T: DeserializeOwned>(whole: &mut Value, path: &mut Vec<Step>, value: Value) -> bool {
    let Some((step, parent)) = path.split_last().map(|(step, parent)| (step.clone(), parent.to_vec())) else {
        return false;
    };
    let mut before = None;
    match (&step, at(whole, &parent)) {
        (Step::Field(name), Some(parent)) => {
            before = fields_of(parent).and_then(|fields| fields.insert(name.clone(), value.clone()));
        }
        (Step::Next, Some(parent)) => list(parent).into_iter().for_each(|list| list.push(value.clone())),
        (_, None) => return false,
    }
    let fits = |whole: &Value| T::deserialize(whole).is_ok();
    if fits(whole) {
        return true;
    }
    let empty = match &value {
        Value::Array(_) => Value::Array(Vec::new()),
        Value::Object(_) => Value::Object(Map::new()),
        _ => Value::Null,
    };
    if !empty.is_null()
        && let Some(place) = at(whole, path)
    {
        *place = empty;
        if fits(whole) {
            let entries: Vec<(Step, Value)> = match value {
                Value::Array(entries) => entries.into_iter().map(|entry| (Step::Next, entry)).collect(),
                Value::Object(entries) => {
                    entries.into_iter().map(|(name, entry)| (Step::Field(name), entry)).collect()
                }
                _ => Vec::new(),
            };
            let (mut kept, mut kept_fields) = (Vec::new(), Map::new());
            for (step, entry) in entries {
                path.push(step);
                put::<T>(whole, path, entry);
                path.pop();
                // The next one is tried in an empty place again.
                match at(whole, path) {
                    Some(Value::Array(list)) => kept.append(list),
                    Some(Value::Object(fields)) => kept_fields.append(fields),
                    _ => {}
                }
            }
            match at(whole, path) {
                Some(Value::Array(list)) => *list = kept,
                Some(Value::Object(fields)) => *fields = kept_fields,
                _ => {}
            }
            return false;
        }
    }
    // Nothing of it can be used.
    match (step, at(whole, &parent)) {
        (Step::Field(name), Some(parent)) => {
            fields_of(parent).into_iter().for_each(|fields| match before.take() {
                Some(before) => _ = fields.insert(name.clone(), before),
                None => _ = fields.remove(&name),
            });
        }
        (Step::Next, Some(parent)) => list(parent).into_iter().for_each(|list| _ = list.pop()),
        _ => {}
    }
    false
}

/// The entries before a syntax error, such as where a file was cut off.
fn readable_part(text: &str, error: &serde_json::Error) -> Option<Value> {
    let line = text.split_inclusive('\n').take(error.line().saturating_sub(1)).map(str::len).sum::<usize>();
    let end = (line + error.column()).min(text.len());
    let (mut open, mut in_text, mut is_escaped) = (Vec::new(), false, false);
    // Where the file could end, and what would have to follow. Only the last ones: what is broken long before the error is
    // not worth trying a large file again and again.
    let mut ends: VecDeque<(usize, Vec<u8>)> = VecDeque::new();
    for (i, byte) in text.bytes().enumerate().take(end) {
        if open.len() > MOST_LEVELS {
            break;
        }
        if ends.len() > MOST_ENDS {
            ends.pop_front();
        }
        match byte {
            _ if is_escaped => is_escaped = false,
            b'\\' if in_text => is_escaped = true,
            b'"' => {
                in_text = !in_text;
                if !in_text {
                    ends.push_back((i + 1, open.clone()));
                }
            }
            _ if in_text => {}
            b'{' | b'[' => {
                open.push(if byte == b'{' { b'}' } else { b']' });
                ends.push_back((i + 1, open.clone()));
            }
            b'}' | b']' => {
                open.pop();
                ends.push_back((i + 1, open.clone()));
            }
            b',' => ends.push_back((i, open.clone())),
            _ => {}
        }
    }
    ends.iter().rev().find_map(|(end, open)| {
        let closed: Vec<u8> = text.bytes().take(*end).chain(open.iter().rev().copied()).collect();
        serde_json::from_slice(&closed).ok()
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    use super::*;

    #[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
    #[serde(default)]
    struct Place {
        x: f32,
        label: String,
    }

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    #[serde(default)]
    struct Settings {
        scale: f32,
        places: Vec<Place>,
        keys: BTreeMap<String, String>,
        window: Option<Place>,
    }

    impl Default for Settings {
        fn default() -> Self {
            Self { scale: 1.5, places: Vec::new(), keys: BTreeMap::new(), window: None }
        }
    }

    fn read(text: &str) -> (Settings, Vec<String>) {
        let Salvaged { value, lost } = salvage(text);
        (value, lost)
    }

    #[test]
    fn keeps_each_entry_that_fits() {
        let (read, lost) = read(
            r#"{"scale": "big", "places": [{"x": 1}, 7, {"x": "wrong", "label": "b"}, {"x": 3}],
                "keys": {"a": "1", "b": 2}, "window": {"x": 4, "label": []}, "other": 1}"#,
        );
        let place = |x: f32, label: &str| Place { x, label: label.into() };
        assert_eq!(read.scale, 1.5);
        assert_eq!(read.places, [place(1.0, ""), place(0.0, "b"), place(3.0, "")]);
        assert_eq!(read.keys, BTreeMap::from([("a".into(), "1".into())]));
        assert_eq!(read.window, Some(place(4.0, "")));
        assert_eq!(lost, ["scale", "places", "keys", "window"]);
    }

    #[test]
    fn takes_no_longer_than_it_has_to() {
        let start = std::time::Instant::now();
        let entries: Vec<_> = (0..20_000).map(|i| format!(r#"{{"x": {i}}}, 7"#)).collect();
        let (many, _) = read(&format!(r#"{{"places": [{}]}}"#, entries.join(",")));
        assert_eq!((many.places.len(), many.places[19_999].x), (20_000, 19_999.0));
        let entries: Vec<_> = (0..20_000).map(|i| format!(r#""{i}": "a", "b{i}": 1"#)).collect();
        let (many, _) = read(&format!(r#"{{"keys": {{{}}}}}"#, entries.join(",")));
        assert_eq!(many.keys.len(), 20_000);
        read(&"[".repeat(200_000));
        read(&format!(r#"{{"places": [{}x"#, "nul, \"\",".repeat(50_000)));
        assert!(start.elapsed() < std::time::Duration::from_secs(3), "{:?}", start.elapsed());
    }

    #[test]
    fn keeps_what_comes_before_a_syntax_error() {
        let whole = r#"{"scale": 2.0, "keys": {"a": "1,}", "b": "2"}, "places": [{"x": 1}, {"x": 2}]}"#;
        assert_eq!(read(whole).1, Vec::<String>::new());
        let after = |text: &str| whole.find(text).unwrap() + text.len();
        for end in 0..whole.len() {
            let count = |ends: [usize; 2]| ends.iter().filter(|e| end >= **e).count();
            let (part, lost) = read(&whole[..end]);
            assert_eq!(lost.len(), 1, "{end}");
            assert_eq!(part.scale, if end >= after("2.0,") { 2.0 } else { 1.5 }, "{end}");
            assert_eq!(part.keys.len(), count([after("1,}\""), after("\"2\"")]), "{end}");
            assert_eq!(part.places.len(), count([after("[{"), after("}, {")]), "{end}");
        }
        let (part, _) = read("{\"scale\": 2.0,\n \"keys\": {\"a\": \"1\", b: 3}, \"places\": []}");
        assert_eq!((part.scale, part.keys.len()), (2.0, 1));
        assert_eq!(read("not json").1, ["everything"]);
        assert_eq!(read("[1, 2]").1, ["everything"]);
    }
}
