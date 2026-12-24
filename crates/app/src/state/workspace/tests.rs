use super::*;
use crate::state::project::tests::PRINTER;

/// A workspace for a Bambu Lab X1 Carbon.
pub(crate) fn workspace() -> Workspace {
    let prefs = Prefs { printer: PRINTER.into(), ..Prefs::default() };
    with_prefs(prefs)
}

fn with_prefs(prefs: Prefs) -> Workspace {
    with_catalog(Catalog::new(rslicer_presets::Library::embedded()), prefs)
}

fn with_catalog(catalog: Catalog, prefs: Prefs) -> Workspace {
    Workspace::new(catalog, prefs, || {}).unwrap()
}

pub(crate) fn settle(w: &mut Workspace) {
    for _ in 0..2000 {
        w.tick();
        if w.is_idle() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("jobs never ended");
}

#[test]
fn everything_the_user_does_can_be_undone() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.run(Command::Duplicate);
    assert_eq!(w.document().objects[0].instances.len(), 2);
    w.run(Command::Delete);
    assert_eq!(w.document().objects[0].instances.len(), 1);
    assert!(w.selection.is_empty(), "nothing deleted stays selected");
    w.run(Command::Undo);
    w.run(Command::Undo);
    w.run(Command::Undo);
    assert!(w.document().objects.is_empty());
    w.run(Command::Redo);
    assert_eq!(w.document().objects.len(), 1);
}

#[test]
fn slicing_goes_stale_and_undo_makes_it_current_again() {
    let mut w = workspace();
    w.run(Command::AddCube);
    settle(&mut w);
    w.run(Command::Slice);
    settle(&mut w);
    let plate = w.plate();
    assert!(w.is_sliced(plate) && !w.can(Command::Slice) && w.can(Command::Print));
    w.set_setting(&Target::Print, "wall_loops", Some("5"), None);
    assert!(w.is_stale(plate) && w.can(Command::Slice) && !w.can(Command::Print));
    assert!(w.result(plate).is_some(), "the old toolpaths stay for comparison");
    w.run(Command::Undo);
    assert!(w.is_sliced(plate));
}

#[test]
fn problems_block_slicing_until_fixed() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.transform_selection("Move", None, false, |p| {
        DAffine3::from_translation(DVec3::X * -200.0) * p.transform
    });
    settle(&mut w);
    assert!(w.is_blocked(w.plate()) && !w.can(Command::Slice));
    let problem = w.problems(w.plate()).next().unwrap().clone();
    w.apply_fix(&problem);
    settle(&mut w);
    assert!(!w.is_blocked(w.plate()));
}

#[test]
fn dropping_on_another_plate_moves_there() {
    let mut w = workspace();
    w.run(Command::AddCube);
    let first = w.plate();
    w.run(Command::NewPlate);
    let second = w.plate();
    w.run(Command::PreviousPlate);
    assert_eq!(w.plate(), first);
    w.run(Command::SelectAll);
    let before = w.selection_bounds().center();
    let from = w.grab();
    let shift = Vec3::new(w.bed().size().x * 1.2, 0.0, 0.0);
    w.drag(&from, before, GizmoDrag::Translate(shift), 1);
    w.drop_selection();
    assert_eq!(w.plate(), second);
    assert!(w.selection_bounds().center().distance(before + shift) < 1e-2, "it must not jump");
    w.run(Command::Undo);
    assert_eq!(w.document().on_plate(first).count(), 1, "one undo takes the whole move back");
}

#[test]
fn rotating_keeps_objects_on_the_plate_and_mirrors_flip() {
    let mut w = workspace();
    w.run(Command::AddCone);
    let from = w.grab();
    let center = w.selection_bounds().center();
    w.drag(&from, center, GizmoDrag::Rotate(Vec3::X, 1.0), 1);
    assert!(w.selection_bounds().min.z.abs() < 1e-3);
    let before = w.selection_bounds().size();
    w.run(Command::MirrorY);
    assert!(w.selection_bounds().size().distance(before) < 1e-3);
    let copy = w.selected().next().unwrap();
    assert!(w.document().instance(copy).unwrap().1.transform.matrix3.determinant() < 0.0);
}

