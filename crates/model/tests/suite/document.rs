//! What a document promises about ids, sharing, undo and change detection.

use crate::common;

use std::sync::Arc;

use common::*;
use rslicer_config::{DynamicConfig, Lookup, keys, mixed};
use rslicer_geometry::glam::{DAffine3, DVec3};
use rslicer_mesh::Paint;
use rslicer_model::*;
use rslicer_presets::{Libraries, Library, MANIFEST, PresetKey};

#[test]
fn objects_stand_centered_on_their_position() {
    let (document, plate, _) = project(1);
    let (object, instance) = document.on_plate(plate).next().unwrap();
    let bounds = object.bounds(&instance.transform);
    assert_near(bounds.min, [90.0, 90.0, 0.0], 1e-4);
    assert_near(bounds.max, [110.0, 110.0, 20.0], 1e-4);
}

#[test]
fn copies_of_a_document_share_what_is_not_changed() {
    let (old, plate, id) = project(1);
    let mut new = old.clone();
    new.insert(standing("Other", [Part::new("Other", cube(5.0, 5.0, 5.0))], plate, [10.0, 10.0]));
    assert!(Arc::ptr_eq(old.object(id).unwrap(), new.object(id).unwrap()));
    new.object_mut(id).unwrap().name = "Renamed".into();
    assert_eq!(old.object(id).unwrap().name, "Cube");
    assert!(old.objects[0].parts.is_same(&new.objects[0].parts));
}

#[test]
fn ids_are_never_used_twice() {
    let (document, _, id) = project(1);
    let mut history = History::new(document);
    let first = history.edit("Duplicate", None, |d| d.duplicate_objects(&[id], DVec3::X * 30.0)[0]);
    history.undo();
    let second = history.edit("Duplicate", None, |d| d.duplicate_objects(&[id], DVec3::X * 30.0)[0]);
    assert_ne!(first, second, "a cache could still know the first");
    let document = history.present();
    let mut ids: Vec<u32> = document.plates.iter().map(|p| p.id.0).collect();
    for object in &document.objects {
        ids.push(object.id.0);
        ids.extend(object.parts.iter().map(|p| p.id.0));
        ids.extend(object.instances.iter().map(|i| i.id.0));
    }
    let count = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), count);
}

#[test]
fn copies_can_have_the_numbers_of_a_file() {
    let (mut document, _, id) = project(1);
    let copies = vec![Instance::clone(&document.objects[0].instances[0]); 3];
    document.add_instances(id, copies);
    let numbers = |d: &Document| d.objects[0].instances.iter().map(|i| i.id.0).collect::<Vec<_>>();
    let [a, b, c, d] = numbers(&document)[..] else { panic!() };
    // The second wants the number of the last, which has to give it up; two want the same; one is out of range.
    let mut wanted = [(69, a), (d, b), (88, c), (88, d), (u32::MAX, c)].map(|(n, id)| (n, InstanceId(id)));
    document.number_instances(&mut wanted);
    let new = numbers(&document);
    assert_eq!(new[..3], [69, d, c]);
    assert!(new[3] > 69, "{new:?}");
    assert_eq!(wanted.map(|(_, id)| id.0), [69, d, c, new[3], c]);
    let next = document.duplicate_objects(&[id], DVec3::X)[0];
    assert!(document.object(next).unwrap().instances.iter().all(|i| i.id.0 > new[3]));
}

#[test]
fn replacing_keeps_the_ids_that_still_mean_the_same() {
    let (mut document, _, id) = project(1);
    let old = Object::clone(document.object(id).unwrap());
    let twin = Object { name: "Twin".into(), ..old.clone() };
    let ids = document.replace_object(id, [old.clone(), twin]);
    assert_eq!(ids[0], id);
    assert_ne!(ids[1], id);
    assert_eq!(document.objects[0].parts[0].id, old.parts[0].id);
    assert_ne!(document.objects[1].parts[0].id, old.parts[0].id);
    assert_ne!(document.objects[1].instances[0].id, old.instances[0].id);
}

