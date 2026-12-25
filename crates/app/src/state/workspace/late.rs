//! Tests of what ends after things have moved on: another project, another plate, other changes.

use rslicer_device::{AfterUpload, UploadJob};

use super::tests::{settle, workspace};
use super::*;

/// As after "Discard changes".
fn start_over(w: &mut Workspace) {
    w.proceed(&Pending::New);
}

fn sliced(shape: Command) -> Workspace {
    let mut w = workspace();
    w.run(shape);
    settle(&mut w);
    w.slice(w.plate());
    settle(&mut w);
    w
}

fn texts(w: &Workspace) -> Vec<&str> {
    w.notes.iter().map(|note| note.text.as_str()).collect()
}

#[test]
fn a_save_that_ends_late_belongs_to_its_own_project() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.3mf");
    let mut w = workspace();
    w.run(Command::AddCube);
    w.save(&path);
    start_over(&mut w);
    w.run(Command::AddSphere);
    settle(&mut w);
    assert!(texts(&w).contains(&"Saved a.3mf"), "the user hears of it all the same");
    assert_eq!(w.file, None, "or the next save would write over it");
    assert!(w.has_unsaved_work());
}

#[test]
fn the_latest_of_several_saves_stays() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.3mf");
    let mut w = workspace();
    for _ in 0..6 {
        w.run(Command::AddCube);
        w.save(&path);
    }
    settle(&mut w);
    assert!(!w.is_modified());
    let mut other = workspace();
    other.open(&path, None);
    settle(&mut other);
    assert_eq!(other.document().objects.len(), 6);
}

#[test]
fn names_keep_their_dots() {
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    let mut w = workspace();
    w.run(Command::AddCube);
    for (typed, saved) in [("My.v2", "My.v2.3mf"), ("Big.3MF", "Big.3MF"), ("plain", "plain.3mf")] {
        w.save_as(&at(typed), w.moment());
        settle(&mut w);
        assert_eq!(w.file, Some(at(saved)));
        let names = std::fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().file_name());
        assert!(names.into_iter().any(|name| name == *saved), "{saved}");
    }
    // The system has only asked about "My.v2".
    let before = std::fs::read(at("My.v2.3mf")).unwrap();
    w.run(Command::AddSphere);
    w.save_as(&at("My.v2"), w.moment());
    settle(&mut w);
    assert!(std::fs::read(at("My.v2.3mf")).unwrap() == before && w.is_modified());
    // The project that was to be saved is gone.
    let moment = w.moment();
    start_over(&mut w);
    w.save_as(&at("other"), moment);
    settle(&mut w);
    assert!(!at("other.3mf").exists());
}

#[test]
fn results_of_the_last_project_do_not_reach_the_next() {
    let mut w = workspace();
    w.run(Command::AddCube);
    settle(&mut w);
    w.run(Command::SelectAll);
    for command in [Command::Arrange, Command::Orient, Command::FillPlate] {
        w.run(command);
    }
    w.slice(w.plate());
    start_over(&mut w);
    assert!(w.is_idle(), "nobody waits for it any more");
    w.run(Command::AddSphere);
    let before = w.document().clone();
    settle(&mut w);
    assert!(w.result(w.plate()).is_none());
    assert_eq!(w.document().objects.len(), 1);
    assert_eq!(w.document().objects[0].instances[0].transform, before.objects[0].instances[0].transform);
    assert_eq!(w.undo_label(), Some("Add Sphere"));
}

#[test]
fn tools_and_messages_end_with_their_project() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.run(Command::NewPlate);
    w.run(Command::DeletePlate);
    let note = w.notes.pop().unwrap();
    w.run(Command::SelectAll);
    w.run(Command::Cut);
    w.tick();
    assert!(w.knife.is_some());
    start_over(&mut w);
    assert!(w.knife.is_none() && w.tool == Tool::Select);
    w.run(Command::AddCube);
    w.act(note.moment, note.action.unwrap());
    assert_eq!(w.document().objects.len(), 1, "it was about the other project");
}

#[test]
fn what_changes_while_arranging_stays() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.run(Command::AddCube);
    settle(&mut w);
    // Fewer copies than there were.
    w.run(Command::Arrange);
    w.run(Command::Delete);
    settle(&mut w);
    assert_eq!(w.document().on_plate(w.plate()).count(), 1);

    w.run(Command::SelectAll);
    w.run(Command::Arrange);
    w.transform_selection("Move", None, false, |p| DAffine3::from_translation(DVec3::X * 30.0) * p.transform);
    let place = |w: &Workspace| w.document().on_plate(w.plate()).next().unwrap().1.transform;
    let moved = place(&w);
    settle(&mut w);
    assert_eq!((place(&w), w.undo_label()), (moved, Some("Move")));
    assert!(texts(&w).iter().any(|text| text.starts_with("The plate changed in the meantime")));

    w.run(Command::Orient);
    w.turn_to(0, 30.0, None);
    let turned = place(&w);
    settle(&mut w);
    assert_eq!(place(&w), turned);

    // Colours and settings do not move anything.
    w.run(Command::Arrange);
    w.set_setting(&Target::Print, "wall_loops", Some("5"), None);
    settle(&mut w);
    assert_eq!(w.undo_label(), Some("Arrange"));
}

