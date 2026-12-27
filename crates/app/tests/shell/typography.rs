//! What people read has the characters of print: ’ and not ', … and not three dots, × and not x.

use std::path::Path;

/// The texts in quotes of Rust code that people may read, with their lines: without comments, logs and tests.
fn texts(code: &str) -> Vec<(usize, String)> {
    let code = code.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
    let mut found = Vec::new();
    // A text can go on over several lines.
    let mut open: Option<(usize, String)> = None;
    for (index, line) in code.lines().enumerate() {
        let is_for_people =
            !["tracing::", "expect(", "panic!", "assert", "#["].iter().any(|one| line.contains(one));
        let mut letters = line.chars().peekable();
        let mut before = ' ';
        while let Some(letter) = letters.next() {
            match (&mut open, letter) {
                (Some((_, text)), '\\') => text.extend(letters.next()),
                (Some(_), '"') => found.extend(open.take().filter(|_| is_for_people)),
                (Some((_, text)), _) => text.push(letter),
                (None, '/') if letters.peek() == Some(&'/') => break,
                (None, '"') if before != '\'' => open = Some((index + 1, String::new())),
                (None, _) => {}
            }
            before = letter;
        }
    }
    found
}

fn what_is_wrong(text: &str) -> Option<&'static str> {
    // A single word is a name, a key, or what somebody may type.
    if !text.contains(' ') {
        return None;
    }
    let letters: Vec<char> = text.chars().collect();
    let has = |test: fn(&[char]) -> bool| letters.windows(3).any(test);
    if has(|w| w[0].is_alphabetic() && w[1] == '\'' && w[2].is_alphabetic()) {
        Some("’ instead of '")
    } else if text.contains("...") {
        Some("… instead of three dots")
    } else if has(|w| w[0].is_ascii_digit() && w[1] == 'x' && w[2].is_ascii_digit()) || text.contains("} x {")
    {
        Some("× instead of x")
    } else {
        None
    }
}

fn look_at(folder: &Path, wrong: &mut Vec<String>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            look_at(&path, wrong);
        } else if path.extension().is_some_and(|ending| ending == "rs") && !path.ends_with("tests.rs") {
            for (line, text) in texts(&std::fs::read_to_string(&path).unwrap()) {
                if let Some(what) = what_is_wrong(&text) {
                    wrong.push(format!("{}:{line}: {what}: {text}", path.display()));
                }
            }
        }
    }
}

#[test]
fn texts_have_the_characters_of_print() {
    let mut wrong = Vec::new();
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    look_at(&here.join("src"), &mut wrong);
    look_at(&here.join("../ui/src"), &mut wrong);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_names_and_tips_of_settings_too() {
    let mut wrong = Vec::new();
    for def in rslicer_config::OptionId::all().map(|id| id.def()) {
        for text in [def.label, def.tooltip] {
            wrong.extend(what_is_wrong(text).map(|what| format!("{}: {what}: {text}", def.name)));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn it_finds_what_is_wrong() {
    let code = "// don't\nlet a = \"the printer's bed\"; // \"it's\"\nlet b = \"Open the \\\n    file...\";\nlet c = '\"'; let d = \"3x4 and\";";
    let found: Vec<_> =
        texts(code).into_iter().filter_map(|(line, text)| Some((line, what_is_wrong(&text)?))).collect();
    assert_eq!(found, [(2, "’ instead of '"), (3, "… instead of three dots"), (5, "× instead of x")]);
}
