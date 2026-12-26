//! What comes in from OrcaSlicer means here what it means there.

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, OnceLock};

use rslicer_config::validate::correct_misprints;
use rslicer_config::variants::{expand_to_extruders, select_filament_variants};
use rslicer_config::{DynamicConfig, List, Lookup, OptionId, Value, keys};
use rslicer_orca::describe::{Described, describe};
use rslicer_orca::interop::Names;
use rslicer_orca::open::{OpenError, Opened, Origin, Saved, load_files, open};
use rslicer_orca::{Catalog, Choice, Kind as OldKind, Library, Selection, import};
use rslicer_presets::trust::Place;
use rslicer_presets::{DEFAULT_COLOR, Kind, Libraries, OwnLibrary, PrinterInUse, Setup};

fn official() -> Libraries {
    static LIBRARIES: OnceLock<Libraries> = OnceLock::new();
    let all = LIBRARIES.get_or_init(|| {
        let mut libraries = Libraries::new();
        libraries.insert(rslicer_library::official());
        libraries
    });
    all.clone()
}

fn composed(libraries: &Libraries, opened: &Opened) -> DynamicConfig {
    let mut libraries = libraries.clone();
    opened.library.iter().for_each(|library| _ = libraries.insert(library.clone()));
    libraries.compose(&opened.setup).unwrap().config
}

/// Settings that the slicer reads otherwise.
fn differences(old: &DynamicConfig, new: &DynamicConfig) -> Vec<OptionId> {
    let read = |config: &DynamicConfig| {
        let mut config = config.clone();
        correct_misprints(&mut config);
        expand_to_extruders(&mut config);
        select_filament_variants(&mut config, &[]);
        config
    };
    let (old, new) = (read(old), read(new));
    // Texts that hold numbers are written in several ways.
    let tidy = |id: OptionId, value: &Value| {
        let tidy = |value: &Value| {
            let written = rslicer_config::file_value::encode(id, value).ok()?;
            rslicer_config::file_value::decode_value(id, &written).ok()
        };
        match value.list_len().filter(|_| id.def().per.is_some()) {
            Some(count) => {
                let each = (0..count).map(|index| tidy(&value.select([index])));
                Value::concat(&each.collect::<Option<Vec<_>>>()?)
            }
            None => tidy(value),
        }
    };
    // What is missing at the end of a list for tools is as the first.
    let stretched = |value: &Value, count: usize| match value.list_len() {
        Some(len @ 1..) if len < count => {
            value.select((0..count).map(|index| if index < len { index } else { 0 }))
        }
        _ => value.clone(),
    };
    let is_same = |id: OptionId| {
        let (Some(old), Some(new)) = (old.value(id), new.value(id)) else { return true };
        // The library knows more about some nozzles than Orca.
        if id == keys::NOZZLE_TYPE.id && old == id.default_value() {
            return true;
        }
        let len = |value: &Value| value.list_len().filter(|_| id.def().per.is_some()).unwrap_or(0);
        let count = len(old).max(len(new));
        let (old, new) = (&stretched(old, count), &stretched(new, count));
        old.is_close(new) || tidy(id, old).zip(tidy(id, new)).is_some_and(|(old, new)| old.is_close(&new))
    };
    // The conversion says what kind of nozzle it is where Orca only has another preset for it. Orca writes that all filaments go to the first tool where it does not use the setting; the plate of the model is said in
    // the settings of the project.
    let maps = [
        keys::FILAMENT_MAP.id,
        keys::FILAMENT_MAP_2.id,
        keys::PHYSICAL_EXTRUDER_MAP.id,
        keys::DEFAULT_BED_TYPE.id,
        keys::NOZZLE_VOLUME_TYPE.id,
    ];
    OptionId::all().filter(|id| id.is_setting() && !maps.contains(id) && !is_same(*id)).collect()
}

