//! The user's own library. The cases of `rslicer-orca`'s catalog tests about saving, undo and renaming live on here.

use crate::common;

use std::fs;

use common::{Home, edits, files, id, key, preset, preset_id, write};
use rslicer_config::Value;
use rslicer_presets::{
    Conditions, CopyAs, Dependents, Export, Facts, ImportError, Incoming, Kind, Libraries, Need, OwnError,
    OwnLibrary, PresetFile, SaveError, export,
};

const FILAMENT: Kind = Kind::Filament;
const PROCESS: Kind = Kind::Process;
const PRINTER: Kind = Kind::Printer;

fn save(
    home: &mut Home,
    source: &str,
    name: &str,
    copy: CopyAs,
    list: &[(&str, Value)],
) -> rslicer_presets::Saved {
    let facts = home.facts("acme/one");
    home.own.save_as(&mut home.libraries, FILAMENT, &key(source), name, copy, &edits(list), &[facts]).unwrap()
}

#[test]
fn nothing_is_written_before_something_is_saved() {
    let mut home = Home::new();
    assert!(!home.folder().exists());
    save(&mut home, "acme/pla", "My PLA", CopyAs::Linked, &[("material.price", vec![12.0].into())]);
    let manifest = home.text("library.toml");
    assert_eq!(manifest, "schema = 1\nid = \"my\"\nname = \"My presets\"\n");
    assert_eq!(
        home.text("filaments/my-pla.toml"),
        "schema = 1\nkind = \"filament\"\nid = \"my-pla\"\nname = \"My PLA\"\nextends = \"rslicer:acme/pla\"\n\n\
         [settings.material]\nprice = 12\n"
    );
    let before = files(&home.folder());
    home.reopen();
    assert_eq!(files(&home.folder()), before);
    let facts = home.facts("acme/one");
    assert_eq!(home.value(FILAMENT, "my:my-pla", &facts, "material.price").as_deref(), Some("12"));
    assert_eq!(home.value(FILAMENT, "my:my-pla", &facts, "flow.max_volumetric_speed").as_deref(), Some("20"));
}

#[test]
fn a_folder_with_presets_needs_no_manifest() {
    let mut home = Home::new();
    write(&home.folder(), "filaments/x.toml", &preset(FILAMENT, "x", ""));
    home.reopen();
    assert!(home.libraries.find(FILAMENT, &key("my:x")).is_some());
    write(&home.folder(), "library.toml", "schema = 1\nid = \"other\"\nname = \"x\"\n");
    let error = OwnLibrary::open(home.folder(), &mut Libraries::new()).unwrap_err();
    assert!(matches!(error, OwnError::OtherLibrary { found, .. } if found.as_str() == "other"));
}

#[test]
fn saving_changes_only_what_it_is_about() {
    let mut home = Home::new();
    let text = "# Mine.\nschema = 1\nkind = \"filament\"\nid = \"x\"\nname = \"X\"\nextends = \"rslicer:acme/pla\"\n\n\
                [settings.temperature]\nnozzle = 220 # hot\n\n[[when]]\nnozzle = 0.2 # slow\n\
                [when.settings.flow]\nmax_volumetric_speed = 4\n";
    write(&home.folder(), "filaments/x.toml", text);
    home.reopen();
    let x = key("my:x");
    let one = home.facts("acme/one");
    let mut put = |facts: &Facts, list: &[(&str, Value)]| {
        home.own.save(&mut home.libraries, FILAMENT, &x, &edits(list), std::slice::from_ref(facts)).unwrap();
        fs::read_to_string(home.own.folder().join("filaments/x.toml")).unwrap()
    };
    assert_eq!(put(&one, &[("temperature.nozzle", vec![225].into())]), text.replace("220", "225"));
    // What the preset says about a nozzle is changed there and nowhere else.
    let small = one.clone().with_nozzle(0.2);
    let slow = [("flow.max_volumetric_speed", vec![5.0].into())];
    assert_eq!(put(&small, &slow), text.replace("220", "225").replace("= 4", "= 5"));
    // The value of the parent need not be stated.
    let text = put(&one, &[("temperature.nozzle", vec![210].into())]);
    assert!(!text.contains("210") && !text.contains("225"), "{text}");
    let text = put(&one, &[("flow.max_volumetric_speed", vec![9.0].into())]);
    assert!(text.contains("= 5") && text.contains("= 9") && text.contains("# slow"), "{text}");
}