#[test]
fn names_stay_unique() {
    let (mut document, _, id) = project(1);
    assert_eq!(document.free_name("Cube"), "Cube 2");
    document.duplicate_objects(&[id], DVec3::ZERO);
    assert_eq!(document.free_name("Cube 2"), "Cube 3");
    document.object_mut(id).unwrap().name = "M8".into();
    assert_eq!(document.free_name("M8"), "M8 2");
}

#[test]
fn undo_walks_back_and_forth() {
    let (document, _, id) = project(1);
    let mut history = History::new((document, "selection"));
    assert!(!history.is_modified());
    for step in 1..=50 {
        history.edit("Move", Some(7), |(d, _)| {
            let instance = d.object(id).unwrap().instances[0].id;
            d.transform_instances(&[instance], DAffine3::from_translation(DVec3::X * f64::from(step)));
        });
    }
    history.seal();
    let state = history.state();
    history.edit("Rename", None, |(d, view)| {
        d.object_mut(id).unwrap().name = "New".into();
        *view = "other";
    });
    history.mark_saved(state);
    assert!(history.is_modified());
    assert_eq!(history.undo_labels().collect::<Vec<_>>(), ["Rename", "Move"]);
    assert!(history.undo());
    assert!(!history.is_modified(), "back at what was saved");
    assert_eq!((history.present().1, history.redo_labels().next()), ("selection", Some("Rename")));
    let x = |h: &History<(Document, &str)>| h.present().0.objects[0].instances[0].transform.translation.x;
    assert_eq!(x(&history), 100.0 + 1275.0);
    assert!(history.undo() && !history.undo());
    assert_eq!(x(&history), 100.0);
    assert!(history.redo() && history.redo() && !history.redo());
    assert_eq!(history.present().0.objects[0].name, "New");
    history.undo();
    history.edit("Else", None, |(d, _)| {
        d.add_plate();
    });
    assert!(!history.redo(), "a new edit ends the redo path");
}

#[test]
fn undo_forgets_by_memory() {
    let (document, plate, _) = project(1);
    let mut history = History::new(document);
    let ball = || rslicer_mesh::shapes::sphere(10.0, 200);
    let size = size_of_val(ball().vertices()) + size_of_val(ball().triangles());
    history.max_memory = 5 * size;
    for _ in 0..20 {
        // The old mesh is only kept by the history.
        history.edit("Replace", None, |d| {
            let last = d.objects.last().unwrap().id;
            d.remove_object(last);
            d.insert(standing("Ball", [Part::new("Ball", ball())], plate, [50.0, 50.0]))
        });
    }
    assert_eq!(history.undo_labels().count(), 4, "steps of about one mesh each");
    // Moving things costs next to nothing.
    for _ in 0..900 {
        history.edit("Rename", None, |d| {
            let last = d.objects.last().unwrap().id;
            d.object_mut(last).unwrap().name.push('x');
        });
    }
    assert!(history.undo_labels().count() > 900);
}

#[test]
fn fingerprints_follow_meaning() {
    let (mut document, plate, id) = project(1);
    let empty_config: Shared<DynamicConfig> = DynamicConfig::new().into();
    let print = |document: &Document, plate| document.fingerprint(&empty_config, plate);
    let before = print(&document, plate);
    document.object_mut(id).unwrap().name = "Renamed".into();
    assert_eq!(print(&document, plate), before, "names do not affect slicing");
    let mut config = DynamicConfig::new();
    config.set(keys::WALL_LOOPS, 4);
    assert_ne!(document.fingerprint(&config.into(), plate), before);

    let part = document.objects[0].parts[0].id;
    let mut paint = Paint::default();
    paint.set(3, 1);
    document.part_mut(part).unwrap().paint.seam = paint.into();
    let painted = print(&document, plate);
    assert_ne!(painted, before);

    let other = document.add_plate();
    let empty = print(&document, other);
    let instance = document.objects[0].instances[0].id;
    document.transform_instances(&[instance], DAffine3::from_translation(DVec3::X));
    assert_ne!(print(&document, plate), painted);
    assert_eq!(print(&document, other), empty);
}