#[test]
fn scaling_a_turned_object_follows_the_world_axis() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.turn_to(2, 90.0, None);
    let from = w.grab();
    w.drag(&from, w.selection_bounds().center(), GizmoDrag::Scale(Vec3::new(2.0, 1.0, 1.0)), 1);
    let size = w.selection_bounds().size();
    assert!(size.distance(Vec3::new(40.0, 20.0, 20.0)) < 1e-2, "{size}");
}

#[test]
fn merging_and_splitting_leave_everything_in_place() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.run(Command::AddSphere);
    w.run(Command::SelectAll);
    let before = w.selection_bounds();
    w.run(Command::Merge);
    assert_eq!((w.document().objects.len(), w.document().objects[0].parts.len()), (1, 2));
    let merged = w.selection_bounds();
    assert!(merged.min.distance(before.min) < 1e-3 && merged.max.distance(before.max) < 1e-3);
    w.run(Command::Split);
    assert_eq!(w.document().objects.len(), 2);
    assert!(w.selection_bounds().min.distance(before.min) < 1e-3);
}

#[test]
fn switching_presets_keeps_changes_and_offers_to_drop_them() {
    let folder = tempfile::tempdir().unwrap();
    let library = rslicer_presets::Library::embedded();
    let prefs = Prefs { printer: PRINTER.into(), ..Prefs::default() };
    let mut w = with_catalog(Catalog::open(library, folder.path()).0, prefs);
    w.set_setting(&Target::Print, "wall_loops", Some("7"), None);
    w.choose_quality("0.12mm Fine @BBL X1C");
    assert_eq!(w.number(Scope::Print, 0, "wall_loops"), 7.0);
    let note = w.notes.pop().unwrap();
    assert_eq!(note.text, "Kept your 1 changed setting");
    w.act(note.action.unwrap());
    assert!(!w.presets().process.is_modified());
    w.set_setting(&Target::Print, "wall_loops", Some("7"), None);
    assert!(!w.can_save_preset(Scope::Print, 0), "built-in presets are read-only");
    w.save_preset(Scope::Print, 0, Some("Strong"));
    assert!(!w.presets().process.is_modified());
    assert_eq!(w.preset_name(Scope::Print, 0), "Strong");
    assert_eq!(w.number(Scope::Print, 0, "wall_loops"), 7.0);
    assert_eq!(w.offers().processes[0].name, "Strong", "the user's own come first");
    w.set_setting(&Target::Print, "wall_loops", Some("8"), None);
    w.save_preset(Scope::Print, 0, None);
    w.rename_preset(Scope::Print, "Strong", "Stronger");
    assert_eq!(w.preset_name(Scope::Print, 0), "Stronger");
    assert_eq!(w.number(Scope::Print, 0, "wall_loops"), 8.0);
}

#[test]
fn another_printer_brings_presets_that_suit_it() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.set_setting(&Target::Print, "wall_loops", Some("7"), None);
    let model = rslicer_presets::Library::embedded().find_vendor("Prusa").unwrap().models().next().unwrap();
    w.add_printer(model, model.variants().next().unwrap());
    assert_eq!(w.printer_model(), model.name());
    assert_eq!(w.number(Scope::Print, 0, "wall_loops"), 7.0);
    let offers = w.offers();
    assert!(offers.processes.iter().any(|o| o.name == w.preset_name(Scope::Print, 0)));
    assert!(offers.filaments.iter().any(|o| o.name == w.preset_name(Scope::Filament, 0)));
    assert!(offers.printers.iter().any(|o| o.name == w.preset_name(Scope::Printer, 0)));
    w.run(Command::Undo);
    assert_eq!(w.preset_name(Scope::Printer, 0), PRINTER);
}