/// Changes have a slot for each tool in use, files say what differs.
#[test]
fn lists_are_changed_slot_by_slot() {
    let mut home = Home::new();
    save(&mut home, "acme/pla", "X", CopyAs::Linked, &[]);
    let x = key("my:x");
    let two = home.facts("acme/two");
    let tools = [two.clone().with_tool(1), two.clone().with_tool(2).with_nozzle(0.6)];
    let mut put = |edit: Value| {
        let change = edits(&[("temperature.nozzle", edit)]);
        home.own.save(&mut home.libraries, FILAMENT, &x, &change, &tools).unwrap();
        let chain = home.libraries.chain(FILAMENT, &x).unwrap();
        let values = tools.iter().map(|facts| chain.resolve(facts).text(id("temperature.nozzle")).unwrap());
        let text = fs::read_to_string(home.own.folder().join("filaments/x.toml")).unwrap();
        (values.collect::<Vec<_>>().join(","), text)
    };
    // The other tool keeps what its parent says.
    let (values, text) = put(Value::Ints([None, Some(230)].into()));
    assert_eq!(values, "215,230");
    assert!(text.ends_with("[[when]]\nnozzle = 0.6\n[when.settings.temperature]\nnozzle = 230\n"), "{text}");
    assert_eq!(put(vec![220, 225].into()).0, "220,225");
    let (values, _) = put(vec![218].into());
    assert_eq!(values, "218,218");
    assert_eq!(put(vec![215].into()).0, "215,215");

    let same = [tools[0].clone(), tools[0].clone()];
    let change = edits(&[("temperature.nozzle", vec![1, 2].into())]);
    let error = home.own.save(&mut home.libraries, FILAMENT, &x, &change, &same).unwrap_err();
    assert!(matches!(error, OwnError::Save(SaveError::Alike(_))), "{error}");
}

#[test]
fn printers_have_limits_for_two_modes() {
    let mut home = Home::new();
    let garage = home.own.duplicate(&mut home.libraries, PRINTER, &key("acme/one"), "Garage").unwrap().key;
    let facts = home.facts("my:garage");
    let change = edits(&[("limits.max_speed.x", vec![600.0, 200.0].into())]);
    home.own.save(&mut home.libraries, PRINTER, &garage, &change, std::slice::from_ref(&facts)).unwrap();
    let text = home.text("printers/garage.toml");
    let when = "[settings.limits.max_speed]\nx = 600\n\n[[when]]\nmode = \"quiet\"\n[when.settings.limits.max_speed]\nx = 200\n";
    assert!(text.ends_with(when), "{text}");
}

#[test]
fn libraries_are_read_only() {
    let mut home = Home::new();
    let facts = Facts::default();
    let change = edits(&[("temperature.nozzle", vec![300].into())]);
    let error = home
        .own
        .save(&mut home.libraries, FILAMENT, &key("acme/pla"), &change, std::slice::from_ref(&facts))
        .unwrap_err();
    assert!(matches!(error, OwnError::ReadOnly(_)));
    let error = home.own.rename(&mut home.libraries, FILAMENT, &key("acme/pla"), "x").unwrap_err();
    assert!(matches!(error, OwnError::ReadOnly(_)));
    assert!(!home.own.can_save(&home.libraries, FILAMENT, &key("acme/pla")));
}

#[test]
fn copies_of_own_presets_are_like_the_original() {
    let mut home = Home::new();
    save(&mut home, "acme/pla", "First", CopyAs::Linked, &[("material.price", vec![12.0].into())]);
    let path = home.folder().join("filaments/first.toml");
    let text = home.text("filaments/first.toml").replace("price", "# note\nprice");
    fs::write(path, &text).unwrap();
    let copy = home.own.duplicate(&mut home.libraries, FILAMENT, &key("my:first"), "Second").unwrap();
    assert_eq!(copy.key, key("my:second"));
    assert_eq!(
        home.text("filaments/second.toml"),
        text.replace("first", "second").replace("First", "Second")
    );
}