#[test]
fn changes_name_what_differs() {
    let (old, plate, id) = project(1);
    assert!(!Changes::between(&old, &old.clone()).any());

    let mut new = old.clone();
    let instance = new.objects[0].instances[0].id;
    new.transform_instances(&[instance], DAffine3::from_translation(DVec3::X));
    let moved = ObjectChanges { instances: true, ..Default::default() };
    assert_eq!(Changes::between(&old, &new).objects, [(id, moved)]);
    new.transform_instances(&[instance], DAffine3::from_rotation_z(1.0));
    let turned = ObjectChanges { orientation: true, ..moved };
    assert_eq!(Changes::between(&old, &new).objects, [(id, turned)]);

    let mut new = old.clone();
    let added = new.insert(standing("New", [Part::new("New", cube(5.0, 5.0, 5.0))], plate, [10.0, 10.0]));
    new.object_mut(id).unwrap().settings.set(keys::WALL_LOOPS, 5);
    new.objects.relocate(added, 0);
    let changes = Changes::between(&old, &new);
    assert_eq!((changes.added, changes.order, changes.setup), (vec![added], false, false));
    assert_eq!(changes.objects, [(id, ObjectChanges { settings: true, ..Default::default() })]);
    let mut swapped = new.clone();
    swapped.objects.relocate(added, 1);
    assert!(Changes::between(&new, &swapped).order);

    let mut new = old.clone();
    let part = new.objects[0].parts[0].id;
    new.part_mut(part).unwrap().transform.translation.z += 1.0;
    let geometry = ObjectChanges { geometry: true, ..Default::default() };
    assert_eq!(Changes::between(&old, &new).objects, [(id, geometry)]);
    // An edit that changes nothing in the end.
    new.part_mut(part).unwrap().transform.translation.z -= 1.0;
    assert!(!Changes::between(&old, &new).any());
}

#[test]
fn plates_can_be_duplicated_and_removed() {
    let (mut document, plate, id) = project(1);
    let instance = Instance::new(plate, DAffine3::from_translation(DVec3::new(50.0, 50.0, 0.0)));
    document.add_instances(id, [instance]);
    let copy = document.duplicate_plate(plate).unwrap();
    assert_eq!((document.objects.len(), document.on_plate(copy).count()), (2, 2));
    assert!(document.objects[0].parts[0].mesh.is_same(&document.objects[1].parts[0].mesh));
    document.remove_plate(plate);
    assert_eq!((document.objects.len(), document.plates.len()), (1, 1));
    document.remove_plate(copy);
    assert_eq!((document.objects.len(), document.plates.len()), (0, 1), "the last plate stays");
}

#[test]
fn the_last_solid_part_stays() {
    let (mut document, _, id) = project(1);
    let solid = document.objects[0].parts[0].id;
    assert!(!document.remove_part(solid));
    assert!(!document.set_part_kind(solid, PartKind::Modifier));
    let modifier = Part::new("Modifier", cube(5.0, 5.0, 5.0)).with_kind(PartKind::Modifier);
    let modifier = document.add_part(id, modifier).unwrap();
    assert!(!document.remove_part(solid));
    assert!(document.remove_part(modifier));
    assert!(!document.remove_part(modifier));
}

#[test]
fn adding_parts_does_not_move_the_object() {
    let (mut document, _, id) = project(1);
    let part =
        Part::new("Tower", cube(5.0, 5.0, 40.0)).with_transform(DAffine3::from_translation(DVec3::X * 30.0));
    let part = document.add_part(id, part).unwrap();
    let object = &document.objects[0];
    let bounds = object.bounds(&object.instances[0].transform);
    assert_near(bounds.min, [90.0, 90.0, 0.0], 1e-4);
    assert_near(bounds.max, [135.0, 110.0, 40.0], 1e-4);
    // The origin follows the footprint.
    let own = object.bounds(&DAffine3::IDENTITY);
    assert_near(own.center().with_z(own.min.z), [0.0; 3], 1e-4);
    assert_eq!(document.part(part).unwrap().1.name, "Tower");
}

