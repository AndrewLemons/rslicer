//! The first run, the library, calibrations, questions and messages.

use egui::accesskit::Role;
use rslicer_app::state::library::LibraryPage;

use super::*;

pub const SCREENS: &[Screen] = &[
    ("first-run", NORMAL, false, |_| {}),
    ("first-run-dark", NORMAL, true, |_| {}),
    ("first-run-small", SMALL, false, |_| {}),
    ("first-run-maker", NORMAL, false, |app| app.shell.workspace.adding.maker = Some("Bambu Lab".into())),
    ("first-run-maker-dark", NORMAL, true, |app| app.shell.workspace.adding.maker = Some("Creality".into())),
    ("first-run-found", NORMAL, false, |app| app.shell.workspace.adding.query = "ender 3".into()),
    ("first-run-nothing", NORMAL, false, |app| app.shell.workspace.adding.query = "qqqzz".into()),
    ("first-run-printer", NORMAL, false, chosen),
    ("first-run-printer-dark", NORMAL, true, chosen),
    ("first-run-printer-small", SMALL, false, chosen),
    ("first-run-scaled", [1800.0, 1200.0], false, |app| app.shell.workspace.prefs.scale = 2.0),
    ("add-printer-name-taken", NORMAL, false, |app| {
        set_up(app);
        app.shell.workspace.show(Surface::Sheet(Sheet::Library(LibraryTab::Printers)));
        let model = p1s(app);
        app.shell.workspace.begin_adding_model(&model);
        app.shell.workspace.adding.new.as_mut().unwrap().name = "Workshop".into();
    }),
    ("lib-printers", NORMAL, false, |app| {
        set_up(app);
        app.shell.workspace.add_printer(&parse_key("rslicer:prusa/mk4s").unwrap(), None, &Default::default());
        list(app, LibraryTab::Printers);
    }),
    ("lib-filaments", NORMAL, false, filaments),
    ("lib-filaments-dark", NORMAL, true, filaments),
    ("lib-filaments-small", SMALL, false, filaments),
    ("lib-filaments-compact", NORMAL, false, |app| {
        app.shell.workspace.prefs.density = Density::Compact;
        filaments(app);
    }),
    ("lib-filaments-all", NORMAL, false, |app| {
        filaments(app);
        app.shell.workspace.library.shows_all = true;
    }),
    ("lib-quality", NORMAL, false, |app| {
        set_up(app);
        app.shell.workspace.set_setting(&Target::Print, "wall.loops", Some("4"), None);
        app.shell.workspace.save_preset(Scope::Print, 0, Some(("Strong hooks", Offered::Model)));
        list(app, LibraryTab::Quality);
    }),
    ("lib-search", NORMAL, false, |app| {
        filaments(app);
        app.shell.workspace.library.query = "petg".into();
    }),
    ("lib-search-nothing", NORMAL, false, |app| {
        filaments(app);
        app.shell.workspace.library.query = "qqqzz".into();
    }),
    ("lib-menu", NORMAL, false, filaments),
    ("lib-rename-dark", NORMAL, true, filaments),
    ("lib-mistakes", NORMAL, false, damaged),
    ("lib-mistakes-list-dark", NORMAL, true, |app| {
        damaged(app);
        app.shell.workspace.library.page = Some(LibraryPage::Mistakes);
    }),
    ("lib-report", NORMAL, false, |app| {
        set_up(app);
        list(app, LibraryTab::Filaments);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("From Kim.zip");
        std::fs::write(&path, incoming()).unwrap();
        app.shell.workspace.import_presets(&path);
        settle_work(app);
    }),
    ("libraries", NORMAL, false, libraries),
    ("libraries-dark", NORMAL, true, libraries),
    ("libraries-update-dark", NORMAL, true, updated),
    ("libraries-update-review", NORMAL, false, |app| {
        updated(app);
        let id = app.shell.workspace.shelf.reviews[0].pending.id.clone();
        let page = LibraryPage::Review(id, false);
        app.shell.workspace.library.page = Some(page);
    }),
    ("libraries-offline", NORMAL, false, |app| {
        libraries(app);
        app.shell.workspace.say_offline(&["presets.example.org".into()]);
    }),
    ("libraries-review", NORMAL, false, review),
    ("libraries-review-dark", NORMAL, true, review),
    ("libraries-review-small", SMALL, false, review),
    ("libraries-share", NORMAL, false, |app| {
        libraries(app);
        app.shell.workspace.library.page = Some(LibraryPage::Share { name: "Kim’s filaments".into() });
    }),
    ("libraries-create-dark", NORMAL, true, |app| {
        libraries(app);
        app.shell.workspace.library.page =
            Some(LibraryPage::Create { name: String::new(), author: String::new() });
    }),
    ("calibrate", NORMAL, false, calibrate),
    ("calibrate-dark", NORMAL, true, |app| {
        calibrate(app);
        app.shell.workspace.calibrating.choose(Calibration::PressureAdvance);
    }),
    ("calibrate-flow", NORMAL, false, |app| {
        calibrate(app);
        app.shell.workspace.calibrating.choose(Calibration::FlowRate);
    }),
    ("calibrate-small", SMALL, false, |app| {
        calibrate(app);
        app.shell.workspace.calibrating.choose(Calibration::Tolerance);
    }),
    ("calibrated", NORMAL, false, |app| calibrated(app, Calibration::PressureAdvance)),
    ("calibrated-dark", NORMAL, true, |app| calibrated(app, Calibration::Temperature)),
    ("ask-remove", NORMAL, false, |app| {
        model(app);
        let (id, name) = ("a".into(), "Workshop P1S".into());
        app.shell.workspace.ask(Pending::RemovePrinter { id, name });
    }),
    ("ask-new-small", SMALL, false, |app| {
        model(app);
        app.shell.workspace.ask(Pending::New);
    }),
    ("toast-one", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.note(NoteKind::Info, "Deleted 3 objects", Some(NoteAction::Undo));
    }),
    ("toast-long-dark", NORMAL, true, |app| {
        model(app);
        let path = "/Volumes/Shared/Projects/2026/A very long name of a folder/Bracket for the shelf in the kitchen, \
                    version 12 (final).step";
        let reason = "the file ends too early, after 2,048 of 81,920 bytes";
        app.shell.workspace.fail_with("open", std::path::Path::new(path), reason);
    }),
];