#[test]
fn a_standalone_copy_says_the_same() {
    let mut home = Home::new();
    let all = save(&mut home, "acme/pla", "All", CopyAs::Standalone, &[]).key.to_string();
    let small = home.facts("acme/one").with_nozzle(0.2);
    for facts in [home.facts("acme/one"), small.clone(), home.facts("acme/two"), home.facts("bee/delta")] {
        assert_eq!(
            home.resolve(FILAMENT, &all, &facts),
            home.resolve(FILAMENT, "acme/pla", &facts),
            "{facts:?}"
        );
    }
    let file = home.text("filaments/all.toml");
    assert!(file.contains("[for]\nprinter = \"rslicer:acme/base\"") && !file.contains("extends"), "{file}");

    let facts = small.clone();
    let only = home.own.save_as(
        &mut home.libraries,
        FILAMENT,
        &key("acme/pla"),
        "Only",
        CopyAs::StandaloneFor(&facts),
        &edits(&[]),
        &[],
    );
    let only = only.unwrap().key.to_string();
    assert_eq!(home.resolve(FILAMENT, &only, &small), home.resolve(FILAMENT, "acme/pla", &small));
    assert!(!home.text("filaments/only.toml").contains("when"));
}

#[test]
fn names_are_taken_in_any_case() {
    let mut home = Home::new();
    save(&mut home, "acme/pla", "Grün", CopyAs::Linked, &[]);
    assert!(home.has("filaments/gruen.toml"));
    let mut copy = |name: &str| home.own.duplicate(&mut home.libraries, FILAMENT, &key("acme/pla"), name);
    let error = copy(" GRÜN ").unwrap_err();
    assert!(matches!(error, OwnError::NameTaken { id, .. } if id == preset_id("gruen")));
    assert!(matches!(copy("  \n"), Err(OwnError::EmptyName)));
    // Another name with the same id.
    assert_eq!(copy("gruen").unwrap().key, key("my:gruen-2"));
    assert_eq!(copy("打印机").unwrap().key, key("my:filament"));
}

#[test]
fn files_that_cannot_be_read_stay() {
    let mut home = Home::new();
    let newer = "schema = 1\nkind = \"filament\"\nid = \"newer\"\nname = \"Newer\"\nfuture = 1\n[settings.temperature]\nnozzle = 200\n";
    write(&home.folder(), "filaments/damaged.toml", "schema = 1\nkind = \"fila");
    write(&home.folder(), "filaments/newer.toml", newer);
    home.reopen();
    assert_eq!(home.libraries.get(&OwnLibrary::id()).unwrap().problems().len(), 1);
    let saved = save(&mut home, "acme/pla", "Damaged", CopyAs::Linked, &[]);
    assert_eq!(saved.key, key("my:damaged-2"), "the file of that name stays");
    assert!(saved.backups.is_empty());
    assert_eq!(home.text("filaments/damaged.toml"), "schema = 1\nkind = \"fila");

    // One with more in it than we know is copied first, and keeps it.
    let change = edits(&[("temperature.nozzle", vec![210].into())]);
    let saved = home.own.save(&mut home.libraries, FILAMENT, &key("my:newer"), &change, &[]).unwrap();
    assert_eq!(fs::read_to_string(&saved.backups[0]).unwrap(), newer);
    assert_eq!(home.text("filaments/newer.toml"), newer.replace("200", "210"));
    home.reopen();
    assert_eq!(home.libraries.get(&OwnLibrary::id()).unwrap().entries().len(), 2, "backups are no presets");
}

