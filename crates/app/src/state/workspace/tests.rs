use rslicer_formats::threemf::Export;
use rslicer_presets::Installed;

use super::*;
use crate::engine::Fix;
use crate::state::project::tests::{A1, P1S, X1C, key};

/// A workspace for a Bambu Lab X1 Carbon.
pub(crate) fn workspace() -> Workspace {
    for_printer(X1C)
}

pub(crate) fn for_printer(printer: &str) -> Workspace {
    with_prefs(Prefs { printer: printer.into(), ..Prefs::default() })
}

pub(crate) fn with_prefs(prefs: Prefs) -> Workspace {
    with_shelf(Shelf::temporary(rslicer_library::official()).unwrap(), prefs)
}

pub(crate) fn with_shelf(shelf: Shelf, prefs: Prefs) -> Workspace {
    Workspace::new(shelf, prefs, || {})
}

/// The presets in a data folder, without a network.
pub(crate) fn shelf_in(data: &Path) -> Shelf {
    Shelf::open(data, rslicer_library::official(), Arc::new(rslicer_presets::sources::Offline))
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
    w.set_setting(&Target::Print, "wall.loops", Some("5"), None);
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
    let problem = w.problem_groups().remove(0);
    w.fix_problems(&problem);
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
    let mut w = workspace();
    let loops = |w: &Workspace| w.number(Scope::Print, 0, keys::WALL_LOOPS);
    w.set_setting(&Target::Print, "wall.loops", Some("7"), None);
    w.choose_quality(&key("rslicer:bambu/fine-0.12"));
    assert_eq!(loops(&w), 7.0);
    let note = w.notes.pop().unwrap();
    assert_eq!(note.text, "Kept your 1 changed setting");
    w.act(note.moment, note.action.unwrap());
    assert_eq!(w.change_count(Scope::Print, 0), 0);
    w.set_setting(&Target::Print, "wall.loops", Some("7"), None);
    assert!(!w.can_save_preset(Scope::Print, 0), "presets of libraries are read-only");
    w.save_preset(Scope::Print, 0, Some(("Strong", Offered::Model)));
    assert_eq!((w.change_count(Scope::Print, 0), loops(&w)), (0, 7.0));
    assert_eq!(w.preset_name(Scope::Print, 0), "Strong");
    let mine = w.key(Scope::Print, 0).cloned().unwrap();
    assert!(w.offers().processes.iter().any(|offer| offer.key == mine && offer.is_own));
    w.set_setting(&Target::Print, "wall.loops", Some("8"), None);
    assert!(w.can_save_preset(Scope::Print, 0));
    w.save_preset(Scope::Print, 0, None);
    w.rename_preset(Kind::Process, &mine, "Stronger");
    assert_eq!((w.preset_name(Scope::Print, 0).as_str(), loops(&w)), ("Stronger", 8.0));
    // Each step takes the file along.
    let files =
        || shelf_in(w.shelf.data()).libraries.find(Kind::Process, &mine).map(|f| f.entry().name.to_string());
    assert_eq!(files().as_deref(), Some("Stronger"));
    w.run(Command::Undo);
    assert_eq!(w.preset_name(Scope::Print, 0), "Strong");
    w.run(Command::Undo);
    assert_eq!((w.change_count(Scope::Print, 0), loops(&w)), (1, 8.0));
    w.run(Command::Undo);
    w.run(Command::Undo);
    let stored = shelf_in(w.shelf.data());
    assert!(stored.libraries.find(Kind::Process, &mine).is_none(), "as if it had never been saved");
    assert_eq!((w.preset_name(Scope::Print, 0).as_str(), loops(&w)), ("Fine", 7.0));
    w.run(Command::Redo);
    assert_eq!((w.preset_name(Scope::Print, 0).as_str(), loops(&w)), ("Strong", 7.0));
}

#[test]
fn new_presets_are_listed_where_the_user_says() {
    for (offered, on_p1s, on_a1) in
        [(Offered::Printer, false, false), (Offered::Model, true, false), (Offered::Anywhere, true, true)]
    {
        let mut w = for_printer(P1S);
        // The user has two of them.
        let first = w.add_printer(&key(P1S), Some("Left one"), &Installed::default()).unwrap();
        let second = w.add_printer(&key(P1S), Some("Right one"), &Installed::default()).unwrap();
        w.choose_printer(&first);
        w.set_setting(&Target::Print, "wall.loops", Some("7"), None);
        w.save_preset(Scope::Print, 0, Some(("Strong", offered)));
        let mine = w.key(Scope::Print, 0).cloned().unwrap();
        let is_offered = |w: &mut Workspace| w.offers().processes.iter().any(|offer| offer.key == mine);
        assert!(is_offered(&mut w));
        w.choose_printer(&second);
        assert_eq!(is_offered(&mut w), on_p1s, "{offered:?}");
        w.choose_printer(&key(A1));
        assert_eq!(is_offered(&mut w), on_a1, "{offered:?}");
        // A layer height that was made for one nozzle is not for all.
        w.choose_printer(&first);
        w.install(w.with_nozzle(0, &NozzleChange::Size(0.2)).unwrap());
        assert!(!is_offered(&mut w), "{offered:?}");
        // It can be changed later.
        w.choose_printer(&second);
        w.offer_preset(Kind::Process, &mine, Offered::Anywhere);
        assert!(is_offered(&mut w));
    }
}

#[test]
fn deleting_a_preset_in_use_keeps_how_it_prints() {
    let mut w = workspace();
    let parent = w.key(Scope::Print, 0).cloned().unwrap();
    w.set_setting(&Target::Print, "wall.loops", Some("7"), None);
    w.save_preset(Scope::Print, 0, Some(("Strong", Offered::Model)));
    let mine = w.key(Scope::Print, 0).cloned().unwrap();
    w.delete_preset(Kind::Process, &mine);
    assert_eq!(w.key(Scope::Print, 0), Some(&parent));
    assert_eq!((w.number(Scope::Print, 0, keys::WALL_LOOPS), w.change_count(Scope::Print, 0)), (7.0, 1));
    assert!(!w.has_own_preset(Kind::Process, "Strong"));
    w.run(Command::Undo);
    assert_eq!(w.key(Scope::Print, 0), Some(&mine));
    assert!(w.has_own_preset(Kind::Process, "strong "), "whatever the case");
}

#[test]
fn a_change_survives_the_way_to_another_nozzle_and_back() {
    let mut w = with_prefs(Prefs::default());
    w.add_printer(&key(P1S), None, &Installed::default()).unwrap();
    w.run(Command::AddCube);
    w.set_setting(&Target::Print, "wall.loops", Some("4"), None);
    let quality = w.preset_name(Scope::Print, 0);
    w.install(w.with_nozzle(0, &NozzleChange::Size(0.2)).unwrap());
    assert_eq!(w.installed()[0].nozzle, Some(0.2));
    assert_eq!(w.my_printers().len(), 1, "it is the same printer");
    w.install(w.with_nozzle(0, &NozzleChange::Size(0.4)).unwrap());
    assert_eq!((w.preset_name(Scope::Print, 0), w.number(Scope::Print, 0, keys::WALL_LOOPS)), (quality, 4.0));
    // The printer remembers it for the next project, and undo takes that along.
    w.install(w.with_nozzle(0, &NozzleChange::Size(0.6)).unwrap());
    let stored = |w: &Workspace| {
        let printers = shelf_in(w.shelf.data()).libraries.my_printers();
        printers[0].details.as_ref().unwrap().facts[0].nozzle
    };
    assert_eq!(stored(&w), Some(0.6));
    w.run(Command::Undo);
    assert_eq!((stored(&w), w.installed()[0].nozzle), (Some(0.4), Some(0.4)));
    assert!(w.with_nozzle(0, &NozzleChange::Size(0.55)).is_none(), "there is none of that size");
}

