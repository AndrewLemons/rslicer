//! Presets that the user marked or used last, and commands that may run after slicing.

use crate::common;

use common::{Home, edits, key, preset};
use rslicer_config::Value;
use rslicer_presets::{Approvals, Favorites, Incoming, Kind, ListError, PresetKey, ScriptSource, Setup};

const FILAMENT: Kind = Kind::Filament;
const PROCESS: Kind = Kind::Process;

fn ids(keys: impl IntoIterator<Item = PresetKey>) -> Vec<String> {
    keys.into_iter().map(|key| key.id.to_string()).collect()
}

#[test]
fn favorites_and_the_latest_come_first() {
    let home = Home::new();
    let data = home.temporary.path().join("data");
    let mut favorites = Favorites::open(&data).unwrap();
    assert!(!data.exists(), "reading writes nothing");
    favorites.mark(&home.libraries, PROCESS, &key("acme/draft"), true).unwrap();
    for used in ["generic/petg", "bee/unknown", "acme/pla", "generic/petg"] {
        favorites.used(&home.libraries, FILAMENT, &key(used)).unwrap();
    }
    assert_eq!(ids(favorites.recent(FILAMENT)), ["generic/petg", "acme/pla", "bee/unknown"]);

    let favorites = Favorites::open(&data).unwrap();
    let offers = |favorites| home.libraries.offers_for(&key("acme/one").into(), None, favorites).unwrap();
    let with = offers(Some(&favorites));
    assert_eq!(ids(with.first_processes.clone()), ["acme/draft"]);
    // What does not go with the printer is not there.
    assert_eq!(ids(with.first_filaments.clone()), ["generic/petg", "acme/pla"]);
    let draft = with.processes.iter().find(|one| one.key == key("acme/draft")).unwrap();
    assert_eq!((draft.is_favorite, draft.recent), (true, None));
    let filaments = with.brands.iter().flat_map(|brand| &brand.materials).flat_map(|one| &one.filaments);
    let recent: Vec<_> = filaments.filter_map(|one| Some((one.recent?, one.key.id.to_string()))).collect();
    assert_eq!(recent, [(1, "acme/pla".to_string()), (0, "generic/petg".to_string())]);
    // The order of the whole lists is the same with marks and without.
    let order = |offers: &rslicer_presets::Offers| ids(offers.processes.iter().map(|one| one.key.clone()));
    assert_eq!(order(&with), order(&offers(None)));
}

#[test]
fn marks_follow_a_preset_to_another_id() {
    let mut home = Home::new();
    let data = home.temporary.path().join("data");
    let mine = home.own.duplicate(&mut home.libraries, FILAMENT, &key("acme/pla"), "Mine").unwrap().key;
    let mut favorites = Favorites::open(&data).unwrap();
    favorites.mark(&home.libraries, FILAMENT, &mine, true).unwrap();
    favorites.used(&home.libraries, FILAMENT, &mine).unwrap();
    let new = common::preset_id("other");
    let other = home.own.change_id(&mut home.libraries, FILAMENT, &mine, &new).unwrap().key;
    assert!(favorites.is_marked(&home.libraries, FILAMENT, &other));
    let offers = home.libraries.offers_for(&key("acme/one").into(), None, Some(&favorites)).unwrap();
    assert_eq!(offers.first_filaments, std::slice::from_ref(&other));
    favorites.used(&home.libraries, FILAMENT, &other).unwrap();
    assert_eq!(favorites.recent(FILAMENT).count(), 1);
    favorites.mark(&home.libraries, FILAMENT, &other, false).unwrap();
    assert_eq!(favorites.marked(FILAMENT).count(), 0);
}

#[test]
fn files_edited_by_hand_keep_what_is_not_ours() {
    let home = Home::new();
    let data = home.temporary.path().join("data");
    let path = data.join("favorites.toml");
    let text = "# Mine\nnote = 1\n\n[favorites]\nfilaments = [\n    # For masks.\n    \"rslicer:acme/pla\",\n    \"what?\",\n]\n";
    common::write(&data, "favorites.toml", text);
    // Two instances of the program.
    let mut one = Favorites::open(&data).unwrap();
    let mut two = one.clone();
    one.mark(&home.libraries, FILAMENT, &key("generic/petg"), true).unwrap();
    two.mark(&home.libraries, FILAMENT, &key("generic/pla"), true).unwrap();
    let new = text
        .replace("\"what?\",\n", "\"what?\",\n    \"rslicer:generic/petg\",\n    \"rslicer:generic/pla\",\n");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), new);
    assert_eq!(ids(two.marked(FILAMENT)), ["acme/pla", "generic/petg", "generic/pla"]);

    // A mistake is told, and not written over.
    std::fs::write(&path, "\n[favorites\n").unwrap();
    assert!(matches!(Favorites::open(&data), Err(ListError::Broken { line: 2, .. })));
    one.mark(&home.libraries, FILAMENT, &key("generic/petg"), false).unwrap_err();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "\n[favorites\n");
}

#[test]
fn a_yes_to_commands_is_remembered() {
    let folder = tempfile::tempdir().unwrap();
    let mut approvals = Approvals::open(folder.path()).unwrap();
    assert!(!approvals.has("ab12") && !approvals.has(""));
    approvals.add("ab12").unwrap();
    approvals.add("ab12").unwrap();
    let approvals = Approvals::open(folder.path());
    let mut approvals = approvals.unwrap();
    assert!(approvals.has("ab12") && !approvals.has("ab1"));
    let text = std::fs::read_to_string(folder.path().join("approvals.toml")).unwrap();
    assert!(text.starts_with("# Commands") && text.ends_with("\nscripts = [\n    \"ab12\",\n]\n"), "{text}");
    approvals.clear().unwrap();
    assert!(!Approvals::open(folder.path()).unwrap().has("ab12"));
    std::fs::write(folder.path().join("approvals.toml"), "scripts = \"ab12\"\n").unwrap();
    let mut approvals = Approvals::open(folder.path()).unwrap();
    assert!(!approvals.has("ab12"));
    assert!(approvals.add("cd34").is_err() && !approvals.has("cd34"));
}

#[test]
fn commands_come_from_somewhere() {
    let mut home = Home::new();
    let setup = Setup::new(key("acme/one"), key("acme/standard"), [key("acme/pla")]);
    let source = |home: &Home, setup: &Setup| home.libraries.compose(setup).unwrap().source_of_scripts();
    assert_eq!(source(&home, &setup), None);
    let text =
        "extends = \"rslicer:acme/standard\"\n[settings.output]\npost_processing_scripts = [\"/bin/x\"]\n";
    let incoming = Incoming::parse(&preset(PROCESS, "x", text), "x.toml", &home.libraries).unwrap();
    let mine = home.own.import(&mut home.libraries, &incoming).unwrap().key;
    let mut setup = Setup { process: mine.clone().into(), ..setup };
    assert_eq!(source(&home, &setup), Some(ScriptSource::Preset { key: mine, name: "x".into() }));
    let other = edits(&[("output.post_processing_scripts", Value::Strs(vec!["/bin/y".into()].into()))]);
    setup.process.edits = other.clone();
    assert_eq!(source(&home, &setup), Some(ScriptSource::Edit));
    setup.project = other;
    assert_eq!(source(&home, &setup), Some(ScriptSource::Project));
}
