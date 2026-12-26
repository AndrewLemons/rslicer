//! Files and projects in the way of Orca, without its profiles.

use std::fs;

use rslicer_config::enums::HostType;
use rslicer_config::{Lookup, keys};
use rslicer_orca::describe::{Described, describe, describe_stated};
use rslicer_orca::open::{Origin, Saved, load_files, open};
use rslicer_presets::trust::Place;
use rslicer_presets::{Libraries, PresetId, PresetKey, Setup};

fn official() -> Libraries {
    let mut libraries = Libraries::new();
    libraries.insert(rslicer_library::official());
    libraries
}

/// What we say to Orca is enough to know the presets and their changes again.
#[test]
fn projects_for_orca_can_be_opened() {
    let libraries = official();
    for printer in ["bambu/p1s", "bambu/h2d", "voron/2.4-350"] {
        let library = rslicer_library::official().id().clone();
        let key = PresetKey { library, id: PresetId::new(printer).unwrap() };
        let mut setup = libraries.start(key.into()).unwrap();
        setup.process.edits.set(keys::WALL_LOOPS, 7);
        let composition = libraries.compose(&setup).unwrap();
        let described = describe(&libraries, &setup, &composition).unwrap();
        assert!(described.presets.is_empty(), "Orca has them");
        let mut config = composition.config;
        config.apply(&described.options);
        let opened = open(&libraries, Saved { config: &config, presets: &[] }, None).unwrap();
        assert!(opened.presets.iter().all(|one| matches!(one.origin, Origin::Known(_))), "{opened:?}");
        // It also says which nozzles the printer has where the setup means the usual ones.
        assert_eq!(opened.setup.printer.preset, setup.printer.preset);
        assert!(opened.setup.printer.edits.is_empty());
        assert_eq!(opened.setup.process, setup.process);
        assert_eq!(opened.setup.filaments, setup.filaments);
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
    assert_eq!(&*config.get(keys::BOOKKEEPING_PRINTER_MODEL).unwrap(), "Shop One");
    assert_eq!(config.get(keys::TEMPERATURE_NOZZLE).unwrap()[0], 199);
    let lost =
        write("lost.json", r#"{"type": "filament", "name": "Lost", "from": "User", "inherits": "Nothing"}"#);
    let error = load_files(&libraries, &[&lost]).unwrap_err();
    assert!(error.to_string().contains("Nothing"), "{error}");
}

fn start(libraries: &Libraries, printer: &str) -> Setup {
    let library = rslicer_library::official().id().clone();
    libraries.start(PresetKey { library, id: PresetId::new(printer).unwrap() }.into()).unwrap()
}

fn described(libraries: &Libraries, setup: &Setup) -> Described {
    describe(libraries, setup, &libraries.compose(setup).unwrap()).unwrap()
}

/// The command line and the settings of a model change all presets of a kind at once.
#[test]
fn changes_of_the_project_are_changes_of_its_presets() {
    let libraries = official();
    let mut setup = start(&libraries, "voron/2.4-350");
    setup.filaments.push(setup.filaments[0].clone());
    let usual = libraries.compose(&setup).unwrap().config.get(keys::FLOW_RATIO).unwrap()[0];
    setup.project.set(keys::WALL_LOOPS, 7);
    setup.project.set(keys::FLOW_RATIO, vec![usual, 0.5].into());
    setup.project.set(keys::Z_HOP_HEIGHT, vec![1.25].into());
    // These belong to no preset.
    setup.project.set(keys::PROJECT_FLUSH_MULTIPLIER, vec![0.5].into());
    let changed = described(&libraries, &setup).options.get(keys::BOOKKEEPING_CHANGED_SETTINGS).unwrap();
    let changed: Vec<&str> = changed.iter().map(|one| &**one).collect();
    assert_eq!(changed, ["wall_loops", "", "filament_flow_ratio", "z_hop"]);
}

#[test]
fn presets_are_for_the_printers_that_orca_names() {
    let libraries = official();
    let options = described(&libraries, &start(&libraries, "voron/2.4-350")).options;
    // Ours is for what all of these are based on.
    let printers = options.get(keys::BOOKKEEPING_PROCESS_COMPATIBLE_PRINTERS).unwrap();
    for name in ["Voron 2.4 250 0.4 nozzle", "Voron 2.4 350 0.4 nozzle", "Voron Trident 300 0.4 nozzle"] {
        assert!(printers.iter().any(|one| &**one == name), "{name} in {printers:?}");
    }
    // Orca's own id. What a printer of Bambu Lab calls it is only for that printer.
    let options = described(&libraries, &start(&libraries, "bambu/p1s")).options;
    assert_eq!(&*options.get(keys::BOOKKEEPING_FILAMENT_IDS).unwrap()[0], "OFoiVqVM");
    let options = described(&libraries, &start(&libraries, "creality/k2")).options;
    assert_eq!(options.get(keys::CONNECTION_HOST_TYPE), Some(HostType::CrealityPrint));
    assert_eq!(&*options.get(keys::CONNECTION_AGENT).unwrap(), "crealityprint");
}

/// Orca's configuration of the files of a vendor has what is in the files, even where the library knows better.
#[test]
fn files_of_a_vendor_are_described_as_they_are() {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        let path = folder.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    };
    write(
        "Voron.json",
        r#"{"machine_list": [{"name": "Voron 2.4 350 0.4 nozzle", "sub_path": "machine/v.json"}],
        "process_list": [{"name": "0.20mm Standard @Voron", "sub_path": "process/p.json"}]}"#,
    );
    let printer = write(
        "Voron/machine/v.json",
        r#"{"type": "machine", "name": "Voron 2.4 350 0.4 nozzle", "from": "system", "instantiation": "true",
        "printer_model": "Voron 2.4 350", "nozzle_diameter": ["0.4"], "printer_variant": "0.4",
        "default_print_profile": "Mine of old"}"#,
    );
    let process = write(
        "Voron/process/p.json",
        r#"{"type": "process", "name": "0.20mm Standard @Voron", "from": "system", "instantiation": "true",
        "layer_height": "0.2", "compatible_printers": ["Voron 2.4 350 0.4 nozzle", "A Voron of old"]}"#,
    );
    let mut libraries = official();
    let files = load_files(&libraries, &[&printer, &process]).unwrap();
    files.library.clone().map(|library| libraries.insert(library));
    let filament = start(&libraries, "voron/2.4-350").filaments[0].preset.clone();
    let [printer, process] = &*files.presets else { panic!() };
    let mut setup = Setup::new(printer.key.clone(), process.key.clone(), [filament]);
    let describe = |setup: &Setup| {
        let composition = libraries.compose(setup).unwrap();
        describe_stated(&libraries, setup, &composition, &files.stated).unwrap().options
    };
    let options = describe(&setup);
    let printers = options.get(keys::BOOKKEEPING_PROCESS_COMPATIBLE_PRINTERS).unwrap();
    assert_eq!(
        printers.iter().map(|one| &**one).collect::<Vec<_>>(),
        ["Voron 2.4 350 0.4 nozzle", "A Voron of old"]
    );
    assert_eq!(&*options.get(keys::BOOKKEEPING_DEFAULT_PROCESS).unwrap(), "Mine of old");
    assert_eq!(&*options.get(keys::BOOKKEEPING_PRINTER_PRESET).unwrap(), "Voron 2.4 350 0.4 nozzle");
    assert_eq!(&*options.get(keys::BOOKKEEPING_PROCESS_PRESET).unwrap(), "0.20mm Standard @Voron");
    // They say nothing about other printers.
    setup.printer = start(&libraries, "bambu/p1s").printer;
    assert_ne!(
        options.get(keys::BOOKKEEPING_DEFAULT_PROCESS),
        describe(&setup).get(keys::BOOKKEEPING_DEFAULT_PROCESS)
    );
}