#[test]
fn children_follow_their_parent() {
    let mut home = Home::new();
    save(&mut home, "generic/pla", "Root", CopyAs::Standalone, &[]);
    let child = "schema = 1\nkind = \"filament\"\nid = \"child\"\nname = \"Child\"\nextends = \"root\" # the root\n\n\
                 [settings.material]\nprice = 30.0 # paid\n";
    write(&home.folder(), "filaments/child.toml", child);
    let facts = home.facts("acme/one");
    let change = edits(&[("material.density", vec![1.5].into()), ("material.price", vec![20.0].into())]);
    home.own
        .save(&mut home.libraries, FILAMENT, &key("my:root"), &change, std::slice::from_ref(&facts))
        .unwrap();
    let value = |home: &Home, name: &str| home.value(FILAMENT, "my:child", &facts, name).unwrap();
    assert_eq!(
        (value(&home, "material.density"), value(&home, "material.price")),
        ("1.5".into(), "30".into())
    );

    let error =
        home.own.delete(&mut home.libraries, FILAMENT, &key("my:root"), Dependents::Refuse).unwrap_err();
    assert_eq!(error.to_string(), "`Root` is used by `Child`");

    // A name is only a name.
    home.own.rename(&mut home.libraries, FILAMENT, &key("my:root"), "Our PLA").unwrap();
    assert_eq!(home.text("filaments/child.toml"), child);
    let new = preset_id("ours/pla");
    home.own.change_id(&mut home.libraries, FILAMENT, &key("my:root"), &new).unwrap();
    assert_eq!(home.text("filaments/child.toml"), child.replace("\"root\"", "\"ours/pla\""));
    assert!(
        !home.has("filaments/root.toml")
            && home.text("filaments/ours/pla.toml").contains("formerly = [\"root\"]")
    );
    assert!(home.libraries.find(FILAMENT, &key("my:root")).is_some(), "projects still find it");

    // The child takes over what it had from its parent.
    let before =
        [facts.clone(), facts.clone().with_nozzle(0.2)].map(|f| home.resolve(FILAMENT, "my:child", &f));
    home.own.delete(&mut home.libraries, FILAMENT, &key("my:ours/pla"), Dependents::Keep).unwrap();
    let after =
        [facts.clone(), facts.clone().with_nozzle(0.2)].map(|f| home.resolve(FILAMENT, "my:child", &f));
    assert_eq!(before, after);
    let text = home.text("filaments/child.toml");
    assert!(text.contains("price = 30.0 # paid") && !text.contains("extends"), "{text}");
    assert!(!home.has("filaments/ours"));
}

#[test]
fn what_was_deleted_or_saved_over_comes_back() {
    let mut home = Home::new();
    let created = save(&mut home, "acme/pla", "My PLA", CopyAs::Linked, &[]);
    let path = home.folder().join("filaments/my-pla.toml");
    let text = home.text("filaments/my-pla.toml") + "\n# A note\r\n[settings.future]\nx = 1";
    fs::write(&path, &text).unwrap();
    let mine = key("my:my-pla");
    let deleted = home.own.delete(&mut home.libraries, FILAMENT, &mine, Dependents::Refuse).unwrap();
    assert!(!path.exists() && home.libraries.find(FILAMENT, &mine).is_none());
    assert_eq!(fs::read_to_string(&deleted.backups[0]).unwrap(), text);
    let again = home.own.undo(&mut home.libraries, &deleted.change).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    assert!(home.libraries.find(FILAMENT, &mine).is_some());
    let back = home.own.undo(&mut home.libraries, &again).unwrap();
    assert!(!path.exists());
    home.own.undo(&mut home.libraries, &back).unwrap();

    let error = home.own.undo(&mut home.libraries, &created.change).unwrap_err();
    assert!(matches!(error, OwnError::Changed(_)), "it is not that version any more");
    let change = edits(&[("material.price", vec![99.0].into())]);
    let saved = home.own.save(&mut home.libraries, FILAMENT, &mine, &change, &[]).unwrap();
    let price = |home: &Home| home.value(FILAMENT, "my:my-pla", &Facts::default(), "material.price");
    assert_eq!(price(&home).as_deref(), Some("99"));
    home.own.undo(&mut home.libraries, &saved.change).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    assert_eq!(price(&home), None);
}

#[test]
fn undo_leaves_no_preset_without_its_parent() {
    let mut home = Home::new();
    let created = save(&mut home, "acme/pla", "Root", CopyAs::Linked, &[]);
    write(&home.folder(), "filaments/child.toml", &preset(FILAMENT, "child", "extends = \"root\"\n"));
    let error = home.own.undo(&mut home.libraries, &created.change).unwrap_err();
    assert_eq!(error.to_string(), "`Root` is used by `child`");
    assert!(home.has("filaments/root.toml"));

    let root = key("my:root");
    let renamed = home.own.change_id(&mut home.libraries, FILAMENT, &root, &preset_id("stem")).unwrap();
    let before = files(&home.folder());
    let again = home.own.undo(&mut home.libraries, &renamed.change).unwrap();
    assert!(home.has("filaments/root.toml") && !home.has("filaments/stem.toml"));
    home.own.undo(&mut home.libraries, &again).unwrap();
    assert_eq!(files(&home.folder()), before);
}

