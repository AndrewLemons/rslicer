//! What fits on a bed.

use crate::common;

use common::*;
use rslicer_config::{DynamicConfig, OptionId, keys};
use rslicer_geometry::glam::{DAffine3, DVec2, DVec3};
use rslicer_model::*;

fn rectangle(width: f64, depth: f64) -> Vec<DVec2> {
    [(0.0, 0.0), (width, 0.0), (width, depth), (0.0, depth)].map(DVec2::from).to_vec()
}

fn at(x: f64, y: f64, z: f64) -> DAffine3 {
    DAffine3::from_translation(DVec3::new(x, y, z))
}

fn cube20() -> Object {
    Object::new("Cube", [Part::new("Cube", cube(20.0, 20.0, 20.0))])
}

// Orca: test_buildvolume.cpp
#[test]
fn nozzles_without_a_height_reach_as_high_as_the_bed() {
    let areas = [rectangle(200.0, 200.0), rectangle(100.0, 200.0)];
    let areas: Vec<&[DVec2]> = areas.iter().map(Vec::as_slice).collect();
    let volume = BuildVolume::new(Outline::new(&rectangle(200.0, 200.0)), 250.0);
    let heights = |v: BuildVolume| v.nozzles.iter().map(|(_, height)| *height).collect::<Vec<_>>();
    assert_eq!(heights(volume.clone().with_nozzles(&areas, &[180.0])), [180.0, 250.0]);
    assert_eq!(heights(volume.clone().with_nozzles(&areas, &[180.0, 200.5])), [180.0, 200.5]);
    assert!(volume.with_nozzles(&areas[..1], &[]).nozzles.is_empty(), "no different from the bed");
}

#[test]
fn outlines_are_recognized() {
    assert!(matches!(Outline::new(&rectangle(256.0, 200.0)), Outline::Rectangle(_)));
    let circle: Vec<_> = (0..72).map(|i| DVec2::from_angle(f64::from(i * 5).to_radians()) * 100.0).collect();
    let Outline::Circle { center, radius } = Outline::new(&circle) else { panic!() };
    assert!(center.length() < 1e-6 && (radius - 100.0).abs() < 1e-6);
    let mut cut_off = rectangle(200.0, 200.0);
    cut_off[2].x = 150.0;
    assert!(matches!(Outline::new(&cut_off), Outline::Custom(_)));
    // Broken profiles.
    for points in [&[][..], &[DVec2::ZERO], &[DVec2::ZERO; 9]] {
        let volume = BuildVolume::new(Outline::new(points), 100.0);
        assert!(!volume.place(&cube20(), &at(0.0, 0.0, 0.0)).is_printable());
    }
}

#[test]
fn objects_are_placed_on_a_rectangle() {
    let volume = BuildVolume::new(Outline::new(&rectangle(200.0, 200.0)), 250.0);
    let place = |x, y, z| volume.place(&cube20(), &at(x, y, z));
    assert_eq!(place(100.0, 100.0, 0.0), Placement::Inside);
    assert_eq!(place(10.0, 190.0, 0.0), Placement::Inside, "exactly at the edge");
    assert_eq!(place(9.0, 100.0, 0.0), Placement::Crossing);
    assert_eq!(place(-20.0, 100.0, 0.0), Placement::Outside);
    assert_eq!(place(1e9, 100.0, 0.0), Placement::Outside);
    assert_eq!(place(100.0, 100.0, 240.0), Placement::Crossing, "too high");
    assert_eq!(place(100.0, 100.0, -10.0), Placement::Inside, "sunk into the bed");
    assert_eq!(place(100.0, 100.0, -20.0), Placement::Below);
    // Only what is above the bed counts: this one leans over the edge below it.
    let mut leaning =
        DAffine3::from_translation(DVec3::new(7.0, 100.0, -10.0)) * DAffine3::from_rotation_y(0.5);
    assert_eq!(volume.place(&cube20(), &leaning), Placement::Inside);
    leaning.translation.z = 5.0;
    assert_eq!(volume.place(&cube20(), &leaning), Placement::Crossing);
    let unlimited = BuildVolume { height: 0.0, ..volume };
    assert_eq!(unlimited.place(&cube20(), &at(100.0, 100.0, 2400.0)), Placement::Inside);
}

#[test]
fn concave_objects_and_beds() {
    // Two pillars beside the corner that is missing from the bed.
    let bed = [(0.0, 0.0), (200.0, 0.0), (200.0, 100.0), (100.0, 100.0), (100.0, 200.0), (0.0, 200.0)];
    let volume = BuildVolume::new(Outline::new(&bed.map(DVec2::from)), 250.0);
    let pillars = [[80.0, 0.0, 0.0], [0.0, 80.0, 0.0]].map(|p| Part::new("Pillar", cube_at([10.0; 3], p)));
    let pillars = Object::new("Pillars", pillars);
    // They span 90 mm. The hull of both reaches over the corner at 100 long before they do.
    assert_eq!(volume.place(&pillars, &at(60.0, 60.0, 0.0)), Placement::Inside);
    assert_eq!(volume.place(&pillars, &at(105.0, 105.0, 0.0)), Placement::Inside);
    assert_eq!(volume.place(&pillars, &at(135.0, 135.0, 0.0)), Placement::Inside);
    assert_eq!(volume.place(&pillars, &at(140.0, 140.0, 0.0)), Placement::Crossing);
    assert_eq!(volume.place(&cube20(), &at(170.0, 170.0, 0.0)), Placement::Outside);
}