#[test]
fn a_quality_that_needs_another_filament_says_so() {
    let mut w = for_printer("rslicer:snapmaker/u1");
    let find = |w: &mut Workspace, name: &str| {
        let offers = w.offers();
        offers.processes.iter().find(|one| one.name.contains(name)).map(|one| one.key.clone())
    };
    let benchy = find(&mut w, "Benchy").unwrap();
    w.choose_quality(&benchy);
    let offers = w.offers();
    let filaments = offers.brands.iter().flat_map(|brand| &brand.materials).flat_map(|one| &one.filaments);
    let filament = filaments.clone().find(|one| one.name.contains("ABS Benchy")).unwrap().key.clone();
    w.choose_filament(0, &filament);
    for (name, value) in [("material.density", "1.31"), ("flow.ratio", "0.91")] {
        w.set_setting(&Target::Filament(0), name, Some(value), None);
    }
    w.notes.clear();
    let other = w.offers().processes.iter().find(|one| !one.name.contains("Benchy")).unwrap().key.clone();
    w.choose_quality(&other);
    assert_ne!(w.key(Scope::Filament, 0), Some(&filament));
    for (id, value) in [(keys::MATERIAL_DENSITY.id, 1.31), (keys::FLOW_RATIO.id, 0.91)] {
        assert_eq!(w.number(Scope::Filament, 0, id), value, "changes are carried over");
    }
    let note = w.notes.iter().find(|note| note.text.contains("which fits this quality")).unwrap().clone();
    assert!(note.text.contains(&w.preset_name(Scope::Filament, 0)), "{}", note.text);
    w.act(note.moment, note.action.unwrap());
    assert_eq!(w.key(Scope::Filament, 0), Some(&filament));
}

#[test]
fn a_new_printer_on_an_empty_plate_says_what_it_replaces() {
    let mut w = workspace();
    w.set_setting(&Target::Print, "wall.loops", Some("7"), None);
    w.choose_printer(&key("rslicer:snapmaker/u1"));
    let note = w.notes.last().unwrap().clone();
    assert_eq!(note.text, "Your 1 change for the old printer did not come along");
    w.act(note.moment, note.action.unwrap());
    assert_eq!(w.number(Scope::Print, 0, keys::WALL_LOOPS), 7.0);
}

#[test]
fn another_printer_brings_presets_that_suit_it() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.set_setting(&Target::Print, "wall.loops", Some("7"), None);
    let model = w.shelf.models().iter().find(|model| model.maker == "Prusa").unwrap().clone();
    w.add_printer(&model.key, None, &Installed::default());
    assert_eq!((w.printer_model(), w.model_label()), (model.called.clone(), model.name.clone()));
    assert_eq!(w.number(Scope::Print, 0, keys::WALL_LOOPS), 7.0);
    let offers = w.offers();
    assert!(offers.processes.iter().any(|one| Some(&one.key) == w.key(Scope::Print, 0)));
    let mut filaments =
        offers.brands.iter().flat_map(|brand| &brand.materials).flat_map(|one| &one.filaments);
    assert!(filaments.any(|one| Some(&one.key) == w.key(Scope::Filament, 0)));
    assert_eq!(w.my_printers().len(), 1);
    w.run(Command::Undo);
    assert_eq!(w.key(Scope::Printer, 0), Some(&key(X1C)));
}

#[test]
fn the_first_printer_is_asked_for_and_remembered() {
    let data = tempfile::tempdir().unwrap();
    let mut w = with_shelf(shelf_in(data.path()), Prefs::default());
    assert!(w.needs_printer());
    w.add_printer(&key(P1S), Some("Garage"), &crate::state::models::with_nozzle(0.6));
    assert!(!w.needs_printer());
    w.set_color(0, [1, 2, 3], None);
    let again = with_shelf(shelf_in(data.path()), w.prefs.clone());
    assert_eq!(again.preset_name(Scope::Printer, 0), "Garage");
    assert_eq!(again.installed()[0].nozzle, Some(0.6));
    assert_eq!(again.key(Scope::Filament, 0), w.key(Scope::Filament, 0));
    assert_eq!(project::color(again.document(), 0), [1, 2, 3]);
}

#[test]
fn new_connections_start_with_what_the_printer_is_usually_reached_by() {
    let mut w = workspace();
    let kinds = ["bambu/p1s", "prusa/mk4s", "qidi/q2", "snapmaker/u1", "voron/2.4-350"].map(|printer| {
        w.choose_printer(&key(&format!("rslicer:{printer}")));
        assert_eq!(w.key(Scope::Printer, 0).unwrap().to_string(), format!("rslicer:{printer}"));
        w.usual_connection()
    });
    use rslicer_device::HostKind::{BambuLan, Moonraker, PrusaLink, Qidi, Snapmaker};
    assert_eq!(kinds, [BambuLan, PrusaLink, Qidi, Snapmaker, Moonraker]);
}

#[test]
fn favorites_and_what_was_used_come_first() {
    let mut w = workspace();
    let offers = w.offers();
    let last = offers.brands.last().unwrap().materials.last().unwrap().filaments.last().unwrap();
    w.mark_favorite(Kind::Filament, &last.key, true);
    settle(&mut w);
    assert_eq!(w.offers().first_filaments, std::slice::from_ref(&last.key));
    let other = offers.brands[0].materials[0].filaments[0].key.clone();
    w.choose_filament(0, &other);
    settle(&mut w);
    assert_eq!(w.offers().first_filaments, [last.key.clone(), other.clone()]);
    w.mark_favorite(Kind::Filament, &last.key, false);
    settle(&mut w);
    assert_eq!(w.offers().first_filaments, [other]);
}

#[test]
fn the_origin_of_a_value_is_told_with_what_it_replaced() {
    let mut w = for_printer(P1S);
    let id = keys::WALL_LOOPS.id;
    w.set_setting(&Target::Print, "wall.loops", Some("7"), None);
    let origins = w.origins(&Target::Print, id);
    assert_eq!((origins[0].what.as_str(), origins[0].value.as_str()), ("Your change", "7"));
    let preset = origins.iter().find(|origin| origin.file.is_some()).expect("a preset says it");
    let file = preset.file.as_ref().unwrap();
    assert!(
        file.file.ends_with(".toml") && file.line > 0 && file.library == "Comes with rslicer",
        "{file:?}"
    );
    assert_eq!(origins.last().unwrap().what, "Without any preset");
    // An object goes before all of them.
    w.run(Command::AddCube);
    w.run(Command::SelectAll);
    let target = w.print_target();
    assert!(matches!(target, Target::Objects(_)));
    w.set_setting(&target, "wall.loops", Some("3"), None);
    let origins = w.origins(&target, id);
    let first: Vec<_> = origins.iter().take(2).map(|one| (one.what.as_str(), one.value.as_str())).collect();
    assert_eq!(first, [("This object", "3"), ("Your change", "7")]);
    // Conditions are told where a preset has some.
    let says_when = |name: &str| {
        let filament = rslicer_config::OptionId::from_name_in(Kind::Filament, name).unwrap();
        w.origins(&Target::Filament(0), filament).iter().any(|one| one.when.starts_with("for "))
    };
    let all = w.catalogue.settings.iter().filter(|one| one.scope == Scope::Filament);
    assert!(all.into_iter().any(|one| says_when(one.name)), "PLA of Bambu differs between their printers");
}

#[test]
fn presets_change_on_disk_while_the_app_runs() {
    let mut w = workspace();
    w.set_setting(&Target::Print, "wall.loops", Some("7"), None);
    w.save_preset(Scope::Print, 0, Some(("Strong", Offered::Model)));
    let mine = w.key(Scope::Print, 0).cloned().unwrap();
    let path = w.file_of(Kind::Process, &mine).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("loops = 7"), "{text}");
    std::fs::write(&path, text.replace("loops = 7", "loops = 11")).unwrap();
    w.look_at_disk();
    settle(&mut w);
    assert_eq!(w.number(Scope::Print, 0, keys::WALL_LOOPS), 11.0);
    assert!(w.notes.iter().all(|note| note.kind != NoteKind::Error), "{:?}", w.notes);
    // A mistake takes the preset away, but nothing else.
    std::fs::write(&path, "kind = 3").unwrap();
    w.look_at_disk();
    settle(&mut w);
    assert!(w.presets().failure.is_some());
    assert_eq!(w.number(Scope::Print, 0, keys::WALL_LOOPS), 11.0, "as it was last");
    w.choose_quality(&key("rslicer:bambu/fine-0.12"));
    assert!(w.presets().failure.is_none());
}