// Orca: Model.cpp::ModelVolume::update_extruder_count_when_delete_filament
#[test]
fn removing_a_filament_updates_everything_that_names_it() {
    let (mut document, plate, id) = project(4);
    let object = document.object_mut(id).unwrap();
    object.set_filament(3);
    object.settings.set(keys::FILAMENT_FOR_SUPPORT, 2);
    object.height_ranges.push(HeightRange { from: 1.0, to: 2.0, settings: Default::default() });
    object.height_ranges[0].settings.set(keys::FILAMENT_FOR_OBJECT, 3);
    let mut paint = Paint::default();
    (1..=4).for_each(|state| paint.set(u32::from(state), state));
    let part = object.parts.at_mut(0);
    part.paint.color = paint.into();
    part.set_filament(Some(1));
    document.setup.as_mut().unwrap().edit().process.edits.set(keys::FILAMENT_FOR_PRIME_TOWER, 4);
    let states = |d: &Document| {
        let paint = &d.objects[0].parts[0].paint.color;
        (1..=4).map(|t| paint.hex(t).unwrap_or_default()).collect::<Vec<_>>()
    };

    let mut other = document.clone();
    assert!(document.remove_filament(1, None));
    let object = &document.objects[0];
    assert_eq!((object.filament(), object.parts[0].filament()), (2, None));
    assert_eq!(rslicer_config::Lookup::get(&object.settings, keys::FILAMENT_FOR_SUPPORT), None);
    assert_eq!(
        rslicer_config::Lookup::get(&object.height_ranges[0].settings, keys::FILAMENT_FOR_OBJECT),
        Some(2)
    );
    assert_eq!(states(&document), ["4", "", "8", "0C"]);
    assert_eq!(document.setup.as_ref().unwrap().process.edits.get(keys::FILAMENT_FOR_PRIME_TOWER), Some(3));
    assert_eq!(document.color(1), Some(Color::rgb(2, 0, 0)));

    assert!(other.remove_filament(1, Some(3)));
    assert_eq!(states(&other), ["4", "0C", "8", "0C"]);
    assert_eq!(other.objects[0].parts[0].filament(), Some(2));
    assert_eq!(other.filaments_used(plate).into_iter().collect::<Vec<_>>(), [0, 1, 2]);
    while other.remove_filament(0, None) {}
    assert_eq!((other.filament_count(), other.objects[0].filament()), (1, 0));
}