/// What Orca starts with on its printers is a setup of known presets here, without a change.
#[test]
fn projects_of_every_printer_are_known() {
    let catalog = Catalog::new(Library::embedded());
    let libraries = official();
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut count = 0;
    for printer in catalog.presets(OldKind::Printer).into_iter().step_by(7) {
        let name = printer.name().to_owned();
        let old = catalog.start(printer.preset().unwrap()).unwrap().full_config();
        let opened = open(&libraries, Saved { config: &old, presets: &[] }, None).unwrap();
        count += 1;
        let mut note = |what: String| found.entry(what).or_default().push(name.clone());
        for one in &opened.presets {
            if !matches!(one.origin, Origin::Known(_)) {
                note(format!("{:?} {:?} {}", one.place, one.origin, one.name));
            }
        }
        opened.followed.iter().for_each(|one| note(format!("followed {one:?}")));
        let setup = &opened.setup;
        let edits = [&setup.printer.edits, &setup.process.edits, &setup.filaments[0].edits];
        let changed: Vec<String> = edits
            .iter()
            .flat_map(|edits| edits.iter())
            .map(|(id, value)| format!("{id} {value:?}"))
            .collect();
        if !changed.is_empty() {
            note(format!("{} {} edits {}", setup.printer.preset, setup.process.preset, changed.join(", ")));
        }
        differences(&old, &composed(&libraries, &opened)).iter().for_each(|id| {
            note(format!("value {id} {:?} {:?}", old.value(*id), composed(&libraries, &opened).value(*id)))
        });
    }
    for (what, printers) in &found {
        println!("{what}: {} such as {}", printers.len(), printers[0]);
    }
    println!("{count} printers");
    assert!(found.is_empty());
}

const X1C: &str = "Bambu Lab X1 Carbon 0.4 nozzle";

fn choose(catalog: &Catalog, kind: OldKind, name: &str) -> Choice {
    let found = catalog.find(kind, name).unwrap_or_else(|| panic!("no {name}"));
    found.preset().unwrap().into()
}

fn start(catalog: &Catalog, printer: &str) -> Selection {
    catalog.start(choose(catalog, OldKind::Printer, printer)).unwrap()
}

fn read(config: &DynamicConfig) -> Opened {
    open(&official(), Saved { config, presets: &[] }, None).unwrap()
}