#[test]
fn one_preset_goes_to_somebody_else() {
    let folder = tempfile::tempdir().unwrap();
    let mut w = workspace();
    w.set_setting(&Target::Filament(0), "flow.ratio", Some("0.91"), None);
    w.save_preset(Scope::Filament, 0, Some(("Dried", Offered::Model)));
    let mine = w.key(Scope::Filament, 0).cloned().unwrap();
    for (how, name) in
        [(rslicer_presets::Export::Linked, "a.toml"), (rslicer_presets::Export::Standalone, "b.toml")]
    {
        let path = folder.path().join(name);
        w.export_preset(Kind::Filament, &mine, how, &path);
        let mut other = workspace();
        other.import_presets(&path);
        settle(&mut other);
        assert!(other.has_own_preset(Kind::Filament, "Dried"), "{:?}", other.notes);
        other.choose_filament(0, &mine);
        assert_eq!(other.number(Scope::Filament, 0, keys::FLOW_RATIO), 0.91, "{name}");
        // It was one step.
        other.run(Command::Undo);
        other.run(Command::Undo);
        assert!(!other.has_own_preset(Kind::Filament, "Dried"));
    }
}

#[test]
fn values_that_cannot_be_used_are_marked() {
    let mut w = workspace();
    let id = OptionId::from_name("layer.height").unwrap();
    assert_eq!(w.invalid(id), None);
    w.set_setting(&Target::Print, "layer.height", Some("0"), None);
    assert!(w.invalid(id).is_some());
    w.set_setting(&Target::Print, "layer.height", Some("thick"), None);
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
    assert_eq!(w.document().filament_count(), 1, "the last one stays");
}

#[test]
fn calibration_adds_a_plate_and_keeps_the_project() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.calibrate(Calibration::FlowRate, w.wish(0));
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

    w.run(Command::Duplicate);
    settle(&mut w);
    std::thread::sleep(AUTO_SLICE_DELAY);
    w.tick();
    assert!(w.is_slicing(w.plate()));
    w.run(Command::StopSlicing);
    settle(&mut w);
    w.tick();
    assert!(!w.is_slicing(w.plate()) && !w.is_sliced(w.plate()), "stopped is stopped");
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
    w.set_setting(&Target::Print, "wall.loops", Some("5"), None);
    w.save(&path);
    settle(&mut w);
    assert!(!w.is_modified(), "{:?}", w.notes);

    // Unsaved work is not lost without asking.
    let mut other = workspace();
    other.run(Command::AddSphere);
    other.open(&path, None);
    settle(&mut other);
    assert!(other.is_asked(&Pending::Open));
    assert_eq!(other.document().objects[0].name, "Sphere");
    other.proceed(&Pending::Open);
    settle(&mut other);
    assert_eq!(other.document().objects[0].name, "Cube");
    assert_eq!(other.name(), "lamp");
    assert_eq!(other.number(Scope::Print, 0, keys::WALL_LOOPS), 5.0);
    assert_eq!(project::color(other.document(), 1), [10, 200, 30]);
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
    w.export_gcode(w.finished().unwrap(), &path);
    settle(&mut w);
    w.run(Command::New);
    w.proceed(&Pending::New);
    w.open(&path, None);
    settle(&mut w);
    assert!(w.is_viewing() && w.shows_toolpaths(), "{:?}", w.notes);
    assert_eq!(w.name(), "cube.gcode");
    assert!(!w.can(Command::AddCube) && !w.can(Command::Save));
    w.run(Command::Prepare);
    assert!(!w.is_viewing() && !w.shows_toolpaths() && w.document().objects.is_empty());
}

#[test]
fn the_build_plate_follows_the_printer_until_the_user_picks_one() {
    use rslicer_config::enums::BedType;
    let mut w = workspace();
    w.choose_printer(&key(P1S));
    let (plates, plate) = w.build_plates();
    assert_eq!(plate, BedType::TexturedPei);
    assert!(plates.len() > 3 && !plates.contains(&BedType::Default));
    w.run(Command::AddCube);
    w.choose_build_plate(BedType::HighTemp);
    w.choose_printer(&key(X1C));
    assert_eq!(w.build_plates().1, BedType::HighTemp, "what the user picked stays");
    w.choose_printer(&key(P1S));
    w.proceed(&Pending::New);
    assert_eq!(w.build_plates().1, BedType::HighTemp, "and is remembered");
}

#[test]
fn project_files_not_understood_are_kept_when_saving() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lamp.3mf");
    let mut w = workspace();
    w.run(Command::AddCube);
    let mut project = Document::clone(w.document());
    project.info.edit().presets = vec![rslicer_model::EmbeddedPreset {
        kind: rslicer_model::PresetKind::Process,
        json: "{\"name\": \"fut".into(),
    }];
    Export::new(&project, Some(&w.resolved.config)).save(&path).unwrap();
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

/// Writes a color PLY: a cube of the given size whose bottom has another color than the rest.
fn two_colored(path: &Path, size: f32) {
    let mesh = rslicer_mesh::shapes::cuboid(size.into(), size.into(), size.into());
    let mut text = format!(
        "ply\nformat ascii 1.0\nelement vertex {}\nproperty float x\nproperty float y\nproperty float z\n\
         property uchar red\nproperty uchar green\nproperty uchar blue\nelement face {}\n\
         property list uchar int vertex_indices\nend_header\n",
        mesh.triangles().len() * 3,
        mesh.triangles().len()
    );
    for i in 0..mesh.triangles().len() {
        let corners = mesh.corners(i);
        let color = if corners.iter().all(|c| c.z < size / 2.0) { "250 40 40" } else { "30 60 220" };
        for c in corners {
            text += &format!("{} {} {} {color}\n", c.x, c.y, c.z);
        }
    }
    for i in 0..mesh.triangles().len() {
        text += &format!("3 {} {} {}\n", i * 3, i * 3 + 1, i * 3 + 2);
    }
    std::fs::write(path, text).unwrap();
}

#[test]
fn colors_of_models_become_filaments() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("two.ply");
    two_colored(&path, 20.0);
    let mut w = workspace();
    w.open(&path, None);
    settle(&mut w);
    let matching = w.matching.as_ref().expect("a question about colors");
    assert_eq!(matching.colors().len(), 2);
    w.match_new();
    assert_eq!(w.document().filament_count(), 3);
    let slots: BTreeSet<_> = w.matching.as_ref().unwrap().colors().map(|(_, slot)| slot).collect();
    assert_eq!(slots, [1, 2].into());
    let states = |w: &Workspace| {
        w.document().objects[0].parts[0].paint.color.states().map(usize::from).collect::<Vec<_>>()
    };
    assert_eq!(states(&w), [2, 3]);
    for (tint, slot) in w.matching.as_ref().unwrap().colors() {
        assert_eq!(project::color(w.document(), slot), tint.color);
    }
    w.match_color(0, 0);
    assert!(states(&w).contains(&1));
    w.run(Command::Undo);
    assert_eq!(states(&w), [2, 3]);
    for _ in 0..3 {
        w.run(Command::Undo);
    }
    w.tick();
    assert!(w.document().objects.is_empty() && w.matching.is_none());
}

#[test]
fn tiny_models_may_be_in_inches() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("tiny.stl");
    let mesh = rslicer_mesh::shapes::cuboid(1.0, 1.0, 1.0);
    rslicer_formats::write_stl(&mesh, std::fs::File::create(&path).unwrap()).unwrap();
    let mut w = workspace();
    w.open(&path, None);
    settle(&mut w);
    let action = w.notes.iter().find_map(|n| n.action.clone()).expect("an offer");
    w.act(w.moment(), action);
    let size = w.world_bounds(&w.document().objects[0].instances[0]).size();
    assert!((size - 25.4).abs().max_element() < 1e-3, "{size}");
}

#[test]
fn files_for_printers_show_each_of_their_plates() {
    use rslicer_formats::threemf::{Export, SliceInfo, SlicedPlate};
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("both.gcode.3mf");
    let mut document = Document::default();
    document.add_plate();
    let mut export = Export::new(&document, None);
    for plate in [1, 2] {
        let text = format!("G90\nM83\nG1 Z0.2\nG1 X10 Y10 F600\nG1 X{} Y10 E2\n", 10 + plate * 20);
        export.sliced.push(SlicedPlate {
            info: SliceInfo { plate, ..Default::default() },
            gcode: Box::new(std::io::Cursor::new(text.into_bytes())),
            layout: None,
        });
    }
    export.is_only_gcode = true;
    export.save(&path).unwrap();
    let mut w = workspace();
    w.open(&path, None);
    settle(&mut w);
    assert!(w.is_viewing(), "{:?}", w.notes);
    let (plates, shown) = w.viewed_plates().unwrap();
    assert_eq!((&*plates, shown), (&[1, 2][..], 1));
    let width = |w: &Workspace| w.result(w.plate()).unwrap().sliced.toolpath.bounds().max.x;
    let first = width(&w);
    w.view_plate(2);
    settle(&mut w);
    assert_eq!(w.viewed_plates().unwrap().1, 2);
    assert!(width(&w) > first + 15.0);
}

