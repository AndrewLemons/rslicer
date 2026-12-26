//! Files and projects in the way of Orca, without its profiles.

use std::fs;

use rslicer_config::{Lookup, keys};
use rslicer_orca::describe::describe;
use rslicer_orca::open::{Origin, Saved, load_files, open};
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
    assert_eq!(&*config.get(keys::PRINTER_MODEL).unwrap(), "Shop One");
    assert_eq!(config.get(keys::NOZZLE_TEMPERATURE).unwrap()[0], 199);
    let lost =
        write("lost.json", r#"{"type": "filament", "name": "Lost", "from": "User", "inherits": "Nothing"}"#);
    let error = load_files(&libraries, &[&lost]).unwrap_err();
    assert!(error.to_string().contains("Nothing"), "{error}");
}