#[test]
fn presets_and_their_edits_are_part_of_the_project() {
    let key = |text: &str| {
        let (library, id) = text.split_once(':').unwrap();
        PresetKey { library: library.parse().unwrap(), id: id.parse().unwrap() }
    };
    let (document, plate, id) = project(3);
    let mut history = History::new(document);
    let mut setup = Setup::new(
        key("my:printer"),
        key("rslicer:fine"),
        ["a", "b", "c"].map(|f| key(&format!("rslicer:{f}"))),
    );
    setup.process.edits.set(keys::FILAMENT_FOR_PRIME_TOWER, 3);
    setup.project.set(keys::FILAMENT_FOR_SUPPORT, 2);
    setup.project.set(keys::FLOW_RATIO, [0.9, 1.0, 1.1].into());
    setup.project.set(keys::FLOW_MAX_VOLUMETRIC_SPEED, [12.0].into());
    history.edit("Presets", None, |d| d.set_setup(setup.clone()));
    history.edit("Color", None, |d| (0..3).for_each(|i| d.set_color(i, Color::rgb(i as u8, 0, 0))));
    history.edit("Remove", None, |d| assert!(d.remove_filament(1, None)));

    let document = history.present();
    let left = document.setup.as_ref().unwrap();
    let filaments: Vec<_> = left.filaments.iter().map(|f| f.preset.to_string()).collect();
    assert_eq!(filaments, ["rslicer:a", "rslicer:c"]);
    assert_eq!(left.process.edits.get(keys::FILAMENT_FOR_PRIME_TOWER), Some(2));
    assert_eq!(left.project.get(keys::FILAMENT_FOR_SUPPORT), None);
    assert_eq!(left.project.text(keys::FLOW_RATIO.id).unwrap(), "0.9,1.1");
    assert_eq!(left.project.text(keys::FLOW_MAX_VOLUMETRIC_SPEED.id).unwrap(), "12");
    assert_eq!((document.filament_count(), document.color(1)), (2, Some(Color::rgb(2, 0, 0))));

    // The values of a preset decide what is used, and whether something has to be sliced again.
    let mut config = DynamicConfig::new();
    let before = document.fingerprint(&config.clone().into(), plate);
    assert_eq!(document.filaments_used_with(&config, plate).into_iter().collect::<Vec<_>>(), [0]);
    config.set(keys::FILAMENT_FOR_SPARSE_INFILL, 2);
    assert_eq!(document.filaments_used_with(&config, plate).into_iter().collect::<Vec<_>>(), [0, 1]);
    assert_ne!(document.fingerprint(&config.clone().into(), plate), before);
    document.with_config(&config, None, document.object(id).map(|o| &**o), None, |settings| {
        assert_eq!(settings.get(keys::FILAMENT_FOR_SPARSE_INFILL), Some(2));
    });

    while history.undo() {}
    assert_ne!(**history.present().setup.as_ref().unwrap(), setup);
    history.redo();
    assert_eq!(**history.present().setup.as_ref().unwrap(), setup);
}

/// As after reading a file of another program, until its presets are found.
#[test]
fn filaments_count_without_presets() {
    let (mut document, plate, id) = project(1);
    document.clear_setup(3);
    assert!(document.setup.is_none() && document.project().is_empty() && document.project_mut().is_none());
    document.object_mut(id).unwrap().set_filament(2);
    assert_eq!((document.filament_count(), document.filaments_used(plate).contains(&2)), (3, true));
    let mut other = document.clone();
    assert!(other.remove_filament(0, None));
    assert_eq!((other.filament_count(), other.objects[0].filament()), (2, 1));
    let setup = Setup::new(preset("my:printer"), preset("my:process"), ["my:a", "my:b"].map(preset));
    document.set_setup(setup);
    assert_eq!((document.filament_count(), document.objects[0].filament()), (2, 0), "it has no third one");
}

#[test]
fn repair_parks_what_lost_its_plate() {
    let (mut document, plate, _) = project(1);
    document.plates = List::default();
    document.repair();
    assert_eq!(document.objects[0].instances[0].plate, None);
    assert_ne!(document.plates[0].id, plate);
}

#[test]
fn copies_can_become_objects_of_their_own() {
    let (mut document, plate, id) = project(1);
    let more = (0..3).map(|i| Instance::new(plate, DAffine3::from_translation(DVec3::Y * f64::from(i))));
    let added = document.add_instances(id, more);
    let made = document.make_independent(&added[1..]);
    assert_eq!(made.len(), 1);
    assert_eq!(document.object(id).unwrap().instances.len(), 2);
    assert_eq!(document.object(made[0]).unwrap().instances.len(), 2);
    assert!(document.instance(added[1]).is_none_or(|(o, _)| o.id == made[0]));
    assert_eq!(document.make_independent(&[document.object(made[0]).unwrap().instances[0].id]).len(), 1);
}

// Orca: test_part_plate.cpp
mod filaments {
    use super::*;

    fn used(document: &Document, plate: PlateId) -> Vec<usize> {
        document.filaments_used(plate).into_iter().map(|slot| slot + 1).collect()
    }

