//! Where the value of a setting comes from, in words.

use std::path::Path;

use rslicer_config::OptionId;
use rslicer_presets::{
    Conditions, Kind, Layer, Libraries, LibraryId, OwnLibrary, PresetKey, Reference, Scope as Table, Source,
};

use super::catalogue::{self, Scope, Variant};
use super::resolved::{Resolved, is_foreign, name_of};

/// One of the places that say what a setting is.
#[derive(Clone, Debug, PartialEq)]
pub struct Origin {
    /// The name of a preset, or what else it is.
    pub what: String,
    /// When the preset says so: `for 0.2 mm nozzles`. Empty if it always does.
    pub when: String,
    /// As text of a file.
    pub value: String,
    pub file: Option<FileOrigin>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileOrigin {
    pub kind: Kind,
    pub key: PresetKey,
    /// The library it belongs to, for people.
    pub library: String,
    /// Below the folder of the library.
    pub file: String,
    pub line: u32,
}

/// All that say something about a setting for the nozzle with the number `tool`; what counts is first. The rest was replaced.
pub fn origins(presets: &Resolved, id: OptionId, scope: Scope, slot: usize, tool: usize) -> Vec<Origin> {
    let Some(composition) = &presets.composition else { return Vec::new() };
    let Some(part) = presets.part(scope, slot) else { return Vec::new() };
    let Some(trace) = composition.trace(id, presets.index(id, scope, slot, tool)) else { return Vec::new() };
    let libraries = &presets.libraries;
    let origin = |layer: &Layer| {
        let value = catalogue::read(id.def(), &layer.value, Variant::default());
        let said =
            |what: &str| Origin { what: what.into(), when: String::new(), value: value.clone(), file: None };
        match &layer.source {
            Source::Default => said("Without any preset"),
            Source::Edit => said("Your change"),
            Source::Project => said("This project"),
            Source::Computed => said("Follows from other settings"),
            Source::Preset(origin) => {
                let kind = scope.kind();
                let when = match origin.scope {
                    None => "from what is installed".into(),
                    Some(Table::Always) => String::new(),
                    Some(Table::When(index)) => {
                        let preset = part.chain.presets().find(|(key, _)| *key == origin.preset);
                        let table = preset.and_then(|(_, preset)| preset.when.get(index));
                        table
                            .map(|table| in_words(&table.conditions, libraries, &origin.preset.library))
                            .unwrap_or_default()
                    }
                };
                Origin {
                    what: name_of(libraries, kind, origin.preset),
                    when,
                    value,
                    file: Some(FileOrigin {
                        kind,
                        key: origin.preset.clone(),
                        library: library_name(libraries, origin.preset),
                        file: below(libraries, origin.preset, origin.file),
                        line: origin.line,
                    }),
                }
            }
        }
    };
    trace.layers.iter().rev().map(origin).collect()
}

/// The place of a file in its library, which is shorter than the one on the disk.
fn below(libraries: &Libraries, key: &PresetKey, file: &str) -> String {
    let library = libraries.get(&key.library);
    let folder = library.and_then(|library| library.folder());
    let short = folder.and_then(|folder| Path::new(file).strip_prefix(folder).ok());
    short.map_or_else(|| file.to_owned(), |short| short.display().to_string())
}

pub fn library_name(libraries: &Libraries, key: &PresetKey) -> String {
    if key.library == OwnLibrary::id() {
        return "Your presets".into();
    }
    if is_foreign(key) {
        return "Came with this project".into();
    }
    if key.library.as_str() == LibraryId::OFFICIAL {
        return "Comes with rslicer".into();
    }
    libraries
        .get(&key.library)
        .map_or_else(|| key.library.to_string(), |library| library.manifest().name.clone())
}

/// `for 0.2 mm nozzles with high flow`. Empty if there is no condition.
pub fn in_words(conditions: &Conditions, libraries: &Libraries, home: &LibraryId) -> String {
    let words = |list: &[String]| either(&list.iter().map(|word| plain(word)).collect::<Vec<_>>());
    let names = |kind, list: &[Reference]| {
        either(&list.iter().map(|one| name_of(libraries, kind, &one.within(home))).collect::<Vec<_>>())
    };
    let mut parts = Vec::new();
    if !conditions.printer.is_empty() {
        parts.push(format!("the {}", names(Kind::Printer, &conditions.printer)));
    }
    if !conditions.tags.is_empty() {
        parts.push(format!("printers of the kind {}", words(&conditions.tags)));
    }
    if !conditions.nozzle.is_empty() {
        let sizes: Vec<String> = conditions.nozzle.iter().map(ToString::to_string).collect();
        parts.push(format!("{} mm nozzles", either(&sizes)));
    }
    if !conditions.nozzle_flow.is_empty() {
        parts.push(format!("{} flow", words(&conditions.nozzle_flow)));
    }
    if !conditions.nozzle_material.is_empty() {
        parts.push(format!("nozzles of {}", words(&conditions.nozzle_material)));
    }
    if !conditions.extruder.is_empty() {
        parts.push(format!("{} extruders", words(&conditions.extruder)));
    }
    if !conditions.tool.is_empty() {
        let tools: Vec<String> = conditions.tool.iter().map(ToString::to_string).collect();
        parts.push(format!("nozzle {}", either(&tools)));
    }
    if !conditions.mode.is_empty() {
        parts.push(format!("the {} mode", words(&conditions.mode)));
    }
    if !conditions.process.is_empty() {
        parts.push(format!("the quality {}", names(Kind::Process, &conditions.process)));
    }
    parts.extend(conditions.not_understood.iter().map(|fact| format!("“{fact}”, which is not known here")));
    match parts.as_slice() {
        [] => String::new(),
        parts => format!("for {}", parts.join(", ")),
    }
}

fn plain(word: &str) -> String {
    word.replace('_', " ")
}

fn either(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} or {last}", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::project::tests::{key, libraries};

    #[test]
    fn conditions_read_as_a_sentence() {
        let libraries = libraries();
        let home = LibraryId::OFFICIAL.parse().unwrap();
        let conditions = Conditions {
            printer: vec![key("rslicer:bambu/p1s").into()],
            nozzle: vec![0.2, 0.4, 0.6],
            nozzle_material: vec!["hardened_steel".into()],
            ..Conditions::default()
        };
        assert_eq!(
            in_words(&conditions, &libraries, &home),
            "for the P1S, 0.2, 0.4 or 0.6 mm nozzles, nozzles of hardened steel"
        );
        assert_eq!(in_words(&Conditions::default(), &libraries, &home), "");
    }
}
