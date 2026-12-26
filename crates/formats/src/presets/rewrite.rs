//! Changing what preset files call themselves and others, in their text.
//!
//! Presets move to another library when they travel with a project. The rest of their files stays as it is, also what this
//! version does not know: files of newer versions can be used too.

use rslicer_presets::{Kind, LibraryId, PresetFile, PresetId, Reference};
use toml_edit::{DocumentMut, Item, TableLike, Value};

/// How to rename.
pub(super) struct Names<'a> {
    pub id: &'a dyn Fn(&PresetId) -> PresetId,
    pub reference: &'a dyn Fn(Kind, &Reference) -> Reference,
}

/// Renames a preset and what it refers to. With `forget`, it also loses what has no meaning in a project: pictures and models,
/// which do not travel with it, and which preset it stands in for in lists.
///
/// `None` if the text is not TOML.
pub(super) fn rename(text: &str, kind: Kind, names: &Names, forget: bool) -> Option<String> {
    let mut document: DocumentMut = text.parse().ok()?;
    let root = document.as_table_mut();
    if forget {
        root.remove("replaces");
    }
    let refer = |kind| move |text: &str| Some((names.reference)(kind, &text.parse().ok()?).to_string());
    let rename_id = |text: &str| Some((names.id)(&text.parse().ok()?).to_string());
    change(root.get_mut("id"), &rename_id);
    change(root.get_mut("formerly"), &rename_id);
    change(root.get_mut("extends"), &refer(kind));
    change(root.get_mut("replaces"), &refer(kind));
    let section = |section: &mut dyn TableLike| {
        if forget {
            section.remove("image");
            section.remove("bed");
            section.remove("hotend_model");
        }
        if let Some(default) = section.get_mut("default").and_then(Item::as_table_like_mut) {
            change(default.get_mut("process"), &refer(Kind::Process));
            change(default.get_mut("filaments"), &refer(Kind::Filament));
        }
        change(section.get_mut("starter_filaments"), &refer(Kind::Filament));
        change(section.get_mut("runs_gcode_of"), &refer(Kind::Printer));
    };
    if let Some(printer) = root.get_mut("printer").and_then(Item::as_table_like_mut) {
        section(printer);
    }
    for name in ["for", "when"] {
        each_table(root.get_mut(name), &mut |table| {
            // The fact of this name is a reference, and what differs is a table.
            match table.get_mut("printer") {
                Some(item) if item.is_table_like() => section(item.as_table_like_mut().expect("it is one")),
                item => change(item, &refer(Kind::Printer)),
            }
            change(table.get_mut("process"), &refer(Kind::Process));
        });
    }
    Some(document.to_string())
}

/// Changes a text, or each in a list. What `new` returns nothing for stays.
fn change(item: Option<&mut Item>, new: &dyn Fn(&str) -> Option<String>) {
    let one = |value: &mut Value| {
        let Some(new) = value.as_str().and_then(new).filter(|new| Some(&**new) != value.as_str()) else {
            return;
        };
        let mut new = Value::from(new);
        *new.decor_mut() = value.decor().clone();
        *value = new;
    };
    match item.and_then(Item::as_value_mut) {
        Some(Value::Array(list)) => list.iter_mut().for_each(one),
        Some(value) => one(value),
        None => {}
    }
}

fn each_table(item: Option<&mut Item>, each: &mut dyn FnMut(&mut dyn TableLike)) {
    match item {
        Some(Item::Table(table)) => each(table),
        Some(Item::ArrayOfTables(tables)) => tables.iter_mut().for_each(|table| each(table)),
        Some(Item::Value(Value::InlineTable(table))) => each(table),
        Some(Item::Value(Value::Array(list))) => {
            list.iter_mut().filter_map(Value::as_inline_table_mut).for_each(|table| each(table));
        }
        _ => {}
    }
}

/// A text that two presets have in common if they mean the same: without comments, order and what [`rename`] forgets, and
/// with the library in every reference.
pub(super) fn meaning(text: &str, kind: Kind, home: &LibraryId) -> String {
    let qualify = |_: Kind, one: &Reference| Reference::from(one.within(home));
    let names = Names { id: &PresetId::clone, reference: &qualify };
    let plain = || {
        let text = rename(text, kind, &names, true)?;
        let file = PresetFile::parse(text, "").ok()?;
        // Nobody knows what the rest means.
        file.preset().problems.is_empty().then(|| file.preset().to_toml().ok())?
    };
    plain().unwrap_or_else(|| text.replace("\r\n", "\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"# Mine
schema = 1
kind = "printer"
id = "a/one"        # keep
name = "One"
formerly = ["a/old"]
extends = 'a/base'
replaces = "a/other"

[printer]
image = "assets/a.png"
default = { process = "other:x", filaments = ["f", "rslicer:g"] }
runs_gcode_of = ["a/two"]

[[when]]
nozzle = 0.2
[when.printer]
default = { process = "p" }

[[when]]
printer = ["a/base", "zzz:q"]
process = "p"
new_fact = "a/base"
"#;

    #[test]
    fn everything_but_names_stays() {
        let id = |id: &PresetId| format!("lib/{id}").parse().unwrap();
        let reference = |_: Kind, one: &Reference| match &one.library {
            Some(_) => one.clone(),
            None => format!("lib/{}", one.id).parse().unwrap(),
        };
        let names = Names { id: &id, reference: &reference };
        let new = rename(FILE, Kind::Printer, &names, false).unwrap();
        let expected = FILE
            .replace("\"a/one\" ", "\"lib/a/one\" ")
            .replace("\"a/old\"", "\"lib/a/old\"")
            .replace("'a/base'", "\"lib/a/base\"")
            .replace("\"a/other\"", "\"lib/a/other\"")
            .replace("[\"f\"", "[\"lib/f\"")
            .replace("\"a/two\"", "\"lib/a/two\"")
            .replace("process = \"p\"", "process = \"lib/p\"")
            .replace("[\"a/base\"", "[\"lib/a/base\"");
        assert_eq!(new, expected);
        let short = rename(FILE, Kind::Printer, &names, true).unwrap();
        assert!(!short.contains("image") && !short.contains("replaces"), "{short}");
    }

    #[test]
    fn comments_and_pictures_do_not_change_the_meaning() {
        let home = "lib".parse().unwrap();
        let known = FILE.replace("new_fact = \"a/base\"\n", "");
        let meaning = |text: &str| meaning(text, Kind::Printer, &home);
        let other =
            known.replace("# Mine\n", "").replace("a.png", "b.png").replace("'a/base'", "'lib:a/base'");
        assert_eq!(meaning(&known), meaning(&other));
        assert_ne!(meaning(&known), meaning(&known.replace("0.2", "0.4")));
        // What this version does not know can make a difference.
        assert_ne!(meaning(FILE), meaning(&FILE.replace("new_fact = \"a/base\"", "new_fact = 1")));
    }
}
