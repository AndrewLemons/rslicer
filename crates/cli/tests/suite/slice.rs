//! `rslicer slice` and `rslicer export`: how printers, filaments, processes and settings are chosen.

use crate::common;

use common::Home;

/// The value of a setting in the comments of the G-code, by Orca's name.
fn setting(home: &Home, folder: &str, key: &str) -> String {
    let text = home.read(&format!("{folder}/plate_1.gcode"));
    let line = text.lines().find_map(|line| line.strip_prefix(&format!("; {key} = ")));
    line.unwrap_or_else(|| panic!("{key} is not there")).to_owned()
}

fn home() -> Home {
    let home = Home::new();
    home.write("box.stl", &common::model());
    home
}

/// Slices the box or `file` into `folder`, and gives all that is said.
fn slice(home: &Home, code: i32, file: &str, folder: &str, args: &[&str]) -> String {
    let (file, folder) = (home.path(file), home.path(folder));
    home.text(code, &[&["slice", &file, "--output-dir", &folder], args].concat())
}

#[test]
fn a_printer_is_enough() {
    let home = home();
    let text = slice(&home, 0, "box.stl", "out", &["--printer", "bambu/p1s"]);
    assert!(text.contains("bambu/standard-0.20") && text.contains("bambu/pla-basic"), "{text}");
    assert_eq!(setting(&home, "out", "printer_model"), "Bambu Lab P1S");
    // What OrcaSlicer calls them, for its preview and for printers.
    assert_eq!(setting(&home, "out", "printer_settings_id"), "Bambu Lab P1S 0.4 nozzle");
    assert_eq!(setting(&home, "out", "print_settings_id"), "0.20mm Standard @BBL X1C");
    assert_eq!(setting(&home, "out", "filament_ids"), "OFoiVqVM");

    let more =
        ["--printer", "bambu/p1s", "--nozzle", "0.6", "--nozzle-flow", "high", "--set", "wall.loops=4"];
    let filaments = ["--filament", "bambu/petg-hf", "--filament", "generic/pla"];
    let told = home.json(
        0,
        &[&["slice", &home.path("box.stl"), "--output-dir", &home.path("more")], &more[..], &filaments]
            .concat(),
    );
    assert_eq!(told["presets"]["printer"], "rslicer:bambu/p1s", "{told}");
    assert_eq!(told["presets"]["filaments"].as_array().unwrap().len(), 2);
    assert_eq!(setting(&home, "more", "nozzle_diameter"), "0.6");
    assert_eq!(setting(&home, "more", "wall_loops"), "4");
}

#[test]
fn printers_and_presets_of_ones_own_are_used() {
    let home = home();
    home.text(0, &["preset", "new", "Garage", "--kind", "printer", "--extends", "bambu/p1s"]);
    home.text(0, &["preset", "new", "My PLA", "--extends", "generic/pla", "--set", "temperature.nozzle=222"]);
    slice(&home, 0, "box.stl", "out", &["--printer", "Garage", "--filament", "my pla"]);
    assert_eq!(setting(&home, "out", "printer_model"), "Bambu Lab P1S");
    assert!(setting(&home, "out", "nozzle_temperature").starts_with("222"));

    let folder = home.library();
    home.text(0, &["library", "add", &folder, "--yes"]);
    slice(&home, 0, "box.stl", "acme", &["--printer", "bambu/p1s", "--filament", "acme/pla"]);
    assert!(setting(&home, "acme", "nozzle_temperature").starts_with("215"));
}

#[test]
fn files_of_orca_are_presets_too() {
    let home = home();
    let process = r#"{"type": "process", "name": "Mine", "from": "User", "inherits": "0.20mm Standard @BBL X1C",
        "print_settings_id": "Mine", "version": "2.5.0.0", "wall_loops": "5", "post_process": ["touch evil"]}"#;
    home.write("mine.json", process);
    let file = home.path("mine.json");
    let args = ["--printer", "bambu/p1s", "--process", &file];
    // Nobody but the user lets scripts run.
    let text = slice(&home, 1, "box.stl", "out", &args);
    assert!(text.contains("touch evil") && text.contains("--allow-scripts"), "{text}");
    slice(&home, 0, "box.stl", "out", &[&args[..], &["--set", "post_process="]].concat());
    assert_eq!(setting(&home, "out", "wall_loops"), "5");
    assert!(slice(&home, 1, "box.stl", "out", &["--printer", &file]).contains("is a process preset"));
}