/// A project that says what it changes has the rest from the presets, which may have changed since.
#[test]
fn differences_that_a_project_does_not_declare_are_told() {
    let libraries = official();
    let mut setup = start(&libraries, "voron/2.4-350");
    setup.process.edits.set(keys::WALL_LOOPS, 7);
    let mut config = libraries.compose(&setup).unwrap().config;
    config.apply(&described(&libraries, &setup).options);
    config.set(keys::TOP_SHELL_LAYERS, 11);
    config
        .set_value(keys::PROJECT_CUTTER_PATH.id, config.value(keys::BED_PRINTABLE_AREA.id).unwrap().clone())
        .unwrap();
    let opened = open(&libraries, Saved { config: &config, presets: &[] }, None).unwrap();
    assert_eq!(opened.setup.process.edits, setup.process.edits);
    let told: Vec<_> = opened.followed.iter().map(|one| (&one.place, one.id)).collect();
    let cutter = (&Place::Project, keys::PROJECT_CUTTER_PATH.id);
    assert_eq!(told, [cutter, (&Place::Process, keys::TOP_SHELL_LAYERS.id)]);
    assert_eq!(opened.followed[1].saved, 11.into());
    // Without any declaration nobody knows what is a change, so that all are.
    config.remove(keys::BOOKKEEPING_CHANGED_SETTINGS);
    let opened = open(&libraries, Saved { config: &config, presets: &[] }, None).unwrap();
    assert_eq!(opened.setup.process.edits.get(keys::TOP_SHELL_LAYERS), Some(11));
}