/// What the user has of their own does in Orca and here the same.
#[test]
fn presets_of_users_mean_the_same() {
    let vendors = Catalog::new(Library::embedded());
    for name in [
        X1C,
        "Bambu Lab H2D 0.4 nozzle",
        "Bambu Lab A1 mini 0.2 nozzle",
        "Voron 2.4 350 0.6 nozzle",
        "Prusa XL 5T 0.4 nozzle",
        "Sovol SV06 0.4 nozzle",
    ] {
        let begin = start(&vendors, name);
        let folder = tempfile::tempdir().unwrap();
        let (process, filament) = (&begin.process.preset.name, &begin.filaments[0].preset.name);
        let speeds =
            begin.process.preset.config.value(keys::OUTER_WALL_SPEED.id).unwrap().list_len().unwrap();
        let ids = begin.process.preset.config.text(keys::PRINT_EXTRUDER_ID).unwrap_or_default();
        let variants = begin.process.preset.config.text(keys::PRINT_EXTRUDER_VARIANT).unwrap_or_default();
        let list = |text: &str, by: char| -> Vec<String> {
            text.split(by).filter(|one| !one.is_empty()).map(|one| one.trim_matches('"').to_owned()).collect()
        };
        let speeds: Vec<String> =
            (0..speeds).map(|slot| if slot == 1 { "nil".into() } else { (50 + slot).to_string() }).collect();
        let files = [
            serde_json::json!({"type": "machine", "name": "My printer", "from": "User", "inherits": name,
                "z_offset": "-0.03", "retraction_length": ["1.1"], "machine_max_speed_x": ["333", "111"],
                "machine_start_gcode": "G28 ; mine"}),
            serde_json::json!({"type": "process", "name": "My process", "from": "User", "inherits": &**process,
                "wall_loops": "7", "outer_wall_speed": speeds, "print_extruder_id": list(&ids, ','),
                "print_extruder_variant": list(&variants, ';'), "compatible_printers": ["My printer", name]}),
            serde_json::json!({"type": "filament", "name": "My filament", "from": "User", "inherits": &**filament,
                "nozzle_temperature": ["217"], "filament_retraction_length": ["0.3"], "filament_z_hop": ["nil"],
                "filament_vendor": ["Me"], "compatible_printers": ["My printer"]}),
        ];
        let mut catalog = Catalog::open(Library::embedded(), folder.path().join("old")).0;
        let mut libraries = official();
        let own = OwnLibrary::open(folder.path().join("new"), &mut libraries).unwrap();
        for (index, json) in files.iter().enumerate() {
            let path = folder.path().join(format!("{index}.json"));
            fs::write(&path, json.to_string()).unwrap();
            assert_eq!(catalog.import(&path, |_, _| false).unwrap().presets.len(), 1);
            let new = import::read(&path, &libraries).unwrap();
            assert!(new.left_out.is_empty(), "{:?}", new.left_out);
            new.save(&own, &mut libraries).into_iter().for_each(|saved| _ = saved.unwrap());
        }
        let mut old = Selection::new(
            choose(&catalog, OldKind::Printer, "My printer"),
            choose(&catalog, OldKind::Process, "My process"),
            [choose(&catalog, OldKind::Filament, "My filament")],
        );
        old.use_default_bed();
        old.update_flush_volumes();
        let key = |id: &str| OwnLibrary::key(&id.parse().unwrap());
        let setup = Setup {
            printer: PrinterInUse::from(key("my-printer")),
            ..Setup::new(key("my-printer"), key("my-process"), [key("my-filament")])
        };
        let new = libraries.compose(&setup).unwrap().config;
        let old = old.full_config();
        let found: Vec<_> = differences(&old, &new)
            .into_iter()
            .map(|id| format!("{id}: {:?} instead of {:?}", new.value(id), old.value(id)))
            .collect();
        assert!(found.is_empty(), "{name}: {found:#?}");
    }
}

#[test]
fn changes_of_a_project_are_edits() {
    let catalog = Catalog::new(Library::embedded());
    let mut old = start(&catalog, X1C);
    old.add_filament_with_color(choose(&catalog, OldKind::Filament, "Generic PETG"), "#00FF00");
    old.process.set(keys::WALL_LOOPS.id, 5.into()).unwrap();
    old.printer.set(keys::Z_OFFSET.id, 0.02.into()).unwrap();
    let hot: List<i32> =
        old.filaments[1].get(keys::NOZZLE_TEMPERATURE).unwrap().iter().map(|_| 251).collect();
    old.filaments[1].set(keys::NOZZLE_TEMPERATURE.id, hot.to_vec().into()).unwrap();
    let file = old.full_config();
    let opened = read(&file);
    assert!(opened.library.is_none() && opened.followed.is_empty());
    let setup = &opened.setup;
    let ids = |edits: &DynamicConfig| edits.ids().map(|id| id.key()).collect::<Vec<_>>();
    assert_eq!(ids(&setup.printer.edits), ["z_offset"]);
    assert_eq!(ids(&setup.process.edits), ["wall_loops"]);
    assert_eq!(ids(&setup.filaments[0].edits), [""; 0]);
    assert_eq!(ids(&setup.filaments[1].edits), ["nozzle_temperature"]);
    assert_eq!(&*setup.project.get(keys::FILAMENT_COLOUR).unwrap()[1], "#00FF00");
    assert_eq!(differences(&file, &composed(&official(), &opened)), []);
    assert_eq!(opened.presets.len(), 4);
    assert_eq!(opened.presets[3].place, Place::Filament(1));
}

