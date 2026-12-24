//! No option silently does nothing: slicing reads it, or `rslicer_config::Unread` tells why not.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rslicer_config::OptionId;

/// What decides how a plate is printed.
const SLICING: [&str; 7] = ["print", "walls", "fill", "support", "plan", "gcode", "engine"];
/// What prepares it, and brings it to the printer.
const AROUND: [&str; 6] = ["config", "model", "presets", "formats", "device", "cli"];
/// Files of `config` that handle all options alike, or by lists of names.
const GENERAL: [&str; 7] =
    ["unread.rs", "files.rs", "legacy.rs", "normalize.rs", "option.rs", "load.rs", "validate.rs"];

#[test]
fn every_option_is_read_or_excused() {
    let slicing: HashSet<String> = SLICING.iter().flat_map(|name| words(name)).collect();
    let around: HashSet<String> = AROUND.iter().flat_map(|name| words(name)).collect();
    let is_in = |words: &HashSet<String>, id: OptionId| {
        words.contains(&format!(".{}", id.key().to_lowercase())) || words.contains(&id.key().to_uppercase())
    };
    let all: Vec<OptionId> = OptionId::all().collect();
    let silent =
        all.iter().filter(|id| id.unread().is_none() && !is_in(&slicing, **id) && !is_in(&around, **id));
    let silent: Vec<&str> = silent.map(|id| id.key()).collect();
    assert!(silent.is_empty(), "nothing reads these options: {silent:#?}");
    let excused = all.iter().filter(|id| id.unread().is_some() && is_in(&slicing, **id));
    let excused: Vec<_> = excused.map(|id| (id.key(), id.unread())).collect();
    assert!(excused.is_empty(), "these options are read after all: {excused:#?}");
}

/// The names in the code of a crate, with a dot in front of those of fields.
fn words(name: &str) -> HashSet<String> {
    let mut words = HashSet::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join(name).join("src");
    for file in files(&source) {
        let text = std::fs::read_to_string(&file).unwrap();
        // Tests may set what nothing reads.
        let text = text.split("#[cfg(test)]\nmod tests {").next().unwrap_or_default();
        let code: String =
            text.lines().map(|l| l.split("//").next().unwrap_or_default()).collect::<Vec<_>>().join("\n");
        let mut before = "";
        for word in code.split_inclusive(|c: char| !c.is_alphanumeric() && c != '_') {
            let name = word.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
            if !name.is_empty() {
                let is_field = before.trim_end().ends_with('.');
                words.insert(if is_field { format!(".{name}") } else { name.to_owned() });
            }
            if !word.trim().is_empty() {
                before = word;
            }
        }
    }
    assert!(!words.is_empty(), "no code in {}", source.display());
    words
}

fn files(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
    let counts = |path: &PathBuf| {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let is_general = folder.ends_with("config/src") && GENERAL.contains(&&*name);
        name != "tests.rs" && !is_general
    };
    let (folders, files): (Vec<_>, Vec<_>) = entries.filter(counts).partition(|path| path.is_dir());
    files.into_iter().chain(folders.iter().flat_map(|folder| self::files(folder))).collect()
}