#[test]
fn the_first_printer_is_asked_for_and_remembered() {
    let mut w = with_prefs(Prefs::default());
    assert!(w.needs_printer());
    let library = rslicer_presets::Library::embedded();
    let model = library.find(rslicer_presets::Kind::Printer, PRINTER).unwrap().model().unwrap();
    w.add_printer(model, "0.4");
    assert!(!w.needs_printer());
    w.set_color(0, [1, 2, 3], None);
    let again = with_prefs(w.prefs.clone());
    assert_eq!(again.preset_name(Scope::Printer, 0), PRINTER);
    assert_eq!(again.preset_name(Scope::Filament, 0), w.preset_name(Scope::Filament, 0));
    assert_eq!(again.project().color(0), [1, 2, 3]);
}

#[test]
fn only_ticked_filaments_are_offered() {
    let mut w = workspace();
    let all = w.offers().filaments.len();
    let name = w.offers().filaments[3].name.clone();
    w.offer_filament(&name, false);
    assert_eq!(w.offers().filaments.len(), all - 1);
    assert_eq!(w.all_filaments().len(), all);
    w.offer_filament(&name, true);
    assert_eq!(w.offers().filaments.len(), all);
}

#[test]
fn values_that_cannot_be_used_are_marked() {
    let mut w = workspace();
    let id = OptionId::from_key("layer_height").unwrap();
    assert_eq!(w.invalid(id), None);
    w.set_setting(&Target::Print, "layer_height", Some("0"), None);
    assert!(w.invalid(id).is_some());
    w.set_setting(&Target::Print, "layer_height", Some("thick"), None);
    assert_eq!(w.notes.pop().unwrap().kind, NoteKind::Error);
}

#[test]
fn removing_a_filament_renumbers_the_rest() {
    let mut w = workspace();
    w.add_filament();
    w.add_filament();
    w.run(Command::AddCube);
    w.set_filament(2);
    w.remove_filament(1);
    assert_eq!(w.document().objects[0].filament(), 1);
    w.remove_filament(1);
    assert_eq!(w.document().objects[0].filament(), 0);
    w.remove_filament(0);
    assert_eq!(w.presets().filaments.len(), 1, "the last one stays");
}

#[test]
fn calibration_adds_a_plate_and_keeps_the_project() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.calibrate(Calibration::FlowRate);
    assert_eq!(w.document().plates.len(), 2);
    assert_eq!(w.document().on_plate(w.plate()).count(), 9);
    settle(&mut w);
    assert!(!w.is_blocked(w.plate()), "{:?}", w.problems(w.plate()).collect::<Vec<_>>());
}

#[test]
fn auto_slice_waits_for_calm_and_follows_changes() {
    let mut w = workspace();
    w.run(Command::AutoSlice);
    w.run(Command::AddCube);
    settle(&mut w);
    assert!(w.tick().is_some_and(|wait| wait <= AUTO_SLICE_DELAY));
    std::thread::sleep(AUTO_SLICE_DELAY);
    w.tick();
    settle(&mut w);
    assert!(w.is_sliced(w.plate()));
}

#[test]
fn pasted_objects_are_independent() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.run(Command::Copy);
    w.run(Command::Paste);
    assert_eq!(w.document().objects.len(), 2);
    assert!(Arc::ptr_eq(
        w.document().objects[0].parts[0].mesh.mesh(),
        w.document().objects[1].parts[0].mesh.mesh()
    ));
    w.run(Command::DuplicatePlate);
    assert_eq!(w.document().on_plate(w.plate()).count(), 2);
}