#[test]
fn renamed_printers_keep_their_presets() {
    let mut home = Home::new();
    write(&home.folder(), "printers/old.toml", &preset(PRINTER, "old", "extends = \"rslicer:acme/one\"\n"));
    let process = "extends = \"rslicer:acme/standard\"\n\n[for]\nprinter = [\"old\", \"rslicer:bee/delta\"] # mine\n\n\
                   [[when]]\nprinter = \"my:old\"\n[when.settings.layer]\nheight = 0.16\n";
    write(&home.folder(), "processes/fine.toml", &preset(PROCESS, "fine", process));
    home.reopen();
    // Only the case changes, which is no other file on many systems.
    home.own.rename(&mut home.libraries, PRINTER, &key("my:old"), "OLD").unwrap();
    let new = preset_id("new");
    home.own.change_id(&mut home.libraries, PRINTER, &key("my:old"), &new).unwrap();
    let text = process.replace("\"old\"", "\"new\"").replace("\"my:old\"", "\"new\"");
    assert_eq!(home.text("processes/fine.toml"), preset(PROCESS, "fine", &text));
    home.reopen();
    let facts = home.facts("my:old");
    assert!(home.libraries.offered(PROCESS, &facts).any(|found| found.key() == key("my:fine")));
    // The old id is not free: projects may still mean this printer by it.
    let other = home.own.duplicate(&mut home.libraries, PRINTER, &key("acme/one"), "Old").unwrap_err();
    assert!(matches!(other, OwnError::NameTaken { .. }));
    let other = home.own.duplicate(&mut home.libraries, PRINTER, &key("acme/one"), "old!").unwrap();
    assert_eq!(other.key, key("my:old-2"));
}

#[test]
fn presets_are_offered_for_what_the_user_says() {
    let mut home = Home::new();
    let source = key("rslicer:acme/standard");
    let mine = home.own.duplicate(&mut home.libraries, PROCESS, &source, "Mine").unwrap().key;
    let is_offered = |home: &Home, printer: &str| {
        let facts = home.facts(printer);
        home.libraries.offered(PROCESS, &facts).any(|found| found.key() == mine)
    };
    let one = Conditions { printer: vec![key("rslicer:acme/one").into()], ..Conditions::default() };
    let saved = home.own.offer_for(&mut home.libraries, PROCESS, &mine, Some(&[one])).unwrap();
    assert!(is_offered(&home, "acme/one") && !is_offered(&home, "bee/delta"));
    home.own.offer_for(&mut home.libraries, PROCESS, &mine, Some(&[])).unwrap();
    assert!(is_offered(&home, "acme/one") && is_offered(&home, "bee/delta"));
    home.own.offer_for(&mut home.libraries, PROCESS, &mine, None).unwrap();
    assert!(!home.text("processes/mine.toml").contains("[for]"));
    // Each step can be taken back.
    assert!(!saved.change.is_empty());
}

#[test]
fn deleted_printers_leave_their_presets_with_a_choice() {
    let process =
        "extends = \"rslicer:acme/standard\"\n[for]\nprinter = \"garage\"\n[settings.layer]\nheight = 0.16\n";
    let both = "extends = \"rslicer:acme/standard\"\n[for]\nprinter = [\"garage\", \"rslicer:bee/delta\"]\n\
                [[when]]\nprinter = \"garage\"\n[when.settings.layer]\nheight = 0.12\n";
    for dependents in [Dependents::Refuse, Dependents::Keep, Dependents::Delete] {
        let mut home = Home::new();
        write(
            &home.folder(),
            "printers/garage.toml",
            &preset(PRINTER, "garage", "extends = \"rslicer:acme/one\"\n"),
        );
        write(&home.folder(), "processes/fine.toml", &preset(PROCESS, "fine", process));
        write(&home.folder(), "processes/both.toml", &preset(PROCESS, "both", both));
        home.reopen();
        let garage = key("my:garage");
        let needs = home.own.dependents(&home.libraries, PRINTER, &garage).unwrap();
        assert_eq!(
            needs.iter().map(|one| (one.id.as_str(), one.needs)).collect::<Vec<_>>(),
            [("fine", Need::MadeFor)]
        );
        let before = files(&home.folder());
        let result = home.own.delete(&mut home.libraries, PRINTER, &garage, dependents);
        match dependents {
            Dependents::Refuse => {
                assert!(matches!(result, Err(OwnError::InUse { .. })));
                assert!(home.has("printers/garage.toml"));
                continue;
            }
            Dependents::Keep => {
                let fine = home.text("processes/fine.toml");
                assert!(fine.contains("[for]\nprinter = \"rslicer:acme/one\""), "{fine}");
            }
            Dependents::Delete => assert!(!home.has("processes/fine.toml")),
        }
        let both = home.text("processes/both.toml");
        assert!(both.contains("[for]\nprinter = \"rslicer:bee/delta\"") && !both.contains("when"), "{both}");
        home.own.undo(&mut home.libraries, &result.unwrap().change).unwrap();
        let after = files(&home.folder()).into_iter().filter(|(path, _)| !path.ends_with(".lock"));
        assert!(after.eq(before.into_iter().filter(|(path, _)| !path.ends_with(".lock"))));
    }
}