#[test]
fn circles_hold_what_is_within_the_radius() {
    let volume = BuildVolume::new(Outline::Circle { center: DVec2::ZERO, radius: 100.0 }, 250.0);
    assert_eq!(volume.place(&cube20(), &at(85.0, 0.0, 0.0)), Placement::Inside);
    assert_eq!(volume.place(&cube20(), &at(65.0, 65.0, 0.0)), Placement::Crossing);
}

fn printer(settings: &[(&str, &str)]) -> DynamicConfig {
    let mut config = DynamicConfig::new();
    config.set(keys::BED_PRINTABLE_AREA, rectangle(200.0, 200.0).into());
    config.set(keys::BED_PRINTABLE_HEIGHT, 250.0);
    for (key, value) in settings {
        config.set_orca_text(OptionId::from_orca_name(key).unwrap(), value).unwrap();
    }
    config
}

#[test]
fn excluded_areas_block() {
    let volume = BuildVolume::of(&printer(&[("bed_exclude_area", "0x0,18x0,18x28,0x28")]));
    assert_eq!(volume.excluded.len(), 1);
    assert_eq!(volume.place(&cube20(), &at(20.0, 20.0, 0.0)), Placement::Blocked);
    assert_eq!(volume.place(&cube20(), &at(28.0, 20.0, 0.0)), Placement::Inside, "touching is fine");
    // A frame around the area.
    let frame = [
        cube_at([40.0, 2.0, 5.0], [0.0, 0.0, 0.0]),
        cube_at([2.0, 40.0, 5.0], [0.0, 0.0, 0.0]),
        cube_at([2.0, 40.0, 5.0], [38.0, 0.0, 0.0]),
        cube_at([40.0, 2.0, 5.0], [0.0, 38.0, 0.0]),
    ];
    let volume = BuildVolume::of(&printer(&[("bed_exclude_area", "90x90,110x90,110x110,90x110")]));
    let frame = Object::new("Frame", frame.map(|mesh| Part::new("Side", mesh)));
    assert_eq!(volume.place(&frame, &at(100.0, 100.0, 0.0)), Placement::Inside);
    assert_eq!(volume.place(&frame, &at(110.0, 100.0, 0.0)), Placement::Blocked);
}

#[test]
fn some_nozzles_reach_less() {
    let areas = "0x0,150x0,150x200,0x200#50x0,200x0,200x200,50x200";
    let volume = BuildVolume::of(&printer(&[
        ("extruder_printable_area", areas),
        ("extruder_printable_height", "250,100"),
    ]));
    let place = |x, z| volume.place(&cube20(), &at(x, 100.0, z));
    assert_eq!(place(100.0, 0.0), Placement::Inside);
    assert_eq!(place(20.0, 0.0), Placement::Limited(1));
    assert_eq!(place(180.0, 0.0), Placement::Limited(2));
    assert_eq!(place(100.0, 90.0), Placement::Limited(1));
    assert_eq!(place(180.0, 90.0), Placement::Crossing, "no nozzle reaches it");
}

#[test]
fn overlaps_are_seen_from_above() {
    let (mut document, plate, id) = project(1);
    let ring = rslicer_mesh::boolean(
        rslicer_mesh::BooleanOp::Difference,
        &cube_at([60.0, 60.0, 10.0], [-30.0, -30.0, 0.0]),
        &cube_at([40.0, 40.0, 30.0], [-20.0, -20.0, -5.0]),
        rslicer_mesh::Monitor::NONE,
    );
    let ring = document.insert(standing("Ring", [Part::new("Ring", ring.unwrap())], plate, [100.0, 100.0]));
    assert_eq!(overlaps(&document, plate), [], "the cube is inside the ring");
    let copies = [id, ring].map(|o| document.object(o).unwrap().instances[0].id);
    document.transform_instances(&copies[..1], DAffine3::from_translation(DVec3::X * 15.0));
    assert_eq!(overlaps(&document, plate), [(copies[0], copies[1])]);
    document.instance_mut(copies[0]).unwrap().printable = false;
    assert_eq!(overlaps(&document, plate), []);
}

// Orca: test_sequential_clearance.cpp "Sequential clearance warns the same rotated copy as print validation"
#[test]
fn copies_are_printed_in_their_order() {
    let mut document = Document::default();
    let plate = document.plates[0].id;
    let mut object = standing("Tower", [Part::new("Tower", cube(10.0, 10.0, 50.0))], plate, [150.0, 80.0]);
    object.instances.push(Instance::new(plate, at(50.0, 80.0, 0.0) * DAffine3::from_rotation_z(1.57)));
    let id = document.insert(object);
    let clearance = SequentialClearance::of(
        &printer(&[
            ("extruder_clearance_radius", "20"),
            ("extruder_clearance_height_to_lid", "30"),
            ("extruder_clearance_height_to_rod", "10"),
        ]),
        0.0,
    );
    let first = document.object(id).unwrap().instances[0].id;
    assert_eq!(
        sequence_clashes(&document, plate, &DynamicConfig::default(), &clearance),
        [Clash::TooTall(first, 10.0)]
    );
}
