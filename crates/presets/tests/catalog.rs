//! Presets of the user, bundles and projects, and what goes with what.

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use rslicer_config::names::MAX_NAME;
use rslicer_config::{ConfigFile, FloatOrPercent, Harm, List, Lookup, OptionId, Setting, keys};
use rslicer_presets::{
    Catalog, Choice, Entry, ForeignPrinter, Issue, Kind, Library, OrcaSettings, Origin, Preset, SaveAs,
    Selection, Slot, StoreError, combined_risks, follow_undeclared, load_file, risks,
};

const X1C: &str = "Bambu Lab X1 Carbon 0.4 nozzle";
const H2D: &str = "Bambu Lab H2D 0.4 nozzle";
const VORON: &str = "Voron 2.4 350 0.4 nozzle";

fn vendors() -> Catalog {
    Catalog::new(Library::embedded())
}

fn open(folder: &Path) -> Catalog {
    let (catalog, warnings) = Catalog::open(Library::embedded(), folder);
    assert!(warnings.is_empty(), "{warnings:?}");
    catalog
}

fn choose(catalog: &Catalog, kind: Kind, name: &str) -> Choice {
    let entry = catalog.find(kind, name).unwrap_or_else(|| panic!("no preset {name}"));
    entry.preset().unwrap().into()
}

fn as_name(name: &str) -> SaveAs<'_> {
    SaveAs { name, ..SaveAs::default() }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Differences other than in the lists that say what goes with what, which projects do not store.
fn differences(a: &Selection, b: &Selection) -> Vec<OptionId> {
    a.full_config().diff(&b.full_config())
}

#[test]
fn every_printer_starts_with_presets_that_fit() {
    let catalog = vendors();
    let library = catalog.library();
    let mut without = Vec::new();
    for printer in library.presets(Kind::Printer) {
        let selection = catalog.start(Preset::from_system(printer).unwrap()).unwrap();
        let missing = selection.choices().any(|(_, choice)| choice.preset.origin == Origin::Default);
        if missing {
            without.push(printer.name());
        }
    }
    assert!(without.is_empty(), "{} printers have nothing that fits: {without:?}", without.len());
}

#[test]
fn filaments_for_a_printer_replace_generic_ones() {
    let catalog = vendors();
    let fit = catalog.fit(&choose(&catalog, Kind::Printer, X1C));
    let names: Vec<_> = fit.filaments(None).iter().map(|filament| filament.name().to_owned()).collect();
    let has = |name: &str| names.iter().any(|own| own == name);
    assert!(has("Bambu PLA Basic @BBL X1C"));
    assert!(!has("Generic PLA @System"), "Bambu has its own");
    assert!(!names.iter().any(|name| name.contains("@BBL P1P")));

    // Copies of a printer take what the original takes.
    let mut catalog = catalog;
    let copy = choose(&catalog, Kind::Printer, X1C);
    let copy = catalog.save_as(&copy, SaveAs { in_project: true, ..as_name("Mine") }).unwrap();
    let fit = catalog.fit(&copy);
    assert_eq!(
        fit.filaments(None).iter().map(|filament| filament.name().to_owned()).collect::<Vec<_>>(),
        names
    );
}

#[test]
fn conditions_decide_without_a_list() {
    let mut catalog = vendors();
    let printer = choose(&catalog, Kind::Printer, VORON);
    let mut process = catalog.start(printer.clone()).unwrap().process;
    process.set(keys::COMPATIBLE_PRINTERS.id, List::<Arc<str>>::Empty.to_value()).unwrap();
    for (condition, holds) in [
        ("nozzle_diameter[0]==0.4", true),
        ("nozzle_diameter[0]>0.4", false),
        ("num_extruders>1", false),
        ("printer_preset=~/Voron.*/", true),
        ("this is no condition", true),
    ] {
        process.set(keys::COMPATIBLE_PRINTERS_CONDITION.id, condition.into()).unwrap();
        let options = SaveAs { in_project: true, replace: true, ..as_name("Conditional") };
        catalog.save_as(&process, options).unwrap();
        let entry = catalog.get(Kind::Process, "Conditional").unwrap();
        assert_eq!(catalog.fit(&printer).accepts(entry), holds, "{condition}");
    }
}

#[test]
fn another_printer_gets_similar_presets() {
    let catalog = vendors();
    let mut selection = Selection::new(
        choose(&catalog, Kind::Printer, X1C),
        choose(&catalog, Kind::Process, "0.24mm Draft @BBL X1C"),
        [
            choose(&catalog, Kind::Filament, "Bambu PLA Basic @BBL X1C"),
            choose(&catalog, Kind::Filament, "Bambu PETG HF @BBL X1C"),
        ],
    );
    assert!(catalog.adapt(&mut selection).unwrap().is_empty());

    selection.filaments[1].set(keys::FILAMENT_COST.id, vec![12.0].into()).unwrap();
    selection.set_printer(choose(&catalog, Kind::Printer, VORON));
    let replaced = catalog.adapt(&mut selection).unwrap();
    assert_eq!(
        replaced.iter().map(|r| r.slot).collect::<Vec<_>>(),
        [Slot::Process, Slot::Filament(0), Slot::Filament(1)]
    );
    assert!(replaced[2].old.is_modified(), "changes can be carried over");
    assert_eq!(selection.process.get(keys::LAYER_HEIGHT), Some(0.24));
    let material = |i: usize| selection.filaments[i].get(keys::FILAMENT_TYPE).unwrap().at(0);
    assert_eq!((&*material(0), &*material(1)), ("PLA", "PETG"));
    let fit = catalog.fit(&selection.printer);
    for (kind, choice) in selection.choices().filter(|(kind, _)| *kind != Kind::Printer) {
        assert!(fit.accepts(catalog.get(kind, &choice.preset.name).unwrap()));
    }
}

