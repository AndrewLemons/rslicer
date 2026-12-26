//! No option silently does nothing: slicing reads it, or `rslicer_config::Unread` tells why not.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rslicer_config::OptionId;

/// What decides how a plate is printed.
const SLICING: [&str; 7] = ["print", "walls", "fill", "support", "plan", "gcode", "engine"];
/// What prepares it, and brings it to the printer.
const AROUND: [&str; 6] = ["config", "model", "presets", "formats", "device", "cli"];
/// Files of `config` that handle all options alike, or by lists of names.
const GENERAL: [&str; 6] = ["files.rs", "legacy.rs", "normalize.rs", "option.rs", "load.rs", "validate.rs"];

#[test]
fn every_option_is_read_or_excused() {
    let slicing: Vec<_> = SLICING.iter().map(|name| words(name)).collect();
    let around: Vec<_> = AROUND.iter().map(|name| words(name)).collect();
    let constant = |id: OptionId| id.path().to_uppercase().replace('.', "_");
    // Code may name a group in one place and its settings in another.
    let may_read = |words: &HashSet<String>, id: OptionId| {
        let (groups, name) = id.path().rsplit_once('.').expect("every option is in a group");
        let names = |group: &str| {
            let typed: String = group.split('_').map(capitalized).collect();
            words.contains(group) || words.contains(&format!(".{group}")) || words.contains(&typed)
        };
        words.contains(&constant(id)) || words.contains(&format!(".{name}")) && groups.split('.').all(names)
    };
    let does_read = |words: &HashSet<String>, id: OptionId| {
        let (start, _) = id.path().rmatch_indices('.').nth(1).unwrap_or((0, ""));
        let field = id.path()[start..].trim_start_matches('.');
        words.contains(&constant(id)) || id.def().overrides.is_none() && words.contains(field)
    };
    let all: Vec<OptionId> = OptionId::all().collect();
    let crates = slicing.iter().chain(&around);
    let silent =
        all.iter().filter(|id| id.unread().is_none() && !crates.clone().any(|words| may_read(words, **id)));
    let silent: Vec<&str> = silent.map(|id| id.path()).collect();
    assert!(silent.is_empty(), "nothing reads these options: {silent:#?}");
    let excused =
        all.iter().filter(|id| id.unread().is_some() && slicing.iter().any(|words| does_read(words, **id)));
    let excused: Vec<_> = excused.map(|id| (id.path(), id.unread())).collect();
    assert!(excused.is_empty(), "these options are read after all: {excused:#?}");
}

fn capitalized(word: &str) -> String {
    let (first, rest) = word.split_at(1);
    first.to_uppercase() + rest
}

/// The names in the code of a crate, with a dot in front of those of fields, and fields with what they are taken from.
fn words(name: &str) -> HashSet<String> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join(name).join("src");
    let words: HashSet<_> = files(&source).iter().flat_map(|file| words_of(file)).collect();
    assert!(!words.is_empty(), "no code in {}", source.display());
    words
}

fn words_of(file: &Path) -> HashSet<String> {
    let mut words = HashSet::new();
    let text = std::fs::read_to_string(file).unwrap();
    // Tests may set what nothing reads.
    let text = text.split("#[cfg(test)]\nmod tests {").next().unwrap_or_default();
    let lines = text.lines().map(|l| l.split("//").next().unwrap_or_default());
    let code = lines.collect::<Vec<_>>().join("\n").replace("r#", "");
    let mut before = "";
    for word in code.split_inclusive(|c: char| !c.is_alphanumeric() && c != '_') {
        let name = word.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
        if !name.is_empty() {
            let is_field = before.trim_end().ends_with('.');
            words.insert(if is_field { format!(".{name}") } else { name.to_owned() });
            if before.ends_with('.') {
                words.insert(format!("{before}{name}"));
            }
        }
        if !word.trim().is_empty() {
            before = word;
        }
    }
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