#[test]
fn projects_come_back_with_their_presets_and_changes() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lamp.3mf");
    let mut w = workspace();
    w.run(Command::AddCube);
    w.add_filament();
    w.set_color(1, [10, 200, 30], None);
    w.set_setting(&Target::Print, "wall_loops", Some("5"), None);
    w.save(&path);
    settle(&mut w);
    assert!(!w.is_modified(), "{:?}", w.notes);

    // Unsaved work is not lost without asking.
    let mut other = workspace();
    other.run(Command::AddSphere);
    other.open(&path, None);
    settle(&mut other);
    assert!(other.requests.contains(&Request::Discard(Pending::Open)));
    assert_eq!(other.document().objects[0].name, "Sphere");
    other.proceed(&Pending::Open);
    settle(&mut other);
    assert_eq!(other.document().objects[0].name, "Cube");
    assert_eq!(other.name(), "lamp");
    assert_eq!(other.number(Scope::Print, 0, "wall_loops"), 5.0);
    assert_eq!(other.project().color(1), [10, 200, 30]);
    let (mine, theirs) = (w.config(), other.config());
    let differs = |id: &OptionId| mine.value(*id) != theirs.value(*id);
    assert_eq!(mine.ids().chain(theirs.ids()).filter(differs).collect::<Vec<_>>(), [], "nothing got lost");
    assert!(other.notes.iter().all(|n| n.kind != NoteKind::Error), "{:?}", other.notes);
}

#[test]
fn gcode_files_are_shown_and_the_project_stays() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("cube.gcode");
    let mut w = workspace();
    w.run(Command::AddCube);
    settle(&mut w);
    w.run(Command::Slice);
    settle(&mut w);
    w.export_gcode(&path);
    settle(&mut w);
    w.run(Command::New);
    w.proceed(&Pending::New);
    w.open(&path, None);
    settle(&mut w);
    assert!(w.is_viewing() && w.show_toolpaths, "{:?}", w.notes);
    assert_eq!(w.name(), "cube.gcode");
    assert!(!w.can(Command::AddCube) && !w.can(Command::Save));
    w.run(Command::ToggleToolpaths);
    assert!(!w.is_viewing() && !w.show_toolpaths && w.document().objects.is_empty());
}

#[test]
fn the_build_plate_follows_the_printer_until_the_user_picks_one() {
    use rslicer_config::enums::BedType;
    let mut w = workspace();
    w.choose_printer("Bambu Lab P1S 0.4 nozzle");
    let (plates, plate) = w.build_plates();
    assert_eq!(plate, BedType::TexturedPei);
    assert!(plates.len() > 3 && !plates.contains(&BedType::Default));
    w.run(Command::AddCube);
    w.choose_build_plate(BedType::HighTemp);
    w.choose_printer(PRINTER);
    assert_eq!(w.build_plates().1, BedType::HighTemp, "what the user picked stays");
    w.choose_printer("Bambu Lab P1S 0.4 nozzle");
    w.proceed(&Pending::New);
    assert_eq!(w.build_plates().1, BedType::HighTemp, "and is remembered");
}

#[test]
fn project_files_not_understood_are_kept_when_saving() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lamp.3mf");
    let mut w = workspace();
    w.run(Command::AddCube);
    let mut project = (**w.project()).clone();
    project.document.info.edit().presets =
        vec![EmbeddedPreset { kind: PresetKind::Process, json: "{\"name\": \"fut".into() }];
    w.engine.save(&project, &path, &crate::jobs::JobCtx::detached()).unwrap();
    let original = std::fs::read(&path).unwrap();
    let files = || std::fs::read_dir(folder.path()).unwrap().map(|e| e.unwrap().path()).collect::<Vec<_>>();

    let mut w = workspace();
    w.open(&path, None);
    settle(&mut w);
    assert_eq!(w.name(), "lamp");
    assert_eq!(files().len(), 1, "opening writes nothing");
    for _ in 0..2 {
        w.run(Command::AddSphere);
        w.run(Command::Save);
        settle(&mut w);
        assert!(!w.is_modified(), "{:?}", w.notes);
        // Only the first time is there anything to keep.
        let copies: Vec<_> = files().into_iter().filter(|file| *file != path).collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(std::fs::read(&copies[0]).unwrap(), original);
        let reveal = Some(NoteAction::Reveal(copies[0].clone()));
        assert!(w.notes.iter().any(|note| note.action == reveal));
    }
}