#[test]
fn detached_presets_keep_their_comments() {
    let mut home = Home::new();
    let text =
        preset(FILAMENT, "x", "extends = \"rslicer:acme/pla\"\n\n[settings.material]\nprice = 5.0 # cheap\n");
    write(&home.folder(), "filaments/x.toml", &text);
    home.reopen();
    let facts = home.facts("acme/two").with_nozzle(0.2);
    let before = home.resolve(FILAMENT, "my:x", &facts);
    home.own.detach(&mut home.libraries, FILAMENT, &key("my:x"), None).unwrap();
    assert_eq!(home.resolve(FILAMENT, "my:x", &facts), before);
    let text = home.text("filaments/x.toml");
    assert!(text.contains("price = 5.0 # cheap") && !text.contains("extends"), "{text}");
    assert!(home.libraries.offered(FILAMENT, &facts).any(|found| found.key() == key("my:x")));
}

#[test]
fn other_libraries_are_noted_as_needed() {
    let mut home = Home::new();
    let club = common::library(
        &home.temporary.path().join("club"),
        "club",
        &[(FILAMENT, "silk", "extends = \"rslicer:generic/pla\"\n")],
    );
    home.libraries.insert(club);
    home.own.sources.insert("club".parse().unwrap(), "https://example.org/club".into());
    save(&mut home, "club:silk", "Mine", CopyAs::Linked, &[]);
    let manifest = home.libraries.get(&OwnLibrary::id()).unwrap().manifest().clone();
    assert_eq!(manifest.dependencies.len(), 1);
    assert_eq!(
        manifest.dependencies.values().next().unwrap().source.as_deref(),
        Some("https://example.org/club")
    );
}

#[test]
fn single_files_travel() {
    let mut home = Home::new();
    write(
        &home.folder(),
        "printers/garage.toml",
        &preset(PRINTER, "garage", "extends = \"rslicer:acme/one\"\n"),
    );
    write(
        &home.folder(),
        "filaments/root.toml",
        &preset(FILAMENT, "root", "extends = \"rslicer:acme/pla\"\n[settings.material]\nprice = 7.0\n"),
    );
    let text = "extends = \"root\"\nformerly = \"y\"\n[for]\nprinter = \"garage\"\n[settings.temperature]\nnozzle = 222 # hot\n";
    write(&home.folder(), "filaments/x.toml", &preset(FILAMENT, "x", text));
    home.reopen();
    let facts = home.facts("acme/one");
    let expected = home.resolve(FILAMENT, "my:x", &facts);
    let linked = export(&home.libraries, FILAMENT, &key("my:x"), Export::Linked).unwrap();
    let alone = export(&home.libraries, FILAMENT, &key("my:x"), Export::Standalone).unwrap();
    assert!(linked.contains("extends = \"rslicer:acme/pla\"") && !linked.contains("garage"), "{linked}");
    assert!(!alone.contains("extends"), "{alone}");

    let mut other = Home::new();
    for (text, id) in [(&linked, "x"), (&alone, "x-2")] {
        let incoming = Incoming::parse(text, "x.toml", &other.libraries).unwrap();
        let saved = other.own.import(&mut other.libraries, &incoming).unwrap();
        assert_eq!(saved.key.id, preset_id(id));
        assert_eq!(other.resolve(FILAMENT, &saved.key.to_string(), &facts), expected);
        assert!(other.libraries.offered(FILAMENT, &facts).any(|found| found.key() == saved.key));
        // The same once more is no other preset.
        if id == "x" {
            assert!(other.own.import(&mut other.libraries, &incoming).unwrap().change.is_empty());
        }
    }
    let names = other.libraries.all(FILAMENT).filter(|one| one.key().library == OwnLibrary::id());
    assert_eq!(names.map(|one| one.entry().name.to_string()).collect::<Vec<_>>(), ["x", "x (2)"]);

    // A preset of a library goes with the comments of its file.
    let one = export(&home.libraries, FILAMENT, &key("acme/pla"), Export::Linked).unwrap();
    let file = PresetFile::parse(&*one, "").unwrap();
    assert_eq!(file.preset().extends.as_ref().unwrap().to_string(), "rslicer:generic/pla");
}