#[test]
fn unsaved_work_survives_a_crash() {
    let data = tempfile::tempdir().unwrap();
    let start = || {
        let mut w = workspace();
        w.keep_copies(data.path());
        w
    };
    let keep = |w: &mut Workspace| {
        w.keep_now();
        settle(w);
    };
    let left = || std::fs::read_dir(data.path().join("unsaved")).map_or(0, Iterator::count);
    let mut w = start();
    keep(&mut w);
    assert_eq!(left(), 0, "nothing to keep");
    w.run(Command::AddCube);
    w.set_setting(&Target::Print, "wall.loops", Some("5"), None);
    keep(&mut w);
    assert_eq!(left(), 1);
    assert_eq!(start().session.found.len(), 0, "it is in use");
    #[cfg(unix)]
    for file in std::fs::read_dir(
        std::fs::read_dir(data.path().join("unsaved")).unwrap().next().unwrap().unwrap().path(),
    )
    .unwrap()
    {
        let file = file.unwrap();
        let mode = std::os::unix::fs::PermissionsExt::mode(&file.metadata().unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600, "{:?} is private", file.file_name());
    }
    // Without saying goodbye.
    drop(w);

    let mut w = start();
    assert_eq!(w.session.found[0].name, "Cube");
    w.recover(0);
    settle(&mut w);
    assert_eq!(w.document().objects[0].name, "Cube");
    assert_eq!(w.number(Scope::Print, 0, keys::WALL_LOOPS), 5.0);
    assert!(w.is_modified() && w.file.is_none());
    drop(w);

    let mut w = start();
    assert_eq!(w.session.found.len(), 1, "it was not saved since");
    w.recover(0);
    settle(&mut w);
    let path = data.path().join("cube.3mf");
    w.save(&path);
    settle(&mut w);
    assert_eq!(left(), 0, "saved work needs no copy");
    w.run(Command::AddSphere);
    keep(&mut w);
    drop(w);

    let mut w = start();
    assert_eq!(
        (w.session.found[0].name.as_str(), w.session.found[0].file.as_ref()),
        ("cube.3mf", Some(&path))
    );
    w.recover(0);
    settle(&mut w);
    assert_eq!(w.file.as_ref(), Some(&path));
    assert_eq!(w.document().objects.len(), 2);
    w.end();
    assert_eq!(left(), 0, "given up");
}

#[test]
fn many_copies_are_put_down_quickly_and_only_on_request() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("many.3mf");
    let mut document = Document::default();
    let mut object = Object::new("Dot", [rslicer_model::Part::new("Dot", Shape::Cube.mesh())]);
    let plate = document.plates[0].id;
    object.instances = (0..1500).map(|_| Instance::new(plate, DAffine3::IDENTITY)).collect();
    document.insert(object);
    threemf::Export::new(&document, None).save(&path).unwrap();
    let mut w = workspace();
    w.import(&path);
    settle(&mut w);
    let size = w.waiting.as_ref().expect("a question").size();
    let pending = Pending::Large { name: "many.3mf".into(), size };
    assert!(w.is_asked(&pending));
    assert_eq!(size.copies, 1500);
    assert!(w.document().objects.is_empty());
    let start = Instant::now();
    w.proceed(&pending);
    assert_eq!(w.document().objects[0].instances.len(), 1500);
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
}

#[test]
fn cuts_with_pins_give_two_halves_that_fit() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.run(Command::Cut);
    let knife = w.knife.as_mut().unwrap();
    knife.joint = Joint::Pins;
    assert!(w.is_in_cut(DVec2::ZERO) && !w.is_in_cut(DVec2::new(30.0, 0.0)));
    w.place_pins();
    assert_eq!(w.knife.as_ref().unwrap().pins.len(), 2);
    w.toggle_pin(DVec2::ZERO);
    w.toggle_pin(DVec2::new(0.5, 0.0));
    w.toggle_pin(DVec2::new(50.0, 0.0));
    assert_eq!(w.knife.as_ref().unwrap().pins.len(), 2);
    w.cut();
    settle(&mut w);
    assert_eq!(w.tool, Tool::Select);
    let objects = &w.document().objects;
    assert_eq!(objects.len(), 2, "{:?}", w.notes);
    // Pegs are solid on one side and holes in the other.
    assert!(objects.iter().all(|o| o.parts.len() == 3));
    w.run(Command::Undo);
    assert_eq!(w.document().objects.len(), 1);
}

#[test]
fn subtracting_keeps_the_chosen_one() {
    use rslicer_mesh::BooleanOp;
    let mut w = workspace();
    w.run(Command::AddCube);
    w.run(Command::AddCylinder);
    let cylinder = w.selected().next().unwrap();
    let cube = w.document().objects[0].instances[0].clone();
    w.edit("Move", None, |d| {
        let at = cube.transform.translation;
        d.instance_mut(cylinder).unwrap().transform.translation = at + DVec3::new(0.0, 0.0, 5.0);
    });
    w.run(Command::SelectAll);
    assert_eq!(w.combinable(), ["Cube", "Cylinder"]);
    w.combine(BooleanOp::Difference, 0);
    settle(&mut w);
    assert_eq!(w.document().objects.len(), 1, "{:?}", w.notes);
    let object = &w.document().objects[0];
    let expected = 8000.0 - std::f64::consts::PI * 100.0 * 15.0;
    assert!((object.volume() - expected).abs() < 10.0, "{} instead of {expected}", object.volume());
}

#[test]
fn simplifying_follows_its_settings_and_can_be_taken_back() {
    let mut w = workspace();
    w.run(Command::AddSphere);
    w.run(Command::Simplify);
    settle(&mut w);
    let [before, fine] = w.draft.as_ref().unwrap().triangles();
    let thinning = Thinning { by_count: true, deviation: 0.0, percent: 10.0 };
    w.thin(thinning);
    settle(&mut w);
    let now = w.draft.as_ref().expect("still open").triangles()[1];
    assert!(fine < before && now <= before / 10 + 1, "{before} {fine} {now}");
    w.run(Command::Undo);
    let count = |w: &Workspace| w.document().objects[0].parts[0].mesh.triangles().len();
    assert_eq!(count(&w), before, "one step");
    w.run(Command::Redo);
    w.run(Command::Undo);
    w.tick();
    w.run(Command::Simplify);
    settle(&mut w);
    w.drop_draft();
    assert_eq!(count(&w), before);
}

#[test]
fn repair_says_what_it_did() {
    let mesh = rslicer_mesh::shapes::cuboid(20.0, 20.0, 20.0);
    let open = mesh.subset(1..mesh.triangles().len() as u32);
    let mut w = workspace();
    w.place(vec![Object::new("Open", [rslicer_model::Part::new("Open", open)])], None);
    settle(&mut w);
    let problem = w.problem_groups().into_iter().find(|p| p.fix == Some(Fix::Repair)).expect("a hint");
    w.fix_problems(&problem);
    settle(&mut w);
    assert!(w.notes.iter().any(|n| n.text.starts_with("Closed 1 hole")), "{:?}", w.notes);
    assert!(!w.problems(w.plate()).any(|p| p.fix == Some(Fix::Repair)));
    w.notes.clear();
    w.run(Command::Repair);
    settle(&mut w);
    assert!(w.notes[0].text.starts_with("Nothing to repair"));
}

#[test]
fn step_files_open_like_any_model() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../step/tests/data/utf8_part_names.step");
    let mut w = workspace();
    w.open(&path, None);
    settle(&mut w);
    assert!(!w.document().objects.is_empty(), "{:?}", w.notes);
}

#[test]
fn faces_are_put_together_and_on_the_plate() {
    use rslicer_mesh::Feature;

    let mut w = workspace();
    w.run(Command::AddCube);
    w.run(Command::AddCylinder);
    let ids: Vec<InstanceId> = w.document().instances().map(|(_, copy)| copy.id).collect();
    let face = |normal: DVec3, point: DVec3| Feature::Face { normal, point, edges: [].into() };
    let bounds = |w: &Workspace, id| w.world_bounds(w.document().instance(id).unwrap().1);
    let (cube, cylinder) = (bounds(&w, ids[0]), bounds(&w, ids[1]));
    // The bottom of the cylinder onto the right side of the cube.
    let bottom = cylinder.center().with_z(cylinder.min.z).as_dvec3();
    let side = cube.center().with_x(cube.max.x).as_dvec3();
    w.mate(ids[1], None, &face(DVec3::NEG_Z, bottom), &face(DVec3::X, side));
    let moved = bounds(&w, ids[1]);
    assert!((moved.min.x - cube.max.x).abs() < 1e-3);
    assert!((moved.size().x - cylinder.size().z).abs() < 1e-3, "it lies on its side");
    // Its round end down again, given as the face of the object, however it is turned now.
    w.place_on_face(ids[1], DVec3::NEG_Z);
    let placed = bounds(&w, ids[1]);
    assert!(placed.min.z.abs() < 1e-3 && (placed.size().z - cylinder.size().z).abs() < 1e-3);
}