#[test]
fn slicing_starts_over_when_asked_after_a_change() {
    let mut w = workspace();
    w.run(Command::AddCube);
    settle(&mut w);
    w.slice(w.plate());
    w.set_setting(&Target::Print, "wall_loops", Some("5"), None);
    w.slice(w.plate());
    settle(&mut w);
    assert!(w.is_sliced(w.plate()));
}

#[test]
fn exports_are_what_the_user_asked_for() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.gcode");
    let mut w = sliced(Command::AddCube);
    // The dialog for the file is open.
    let finished = w.finished().unwrap();
    w.run(Command::AddSphere);
    assert!(w.finished().is_none(), "an outdated plate is not on offer");
    w.export_gcode(finished.clone(), &path);
    settle(&mut w);
    assert!(texts(&w).contains(&"Exported a.gcode, without what you changed since"), "{:?}", w.notes);
    start_over(&mut w);
    w.notes.clear();
    w.export_gcode(finished, &path);
    settle(&mut w);
    assert_eq!(texts(&w), ["Exported a.gcode"]);
}

#[test]
#[cfg(unix)]
fn the_plate_is_the_one_that_was_asked_about() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.set_setting(&Target::Print, "post_process", Some("/usr/bin/true"), None);
    w.run(Command::NewPlate);
    w.run(Command::AddSphere);
    let plates: Vec<_> = w.document().plates.iter().map(|plate| plate.id).collect();
    settle(&mut w);
    plates.iter().for_each(|plate| w.slice(*plate));
    settle(&mut w);
    let order = || Order {
        printer: "p1s".into(),
        is_bundle: false,
        job: UploadJob { remote_name: "cube.gcode".into(), after: AfterUpload::Print, ..Default::default() },
        spools: Vec::new(),
        accepted: Vec::new(),
    };
    let names = |parcel: &Parcel| {
        let gcode = std::fs::read_to_string(&parcel.job.file).unwrap();
        (gcode.contains("Cube"), gcode.contains("Sphere"))
    };
    w.set_plate(plates[0]);
    w.dispatch(order());
    // Commands of the menu bar go on.
    w.set_plate(plates[1]);
    w.answer_scripts(ScriptAnswer::Skip);
    settle(&mut w);
    assert_eq!(names(&w.parcels.pop().unwrap()), (true, false));

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.gcode");
    w.set_plate(plates[0]);
    w.export_gcode(w.finished().unwrap(), &path);
    w.set_plate(plates[1]);
    w.answer_scripts(ScriptAnswer::Skip);
    settle(&mut w);
    assert!(std::fs::read_to_string(&path).unwrap().contains("Cube"));

    // Nobody answers for a project that is gone.
    w.export_gcode(w.finished().unwrap(), &path);
    assert!(w.script_question.is_some());
    start_over(&mut w);
    assert!(w.script_question.is_none());
}

#[test]
fn undo_in_a_message_takes_back_what_the_message_says() {
    let mut w = workspace();
    w.run(Command::NewPlate);
    w.run(Command::DeletePlate);
    let note = w.notes.pop().unwrap();
    let action = note.action.unwrap();
    assert!(w.applies(note.moment, &action));
    w.run(Command::AddCube);
    assert!(!w.applies(note.moment, &action));
    w.act(note.moment, action.clone());
    assert_eq!(w.document().objects.len(), 1, "the cube is not what it was about");
    w.run(Command::Undo);
    w.act(note.moment, action);
    assert_eq!(w.document().plates.len(), 2);
}

#[test]
fn several_files_are_asked_about_one_after_the_other() {
    let folder = tempfile::tempdir().unwrap();
    let paths = ["a.3mf", "b.3mf"].map(|name| folder.path().join(name));
    for (path, shape) in paths.iter().zip([Command::AddCube, Command::AddSphere]) {
        let mut w = workspace();
        w.run(shape);
        w.save(path);
        settle(&mut w);
    }
    let mut w = workspace();
    w.run(Command::AddCone);
    paths.iter().for_each(|path| w.open(path, None));
    settle(&mut w);
    let asked = |w: &mut Workspace| {
        let requests = std::mem::take(&mut w.requests);
        requests.iter().filter(|r| matches!(r, Request::Ask(Pending::Open))).count()
    };
    assert_eq!(asked(&mut w), 1, "one at a time");
    w.turn_away(&Pending::New);
    assert!(w.waiting.is_some(), "that was the answer to something else");
    w.turn_away(&Pending::Open);
    assert_eq!(asked(&mut w), 1, "the second file is not forgotten");
    assert_eq!(w.document().objects[0].name, "Cone");
    w.proceed(&Pending::Open);
    assert!(w.document().objects[0].name != "Cone" && w.waiting.is_none());
}