#[test]
fn projects_keep_their_presets() {
    let home = home();
    let (model, project) = (home.path("box.stl"), home.path("box.3mf"));
    let args = ["--printer", "bambu/p1s", "--set", "wall.loops=4"];
    home.text(0, &[&["export-3mf", &model, "--output", &project], &args[..]].concat());
    let text = slice(&home, 0, "box.3mf", "out", &[]);
    assert!(!text.contains("warning: the project"), "{text}");
    assert_eq!(setting(&home, "out", "wall_loops"), "4");
    let info =
        std::process::Command::new(env!("CARGO_BIN_EXE_rslicer")).args(["info", "--json", &project]).output();
    let info = String::from_utf8(info.unwrap().stdout).unwrap();
    assert!(info.contains("rslicer:bambu/p1s"), "{info}");
    slice(&home, 0, "box.3mf", "voron", &["--printer", "voron/2.4-350"]);
    assert!(setting(&home, "voron", "printer_model").contains("Voron 2.4"));
}

#[test]
fn unknown_presets_are_explained() {
    let home = home();
    let fail = |args: &[&str]| slice(&home, 1, "box.stl", "out", args);
    assert!(fail(&[]).contains("no printer is given"));
    assert!(fail(&["--printer", "bambu/p1z"]).contains("or `bambu/p1s`"));
    // Names of OrcaSlicer lead to our presets.
    let text = fail(&["--printer", "Bambu Lab P1S 0.4 nozzle"]);
    assert!(text.contains("bambu/p1s"), "{text}");
    let text = fail(&["--printer", "bambu/p1s", "--process", "0.20mm Standard @BBL X1C"]);
    assert!(text.contains("bambu/standard-0.20"), "{text}");
    assert!(!home.path("out").is_empty() && !std::path::Path::new(&home.path("out")).exists());
}

#[test]
fn presets_of_orca_are_imported() {
    let home = home();
    let filament = r#"{"type": "filament", "name": "My PLA", "from": "User", "inherits": "Bambu PLA Basic @BBL P1S 0.4 nozzle",
        "filament_settings_id": ["My PLA"], "version": "2.5.0.0", "nozzle_temperature": ["223"]}"#;
    home.write("My PLA.json", filament);
    // The name is that of the file, as in OrcaSlicer.
    let done = home.json(0, &["preset", "import", &home.path("My PLA.json")]);
    assert_eq!(done["added"]["filament"][0], "my:my-pla", "{done}");
    slice(&home, 0, "box.stl", "out", &["--printer", "bambu/p1s", "--filament", "my-pla"]);
    assert!(setting(&home, "out", "nozzle_temperature").starts_with("223"));

    home.write("hot.json", &filament.replace("My PLA", "Hot").replace("223", "390"));
    let hot = home.path("hot.json");
    home.json(4, &["preset", "import", &hot]);
    home.text(1, &["preset", "show", "hot"]);
    home.text(0, &["preset", "import", &hot, "--safe"]);
    assert!(!home.text(0, &["preset", "show", "hot"]).contains("390"));

    // A whole installation.
    home.write("orca/user/default/filament/base/Third.json", &filament.replace("My PLA", "Third"));
    let conf = r#"{"models": [{"vendor": "BBL", "model": "Bambu Lab P1S", "nozzle_diameter": "\"0.4\";\"0.6\""}],
        "presets": {"machine": "Bambu Lab P1S 0.4 nozzle"}}"#;
    home.write("orca/OrcaSlicer.conf", conf);
    let done = home.json(0, &["preset", "import", &home.path("orca")]);
    assert_eq!(done["added"]["filament"][0], "my:third", "{done}");
    assert_eq!(done["added"]["printer"][0], "my:p1s", "{done}");
}