#[test]
fn layer_heights_are_drawn_and_reset() {
    let mut w = workspace();
    w.run(Command::AddSphere);
    w.run(Command::LayerHeights);
    w.tick();
    let ladder = w.ladder.as_ref().expect("an object");
    let (top, layers, normal) = (ladder.top(), ladder.layers, ladder.params.layer_height);
    assert!(layers > 10 && !w.has_curve());
    // A stroke is one step to undo, whatever it goes through.
    for _ in 0..4 {
        w.pull_curve(top / 2.0, Pull::To(normal * 0.6), 4.0, 7);
        w.tick();
    }
    w.seal();
    let ladder = w.ladder.as_ref().unwrap();
    assert!(ladder.profile.height_at(top / 2.0) < normal * 0.75, "{}", ladder.profile.height_at(top / 2.0));
    assert!(ladder.layers > layers && w.has_curve());
    w.run(Command::Undo);
    w.tick();
    assert!(!w.has_curve());
    assert_eq!(w.ladder.as_ref().unwrap().layers, layers);
    // A ball has shallow slopes at the top and the bottom.
    w.adapt_curve(0.3, None);
    w.tick();
    let ladder = w.ladder.as_ref().unwrap();
    assert!(ladder.profile.height_at(top - 0.5) < ladder.profile.height_at(top / 2.0));
    w.drop_curve();
    w.tick();
    assert!(!w.has_curve());
}

#[test]
fn height_ranges_keep_apart_and_have_settings() {
    let mut w = workspace();
    w.run(Command::AddCube);
    let id = w.document().objects[0].id;
    w.add_range(id);
    w.add_range(id);
    let ranges = |w: &Workspace| -> Vec<[f64; 2]> {
        w.document().object(id).unwrap().height_ranges.iter().map(|r| [r.from, r.to]).collect()
    };
    let [first, second] = ranges(&w)[..] else { panic!("two ranges") };
    assert!(first[1] <= second[0]);
    w.move_range(id, 0, first[0], 1000.0, None);
    assert_eq!(ranges(&w)[0][1], second[0], "up to the next one");
    w.select_range(id, 0);
    let target = w.print_target();
    assert_eq!(target, Target::Range(id, 0));
    w.run(Command::LayerHeights);
    w.tick();
    assert_eq!(w.selected_range(), Some((id, 0)), "opening the tool keeps the selection");
    w.run(Command::Delete);
    assert_eq!(ranges(&w), [second]);
    assert_eq!(w.selected_range(), None);
}

#[test]
fn what_a_file_lost_is_told() {
    let flaw = |kind, text: &str| rslicer_formats::Problem {
        kind,
        part: "Lid".into(),
        text: text.into(),
        details: vec!["#12".into()],
    };
    use rslicer_formats::ProblemKind::{Coarse, Missing, NotKept, Open};
    let all = [flaw(Coarse, "is coarse"), flaw(Open, "has gaps"), flaw(Missing, "a face is lost")];
    let (kind, text, details) = files::flaws("lid.step", &all).expect("something to tell");
    assert!(text.contains("could not be read"), "the worst comes first: {text}");
    assert_eq!(kind, NoteKind::Error);
    let titles: Vec<_> = details.sections.iter().map(|(title, _)| title.as_str()).collect();
    assert_eq!(titles, ["Missing", "Coarser than usual"]);
    assert_eq!(details.sections[0].1, ["Lid: a face is lost", "    #12"]);
    // Gaps are a problem of the plate, with a way to close them.
    assert!(files::flaws("lid.stl", &all[1..2]).is_none());
    let attached = [flaw(NotKept, "are not kept")];
    let (kind, text, _) = files::flaws("lid.3mf", &attached).unwrap();
    assert_eq!((kind, text.contains("when you save")), (NoteKind::Info, true));
}

#[test]
fn ears_hold_down_corners() {
    use rslicer_config::enums::BrimType;

    let mut w = workspace();
    w.run(Command::AddCube);
    let id = w.document().objects[0].id;
    let kind = |w: &Workspace| w.document().object(id).unwrap().settings.get(keys::BRIM_TYPE);
    w.turn_to(2, 20.0, None);
    w.run(Command::BrimEars);
    w.tick();
    assert_eq!(w.add_ears_at_corners(125.0, 1.0, 8.0), 4);
    assert_eq!(w.add_ears_at_corners(125.0, 1.0, 8.0), 0, "corners have one each");
    assert_eq!(kind(&w), Some(BrimType::Painted), "or else they would not count");
    let work = w.ears.as_ref().unwrap();
    let corner = work.place(&w.brim_ears()[0]).expect("on the bed");
    let (near, _) = work.snap(corner + DVec2::splat(0.5), 2.0).unwrap();
    assert!(near.distance(corner) < 1e-3, "corners attract");
    w.move_ear(0, corner, 1);
    w.remove_ear(0);
    assert_eq!(w.brim_ears().len(), 3);
    w.remove_ears();
    assert_eq!(kind(&w), None);
    w.run(Command::Undo);
    assert_eq!((w.brim_ears().len(), kind(&w)), (3, Some(BrimType::Painted)));
}

#[test]
#[cfg(unix)]
fn commands_of_files_run_only_after_a_yes() {
    let folder = tempfile::tempdir().unwrap();
    let proof = folder.path().join("ran");
    let command = format!("touch {}", proof.display());
    let mut w = workspace();
    w.run(Command::AddCube);
    w.set_setting(&Target::Print, "output.post_processing_scripts", Some(&command), None);
    settle(&mut w);
    w.slice(w.plate());
    settle(&mut w);
    let path = folder.path().join("cube.gcode");
    let is_asked = |w: &Workspace| w.script_question.as_ref().map(|q| q.scripts.to_string());

    w.export_gcode(w.finished().unwrap(), &path);
    settle(&mut w);
    assert!(is_asked(&w).expect("a question").contains(&command));
    assert!(!path.exists() && !proof.exists(), "nothing happens before the answer");
    w.answer_scripts(ScriptAnswer::Cancel);
    settle(&mut w);
    assert!(!path.exists() && !proof.exists());

    w.export_gcode(w.finished().unwrap(), &path);
    w.answer_scripts(ScriptAnswer::Skip);
    settle(&mut w);
    assert!(path.exists() && !proof.exists());

    w.export_gcode(w.finished().unwrap(), &path);
    assert!(is_asked(&w).is_some(), "to skip them is no yes");
    w.answer_scripts(ScriptAnswer::Run { always: false });
    settle(&mut w);
    assert!(proof.exists(), "{:?}", w.notes);
    std::fs::remove_file(&proof).unwrap();
    w.export_gcode(w.finished().unwrap(), &path);
    assert!(is_asked(&w).is_some() && !proof.exists(), "once is once");
    w.answer_scripts(ScriptAnswer::Run { always: true });
    settle(&mut w);
    assert!(proof.exists());
    std::fs::remove_file(&proof).unwrap();
    w.export_gcode(w.finished().unwrap(), &path);
    assert_eq!(is_asked(&w), None, "the same commands are known now");
    settle(&mut w);
    assert!(proof.exists());

    // One more letter is another command.
    w.set_setting(&Target::Print, "output.post_processing_scripts", Some(&format!("{command}2")), None);
    settle(&mut w);
    w.slice(w.plate());
    settle(&mut w);
    w.export_gcode(w.finished().unwrap(), &path);
    assert!(is_asked(&w).is_some());
}