#[test]
fn saved_presets_hold_their_changes() {
    let folder = tempfile::tempdir().unwrap();
    let mut catalog = open(folder.path());
    assert!(!folder.path().join("process").exists(), "nothing is written without need");
    let mut choice = choose(&catalog, Kind::Process, "0.20mm Standard @BBL X1C");
    assert!(!catalog.can_save(&choice.preset));
    assert!(matches!(catalog.save(&choice), Err(StoreError::ReadOnly(_))));
    choice.set(keys::WALL_LOOPS.id, 5.into()).unwrap();

    let mut mine = catalog.save_as(&choice, as_name("Mine")).unwrap();
    assert!(!mine.is_modified());
    let path = folder.path().join("process/Mine.json");
    let (file, _) = ConfigFile::from_json(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!((&*file.meta.name, &*file.meta.from), ("Mine", "User"));
    assert_eq!(file.config.get(keys::INHERITS).as_deref(), Some("0.20mm Standard @BBL X1C"));
    assert_eq!(file.config.get(keys::WALL_LOOPS), Some(5));
    assert_eq!(file.config.len(), 5, "changes, names and variants only: {:?}", file.config);
    assert!(fs::read_to_string(path.with_extension("info")).unwrap().contains("base_id = G"));

    let changes = mine.changes();
    assert_eq!(changes.len(), 1);
    assert_eq!((&changes[0].value, &changes[0].original), (&5.into(), &2.into()));
    mine.reset(keys::WALL_LOOPS.id);
    mine.set(keys::LAYER_HEIGHT.id, 0.24.into()).unwrap();
    let mine = catalog.save(&mine).unwrap();
    assert_eq!(mine.preset.changes(), [keys::LAYER_HEIGHT.id]);

    // A copy of a copy has the same parent.
    let copy = catalog.save_as(&mine, as_name("Copy")).unwrap();
    assert_eq!(&*copy.preset.parent.as_ref().unwrap().name, "0.20mm Standard @BBL X1C");
    assert!(matches!(catalog.save_as(&mine, as_name("Copy")), Err(StoreError::Exists(_))));
    assert!(matches!(catalog.save_as(&mine, as_name("COPY")), Err(StoreError::Exists(_))));
    for name in ["", "../x", "a/b", "Default Setting"] {
        assert!(matches!(catalog.save_as(&mine, as_name(name)), Err(StoreError::InvalidName(_))));
    }

    let again = open(folder.path());
    for name in ["Mine", "Copy"] {
        let read = choose(&again, Kind::Process, name);
        assert_eq!(read.preset.config.diff(&choose(&catalog, Kind::Process, name).preset.config), []);
    }
}

/// Ported from `A user printer with more extruders than its parent keeps every extruder's values on load` and
/// `A user preset synced to the cloud and back keeps its values on every nozzle variant`.
#[test]
fn files_not_understood_are_kept_when_they_are_replaced() {
    let folder = tempfile::tempdir().unwrap();
    let process = folder.path().join("process");
    let standard = "0.20mm Standard @BBL X1C";
    let of = |settings: &str| format!(r#"{{"from": "User", "inherits": "{standard}", {settings}}}"#);
    let newer = of(r#""name": "Newer", "wall_loops": "5", "from_the_future": "1""#);
    let orphan = r#"{"from": "User", "inherits": "gone", "name": "Orphan", "wall_loops": "7"}"#;
    write(&process.join("Newer.json"), &newer);
    write(&process.join("Damaged.json"), "{\"name\": \"Dam");
    write(&process.join("Orphan.json"), orphan);
    write(&process.join("Fine.json"), &of(r#""name": "Fine", "wall_loops": "3""#));

    let (mut catalog, warnings) = Catalog::open(Library::embedded(), folder.path());
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    for (name, text) in [("Newer", Some(&*newer)), ("Damaged", Some("{\"name\": \"Dam")), ("Fine", None)]
        .into_iter()
        .chain([("Orphan", Some(orphan))])
    {
        let mut choice = choose(&catalog, Kind::Process, standard);
        choice.edits.set(keys::WALL_LOOPS, 4);
        catalog.save_as(&choice, SaveAs { replace: true, ..as_name(name) }).unwrap();
        let backups = catalog.take_backups();
        let kept: Vec<_> = backups.iter().map(|path| fs::read_to_string(path).unwrap()).collect();
        assert_eq!(kept, text.into_iter().collect::<Vec<_>>(), "{name}");
    }
    // Backups are not presets.
    let catalog = open(folder.path());
    assert_eq!(catalog.own(Kind::Process).count(), 4);
}

#[test]
fn values_of_each_variant_survive() {
    let folder = tempfile::tempdir().unwrap();
    let mut catalog = open(folder.path());
    let start = catalog.start(choose(&catalog, Kind::Printer, H2D).preset).unwrap();
    let mut count = 0;
    for (kind, choice) in start.choices().take(3) {
        let (ids, names) = kind.table().keys();
        let slots = rslicer_config::variants::Columns::of(choice, kind.table()).len();
        for slot in 0..slots {
            let mut edited = choice.clone();
            for id in OptionId::all().filter(|id| kind.has(*id) && id.def().per.is_some()) {
                if id == ids.id || id == names.id {
                    continue;
                }
                let value = edited.value(id).unwrap().clone();
                let len = value.list_len().unwrap_or(0);
                if len != slots {
                    continue;
                }
                // Copies the value of another variant, which may or may not be a change.
                let from = (slot + 1) % slots;
                let changed = value.select((0..len).map(|i| if i == slot { from } else { i }));
                edited.set(id, changed).unwrap();
            }
            let name = format!("{kind} {slot}");
            catalog.save_as(&edited, as_name(&name)).unwrap();
            count += 1;
        }
    }
    let again = open(folder.path());
    for kind in Kind::ALL {
        for stored in catalog.own(kind) {
            let read = choose(&again, kind, &stored.preset.name);
            let differ = read.preset.config.diff(&stored.preset.config);
            assert!(differ.is_empty(), "{}: {differ:?}", stored.preset.name);
        }
    }
    assert!(count > 8);
}

#[test]
fn more_nozzles_than_the_parent() {
    let folder = tempfile::tempdir().unwrap();
    let mut catalog = open(folder.path());
    let mut printer = choose(&catalog, Kind::Printer, VORON).config();
    rslicer_config::variants::set_extruder_count(&mut printer, 3);
    printer.set(keys::NOZZLE_DIAMETER, List::from_iter([0.4, 0.6, 0.8]));
    let mut choice = choose(&catalog, Kind::Printer, VORON);
    for (id, value) in printer.iter() {
        choice.set(id, value.clone()).unwrap();
    }
    let saved = catalog.save_as(&choice, as_name("Toolchanger")).unwrap();
    let read = choose(&open(folder.path()), Kind::Printer, "Toolchanger");
    assert_eq!(read.preset.config.diff(&saved.preset.config), []);
    assert_eq!(read.get(keys::NOZZLE_DIAMETER).unwrap(), List::from_iter([0.4, 0.6, 0.8]));
}

#[test]
fn children_follow_their_parent() {
    let folder = tempfile::tempdir().unwrap();
    let mut catalog = open(folder.path());
    let system = choose(&catalog, Kind::Filament, "Generic PLA @System");
    let root = catalog.save_as(&system, SaveAs { detach: true, ..as_name("My PLA @Lab") }).unwrap();
    assert!(root.preset.parent.is_none());
    assert_eq!(root.preset.filament_id, system.preset.filament_id);
    assert!(folder.path().join("filament/base/My PLA @Lab.json").exists());
    assert_eq!(catalog.get(Kind::Filament, "My PLA @Lab").unwrap().alias(), "My PLA");

    let mut child = root.clone();
    child.set(keys::FILAMENT_COST.id, vec![30.0].into()).unwrap();
    let child = catalog.save_as(&child, as_name("Child")).unwrap();
    assert_eq!(&*child.preset.parent.as_ref().unwrap().name, "My PLA @Lab");

    let mut root = root;
    root.set(keys::FILAMENT_COST.id, vec![20.0].into()).unwrap();
    root.set(keys::FILAMENT_DENSITY.id, vec![1.5].into()).unwrap();
    catalog.save(&root).unwrap();
    let mut selection = Selection::new(choose(&catalog, Kind::Printer, X1C), system.clone(), [child]);
    catalog.refresh(&mut selection);
    let child = &selection.filaments[0];
    assert_eq!(child.get(keys::FILAMENT_DENSITY).unwrap().at(0), 1.5);
    assert_eq!(child.get(keys::FILAMENT_COST).unwrap().at(0), 30.0);

    let error = catalog.delete(Kind::Filament, "My PLA @Lab").unwrap_err();
    assert!(matches!(error, StoreError::InUse { by, .. } if by == ["Child".into()]));
    catalog.rename(Kind::Filament, "My PLA @Lab", "Our PLA @Lab").unwrap();
    assert!(!folder.path().join("filament/base/My PLA @Lab.json").exists());
    let mut again = open(folder.path());
    let child = choose(&again, Kind::Filament, "Child");
    assert_eq!(&*child.preset.parent.as_ref().unwrap().name, "Our PLA @Lab");
    assert_eq!(child.get(keys::FILAMENT_DENSITY).unwrap().at(0), 1.5);

    let detached = again.detach(Kind::Filament, "Child").unwrap();
    assert_eq!(detached.config.get(keys::FILAMENT_DENSITY).unwrap().at(0), 1.5);
    assert!(!folder.path().join("filament/Child.json").exists(), "it moved to `base`");
    again.delete(Kind::Filament, "Our PLA @Lab").unwrap();
    let names: Vec<_> = open(folder.path()).own(Kind::Filament).map(|s| s.preset.name.clone()).collect();
    assert_eq!(names, ["Child".into()]);
}

#[test]
fn what_was_deleted_or_saved_over_comes_back() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("filament/My PLA.json");
    let mut catalog = open(folder.path());
    let pla = choose(&catalog, Kind::Filament, "Generic PLA");
    let mut mine = catalog.save_as(&pla, as_name("My PLA")).unwrap();
    // Something that is not known here.
    let text = std::fs::read_to_string(&path).unwrap().replacen('{', "{ \"of_the_future\": \"1\",", 1);
    std::fs::write(&path, &text).unwrap();
    let kept = catalog.version(Kind::Filament, "My PLA").unwrap();

    catalog.delete(Kind::Filament, "My PLA").unwrap();
    let gone = catalog.version(Kind::Filament, "My PLA").unwrap();
    assert!(!path.exists());
    catalog.switch(&gone, &kept).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    assert!(catalog.find(Kind::Filament, "My PLA").is_some());

    mine.set(keys::FILAMENT_COST.id, vec![99.0].into()).unwrap();
    catalog.save(&mine).unwrap();
    let saved = catalog.version(Kind::Filament, "My PLA").unwrap();
    catalog.switch(&saved, &kept).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    let error = catalog.switch(&saved, &gone).unwrap_err();
    assert!(matches!(error, StoreError::Changed(_)), "it is not that version any more");
    catalog.switch(&kept, &gone).unwrap();
    assert!(!path.exists() && catalog.own(Kind::Filament).count() == 0);
}

#[test]
fn renamed_printers_keep_their_presets() {
    let folder = tempfile::tempdir().unwrap();
    let mut catalog = open(folder.path());
    let printer = choose(&catalog, Kind::Printer, VORON);
    let printer = catalog.save_as(&printer, as_name("Old")).unwrap();
    let mut process = catalog.start(printer.clone()).unwrap().process;
    process.set(keys::COMPATIBLE_PRINTERS.id, vec!["Old"].into()).unwrap();
    catalog.save_as(&process, as_name("Mine")).unwrap();
    assert_eq!(catalog.made_for("Old").len(), 1);
    // Only the case changes, which is no other file on many systems.
    catalog.rename(Kind::Printer, "Old", "OLD").unwrap();
    catalog.rename(Kind::Printer, "OLD", "New").unwrap();
    let catalog = open(folder.path());
    assert_eq!(catalog.made_for("New").len(), 1);
    assert_eq!(catalog.own(Kind::Printer).count(), 1);
}

/// Ported from `A directory of user presets loads with each one resolved against its parent`, `An unreadable user
/// preset is counted ...`, `A user filament naming no compatible printer gets the one after its @` and `Removed
/// Generic parent is normalized into a loaded filament's inherits`.
#[test]
fn reads_what_orca_wrote() {
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str, text: &str| write(&folder.path().join(name), text);
    file(
        "process/Fast.json",
        r#"{"from": "User", "inherits": "0.20mm Standard @BBL X1C", "name": "Fast", "version": "1.9.0.2",
            "print_settings_id": "Fast", "wall_loops": "3", "no_such_option": "1"}"#,
    );
    file(
        "process/Fast.info",
        "sync_info = \nuser_id = 1\nsetting_id = PP1\nbase_id = GP004\nupdated_time = 5\n",
    );
    file(
        "filament/Spool.json",
        r#"{"from": "User", "inherits": "Vendor Generic PETG @Gone", "name": "Spool", "version": "1.9.0.2",
            "filament_settings_id": ["Spool"], "filament_cost": ["7"]}"#,
    );
    file(
        "filament/base/Root @Bambu Lab X1 Carbon 0.4 nozzle.json",
        r#"{"from": "User", "inherits": "", "version": "1.9.0.2", "filament_id": "P1234567",
            "filament_settings_id": ["Root @Bambu Lab X1 Carbon 0.4 nozzle"], "filament_type": ["ABS"]}"#,
    );
    file("filament/Orphan.json", r#"{"inherits": "Nothing", "version": "1.9.0.2"}"#);
    file("filament/Broken.json", "{");
    file("filament/Loop.json", r#"{"inherits": "Loop", "version": "1.9.0.2"}"#);
    file("filament/Spool.json.backup-1", "not a preset");
    file("machine/._x.json", "junk of a file system");

    let (mut catalog, warnings) = Catalog::open(Library::embedded(), folder.path());
    let mut found: Vec<_> = warnings
        .iter()
        .map(|w| (w.file.file_name().unwrap().to_string_lossy().into_owned(), &w.issue))
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(
        matches!(&*found, [(a, Issue::Load(_)), (b, Issue::Settings(report)), (c, Issue::Load(_)), (d, Issue::NoParent(_))]
            if a == "Broken.json" && b == "Fast.json" && c == "Loop.json" && d == "Orphan.json"
            && report.unknown == ["no_such_option"]),
        "{found:?}"
    );
    assert!(folder.path().join("filament/Broken.json").exists(), "nothing is deleted");

    let fast = choose(&catalog, Kind::Process, "Fast");
    assert_eq!(fast.preset.changes(), [keys::WALL_LOOPS.id]);
    let spool = choose(&catalog, Kind::Filament, "Spool");
    assert_eq!(spool.get(keys::INHERITS).as_deref(), Some("Generic PETG @System"));
    let root = choose(&catalog, Kind::Filament, "Root @Bambu Lab X1 Carbon 0.4 nozzle");
    assert_eq!(&*root.preset.filament_id, "P1234567");
    assert_eq!(&*root.get(keys::COMPATIBLE_PRINTERS).unwrap().at(0), X1C);

    // The identity in the cloud survives changes.
    let mut fast = fast;
    fast.set(keys::WALL_LOOPS.id, 4.into()).unwrap();
    catalog.save(&fast).unwrap();
    let info = fs::read_to_string(folder.path().join("process/Fast.info")).unwrap();
    assert!(info.contains("setting_id = PP1") && info.contains("sync_info = update"), "{info}");
}

#[test]
fn an_installation_keeps_its_passwords() {
    let orca = tempfile::tempdir().unwrap();
    let json = format!(
        r#"{{"name":"Mine","from":"User","inherits":"{VORON}","version":"2.5.4.0","print_host":"192.0.2.1",
        "printhost_apikey":"hunter2","printhost_password":"hunter2","retraction_length":["1.5"]}}"#
    );
    write(&orca.path().join("user/default/machine/Mine.json"), &json);
    let home = tempfile::tempdir().unwrap();
    let mut catalog = open(home.path());
    assert_eq!(catalog.import_installation(orca.path()).unwrap().presets.len(), 1);
    // Files of earlier versions had them, too.
    write(&home.path().join("machine/Old.json"), &json.replace("Mine", "Old"));
    for catalog in [&catalog, &open(home.path())] {
        let printer = choose(catalog, Kind::Printer, "Mine");
        assert_eq!(printer.get(keys::PRINT_HOST).unwrap_or_default().as_ref(), "");
        assert_eq!(printer.get(keys::PRINTHOST_APIKEY).unwrap_or_default().as_ref(), "");
        let config = catalog.start(printer).unwrap().full_config();
        assert!(!config.ids().any(|id| id.is_connection()));
    }
    let file = fs::read_to_string(home.path().join("machine/Mine.json")).unwrap();
    assert!(file.contains("1.5") && !file.contains("hunter2") && !file.contains("192.0.2.1"), "{file}");
    let old = open(home.path());
    assert_eq!(
        choose(&old, Kind::Printer, "Old").get(keys::PRINTHOST_PASSWORD).unwrap_or_default().as_ref(),
        ""
    );
}

#[test]
fn bundles_travel() {
    let folder = tempfile::tempdir().unwrap();
    let mut catalog = open(folder.path());
    let picture = folder.path().join("bed.png");
    write(&picture, "picture");
    let mut printer = choose(&catalog, Kind::Printer, VORON);
    printer.set(keys::BED_CUSTOM_TEXTURE.id, picture.to_str().unwrap().into()).unwrap();
    printer.set(keys::PRINTHOST_APIKEY.id, "secret".into()).unwrap();
    let printer = catalog.save_as(&printer, as_name("Workshop")).unwrap();
    let start = catalog.start(printer.clone()).unwrap();
    let process = catalog.save_as(&start.process, as_name("Draft")).unwrap();
    let mut archive = Cursor::new(Vec::new());
    catalog.export_printer(&printer.preset, std::slice::from_ref(&process.preset), &mut archive).unwrap();
    let archive = archive.into_inner();
    assert!(!catalog.export(&printer.preset).contains("secret"));

    let other = tempfile::tempdir().unwrap();
    let path = other.path().join("Workshop.orca_printer");
    fs::write(&path, &archive).unwrap();
    let home = other.path().join("user");
    let mut catalog = open(&home);
    for _ in 0..2 {
        let imported = catalog.import(&path, |_, _| panic!("nothing to replace")).unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        assert_eq!(imported.presets.len(), 2);
    }
    let again = open(&home);
    for catalog in [&catalog, &again] {
        let id = catalog.bundles()[0].id.clone();
        assert!(id.starts_with("_local/offline_Workshop_"));
        let printer = choose(catalog, Kind::Printer, &format!("{id}/Workshop"));
        assert!(!catalog.can_save(&printer.preset));
        assert_eq!(fs::read(&*printer.get(keys::BED_CUSTOM_TEXTURE).unwrap()).unwrap(), b"picture");
        assert_eq!(printer.get(keys::PRINTHOST_APIKEY).as_deref(), Some(""));
        let process = catalog.get(Kind::Process, &format!("{id}/Draft")).unwrap();
        assert!(catalog.fit(&printer).accepts(process));
    }

    let id = catalog.bundles()[0].id.clone();
    let printer = choose(&catalog, Kind::Printer, &format!("{id}/Workshop"));
    let copy = catalog.save_as(&printer, as_name("Copy")).unwrap();
    assert!(copy.preset.parent.as_ref().unwrap().origin.is_system(), "independent of the bundle");
    catalog.remove_bundle(&id).unwrap();
    assert!(!home.join(&*id).exists());
    assert_eq!(open(&home).own(Kind::Printer).count(), 1);
}

/// Else the next export would pack a file of this computer that a stranger chose.
#[test]
fn imported_presets_name_no_files_of_the_bed() {
    let folder = tempfile::tempdir().unwrap();
    let mut catalog = open(&folder.path().join("user"));
    let secret = folder.path().join("secret.png");
    write(&secret, "secret");
    let mut printer = choose(&catalog, Kind::Printer, VORON);
    printer.set(keys::BED_CUSTOM_TEXTURE.id, secret.to_str().unwrap().into()).unwrap();
    let own = catalog.save_as(&printer, as_name("Gift")).unwrap();
    assert_eq!(own.get(keys::BED_CUSTOM_TEXTURE).as_deref(), secret.to_str());
    let text = catalog.export(&own.preset);
    assert!(text.contains("secret.png"));
    let is_dropped = |catalog: &Catalog, name: &str| {
        choose(catalog, Kind::Printer, name).get(keys::BED_CUSTOM_TEXTURE).unwrap_or_default().is_empty()
    };

    let mut catalog = open(&folder.path().join("other"));
    let json = folder.path().join("Gift.json");
    fs::write(&json, &text).unwrap();
    assert_eq!(catalog.import(&json, |_, _| false).unwrap().presets.len(), 1);
    assert!(is_dropped(&catalog, "Gift"));

    for (folder_name, structure) in [("plain", None), ("bundle", Some(r#"{"bundle_id": "gift"}"#))] {
        let mut catalog = open(&folder.path().join(folder_name));
        let archive = folder.path().join("gift.zip");
        let mut writer = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        let structure = structure.map(|text| ("bundle_structure.json", text));
        for (name, text) in [("printer/Gift.json", &*text)].into_iter().chain(structure) {
            writer.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut writer, text.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        let imported = catalog.import(&archive, |_, _| false).unwrap();
        assert_eq!((imported.presets.len(), imported.bundle.is_some()), (1, structure.is_some()));
        assert!(is_dropped(&catalog, &imported.presets[0].name));
    }

    let mut catalog = vendors();
    let (file, report) = ConfigFile::from_json(&text).unwrap();
    assert!(catalog.set_project_presets([(Kind::Printer, file, report)]).is_empty());
    assert!(is_dropped(&catalog, "Gift"));

    // Nor do the settings of a project itself, whether its printer is known or not.
    for name in [VORON, "Unknown"] {
        let printer = choose(&catalog, Kind::Printer, VORON);
        let process = Preset::default(Kind::Process);
        let mut project = Selection::new(printer, process, [Preset::default(Kind::Filament)]).full_config();
        project.set(keys::PRINTER_SETTINGS_ID, name.into());
        project.set(keys::INHERITS_GROUP, Default::default());
        project.set(keys::BED_CUSTOM_TEXTURE, secret.to_str().unwrap().into());
        project.set(keys::BED_CUSTOM_MODEL, "//example.com/x.stl".into());
        let opened = catalog.open_project(project, "a.3mf").unwrap().full_config();
        assert_eq!(&*opened.get_or_default(keys::BED_CUSTOM_TEXTURE), "", "{name}");
        assert_eq!(&*opened.get_or_default(keys::BED_CUSTOM_MODEL), "", "{name}");
    }
}

/// The names of a project and of the preset made from it are drawn again and again.
#[test]
fn unknown_presets_of_projects_get_short_names() {
    let mut catalog = vendors();
    let printer = choose(&catalog, Kind::Printer, VORON);
    let process = Preset::default(Kind::Process);
    let mut project = Selection::new(printer, process, [Preset::default(Kind::Filament)]).full_config();
    project.set(keys::PRINTER_SETTINGS_ID, "ä".repeat(MAX_NAME).into());
    project.set(keys::INHERITS_GROUP, Default::default());
    let opened = catalog.open_project(project, &format!("{}.3mf", "b".repeat(300))).unwrap();
    let name = &opened.printer.preset.name;
    assert!(name.starts_with("ää") && name.contains("(bb"), "{name}");
    assert_eq!(rslicer_config::names::clean_name(name), **name);
}

#[test]
fn vendors_list_only_files_in_their_folder() {
    let folder = tempfile::tempdir().unwrap();
    let preset = |name: &str, more: &str| {
        format!(r#"{{"type": "process", "name": "{name}", "from": "system", "instantiation": "true"{more}}}"#)
    };
    write(&folder.path().join("outside.json"), &preset("Outside", r#", "wall_loops": "7""#));
    write(&folder.path().join("Shop/inside.json"), &preset("Inside", r#", "wall_loops": "6""#));
    for (parent, path, loops) in [("Inside", "inside.json", Some(6)), ("Outside", "../outside.json", None)] {
        write(
            &folder.path().join("Shop/mine.json"),
            &preset("Mine", &format!(r#", "inherits": "{parent}""#)),
        );
        let list = format!(
            r#"{{"process_list": [{{"name": "Mine", "sub_path": "mine.json"}}, {{"name": "{parent}", "sub_path": "{path}"}}]}}"#
        );
        write(&folder.path().join("Shop.json"), &list);
        let loaded = load_file(&folder.path().join("Shop/mine.json"), Library::embedded()).ok();
        assert_eq!(loaded.map(|loaded| loaded.preset.config.get(keys::WALL_LOOPS).unwrap()), loops);
    }
}

#[test]
fn single_files_and_plain_archives_become_user_presets() {
    let folder = tempfile::tempdir().unwrap();
    let mut catalog = open(&folder.path().join("user"));
    let mut choice = choose(&catalog, Kind::Process, "0.20mm Standard @BBL X1C");
    choice.set(keys::WALL_LOOPS.id, 7.into()).unwrap();
    let saved = catalog.save_as(&choice, as_name("Seven")).unwrap();
    let path = folder.path().join("Seven.json");
    fs::write(&path, catalog.export(&saved.preset)).unwrap();

    let imported = catalog.import(&path, |_, _| false).unwrap();
    assert!(imported.presets.is_empty() && matches!(imported.warnings[0].issue, Issue::Exists(_)));
    let mut changed = saved.clone();
    changed.set(keys::WALL_LOOPS.id, 8.into()).unwrap();
    catalog.save(&changed).unwrap();
    let imported = catalog.import(&path, |_, name| name == "Seven").unwrap();
    assert_eq!(imported.presets[0].config.get(keys::WALL_LOOPS), Some(7));
    assert_eq!(
        choose(&open(&folder.path().join("user")), Kind::Process, "Seven").get(keys::WALL_LOOPS),
        Some(7)
    );

    // Entries cannot leave the folder, whatever they are called.
    let evil = catalog.export(&saved.preset).replace("\"name\": \"Seven\"", "\"name\": \"../../Seven\"");
    let zip = folder.path().join("evil.zip");
    let mut writer = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
    for (name, text) in [("../../a.json", &*evil), ("readme.txt", "hello"), ("other.json", "{}")] {
        writer.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut writer, text.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
    let imported = catalog.import(&zip, |_, _| true).unwrap();
    assert!(imported.presets.is_empty());
    assert_eq!(imported.warnings.len(), 2);
    assert!(catalog.import(&folder.path().join("none"), |_, _| true).is_err());
    fs::write(&path, "text").unwrap();
    assert!(catalog.import(&path, |_, _| true).is_err());
}

#[test]
fn filaments_travel_by_vendor() {
    let folder = tempfile::tempdir().unwrap();
    let mut catalog = open(folder.path());
    let mut filaments = Vec::new();
    for (name, source) in [("Mine @X1", "Bambu PLA Basic @BBL X1C"), ("Mine @all", "Generic PLA @System")] {
        let filament = choose(&catalog, Kind::Filament, source);
        filaments.push(catalog.save_as(&filament, as_name(name)).unwrap().preset);
    }
    let mut archive = Cursor::new(Vec::new());
    catalog.export_filament(&filaments, &mut archive).unwrap();
    let mut archive = zip::ZipArchive::new(archive).unwrap();
    let structure = std::io::read_to_string(archive.by_name("bundle_structure.json").unwrap()).unwrap();
    let structure: serde_json::Value = serde_json::from_str(&structure).unwrap();
    assert_eq!(structure["filament_name"], "Mine");
    assert_eq!(structure["printer_vendor"][0]["vendor"], "BBL");
    assert_eq!(structure["printer_vendor"][0]["filament_path"][0], "BBL/Mine @X1.json");
}

#[test]
fn projects_come_back_with_their_changes() {
    let mut catalog = vendors();
    for (printer, filaments) in [
        (X1C, &["Bambu PLA Basic @BBL X1C", "Generic PETG"][..]),
        (H2D, &["Bambu PLA Basic @BBL H2D", "Bambu ABS @BBL H2D", "Bambu TPU 95A HF @BBL H2D"]),
        (VORON, &["Generic ABS @System"]),
        ("Prusa XL 5T 0.4 nozzle", &[]),
    ] {
        let printer = choose(&catalog, Kind::Printer, printer);
        let mut selection = catalog.start(printer).unwrap();
        for name in filaments {
            if let Some(filament) = catalog.find(Kind::Filament, name) {
                selection.add_filament_with_color(filament.preset().unwrap(), "#112233");
            }
        }
        let last = selection.filaments.len() - 1;
        selection.process.set(keys::WALL_LOOPS.id, 6.into()).unwrap();
        selection.filaments[last].set(keys::FILAMENT_COST.id, vec![99.0].into()).unwrap();
        let mut volumes = selection.project.get(keys::FLUSH_VOLUMES_MATRIX).unwrap().to_vec();
        volumes[1] += 1.0;
        selection.project.set(keys::FLUSH_VOLUMES_MATRIX, volumes.into());

        let opened = catalog.open_project(selection.full_config(), "test.3mf").unwrap();
        let shown = |s: &Selection| s.full_config().text(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
        assert_eq!(shown(&selection), shown(&opened));
        assert_eq!(differences(&selection, &opened), [], "{}", selection.printer.preset.name);
        let edits = |choice: &Choice| choice.edits.ids().collect::<Vec<_>>();
        assert_eq!(edits(&opened.printer), []);
        assert_eq!(edits(&opened.process), [keys::WALL_LOOPS.id]);
        for (i, (filament, original)) in opened.filaments.iter().zip(&selection.filaments).enumerate() {
            assert_eq!(filament.preset.name, original.preset.name);
            assert_eq!(edits(filament), if i == last { vec![keys::FILAMENT_COST.id] } else { vec![] });
        }
    }
}

/// Orca saves projects without them when it runs on the command line.
#[test]
fn projects_can_lack_filament_changers() {
    let mut catalog = vendors();
    for (printer, count) in [(X1C, 0), (H2D, 2), ("Prusa XL 5T 0.4 nozzle", 5)] {
        let selection = catalog.start(choose(&catalog, Kind::Printer, printer)).unwrap();
        let mut saved = selection.full_config();
        saved.set(keys::EXTRUDER_AMS_COUNT, Vec::<std::sync::Arc<str>>::new().into());
        let opened = catalog.open_project(saved, "test.3mf").unwrap();
        let changers = opened.full_config().get_or_default(keys::EXTRUDER_AMS_COUNT);
        assert_eq!(changers.iter().map(|c| &**c).collect::<Vec<_>>(), vec!["1#0|4#1"; count], "{printer}");
    }
}

/// Values that a project did not change follow newer versions of its presets.
#[test]
fn projects_follow_updated_presets() {
    let mut catalog = vendors();
    let mut selection = catalog.start(choose(&catalog, Kind::Printer, X1C)).unwrap();
    selection.process.set(keys::WALL_LOOPS.id, 6.into()).unwrap();
    let mut config = selection.full_config();
    config.set(keys::TOP_SHELL_LAYERS, 1);
    let opened = catalog.open_project(config, "old.3mf").unwrap();
    assert_eq!(opened.process.get(keys::WALL_LOOPS), Some(6));
    assert_eq!(opened.process.get(keys::TOP_SHELL_LAYERS), selection.process.get(keys::TOP_SHELL_LAYERS));
}

#[test]
fn projects_bring_unknown_presets() {
    let mut other = vendors();
    let printer = choose(&other, Kind::Printer, X1C);
    let start = other.start(printer).unwrap();
    let mut filament = start.filaments[0].clone();
    filament.set(keys::FILAMENT_COST.id, vec![1.0].into()).unwrap();
    let options = SaveAs { in_project: true, detach: true, ..as_name("Theirs") };
    let filament = other.save_as(&filament, options).unwrap();
    let selection = Selection::new(start.printer, start.process, [filament]);
    let config = selection.full_config();

    // As part of the settings only.
    let mut catalog = vendors();
    for _ in 0..2 {
        let opened = catalog.open_project(config.clone(), "gift.3mf").unwrap();
        assert_eq!(&*opened.filaments[0].preset.name, "Theirs (gift.3mf)");
        assert_eq!(opened.filaments[0].preset.origin, Origin::Project);
        assert_eq!(opened.filaments[0].get(keys::FILAMENT_COST).unwrap().at(0), 1.0);
    }
    // As a preset.
    let presets = other.project_presets();
    let files = presets.iter().map(|(kind, file)| (*kind, file.clone(), Default::default()));
    let warnings = catalog.set_project_presets(files);
    assert!(warnings.is_empty(), "{warnings:?}");
    let opened = catalog.open_project(config, "gift.3mf").unwrap();
    assert_eq!(&*opened.filaments[0].preset.name, "Theirs");
    assert_eq!(opened.filaments[0].unsaved_changes(), []);
    assert_eq!(catalog.own(Kind::Filament).count(), 1);
    assert!(catalog.open_project(Default::default(), "x").is_err());
}

#[test]
fn projects_can_lack_presets() {
    let mut catalog = vendors();
    let mut base = catalog.start(choose(&catalog, Kind::Printer, X1C)).unwrap();
    base.set_color(0, "#123456");
    let config = [(keys::WALL_LOOPS.id, 7.into())].into_iter().collect::<rslicer_config::DynamicConfig>();
    assert_eq!(rslicer_presets::missing_presets(&config), Kind::ALL);
    let opened = catalog.complete_project(config, "x", &base).unwrap();
    assert_eq!(opened.process.get(keys::WALL_LOOPS), Some(7));
    assert_eq!(opened.printer.preset.name, base.printer.preset.name);
    assert_eq!(&*opened.project.get_or_default(keys::FILAMENT_COLOUR).at(0), "#123456");

    // Everything but the colours of the filaments.
    let mut config = base.full_config();
    config.remove(keys::FILAMENT_COLOUR);
    let opened = catalog.open_project(config, "x").unwrap();
    assert_eq!(opened.filaments[0].preset.name, base.filaments[0].preset.name);
}

#[test]
fn takes_over_an_installation() {
    let orca = tempfile::tempdir().unwrap();
    let theirs = orca.path().join("user/default");
    {
        let mut catalog = open(&theirs);
        let printer = choose(&catalog, Kind::Printer, X1C);
        let printer = catalog.save_as(&printer, as_name("Mine")).unwrap();
        let system = choose(&catalog, Kind::Filament, "Generic PLA @System");
        catalog.save_as(&system, SaveAs { detach: true, ..as_name("Root") }).unwrap();
        let archive = orca.path().join("b.orca_printer");
        catalog.export_printer(&printer.preset, &[], fs::File::create(&archive).unwrap()).unwrap();
        catalog.import(&archive, |_, _| false).unwrap();
    }
    write(
        &orca.path().join("OrcaSlicer.conf"),
        r##"{"app": {"preset_folder": ""},
            "filaments": ["Generic PLA @System"],
            "models": [{"model": "Bambu Lab X1 Carbon", "nozzle_diameter": "0.4;0.6", "vendor": "BBL"}],
            "presets": {"filaments": null, "machine": "Mine"},
            "orca_presets": [{"machine": "Mine", "process": "0.16mm Optimal @BBL X1C", "filament": "Generic PLA",
                "filament_01": "Gone", "filament_colors": "#FF0000,#00FF00", "curr_bed_type": "4",
                "filament_multi_colors": "#FF0000", "filament_color_types": "1,1",
                "flush_volumes_matrix": "0.000000|1.000000|2.000000|0.000000",
                "flush_volumes_vector": "140|140|140|140", "flush_multiplier": "0.5"}]
            }
            # MD5 checksum 0123"##,
    );
    let list = |folder: &Path| {
        let mut files: Vec<_> = walk(folder);
        files.sort();
        files
    };
    let before = list(orca.path());

    let ours = tempfile::tempdir().unwrap();
    let mut catalog = open(ours.path());
    let imported = catalog.import_installation(orca.path()).unwrap();
    assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
    assert_eq!(imported.presets.len(), 3);
    let names = |catalog: &Catalog| {
        Kind::ALL
            .into_iter()
            .flat_map(|kind| catalog.own(kind).map(|s| s.preset.name.clone()).collect::<Vec<_>>())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&open(ours.path())), names(&open(&theirs)));
    assert_eq!(catalog.import_installation(orca.path()).unwrap().presets.len(), 0, "they are here already");

    let settings = OrcaSettings::read(orca.path()).unwrap();
    assert_eq!(settings.printer, "Mine");
    let selection = catalog.restore(&settings.last_used[0]).unwrap().unwrap();
    assert_eq!(selection.filaments.len(), 2);
    let project = &selection.project;
    assert_eq!(&*project.get(keys::FILAMENT_COLOUR).unwrap().at(1), "#00FF00");
    assert_eq!(project.get(keys::FLUSH_VOLUMES_MATRIX).unwrap().at(2), 2.0);
    assert_eq!(project.text(keys::CURR_BED_TYPE).as_deref(), Some("Textured PEI Plate"));

    catalog.enabled = Some(settings.enabled);
    let printers: Vec<_> = catalog.presets(Kind::Printer).iter().map(|e| e.name().to_owned()).collect();
    assert_eq!(printers.len(), 4, "{printers:?}");
    let filaments = catalog.presets(Kind::Filament);
    assert_eq!(filaments.iter().filter(|e| matches!(e, Entry::System(_))).count(), 1);
    drop(filaments);
    let voron = catalog.library().get(Kind::Printer, H2D).unwrap();
    catalog.enable_printer(voron).unwrap();
    assert!(catalog.presets(Kind::Printer).iter().any(|e| e.name() == H2D));
    assert!(catalog.presets(Kind::Filament).iter().any(|e| e.name().ends_with("@BBL H2D")));
    assert_eq!(list(orca.path()), before, "the installation stays as it is");
}

fn walk(folder: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            let data = fs::read(&path).unwrap();
            files.push((path, data));
        }
    }
    files
}

/// Ported from `deep_diff distinguishes absolute and percentage speeds for each variant`.
#[test]
fn units_are_changes() {
    let catalog = vendors();
    let mut choice = choose(&catalog, Kind::Process, "0.20mm Standard @BBL X1C");
    let speeds = choice.get(keys::SMALL_PERIMETER_SPEED).unwrap();
    let FloatOrPercent::Percent(percent) = speeds.at(0) else { panic!("{speeds:?}") };
    let mut changed = speeds.to_vec();
    changed[0] = FloatOrPercent::Value(percent);
    choice.set(keys::SMALL_PERIMETER_SPEED.id, List::from(changed).to_value()).unwrap();
    assert_eq!(choice.unsaved_changes().len(), 1);
    choice.revert(keys::SMALL_PERIMETER_SPEED.id);
    assert!(!choice.is_modified());
}

/// What was imported counts as the user's own from then on.
#[test]
fn imports_say_what_brings_its_own_gcode() {
    let folder = tempfile::tempdir().unwrap();
    let mut catalog = open(&folder.path().join("user"));
    let mut import = |name: &str, extra: &str| {
        let path = folder.path().join(format!("{name}.json"));
        let text = format!(
            r#"{{"type":"filament","name":"{name}","from":"User","inherits":"Bambu PLA Basic @BBL X1C"{extra}}}"#
        );
        write(&path, &text);
        let imported = catalog.import(&path, |_, _| false).unwrap();
        assert_eq!(imported.presets.len(), 1, "{:?}", imported.warnings);
        let risks = imported.risks().into_iter().flat_map(|(_, risks)| risks).map(|risk| risk.id.key());
        risks.collect::<Vec<_>>()
    };
    assert_eq!(import("Mild", r#","filament_cost":["12"],"nozzle_temperature":["225"]"#), [""; 0]);
    assert_eq!(import("Own", r#","filament_start_gcode":["M104 S400"]"#), ["filament_start_gcode"]);
    // On top of what came earlier only what is new counts.
    assert_eq!(import("Hot", r#","nozzle_temperature":["400"]"#), ["nozzle_temperature"]);
}

/// Files of others name presets as they were at some time.
#[test]
fn old_values_that_can_do_harm_follow_the_preset() {
    let mut catalog = vendors();
    let mut selection = catalog.start(choose(&catalog, Kind::Printer, X1C)).unwrap();
    selection.add_filament(choose(&catalog, Kind::Filament, "Generic PETG"));
    let first = selection.full_config();
    let start = first.get(keys::MACHINE_START_GCODE);
    let heat = keys::NOZZLE_TEMPERATURE_RANGE_HIGH;

    let mut old = first.clone();
    old.set(keys::MACHINE_START_GCODE, "G28 ; an older one".into());
    let hot: List<i32> = old.get(heat).unwrap().iter().map(|_| 480).collect();
    old.set(heat, hot);
    old.set(keys::WALL_LOOPS, 5);
    let mut open = |declared: Option<[&str; 4]>| {
        let mut file = old.clone();
        file.remove(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
        if let Some(names) = declared {
            file.set(keys::DIFFERENT_SETTINGS_TO_SYSTEM, names.map(Arc::from).into_iter().collect());
        }
        let mut opened = catalog.open_project(file.clone(), "old.3mf").unwrap();
        let mut found: Vec<_> =
            follow_undeclared(&mut opened, &file).iter().map(|risk| risk.id.key()).collect();
        found.sort_unstable();
        (found, opened.full_config())
    };
    for declared in [None, Some(["wall_loops", "", "", ""])] {
        let (found, config) = open(declared);
        assert_eq!(found, ["machine_start_gcode", heat.id.key(), heat.id.key()]);
        assert_eq!(config.get(keys::MACHINE_START_GCODE), start);
        assert_eq!(config.get(heat), first.get(heat));
        assert_eq!(config.get(keys::WALL_LOOPS), Some(5));
    }
    let (found, config) = open(Some(["wall_loops", "", heat.id.key(), "machine_start_gcode"]));
    assert_eq!(found, [heat.id.key()]);
    assert_ne!(config.get(keys::MACHINE_START_GCODE), start);
    assert_eq!(config.get(heat).unwrap().last(), Some(&480));
}

#[test]
fn values_from_before_there_were_variants_hold_for_all_of_them() {
    let mut catalog = vendors();
    let mut selection = catalog.start(choose(&catalog, Kind::Printer, X1C)).unwrap();
    selection.add_filament(selection.filaments[0].clone());
    let now = selection.full_config();
    let variants = now.get(keys::FILAMENT_EXTRUDER_VARIANT).unwrap().len();
    assert!(variants > 2);
    let mut old = now.clone();
    for key in [keys::FILAMENT_EXTRUDER_VARIANT.id, keys::FILAMENT_SELF_INDEX.id] {
        old.remove(key);
    }
    old.set(keys::NOZZLE_TEMPERATURE, [225, 235].into_iter().collect());
    let opened = catalog.open_project(old, "old.3mf").unwrap().full_config();
    let each = variants / 2;
    let expected: List<i32> = [vec![225; each], vec![235; each]].concat().into_iter().collect();
    assert_eq!(opened.get(keys::NOZZLE_TEMPERATURE), Some(expected));
    assert_eq!(opened.get(keys::FILAMENT_EXTRUDER_VARIANT), now.get(keys::FILAMENT_EXTRUDER_VARIANT));
}

/// The name may promise the printer on the desk, while everything else is that of another.
#[test]
fn printers_of_files_are_named_with_what_they_build_on() {
    const P1S: &str = "Bambu Lab P1S 0.4 nozzle";
    const A1: &str = "Bambu Lab A1 0.4 nozzle";
    let far = format!("{P1S}{}{A1}", " ".repeat(60));
    let cases = [
        ("Elegoo OrangeStorm Giga 0.4 nozzle", "Bambu Lab P1S 0.4 nozzle home", true, Some("Bambu Lab P1S")),
        (A1, "Bambu Lab P1S 0.4 nozzle home", true, Some("Bambu Lab P1S")),
        (A1, &far, true, Some("Bambu Lab P1S")),
        (A1, "Bambu Lab P1S 0.4 nozzle\u{2028}Bambu Lab A1 0.4 nozzle", true, Some("Bambu Lab P1S")),
        (A1, "P1S, better than Bambu Lab A1 0.4 nozzle", true, Some("Bambu Lab P1S")),
        (A1, "Bambu Lab A1 0.4 nozzle for P1S", true, Some("Bambu Lab P1S")),
        (P1S, "Bambu Lab P1S 0.4 nozzle home", false, None),
        (P1S, "bambu lab  P1S 0.4 Nozzle - Copy", false, None),
        (P1S, "Bobs P1S", true, None),
        (P1S, "Workshop", true, None),
        ("Bambu Lab A1 mini 0.4 nozzle", "Bambu Lab A1 mini 0.4 nozzle silent", false, None),
        (A1, "Bambu Lab A1 mini 0.4 nozzle", true, Some("Bambu Lab A1 mini")),
    ];
    for (base, name, is_disguised, other) in cases {
        let printer = ForeignPrinter::new(&name.into(), &base.into()).unwrap();
        assert_eq!(
            (printer.is_disguised(), printer.other_model()),
            (is_disguised, other),
            "{name} on {base}"
        );
        assert!(!printer.shown_name().contains("  ") && printer.shown_name().chars().count() <= 81);
    }

    let folder = tempfile::tempdir().unwrap();
    for (i, (base, name, ..)) in
        cases.into_iter().filter(|(_, name, ..)| !name.contains('\u{2028}')).enumerate()
    {
        let path = folder.path().join("printer.json");
        write(&path, &format!(r#"{{"type":"machine","name":"{name}","from":"User","inherits":"{base}"}}"#));
        let mut catalog = open(&folder.path().join(i.to_string()));
        let imported = catalog.import(&path, |_, _| false).unwrap();
        if imported.presets.is_empty() {
            // There is a preset with that name.
            continue;
        }
        let name = &imported.presets[0].name;
        let expected = ForeignPrinter::new(name, &base.into());
        assert_eq!(imported.printers(), expected.clone().into_iter().collect::<Vec<_>>());

        // The same within a project. What is here already is the user's own business.
        let mine = choose(&catalog, Kind::Printer, name);
        let mut selection = catalog.start(mine.clone()).unwrap();
        assert_eq!(risks(&selection).foreign_printer, None);
        let foreign = Preset { origin: Origin::Project, ..(*mine.preset).clone() };
        selection.printer = Arc::new(foreign).into();
        assert_eq!(risks(&selection).foreign_printer, expected);
    }
}

#[test]
fn the_nozzle_starts_well_above_the_bed() {
    let catalog = vendors();
    let found = |height: f64, offset: f64| {
        let mut selection = catalog.start(choose(&catalog, Kind::Printer, X1C)).unwrap();
        selection.process.set(keys::INITIAL_LAYER_PRINT_HEIGHT.id, height.into()).unwrap();
        selection.printer.set(keys::Z_OFFSET.id, offset.into()).unwrap();
        let mut found: Vec<_> = risks(&selection).found.iter().map(|risk| risk.id.key()).collect();
        found.sort_unstable();
        found
    };
    assert_eq!(found(0.2, -0.05), [""; 0]);
    assert_eq!(found(0.16, 0.0), [""; 0]);
    // Each of them passes alone.
    assert_eq!(found(0.16, -0.15), ["initial_layer_print_height", "z_offset"]);

    // A plate has a first layer of its own, but the offset of the printer.
    let on_plate = |height: f64, offset: f64| {
        let mut selection = catalog.start(choose(&catalog, Kind::Printer, X1C)).unwrap();
        selection.printer.set(keys::Z_OFFSET.id, offset.into()).unwrap();
        let plate = [(keys::INITIAL_LAYER_PRINT_HEIGHT.id, height.into())].into_iter().collect();
        combined_risks(&[&plate], &selection).first().map(|risk| risk.id.key())
    };
    assert_eq!(on_plate(0.1, 0.0), None);
    assert_eq!(on_plate(0.1, -0.1), Some("initial_layer_print_height"));
}

/// The user's own correction of an endstop is no risk, but what a file makes of it is.
#[test]
fn the_offset_of_the_users_own_printer_is_right() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("printer.json");
    let base = X1C;
    let mine = "My printer";
    write(
        &path,
        &format!(
            r#"{{"type":"machine","name":"{mine}","from":"User","inherits":"{base}","z_offset":"-0.4"}}"#
        ),
    );
    let mut catalog = open(&folder.path().join("own"));
    catalog.import(&path, |_, _| false).unwrap();
    let start = || catalog.start(choose(&catalog, Kind::Printer, mine)).unwrap();
    let keys_of = |found: Vec<rslicer_presets::Risk>| found.iter().map(|r| r.id.key()).collect::<Vec<_>>();
    let plate = |height: f64| [(keys::INITIAL_LAYER_PRINT_HEIGHT.id, height.into())].into_iter().collect();

    let own = start();
    assert_eq!(own.printer.get(keys::Z_OFFSET), Some(-0.4));
    assert_eq!(keys_of(risks(&own).found), [""; 0]);
    assert_eq!(keys_of(combined_risks(&[&plate(0.2)], &own)), [""; 0]);
    // A plate of a file is judged from there.
    assert_eq!(keys_of(combined_risks(&[&plate(0.05)], &own)), ["initial_layer_print_height"]);

    // The offset of a file asks, and gives way to the user's.
    let mut other = start();
    other.printer.set(keys::Z_OFFSET.id, (-0.6).into()).unwrap();
    let found = risks(&other).found;
    assert_eq!(found.iter().map(|risk| risk.id.key()).collect::<Vec<_>>(), ["z_offset"]);
    other.printer.restore(found[0].id, &found[0].usual);
    assert_eq!(other.printer.get(keys::Z_OFFSET), Some(-0.4));
}

/// Every one of these is within a quarter of what is usual.
#[test]
fn flow_is_the_product_of_many_settings() {
    let catalog = vendors();
    let with = |pairs: &[(&str, f64)], own: &[(&str, f64)]| {
        let mut selection = catalog.start(choose(&catalog, Kind::Printer, X1C)).unwrap();
        selection.process.set(keys::SET_OTHER_FLOW_RATIOS.id, true.into()).unwrap();
        for (key, value) in pairs {
            selection.process.set(OptionId::from_key(key).unwrap(), (*value).into()).unwrap();
        }
        let own =
            own.iter().map(|(key, value)| (OptionId::from_key(key).unwrap(), (*value).into())).collect();
        let all: Vec<_> = risks(&selection).found.iter().map(|risk| risk.id.key()).collect();
        let own: Vec<_> = combined_risks(&[&own], &selection).iter().map(|risk| risk.id.key()).collect();
        (all, own)
    };
    let (print, wall) = (("print_flow_ratio", 1.2), ("inner_wall_flow_ratio", 1.2));
    assert_eq!(with(&[print], &[]), (vec![], vec![]));
    assert_eq!(with(&[print, wall], &[]).0, ["print_flow_ratio", "inner_wall_flow_ratio"]);
    assert_eq!(with(&[print], &[wall]), (vec![], vec!["inner_wall_flow_ratio"]));
    assert_eq!(with(&[], &[wall]), (vec![], vec![]));
}

#[test]
fn less_than_no_cooling_is_heat() {
    let catalog = vendors();
    let found = |by: f64| {
        let mut selection = catalog.start(choose(&catalog, Kind::Printer, X1C)).unwrap();
        let count = selection.filaments[0].get(keys::FILAMENT_COOLING_BEFORE_TOWER).unwrap().len();
        let values: List<f64> = vec![by; count].into();
        selection.filaments[0].set(keys::FILAMENT_COOLING_BEFORE_TOWER.id, values.to_value()).unwrap();
        let found = risks(&selection).found;
        found.iter().map(|risk| (risk.id.key(), risk.harm)).collect::<Vec<_>>()
    };
    assert_eq!(found(20.0), []);
    assert_eq!(found(-180.0), [("filament_cooling_before_tower", Harm::Heat)]);
}

/// Lines are made for a nozzle, so they follow the preset together with it.
#[test]
fn undeclared_nozzles_take_their_lines_with_them() {
    let mut catalog = vendors();
    let selection = catalog.start(choose(&catalog, Kind::Printer, X1C)).unwrap();
    let mut file = selection.full_config();
    let first = file.clone();
    file.remove(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
    file.set(keys::NOZZLE_DIAMETER, vec![0.8].into());
    file.set(keys::OUTER_WALL_LINE_WIDTH, FloatOrPercent::Value(0.9));
    file.set(keys::LAYER_HEIGHT, 0.4);
    file.set(keys::WALL_LOOPS, 5);
    let mut opened = catalog.open_project(file.clone(), "old.3mf").unwrap();
    let replaced = follow_undeclared(&mut opened, &file);
    let config = opened.full_config();
    for id in [keys::NOZZLE_DIAMETER.id, keys::OUTER_WALL_LINE_WIDTH.id, keys::LAYER_HEIGHT.id] {
        assert_eq!(config.value(id), first.value(id), "{id}");
        assert!(replaced.iter().any(|risk| risk.id == id), "{id}");
    }
    assert_eq!(config.get(keys::WALL_LOOPS), Some(5));
}