    #[test]
    fn of_features_in_parts_and_ranges() {
        for key in
            [keys::FILAMENT_FOR_OUTER_WALL, keys::FILAMENT_FOR_SPARSE_INFILL, keys::FILAMENT_FOR_TOP_SURFACE]
        {
            let (mut document, plate, id) = project(3);
            assert_eq!(used(&document, plate), [1]);
            let mut range = document.clone();
            document.objects.get_mut(id).unwrap().parts.at_mut(0).settings.set(key, 2);
            assert_eq!(used(&document, plate), [1, 2]);
            let mut settings = rslicer_config::DynamicConfig::new();
            settings.set(key, 2);
            range.object_mut(id).unwrap().height_ranges.push(HeightRange { from: 2.0, to: 5.0, settings });
            assert_eq!(used(&range, plate), [1, 2]);
        }
    }

    #[test]
    fn beyond_the_last_slot_are_the_first() {
        let (mut document, plate, id) = project(3);
        document.object_mut(id).unwrap().set_filament(1);
        document.object_mut(id).unwrap().settings.set(keys::FILAMENT_FOR_OUTER_WALL, 4);
        assert_eq!(used(&document, plate), [1, 2]);
        document.object_mut(id).unwrap().settings.set(keys::FILAMENT_FOR_OBJECT, 4);
        assert_eq!(used(&document, plate), [1]);
        let mut paint = Paint::default();
        paint.set(0, 3);
        document.objects.get_mut(id).unwrap().parts.at_mut(0).paint.color = paint.into();
        assert_eq!(used(&document, plate), [1, 3]);
    }

    #[test]
    fn of_volumes_that_make_regions() {
        use PartKind::*;
        for (kind, expected) in [
            (Modifier, vec![1, 2]),
            (Negative, vec![1]),
            (SupportBlocker, vec![1]),
            (SupportEnforcer, vec![1]),
            (Seam(SeamModifier::Center), vec![1]),
        ] {
            let (mut document, plate, id) = project(3);
            let mut part = Part::new("Other", cube(5.0, 5.0, 5.0)).with_kind(kind);
            part.settings.set(keys::FILAMENT_FOR_OUTER_WALL, 2);
            document.add_part(id, part);
            assert_eq!(used(&document, plate), expected, "{kind:?}");
        }
    }

    #[test]
    fn mixed_stand_for_their_components() {
        let (mut document, plate, id) = project(3);
        document.objects.get_mut(id).unwrap().parts.at_mut(0).settings.set(keys::FILAMENT_FOR_OUTER_WALL, 3);
        let project = document.project_mut().unwrap();
        project.set(keys::MIXED_FILAMENT_ENABLED, [false, false, true].into());
        project.set(keys::MIXED_FILAMENT_COMPONENTS, ["", "", "1,2"].map(Arc::from).into());
        assert_eq!(used(&document, plate), [1, 3]);
        let mixed = mixed::MixedFilaments::of(document.project());
        assert_eq!(mixed.expand(document.filaments_used(plate)), [0, 1]);
    }
}

#[test]
fn the_library_of_a_project_comes_and_goes_with_undo() {
    let folder = tempfile::tempdir().unwrap();
    let library = |id: &str| {
        std::fs::write(folder.path().join(MANIFEST), format!("schema = 1\nid = \"{id}\"\nname = \"A\"\n"))
            .unwrap();
        Arc::new(Library::open_folder(folder.path()).unwrap())
    };
    let (guest, user) = (library("project-1"), library("my"));
    let users: Libraries = {
        let mut all = Libraries::new();
        all.insert(user);
        all
    };
    let (document, ..) = project(1);
    let mut history = History::new(document);
    history.edit("Open", None, |d| d.library = Some(guest.clone()));
    let new = Document::clone(history.present());
    assert!(new.libraries(&users).get(guest.id()).is_some());
    history.undo();
    let old = history.present();
    assert_ne!(**old, new);
    assert!(Changes::between(old, &new).setup);
    assert_eq!(old.libraries(&users).iter().len(), 1);
    // The user's libraries never get it.
    assert_eq!(users.iter().len(), 1);
}