#[test]
fn texts_are_written_changed_and_cut_into_models() {
    let mut w = workspace();
    w.run(Command::AddCube);
    let (object, bounds) = {
        let object = &w.document().objects[0];
        (object.id, w.world_bounds(object.instances.first().unwrap()))
    };
    // From the front, at the middle of the cube.
    let at = bounds.center().as_dvec3() - DVec3::Y * 500.0;
    w.begin_text(Some((at, DVec3::Y)));
    settle(&mut w);
    if w.lettering.as_ref().unwrap().trouble.is_some() {
        return; // There are no fonts on this computer.
    }
    let part = |w: &Workspace| w.document().object(object).unwrap().parts.iter().nth(1).unwrap().clone();
    assert_eq!((part(&w).name.as_str(), w.selection.part), ("Text", Some(part(&w).id)));
    let front = |w: &Workspace| {
        let copy = w.document().object(object).unwrap().instances.first().unwrap();
        let part = part(w);
        part.mesh.bounds_transformed(&(w.placement(copy) * part.transform))
    };
    let depth = front(&w).size().y;
    assert!(
        (depth - 1.0).abs() < 0.1 && (front(&w).max.y - f64::from(bounds.min.y)).abs() < 0.1,
        "raised by 1 mm"
    );

    w.change_lettering(|recipe| {
        let Motif::Text(source) = &mut recipe.motif else { panic!() };
        source.text = "Left".into();
        recipe.kind = rslicer_model::PartKind::Negative;
    });
    // Leaving at once must not lose what was typed.
    w.run(Command::Deselect);
    settle(&mut w);
    assert!(w.lettering.is_none() && w.tool == Tool::Select);
    let cut = part(&w);
    assert_eq!((cut.name.as_str(), cut.kind), ("Left", rslicer_model::PartKind::Negative));
    assert!((front(&w).min.y - f64::from(bounds.min.y)).abs() < 0.1, "goes inside");

    // Later, from the project.
    assert!(w.edit_lettering(cut.id));
    settle(&mut w);
    let (version, place) = (part(&w).mesh.version(), part(&w).transform);
    assert_eq!(version, cut.mesh.version(), "opening changes nothing");
    w.turn_lettering(30.0);
    settle(&mut w);
    assert!((w.lettering_angle() - 30.0).abs() < 1e-6 && part(&w).transform != place);
    w.undo();
    settle(&mut w);
    assert!(w.lettering_angle().abs() < 1e-6, "the tool follows");
    w.undo();
    w.undo();
    settle(&mut w);
    assert_eq!(w.document().object(object).unwrap().parts.len(), 1);
    assert!(w.lettering.is_none());
}

#[test]
fn drawings_become_solid() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("badge.svg");
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="10mm" viewBox="0 0 20 10">
        <rect width="20" height="10"/></svg>"#;
    std::fs::write(&path, svg).unwrap();
    let mut w = workspace();
    w.begin_drawing(&path, None);
    settle(&mut w);
    let object = &w.document().objects[0];
    let size = w.world_bounds(object.instances.first().unwrap()).size();
    assert!((size - Vec3::new(20.0, 10.0, 1.0)).abs().max_element() < 0.05, "{size}");
    let record = object.parts.first().unwrap().emboss.clone().unwrap();
    assert_eq!(record.shape.file.as_ref().unwrap().path, "badge.svg", "no folders of this computer");
    w.change_lettering(|recipe| {
        recipe.how.depth = 3.0;
        recipe.placement *= DAffine3::from_scale(DVec3::new(2.0, 2.0, 1.0));
    });
    settle(&mut w);
    let copy = w.document().objects[0].instances.first().unwrap();
    let bounds = w.world_bounds(copy);
    assert!((bounds.size() - Vec3::new(40.0, 20.0, 3.0)).abs().max_element() < 0.05, "{bounds:?}");
    assert!(bounds.min.z.abs() < 1e-3);

    // It comes back from a file with everything that it takes to change it.
    let file = folder.path().join("a.3mf");
    w.save(&file);
    settle(&mut w);
    let mut other = workspace();
    other.open(&file, None);
    settle(&mut other);
    let part = other.document().objects[0].parts.first().unwrap().id;
    assert!(other.edit_lettering(part));
    settle(&mut other);
    other.change_lettering(|recipe| recipe.how.depth = 2.0);
    settle(&mut other);
    let copy = other.document().objects[0].instances.first().unwrap();
    assert!((other.world_bounds(copy).size() - Vec3::new(40.0, 20.0, 2.0)).abs().max_element() < 0.05);
}

#[test]
fn overhangs_are_turned_towards_the_auxiliary_fan() {
    // A block that leans to the right at 48°, which needs no support.
    let corner = |x: f32, y: f32, z: f32| Vec3::new(x + 0.9 * z, y, z);
    let vertices: Vec<Vec3> = [0.0, 10.0]
        .into_iter()
        .flat_map(|z| {
            [corner(0.0, 0.0, z), corner(40.0, 0.0, z), corner(40.0, 40.0, z), corner(0.0, 40.0, z)]
        })
        .collect();
    let mut triangles = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        triangles.extend([[i, j, j + 4], [i, j + 4, i + 4]]);
    }
    let mesh = rslicer_model::SharedMesh::new(rslicer_mesh::Mesh::new(vertices, triangles).unwrap());
    let lean = |fan: &str, has_fan: &str| {
        let mut w = workspace();
        w.place(vec![Object::new("Leaning", [rslicer_model::Part::new("Leaning", mesh.clone())])], None);
        w.set_setting(&Target::Printer, "auxiliary_fan.side", Some(fan), None);
        w.set_setting(&Target::Printer, "capabilities.auxiliary_fan", Some(has_fan), None);
        w.run(Command::Orient);
        settle(&mut w);
        w.document().objects[0].instances.first().unwrap().transform.matrix3.x_axis.x
    };
    assert!(lean("left", "1") < -0.99, "turned to the left");
    assert!(lean("both", "1") < -0.99);
    assert!(lean("right", "1") > 0.99);
    assert!(lean("undefined", "1") > 0.99 && lean("left", "0") > 0.99, "stays as it is");
}

#[test]
fn spools_are_described_as_the_printer_knows_them() {
    let mut w = workspace();
    let spool = rslicer_device::FilamentSlot { material: "PETG".into(), ..Default::default() };
    let chosen = w.filament_of(&spool).unwrap();
    assert_eq!(w.presets().name_of(Kind::Filament, &chosen), "Generic PETG");
    let filament = w.slot_filament(&chosen, [1, 2, 3]).unwrap();
    assert_eq!((filament.material.as_str(), filament.color), ("PETG", [1, 2, 3, 255]));
    assert_eq!(filament.preset_id, "GFG99");
    assert!(filament.nozzle_range.0 >= 200 && filament.nozzle_range.1 > filament.nozzle_range.0);
}

#[test]
fn models_arrive_turned_the_way_the_printer_prefers() {
    let mut w = workspace();
    w.set_setting(&Target::Printer, "bed.preferred_orientation", Some("90"), None);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bar.stl");
    let mesh = rslicer_mesh::shapes::cuboid(40.0, 10.0, 5.0);
    rslicer_formats::write_stl(&mesh, std::fs::File::create(&path).unwrap()).unwrap();
    w.import(&path);
    settle(&mut w);
    let (object, copy) = w.document().on_plate(w.plate()).next().unwrap();
    let size = object.bounds(&copy.transform).size();
    assert!((size - DVec3::new(10.0, 40.0, 5.0)).length() < 1e-3, "{size}");
}

#[test]
fn projects_without_settings_are_models_for_the_open_one() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("badge.3mf");
    let mut document = Document::default();
    let plate = document.plates[0].id;
    for slot in 0..3 {
        let mut object = Object::new("Piece", [rslicer_model::Part::new("Piece", Shape::Cube.mesh())]);
        object.set_filament(slot);
        object.instances.push(Instance::new(plate, DAffine3::IDENTITY));
        document.insert(object);
    }
    threemf::Export::new(&document, None).save(&path).unwrap();
    let mut w = workspace();
    w.run(Command::AddCube);
    w.open(&path, None);
    settle(&mut w);
    assert_eq!(w.document().objects.len(), 4, "nothing is replaced");
    assert!(!w.is_blocked(w.plate()), "nothing lies on anything else");
    // The file says that there are three filaments, but not which.
    assert_eq!(w.document().filament_count(), 1);
    assert!(w.matching.is_some());
    w.match_new();
    assert_eq!(w.document().filament_count(), 3);
    let used: Vec<_> = w.document().objects.iter().skip(1).map(|o| o.filament()).collect();
    assert_eq!(used, [0, 1, 2]);
}