/// Presets change, and what a project does not declare as changed is meant as they are now.
#[test]
fn undeclared_values_are_those_of_the_presets() {
    let catalog = Catalog::new(Library::embedded());
    let mut old = start(&catalog, X1C);
    old.process.set(keys::WALL_LOOPS.id, 5.into()).unwrap();
    let mut file = old.full_config();
    file.set(keys::TOP_SHELL_LAYERS, 9);
    let config = composed(&official(), &read(&file));
    assert_eq!(config.get(keys::WALL_LOOPS), Some(5));
    assert_ne!(config.get(keys::TOP_SHELL_LAYERS), Some(9));
    // Files that declare nothing at all are taken by their word, except for what could do harm.
    file.remove(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
    file.set(keys::MACHINE_START_GCODE, "G28 ; an older one".into());
    let opened = read(&file);
    let config = composed(&official(), &opened);
    assert_eq!(config.get(keys::TOP_SHELL_LAYERS), Some(9));
    assert_eq!(config.get(keys::MACHINE_START_GCODE), old.full_config().get(keys::MACHINE_START_GCODE));
    let [followed] = &*opened.followed else { panic!("{:?}", opened.followed) };
    assert_eq!((followed.id, &followed.place), (keys::MACHINE_START_GCODE.id, &Place::Printer));
}

/// Orca can be made to use a preset where our library has another in its place, which says otherwise.
#[test]
fn presets_out_of_their_place_keep_their_values() {
    let catalog = Catalog::new(Library::embedded());
    let mut old = start(&catalog, "Creality K2 0.4 nozzle");
    // There is `Generic PLA @K2-all` for this nozzle.
    old.filaments[0] = choose(&catalog, OldKind::Filament, "Generic PLA @Creality K2-all");
    let mut file = old.full_config();
    for declares in [false, true] {
        if declares {
            old.filaments[0].set(keys::FILAMENT_FLOW_RATIO.id, vec![0.9].into()).unwrap();
            file = old.full_config();
        }
        let opened = read(&file);
        assert_eq!(opened.followed, []);
        assert!(opened.library.is_none());
        assert_eq!(differences(&file, &composed(&official(), &opened)), []);
    }
    // What nobody has published stays out.
    file.set(keys::FILAMENT_START_GCODE, ["M104 S999".into()].into_iter().collect());
    let opened = read(&file);
    let [followed] = &*opened.followed else { panic!("{:?}", opened.followed) };
    assert_eq!(followed.id, keys::FILAMENT_START_GCODE.id);
}

/// Lines are made for a nozzle, so they follow the preset together with it.
#[test]
fn undeclared_nozzles_take_their_lines_with_them() {
    let catalog = Catalog::new(Library::embedded());
    let first = start(&catalog, X1C).full_config();
    let mut file = first.clone();
    file.remove(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
    file.set(keys::NOZZLE_DIAMETER, vec![0.8].into());
    file.set(keys::OUTER_WALL_LINE_WIDTH, rslicer_config::FloatOrPercent::Value(0.9));
    file.set(keys::LAYER_HEIGHT, 0.4);
    file.set(keys::WALL_LOOPS, 5);
    let opened = read(&file);
    let config = composed(&official(), &opened);
    for id in [keys::NOZZLE_DIAMETER.id, keys::OUTER_WALL_LINE_WIDTH.id, keys::LAYER_HEIGHT.id] {
        assert_eq!(config.value(id), first.value(id), "{id}");
        assert!(opened.followed.iter().any(|one| one.id == id), "{id}");
    }
    assert_eq!(config.get(keys::WALL_LOOPS), Some(5));
    // One that is declared is another nozzle in the same printer.
    file.set(
        keys::DIFFERENT_SETTINGS_TO_SYSTEM,
        ["", "", "nozzle_diameter"].map(Arc::from).into_iter().collect(),
    );
    let opened = read(&file);
    assert_eq!(opened.setup.printer.installed.nozzle, [0.8]);
    assert_eq!(opened.followed, []);
}

#[test]
fn values_from_before_there_were_variants_hold_for_all_of_them() {
    let catalog = Catalog::new(Library::embedded());
    let mut old = start(&catalog, X1C);
    old.add_filament(old.filaments[0].clone());
    let mut file = old.full_config();
    let each = file.get(keys::FILAMENT_EXTRUDER_VARIANT).unwrap().len() / 2;
    for id in [
        keys::FILAMENT_EXTRUDER_VARIANT.id,
        keys::FILAMENT_SELF_INDEX.id,
        keys::PRINTER_EXTRUDER_VARIANT.id,
        keys::PRINT_EXTRUDER_VARIANT.id,
    ] {
        file.remove(id);
    }
    file.set(keys::NOZZLE_TEMPERATURE, [225, 235].into_iter().collect());
    let config = composed(&official(), &read(&file));
    let expected: List<i32> = [vec![225; each], vec![235; each]].concat().into_iter().collect();
    assert_eq!(config.get(keys::NOZZLE_TEMPERATURE), Some(expected));
}

/// Somebody else's presets come as those of the project, with their names and what they build on.
#[test]
fn unknown_presets_are_made_from_the_project() {
    let catalog = Catalog::new(Library::embedded());
    let mut old = start(&catalog, "Voron 2.4 350 0.4 nozzle");
    old.process.set(keys::WALL_LOOPS.id, 5.into()).unwrap();
    let first = old.full_config();
    let named = |parent: bool| {
        let mut file = first.clone();
        let inherits =
            [&*old.process.preset.name, &*old.filaments[0].preset.name, "Voron 2.4 350 0.4 nozzle"];
        let inherits = inherits.map(|name| if parent { name } else { "" });
        file.set(keys::INHERITS_GROUP, inherits.map(Arc::from).into_iter().collect());
        file.set(keys::PRINT_SETTINGS_ID, "Bob's process".into());
        file.set(keys::PRINTER_SETTINGS_ID, "Bob's printer".into());
        file.set(keys::FILAMENT_SETTINGS_ID, [Arc::from("Bob's PLA")].into_iter().collect());
        file
    };
    for parent in [true, false] {
        let file = named(parent);
        let opened = read(&file);
        let library = opened.library.as_ref().unwrap();
        for one in &opened.presets {
            assert!(one.name.starts_with("Bob's") && one.notes.is_empty(), "{one:?}");
            let Origin::Project(key) = &one.origin else { panic!("{one:?}") };
            assert_eq!(key.library, *library.id());
        }
        let process = library.load(Kind::Process, &opened.setup.process.preset.id).unwrap().unwrap();
        assert_eq!(process.extends.is_some(), parent);
        if parent {
            let ids: Vec<_> = process.settings.iter().map(|one| one.id.key()).collect();
            assert_eq!(ids, ["wall_loops"]);
        }
        assert_eq!(differences(&file, &composed(&official(), &opened)), [], "with a parent: {parent}");
        // The same project is the same library.
        assert_eq!(read(&file).library.unwrap().id(), library.id());
    }
}

#[test]
fn projects_can_lack_presets() {
    let catalog = Catalog::new(Library::embedded());
    let libraries = official();
    let base = read(&start(&catalog, X1C).full_config()).setup;
    let mut file = DynamicConfig::new();
    file.set(keys::PRINT_SETTINGS_ID, "0.16mm Optimal @BBL X1C".into());
    file.set(keys::LAYER_HEIGHT, 0.16);
    file.set(keys::FILAMENT_COLOUR, List::default());
    let saved = Saved { config: &file, presets: &[] };
    let error = open(&libraries, saved, None).unwrap_err();
    assert!(
        matches!(&error, OpenError::Incomplete { missing } if *missing == [Kind::Printer, Kind::Filament]),
        "{error:?}"
    );
    let opened = open(&libraries, saved, Some(&base)).unwrap();
    assert_eq!(opened.setup.printer, base.printer);
    assert_eq!(opened.setup.filaments, base.filaments);
    assert_eq!(opened.presets[0].origin, Origin::Kept);
    assert!(matches!(opened.presets[1].origin, Origin::Known(_)));
    assert_eq!(composed(&libraries, &opened).get(keys::LAYER_HEIGHT), Some(0.16));

    // Colours that nobody chose are not empty.
    let mut file = start(&catalog, X1C).full_config();
    file.set(keys::FILAMENT_COLOUR, [Arc::from("")].into_iter().collect());
    let colors = read(&file).setup.project.get(keys::FILAMENT_COLOUR).unwrap();
    assert_eq!(&*colors[0], DEFAULT_COLOR);
    // Nor are there more filaments than can be used.
    let many: List<Arc<str>> = (0..500).map(|_| Arc::from("#FFFFFF")).collect();
    file.set(keys::FILAMENT_COLOUR, many);
    assert!(matches!(
        open(&libraries, Saved { config: &file, presets: &[] }, None),
        Err(OpenError::TooMany { .. })
    ));
}

/// The files of vendors are resolved with those around them, and then recognized.
#[test]
#[ignore = "needs .reference"]
fn files_of_vendors_are_what_is_here() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.reference/orca-v2.5.4/resources/profiles");
    let file = |path: &str| root.join(path);
    for files in [
        [
            "Voron/machine/Voron 2.4 350 0.4 nozzle.json",
            "Voron/process/0.20mm Standard @Voron.json",
            "OrcaFilamentLibrary/filament/Generic PLA @System.json",
        ],
        [
            "BBL/machine/Bambu Lab X1 Carbon 0.4 nozzle.json",
            "BBL/process/0.20mm Standard @BBL X1C.json",
            "BBL/filament/Bambu PLA Basic @BBL X1C.json",
        ],
        [
            "BBL/machine/Bambu Lab H2D 0.4 nozzle.json",
            "BBL/process/0.20mm Standard @BBL H2D.json",
            "BBL/filament/Bambu PLA Basic @BBL H2D.json",
        ],
    ] {
        let paths = files.map(file);
        let mut libraries = official();
        let files = load_files(&libraries, &paths.each_ref().map(|path| &**path)).unwrap();
        let notes: Vec<_> = files.presets.iter().map(|one| (&one.name, &one.key, &one.notes)).collect();
        assert!(
            files.library.is_none(),
            "{notes:?} {:?}",
            files.library.map(|library| {
                let text = |one: &rslicer_presets::Entry| {
                    library.text(one.kind(), &one.id).unwrap().unwrap().into_owned()
                };
                library.entries().iter().map(text).collect::<String>()
            })
        );
        let load = |path: &std::path::Path| {
            Arc::new(rslicer_orca::load_file(path, Library::embedded()).unwrap().preset)
        };
        let mut old = Selection::new(load(&paths[0]), load(&paths[1]), [load(&paths[2])]);
        old.use_default_bed();
        old.update_flush_volumes();
        let [printer, process, filament] = &*files.presets else { panic!() };
        let mut setup = Setup::new(printer.key.clone(), process.key.clone(), [filament.key.clone()]);
        setup.printer.installed = printer.installed.clone();
        files.library.iter().for_each(|library| _ = libraries.insert(library.clone()));
        assert_eq!(differences(&old.full_config(), &libraries.compose(&setup).unwrap().config), []);
    }
}

#[test]
fn files_come_as_a_library() {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        let path = folder.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    };
    write(
        "Shop.json",
        r#"{"machine_list": [{"name": "base", "sub_path": "machine/base.json"}, {"name": "Shop One 0.4 nozzle", "sub_path": "machine/one.json"}]}"#,
    );
    write(
        "Shop/machine/base.json",
        r#"{"type": "machine", "name": "base", "from": "system", "instantiation": "false",
        "printable_area": ["0x0", "200x0", "200x200", "0x200"], "machine_start_gcode": "G28", "retraction_length": ["0.6"]}"#,
    );
    let printer = write(
        "Shop/machine/one.json",
        r#"{"type": "machine", "name": "Shop One 0.4 nozzle", "from": "system", "inherits": "base",
        "instantiation": "true", "printer_model": "Shop One", "nozzle_diameter": ["0.4"], "printer_variant": "0.4"}"#,
    );
    let filament = write(
        "mine.json",
        r#"{"type": "filament", "name": "Mine", "from": "User", "inherits": "Generic PLA @System",
        "nozzle_temperature": ["199"]}"#,
    );
    let process =
        write("known.json", r#"{"type": "process", "name": "0.20mm Standard @Voron", "from": "User"}"#);
    let mut libraries = official();
    let files = load_files(&libraries, &[&filament, &printer, &process]).unwrap();
    let library = files.library.clone().unwrap();
    assert!(files.presets.iter().zip([&filament, &printer, &process]).all(|(one, path)| one.path == *path));
    let [filament, printer, process] = &*files.presets else { panic!() };
    assert_eq!(process.key.library.as_str(), "rslicer");
    libraries.insert(library);
    let setup = Setup::new(printer.key.clone(), process.key.clone(), [filament.key.clone()]);
    let config = libraries.compose(&setup).unwrap().config;
    assert_eq!(config.get(keys::RETRACTION_LENGTH).unwrap()[0], 0.6);
    assert_eq!(&*config.get(keys::PRINTER_MODEL).unwrap(), "Shop One");
    assert_eq!(config.get(keys::NOZZLE_TEMPERATURE).unwrap()[0], 199);
    let lost =
        write("lost.json", r#"{"type": "filament", "name": "Lost", "from": "User", "inherits": "Nothing"}"#);
    let error = load_files(&libraries, &[&lost]).unwrap_err();
    assert!(error.to_string().contains("Nothing"), "{error}");
}

fn described(opened: &Opened) -> Described {
    let mut libraries = official();
    opened.library.iter().for_each(|library| _ = libraries.insert(library.clone()));
    describe(&libraries, &opened.setup, &libraries.compose(&opened.setup).unwrap()).unwrap()
}

/// What Orca wrote, opened and saved again, says the same about its presets.
#[test]
fn orca_finds_its_presets_again() {
    let catalog = Catalog::new(Library::embedded());
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for printer in catalog.presets(OldKind::Printer).into_iter().step_by(11) {
        let old = catalog.start(printer.preset().unwrap()).unwrap().full_config();
        let new = described(&read(&old));
        let mut note = |what: String| found.entry(what).or_default().push(printer.name().to_owned());
        for (kind, json) in &new.presets {
            note(format!("{kind} {json}"));
        }
        for id in [
            keys::PRINTER_SETTINGS_ID.id,
            keys::PRINT_SETTINGS_ID.id,
            keys::FILAMENT_SETTINGS_ID.id,
            keys::INHERITS_GROUP.id,
            keys::PRINTER_VARIANT.id,
        ] {
            // Some are the same under two names.
            let is_process = id == keys::PRINT_SETTINGS_ID.id;
            let same = |name: &str| {
                Some(Names::get().find(Kind::Process, name).filter(|_| is_process)?.name.clone())
            };
            let value = |config: &DynamicConfig| config.value(id).unwrap_or(id.default_value()).clone();
            let known = [&old, &new.options].map(|config| same(&config.text(id).unwrap_or_default()));
            if let [Some(one), Some(other)] = known
                && Names::get().find(Kind::Process, &one).map(|one| &one.id)
                    == Names::get().find(Kind::Process, &other).map(|one| &one.id)
            {
                continue;
            }
            // One printer calls its nozzle `0.8HS`.
            if id == keys::PRINTER_VARIANT.id && old.text(id).is_some_and(|text| text.ends_with("HS")) {
                continue;
            }
            if value(&old) != value(&new.options) {
                note(format!("{id} {:?} {:?}", value(&old), value(&new.options)));
            }
        }
        // It would not offer the process otherwise.
        let printers = new.options.get(keys::PRINT_COMPATIBLE_PRINTERS).unwrap_or_default();
        if !printers.is_empty() && !printers.iter().any(|one| **one == *printer.name()) {
            note("lacks its own printer".into());
        }
    }
    for (what, printers) in &found {
        println!("{what}: {} such as {}", printers.len(), printers[0]);
    }
    assert!(found.is_empty());
}

/// Presets of users go along, and come back as they were.
#[test]
fn own_presets_go_to_orca_and_back() {
    let catalog = Catalog::new(Library::embedded());
    for name in ["Voron 2.4 350 0.4 nozzle", "Bambu Lab H2D 0.4 nozzle", X1C] {
        let mut old = start(&catalog, name);
        old.process.set(keys::WALL_LOOPS.id, 5.into()).unwrap();
        old.printer.set(keys::Z_OFFSET.id, 0.02.into()).unwrap();
        let mut file = old.full_config();
        let inherits = [&*old.process.preset.name, &*old.filaments[0].preset.name, name];
        file.set(keys::INHERITS_GROUP, inherits.map(Arc::from).into_iter().collect());
        file.set(keys::PRINT_SETTINGS_ID, "Bob's process".into());
        file.set(keys::PRINTER_SETTINGS_ID, "Bob's printer".into());
        file.set(keys::FILAMENT_SETTINGS_ID, [Arc::from("Bob's PLA")].into_iter().collect());
        let first = read(&file);
        let sent = described(&first);
        assert_eq!(sent.presets.len(), 3);
        let options = &sent.options;
        assert_eq!(&*options.get(keys::PRINTER_SETTINGS_ID).unwrap(), "Bob's printer");
        assert_eq!(options.get(keys::INHERITS_GROUP), file.get(keys::INHERITS_GROUP));
        assert_eq!(
            options.get(keys::DIFFERENT_SETTINGS_TO_SYSTEM),
            file.get(keys::DIFFERENT_SETTINGS_TO_SYSTEM)
        );
        let process = &sent.presets.iter().find(|(kind, _)| *kind == Kind::Process).unwrap().1;
        let process: serde_json::Value = serde_json::from_str(process).unwrap();
        assert_eq!(process["wall_loops"], "5");
        assert_eq!(process["compatible_printers"][0], "Bob's printer");
        assert!(process.get("layer_height").is_none(), "{process}");

        let mut project = composed(&official(), &first);
        project.apply(options);
        let presets: Vec<_> = sent.presets.iter().map(|(kind, json)| (*kind, &**json)).collect();
        let second = open(&official(), Saved { config: &project, presets: &presets }, None).unwrap();
        assert_eq!(second.followed, []);
        for one in &second.presets {
            assert!(matches!(one.origin, Origin::Project(_)) && one.name.starts_with("Bob's"), "{one:?}");
        }
        let setup = &second.setup;
        assert!(setup.process.edits.is_empty() && setup.printer.edits.is_empty(), "{setup:?}");
        assert_eq!(differences(&project, &composed(&official(), &second)), []);
        // Orca reads each preset the same with its parent.
        let folder = tempfile::tempdir().unwrap();
        for (index, (_, json)) in presets.iter().enumerate() {
            let path = folder.path().join(format!("{index}.json"));
            fs::write(&path, json).unwrap();
            rslicer_orca::load_file(&path, Library::embedded()).unwrap();
        }
    }
}