#[test]
fn imports_say_what_they_need() {
    let home = Home::new();
    let read = |rest: &str| Incoming::parse(&preset(FILAMENT, "x", rest), "x.toml", &home.libraries);
    let error = read("extends = \"club:silk\"").unwrap_err();
    assert!(matches!(&error, ImportError::NeedsLibrary { library, .. } if library.as_str() == "club"));
    assert_eq!(error.to_string(), "`x` needs the library `club`, which is not here: it extends `silk` in it");
    assert!(matches!(read("extends = \"rslicer:gone\""), Err(ImportError::NeedsPreset { .. })));
    assert!(matches!(read("extends = \"gone\""), Err(ImportError::NeedsUnknown { .. })));
    assert!(matches!(read("extends = \"my:gone\""), Err(ImportError::NeedsAuthor { .. })));
    // A file straight from the folder of the official library names no library.
    let near = read("extends = \"acme/pla\"\n[for]\nprinter = \"acme/one\"").unwrap();
    assert_eq!(near.preset().extends.as_ref().unwrap().to_string(), "rslicer:acme/pla");
    assert_eq!(near.preset().offered_for.as_ref().unwrap()[0].printer[0].to_string(), "rslicer:acme/one");
}

#[test]
fn imported_presets_name_no_files_and_no_connections() {
    let home = Home::new();
    let text = preset(
        PRINTER,
        "x",
        "extends = \"rslicer:acme/one\"\n[printer]\nimage = \"assets/x.png\"\nbed = { model = \"assets/x.stl\" }\n\
         hotend_model = \"assets/h.stl\"\n\
         [settings]\nprinthost_apikey = \"secret\"\n",
    );
    let incoming = Incoming::parse(&text, "x.toml", &home.libraries).unwrap();
    assert_eq!(incoming.dropped(), ["assets/x.png", "assets/x.stl", "assets/h.stl"]);
    let mut home = home;
    home.own.import(&mut home.libraries, &incoming).unwrap();
    let text = home.text("printers/x.toml");
    assert!(!text.contains("assets") && !text.contains("secret"), "{text}");
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_them() {
    use std::os::unix::fs::PermissionsExt;
    let mut home = Home::new();
    save(&mut home, "acme/pla", "X", CopyAs::Linked, &[]);
    let mode = fs::metadata(home.folder().join("filaments/x.toml")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_file_is_used_without_importing_it() {
    let mut home = Home::new();
    let text = "extends = \"rslicer:acme/pla\"\n[settings.material]\nprice = 12\n";
    let folder = home.temporary.path().join("files");
    write(&folder, "mine.toml", &preset(FILAMENT, "mine", text));
    let incoming = Incoming::read(&folder.join("mine.toml"), &home.libraries).unwrap();
    let (first, one) = incoming.to_library(1).unwrap();
    let (second, two) = incoming.to_library(2).unwrap();
    assert_eq!(
        (one.to_string(), two.to_string()),
        ("project-file-1:my/mine".into(), "project-file-2:my/mine".into())
    );
    home.libraries.insert(first);
    home.libraries.insert(second);
    let facts = home.facts("acme/one");
    for key in [&one, &two] {
        assert_eq!(home.value(FILAMENT, &key.to_string(), &facts, "material.price").as_deref(), Some("12"));
        assert_eq!(
            home.value(FILAMENT, &key.to_string(), &facts, "material.vendor").as_deref(),
            Some("Acme")
        );
    }
    assert!(!home.folder().exists());
}