#[test]
fn a_plate_fills_up_around_what_is_there() {
    let mut w = workspace();
    w.run(Command::AddCylinder);
    w.run(Command::AddCube);
    settle(&mut w);
    w.run(Command::FillPlate);
    settle(&mut w);
    let copies = w.document().objects[1].instances.len();
    // 256 mm in cubes of 20 mm with a little room, less the cylinder and the corner that the nozzle cannot use.
    assert!((60..150).contains(&copies), "{copies}");
    assert_eq!(w.document().objects[0].instances.len(), 1);
    assert!(!w.is_blocked(w.plate()), "{:?}", w.problems(w.plate()).collect::<Vec<_>>());
    w.run(Command::Undo);
    assert_eq!(w.document().objects[1].instances.len(), 1);
}

#[test]
fn a_message_about_a_file_begins_with_what_happened() {
    let mut w = workspace();
    let long = Path::new("/somewhere/Bracket for the shelf in the kitchen, version 12 (final).step");
    w.fail_with("open", long, "the file ends too early");
    let note = w.notes.last().unwrap();
    assert_eq!(note.text, "Could not open “Bracket for the shelf in t…(final).step”");
    let Some(NoteAction::Explain(details)) = &note.action else { panic!("{:?}", note.action) };
    let lines: Vec<_> = details.sections.iter().flat_map(|(_, lines)| lines).collect();
    assert_eq!(lines, ["The file ends too early", &long.display().to_string()]);
}

#[test]
fn a_new_p1s_starts_with_its_usual_filaments() {
    let mut w = with_prefs(Prefs::default());
    w.add_printer(&key(P1S), None, &Installed::default());
    assert_eq!(w.preset_name(Scope::Printer, 0), "P1S");
    let named = w.named(Scope::Filament, 0);
    assert_eq!(
        (named.name.as_str(), named.brand.as_str(), named.material.as_str()),
        ("PLA Basic", "Bambu Lab", "PLA")
    );
    assert_eq!(w.named(Scope::Print, 0).text(), "Standard · 0.20 mm");
    let offers = w.offers();
    let bambu = offers.brands.iter().find(|brand| brand.name == "Bambu Lab").unwrap();
    let names: Vec<_> =
        bambu.materials.iter().flat_map(|one| &one.filaments).map(|one| one.name.as_str()).collect();
    for usual in ["PLA Basic", "PLA Matte", "PETG HF", "ABS"] {
        assert_eq!(names.iter().filter(|name| **name == usual).count(), 1, "{usual}: {names:?}");
    }
    // Nobody has to read how other programs tell presets of the same name apart.
    let all = offers.brands.iter().flat_map(|brand| &brand.materials).flat_map(|one| &one.filaments);
    let all = all.map(|one| &one.name).chain(offers.processes.iter().map(|one| &one.name));
    assert!(all.into_iter().all(|name| !name.contains('@') && !name.contains("BBL")));
}

/// That projects as such have none is tested where they are written.
#[test]
fn copies_of_unsaved_work_have_no_keys_of_printers() {
    let data = tempfile::tempdir().unwrap();
    let mut w = workspace();
    w.keep_copies(data.path());
    w.run(Command::AddCube);
    w.edit("Change", None, |document| {
        let setup = document.setup.as_mut().unwrap().edit();
        setup.printer.edits.set_text(keys::CONNECTION_API_KEY.id, "hunter2").unwrap();
    });
    let key = |w: &Workspace| {
        let key = w.setup().unwrap().printer.edits.get(keys::CONNECTION_API_KEY);
        key.map(|key| key.to_string()).unwrap_or_default()
    };
    assert_eq!(key(&w), "hunter2");
    w.keep_now();
    settle(&mut w);
    drop(w);
    let mut folders = vec![data.path().to_owned()];
    let mut files = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files += 1;
                let bytes = std::fs::read(&path).unwrap();
                assert!(!bytes.windows(7).any(|w| w == b"hunter2"), "{path:?}");
            }
        }
    }
    assert!(files > 0);
    let mut w = workspace();
    w.keep_copies(data.path());
    w.recover(0);
    settle(&mut w);
    assert_eq!((w.document().objects.len(), key(&w).as_str()), (1, ""));
}

/// The project that OrcaSlicer itself brings along: a badge in several colors without settings.
#[test]
#[ignore = "needs .reference"]
fn the_badge_of_the_reference_opens_arranged_and_can_be_sliced() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.reference/orca-v2.5.4/resources/handy_models/OrcaSliced.3mf"
    );
    let mut w = workspace();
    w.open(std::path::Path::new(path), None);
    settle(&mut w);
    if w.matching.is_some() {
        w.match_new();
        settle(&mut w);
    }
    assert!(!w.document().objects.is_empty());
    let problems = w.problems(w.plate()).cloned().collect::<Vec<_>>();
    assert!(!w.is_blocked(w.plate()), "{problems:?}");
    w.run(Command::Slice);
    settle(&mut w);
    let result = w.result(w.plate()).expect("it can be sliced");
    println!(
        "{} objects, {} filaments, {} layers, {} s, {:?}, notes {:?}",
        w.document().objects.len(),
        w.document().filament_count(),
        result.sliced.toolpath.layers().len(),
        result.sliced.seconds,
        problems,
        w.notes
    );
}

/// Whatever lies in the folder for unsaved work: starting must neither wait nor change anything elsewhere.
#[test]
#[cfg(unix)]
fn strange_things_among_unsaved_work_do_no_harm() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let data = tempfile::tempdir().unwrap();
    let root = data.path().join("unsaved");
    let folder = |name: &str| {
        let folder = root.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("project.3mf"), "x").unwrap();
        folder
    };
    for i in 0..60 {
        folder(&format!("old {i}"));
    }
    let other = data.path().join("other");
    std::fs::write(&other, "mine").unwrap();
    std::fs::set_permissions(&other, PermissionsExt::from_mode(0o644)).unwrap();
    symlink(&other, folder("link").join("lock")).unwrap();
    for name in ["about.json", "lock"] {
        let made = std::process::Command::new("mkfifo").arg(folder(name).join(name)).status().unwrap();
        assert!(made.success());
    }
    let (sender, done) = std::sync::mpsc::channel();
    let path = data.path().to_owned();
    std::thread::spawn(move || {
        let mut w = workspace();
        w.keep_copies(&path);
        _ = sender.send(w.session.found.len());
    });
    let found = done.recv_timeout(Duration::from_secs(20)).expect("it does not hang");
    assert_eq!(found, 20, "each keeps a file open");
    assert_eq!(other.metadata().unwrap().permissions().mode() & 0o777, 0o644);
}

#[test]
fn a_plate_can_have_a_build_plate_of_its_own() {
    use rslicer_config::enums::BedType;

    let mut w = workspace();
    let plate = w.plate();
    w.edit("Change", None, |d| {
        d.plates.get_mut(plate).unwrap().settings.set(keys::BED_TYPE, BedType::Engineering);
    });
    assert_eq!(w.build_plate(), BedType::Engineering);
    w.choose_build_plate(BedType::HighTemp);
    assert_eq!(w.build_plate(), BedType::HighTemp, "what is chosen counts");
    let used = w.document().with_settings(w.document().plate(plate).map(|plate| &**plate), None, None, |s| {
        s.get(keys::BED_TYPE)
    });
    assert_eq!(used, Some(BedType::HighTemp));
}

/// Prints what is asked about each project in the folder `RSLICER_PROJECTS`, or in the cases for comparing with the
/// reference. Those are ordinary, so nothing should be.
#[test]
#[ignore = "needs .reference"]
fn ordinary_projects_raise_no_questions() {
    let own = std::env::var("RSLICER_PROJECTS").ok();
    let cases = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.reference/cases");
    let folder = own.clone().unwrap_or_else(|| cases.into());
    let mut asked = 0;
    let mut files: Vec<_> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect();
    files.sort();
    for mut path in files {
        if path.is_dir() {
            path.push("project.3mf");
        }
        if !path.extension().is_some_and(|ending| ending == "3mf") || !path.is_file() {
            continue;
        }
        let mut w = workspace();
        w.open(&path, None);
        settle(&mut w);
        let Some(question) = &w.risk_question else {
            println!("quiet {}", path.display());
            // Not because it did not open.
            let is_waiting = w.waiting.is_some();
            let notes = w.notes.iter().map(|note| &note.text);
            println!("    {} objects, waiting: {is_waiting}", w.document().objects.len());
            notes.take(4).for_each(|text| println!("    {text}"));
            continue;
        };
        asked += 1;
        println!("{}", path.display());
        for risk in question.risks.iter().take(12) {
            println!("    {:?} {}", risk.group, risk.text);
            risk.lines.iter().take(3).for_each(|line| println!("        {line}"));
        }
        println!("    {} in all, then {:?}", question.risks.len(), question.safe);
    }
    assert!(own.is_some() || asked == 0, "{asked} projects");
}