#[test]
fn presets_of_a_project_leave_with_it() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.3mf");
    let mut w = workspace();
    w.run(Command::AddCube);
    w.set_setting(&Target::Print, "wall_loops", Some("7"), None);
    let save = rslicer_presets::SaveAs { name: "Theirs", in_project: true, detach: false, replace: false };
    let choice = w.presets().process.clone();
    let saved = w.catalog.save_as(&choice, save).unwrap();
    w.edit_project("Use it", None, |project| project.presets.process = saved);
    w.save(&path);
    settle(&mut w);
    let mut other = workspace();
    other.open(&path, None);
    settle(&mut other);
    assert_eq!(other.preset_name(Scope::Print, 0), "Theirs");
    assert_eq!(other.embedded_presets().len(), 1);
    start_over(&mut other);
    assert_eq!(other.embedded_presets().len(), 0);
    assert_ne!(other.preset_name(Scope::Print, 0), "Theirs");
}

#[test]
fn undo_brings_presets_back_and_redo_takes_them_away() {
    let folder = tempfile::tempdir().unwrap();
    let library = rslicer_presets::Library::embedded();
    let prefs = Prefs { printer: crate::state::project::tests::PRINTER.into(), ..Prefs::default() };
    let mut w = super::tests::with_catalog(Catalog::open(library, folder.path()).0, prefs);
    let file = |name: &str| folder.path().join(format!("process/{name}.json"));
    let quality = w.preset_name(Scope::Print, 0);
    w.set_setting(&Target::Print, "wall_loops", Some("7"), None);
    w.save_preset(Scope::Print, 0, Some("Mine"));
    w.set_setting(&Target::Print, "wall_loops", Some("8"), None);
    w.save_preset(Scope::Print, 0, None);
    let eight = std::fs::read(file("Mine")).unwrap();
    w.rename_preset(Scope::Print, "Mine", "Ours");
    w.choose_quality(&quality);
    w.notes.clear();
    w.delete_preset(Scope::Print, "Ours");
    assert!(!file("Ours").exists());
    // By the button in the message.
    let note = w.notes.pop().unwrap();
    w.act(note.moment, note.action.unwrap());
    assert!(file("Ours").exists());
    assert!(w.offers().processes.iter().any(|offer| offer.name == "Ours"));
    w.run(Command::Redo);
    assert!(!file("Ours").exists());
    assert!(!w.offers().processes.iter().any(|offer| offer.name == "Ours"));
    w.run(Command::Undo);
    assert!(file("Ours").exists());
    // Back over the choice of another one and the new name.
    w.run(Command::Undo);
    w.run(Command::Undo);
    assert!(!file("Ours").exists() && w.preset_name(Scope::Print, 0) == "Mine");
    // Saving is not rolled back, because other projects use the preset too. This one is as it was.
    let state = |w: &Workspace| {
        (
            w.preset_name(Scope::Print, 0),
            w.number(Scope::Print, 0, "wall_loops"),
            w.presets().process.is_modified(),
        )
    };
    w.run(Command::Undo);
    assert_eq!(state(&w), ("Mine".into(), 8.0, false), "that is what the preset has now");
    w.run(Command::Undo);
    assert_eq!(state(&w), ("Mine".into(), 7.0, true));
    w.run(Command::Undo);
    assert_eq!(state(&w), (quality.clone(), 7.0, true));
    assert!(w.notes.last().unwrap().text.contains("stays saved"));
    assert_eq!(std::fs::read(file("Mine")).unwrap(), eight);
    for _ in 0..5 {
        w.run(Command::Redo);
    }
    assert!(file("Ours").exists() && !file("Mine").exists());
    // A change after undoing ends the way forward, but takes nothing from the user.
    for _ in 0..6 {
        w.run(Command::Undo);
    }
    w.set_setting(&Target::Print, "wall_loops", Some("3"), None);
    assert!(!w.can(Command::Redo));
    assert!(file("Mine").exists() && w.offers().processes.iter().any(|offer| offer.name == "Mine"));
}

#[test]
fn the_brush_has_a_filament_that_exists() {
    let mut w = workspace();
    w.run(Command::AddCube);
    assert_eq!(w.easel.brush.state(Medium::Color), 1);
    w.add_filament();
    assert_eq!(w.easel.brush.state(Medium::Color), 2, "the first would change nothing");
    w.add_filament();
    w.easel.brush.load(Medium::Color, 3);
    w.remove_filament(1);
    assert_eq!(w.easel.brush.state(Medium::Color), 2);
    w.remove_filament(1);
    assert_eq!(w.easel.brush.state(Medium::Color), 1);
}