pub fn has(name: &str) -> bool {
    SCREENS.iter().any(|screen| screen.0 == name)
}

/// What a click shows.
pub fn act(name: &str, harness: &mut Harness<'static, App>) {
    harness.run_steps(12);
    match name {
        "lib-menu" => harness.get_by_label("Actions for Dried PETG").click(),
        "lib-rename-dark" => {
            harness.get_by_label("Actions for Dried PETG").click();
            harness.run_steps(6);
            harness.get_by_role_and_label(Role::MenuItem, "Rename…").click();
        }
        _ => {}
    }
    harness.run_steps(24);
}

fn p1s(app: &App) -> rslicer_app::state::models::Model {
    app.shell.workspace.shelf.models().get(&parse_key(P1S).unwrap()).unwrap().clone()
}

fn chosen(app: &mut App) {
    let model = p1s(app);
    app.shell.workspace.adding.choose(&model);
}

fn list(app: &mut App, tab: LibraryTab) {
    settle_work(app);
    app.shell.workspace.notes.clear();
    app.shell.workspace.show(Surface::Sheet(Sheet::Library(tab)));
}

fn filaments(app: &mut App) {
    set_up(app);
    app.shell.workspace.set_setting(&Target::Filament(1), "flow.ratio", Some("0.97"), None);
    list(app, LibraryTab::Filaments);
}

/// The one that waits is a new version of a library in use.
fn updated(app: &mut App) {
    libraries(app);
    let review = &mut app.shell.workspace.shelf.reviews[0];
    review.current = Some("1.1".into());
    review.changed = review.new.split_off(1);
}

fn review(app: &mut App) {
    libraries(app);
    let id = app.shell.workspace.shelf.reviews[0].pending.id.clone();
    app.shell.workspace.library.page = Some(LibraryPage::Review(id, false));
}

/// Somebody edited files of presets, and not all of them well.
fn damaged(app: &mut App) {
    set_up(app);
    let folder = app.shell.workspace.shelf.own_folder().join("filaments");
    let text = |id: &str, name: &str, parent: &str, settings: &str| {
        format!(
            "schema = 1\nkind = \"filament\"\nid = \"{id}\"\nname = \"{name}\"\nextends = \"{parent}\"\n\n[settings]\n{settings}\n"
        )
    };
    let petg = "rslicer:bambu/petg-basic";
    std::fs::create_dir_all(folder.join("old")).unwrap();
    std::fs::write(folder.join("old/silk.toml"), text("silk", "Silk", petg, "flow.ratio = 0.98")).unwrap();
    std::fs::write(folder.join("lost.toml"), text("lost", "Lost", "rslicer:nobody/pla", "")).unwrap();
    std::fs::write(folder.join("odd.toml"), text("odd", "Odd", petg, "flow.ratoi = 0.98")).unwrap();
    app.shell.workspace.arrange_libraries(Task::Look);
    list(app, LibraryTab::Filaments);
}

/// Presets of another program, some of which cannot be taken over as they are.
fn incoming() -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    let preset = |name: &str, more: &str| {
        format!(
            "{{\"type\": \"filament\", \"from\": \"User\", \"name\": \"{name}\", \"inherits\": \"Bambu PLA Basic @BBL X1C\", \
             \"version\": \"2.0.0.0\"{more}}}"
        )
    };
    for (file, text) in [
        ("Kim PLA.json", preset("Kim PLA", ", \"nozzle_temperature\": [\"215\"]")),
        ("Kim fast.json", preset("Kim fast", ", \"nozzle_temperature\": [\"340\"], \"a_new_thing\": \"1\"")),
        ("broken.json", "{\"type\": ".to_owned()),
    ] {
        zip.start_file(file, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn calibrate(app: &mut App) {
    set_up(app);
    app.shell.workspace.show(Surface::Sheet(Sheet::Calibrate));
}

fn calibrated(app: &mut App, kind: Calibration) {
    set_up(app);
    let w = &mut app.shell.workspace;
    w.calibrating.choose(kind);
    w.add_test();
    let reading = match kind {
        Calibration::PressureAdvance => rslicer_app::state::calibrating::Reading::Height(20.0),
        _ => rslicer_app::state::calibrating::Reading::Piece(3),
    };
    let plate = w.plate();
    w.calibrating.read(plate, reading);
    w.notes.clear();
}