#[test]
fn a_project_has_no_more_filaments_than_can_be_opened_again() {
    let mut w = workspace();
    for _ in 0..70 {
        w.add_filament();
    }
    assert_eq!(w.document().filament_count(), rslicer_config::MAX_FILAMENTS);
}

#[test]
fn nothing_gets_out_that_leaves_the_printable_space() {
    let mut w = workspace();
    w.run(Command::AddCube);
    // Close enough to the edge that a wide raft does not fit.
    w.edit("Move", None, |document| {
        let copy = document.objects[0].instances[0].id;
        document.instance_mut(copy).unwrap().transform =
            DAffine3::from_translation(glam::dvec3(13.0, 128.0, 0.0));
    });
    w.run(Command::Slice);
    settle(&mut w);
    assert!(w.finished().is_some());
    for (key, value) in [("raft.first_layer_expansion", "12"), ("xy_compensation.contour", "50")] {
        w.set_setting(&Target::Print, "raft.layers", Some("2"), None);
        w.set_setting(&Target::Print, key, Some(value), None);
        w.notes.clear();
        w.run(Command::Slice);
        settle(&mut w);
        assert!(!w.is_sliced(w.plate()) && w.finished().is_none(), "{key}");
        let said = w.notes.iter().map(|n| &n.text).chain(w.problems(w.plate()).map(|p| &p.text));
        let said: Vec<_> = said.cloned().collect();
        assert!(
            said.iter().any(|text| text.contains("leave the space") || text.contains("wider than the plate")),
            "{said:?}"
        );
        // An export begins with `finished`, and what goes to a printer or its memory card with this.
        let job = rslicer_device::UploadJob::default();
        w.dispatch(Order {
            printer: "p1s".into(),
            is_bundle: true,
            job,
            spools: Vec::new(),
            accepted: Vec::new(),
        });
        settle(&mut w);
        assert!(w.parcels.is_empty(), "{key}");
        w.revert_all(&Target::Print);
    }
}

/// Such as 10 mm in nanometres.
#[test]
fn a_model_in_a_far_too_small_unit_opens_calmly_and_can_be_scaled_down() {
    let folder = tempfile::tempdir().unwrap();
    for height in [1e5, 1e7, 1e30] {
        let path = folder.path().join("rod.stl");
        let mesh = rslicer_mesh::shapes::cuboid(10.0, 10.0, height);
        rslicer_formats::write_stl(&mesh, std::fs::File::create(&path).unwrap()).unwrap();
        let mut w = workspace();
        w.open(&path, None);
        settle(&mut w);
        assert!(w.document().objects.len() == 1 && w.notes.is_empty(), "{:?}", w.notes);
        w.run(Command::Slice);
        settle(&mut w);
        let said: Vec<_> = w.problems(w.plate()).map(|problem| problem.text.clone()).collect();
        assert!(!w.is_sliced(w.plate()) && w.notes.is_empty(), "{:?}", w.notes);
        assert!(said.len() == 1 && said[0].contains("may be in the wrong unit"), "{said:?}");

        w.run(Command::SelectAll);
        let factor = Vec3::new(1.0, 1.0, (20.0 / height) as f32);
        w.drag(&w.grab(), w.selection_bounds().center(), GizmoDrag::Scale(factor), 1);
        w.seal();
        let bounds = w.selection_bounds();
        assert!((bounds.max.z - 20.0).abs() < 0.01 && bounds.min.z.abs() < 0.01, "{height:e}: {bounds:?}");
        settle(&mut w);
        w.run(Command::Slice);
        settle(&mut w);
        let said: Vec<_> = w.problems(w.plate()).map(|problem| &problem.text).collect();
        assert!(w.is_sliced(w.plate()), "{height:e}: {:?} {said:?} {bounds:?}", w.notes);
        w.run(Command::Undo);
        w.tick();
        assert!(w.selection_bounds().max.z as f64 > height * 0.99);
    }
}

#[test]
fn too_little_memory_is_told_and_everything_goes_on() {
    use rslicer_engine::memory::Budget;
    let folder = tempfile::tempdir().unwrap();
    let mut w = workspace();
    w.run(Command::AddCube);
    settle(&mut w);
    let model = folder.path().join("ball.stl");
    let ball = rslicer_mesh::shapes::sphere(20.0, 600);
    rslicer_formats::write_stl(&ball, &mut std::fs::File::create(&model).unwrap()).unwrap();
    let gcode = folder.path().join("long.gcode");
    let lines = (0..300_000).map(|i| format!("G1 X{} Y{} Z0.2 E.1\n", i % 200, i % 170));
    std::fs::write(&gcode, lines.collect::<String>()).unwrap();

    let usual = std::mem::replace(&mut w.engine, Arc::new(Engine::with_budget(Budget::new(1))));
    let project = w.document().clone();
    let attempts: [&dyn Fn(&mut Workspace); 3] =
        [&|w| w.run(Command::Slice), &|w| w.open(&model, None), &|w| w.open(&gcode, None)];
    for (i, attempt) in attempts.iter().enumerate() {
        w.notes.clear();
        attempt(&mut w);
        settle(&mut w);
        let [note] = &w.notes[..] else { panic!("{i}: {:?}", w.notes) };
        assert_eq!(note.kind, NoteKind::Error);
        assert!(note.text.contains("GB of memory"), "{i}: {}", note.text);
        assert!(Arc::ptr_eq(w.document(), &project) && w.viewing.is_none(), "{i}: the project is as it was");
    }
    w.engine = usual;
    w.notes.clear();
    w.run(Command::Slice);
    settle(&mut w);
    assert!(w.is_sliced(w.plate()), "{:?}", w.notes);
    w.open(&model, None);
    settle(&mut w);
    assert_eq!(w.document().objects.len(), 2, "{:?}", w.notes);

    // The same for what changes models, but not for keeping them.
    w.engine = Arc::new(Engine::with_budget(Budget::new(1)));
    let project = w.document().clone();
    for command in [Command::Arrange, Command::FillPlate, Command::Orient, Command::Repair] {
        w.notes.clear();
        w.run(command);
        settle(&mut w);
        let [note] = &w.notes[..] else { panic!("{command:?}: {:?}", w.notes) };
        assert!(note.text.contains("GB of memory"), "{command:?}: {}", note.text);
        assert!(Arc::ptr_eq(w.document(), &project), "{command:?}");
    }
    let saved = folder.path().join("saved.3mf");
    w.notes.clear();
    w.save(&saved);
    settle(&mut w);
    assert!(saved.exists() && w.notes.iter().all(|note| note.kind != NoteKind::Error), "{:?}", w.notes);
}

#[test]
fn renaming_a_project_renames_its_file() {
    let folder = tempfile::tempdir().unwrap();
    let mut w = workspace();
    w.rename_project(" Lamp: v2 ");
    assert_eq!(w.name(), "Lamp- v2", "a name that a file can have");
    w.save(&folder.path().join("Lamp.3mf"));
    settle(&mut w);
    assert_eq!(w.name(), "Lamp");
    w.rename_project("Desk lamp 2.0");
    let path = folder.path().join("Desk lamp 2.0.3mf");
    assert_eq!((w.name().as_str(), w.file.as_ref()), ("Desk lamp 2.0", Some(&path)));
    assert!(path.exists() && w.recent_files(9) == [path.clone()]);

    std::fs::write(folder.path().join("Taken.3mf"), "").unwrap();
    w.rename_project("Taken");
    assert_eq!(w.file, Some(path), "nothing is written over");
    assert_eq!(w.notes.last().map(|note| note.kind), Some(NoteKind::Error));
    w.rename_project("  ");
    assert_eq!(w.name(), "Desk lamp 2.0");
}

#[test]
fn slicing_the_plate_on_show_is_told_by_the_button_and_other_jobs_by_the_pill() {
    let mut w = workspace();
    w.run(Command::AddCube);
    w.run(Command::Slice);
    assert_eq!(w.job_on_show(), None);
    w.run(Command::NewPlate);
    let job = w.job_on_show().expect("another plate is on show");
    w.stop_job(job.id);
    settle(&mut w);
    assert_eq!(w.job_on_show(), None);
}
