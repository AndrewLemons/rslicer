//! Operations on objects.

use crate::common;

use std::f64::consts::PI;

use common::*;
use rslicer_config::{Lookup, keys};
use rslicer_geometry::glam::{DAffine3, DMat3, DVec2, DVec3};
use rslicer_geometry::rotation_from_euler;
use rslicer_mesh::{
    BooleanOp, Connector, ConnectorKind, Dovetail, HOLE_OVERLAP, Mesh, Monitor, Paint, Simplify,
    largest_resting_face, resting_face_towards,
};
use rslicer_model::edit::*;
use rslicer_model::*;

fn first_bounds(object: &Object) -> rslicer_geometry::Aabb<DVec3> {
    object.bounds(&object.instances[0].transform)
}

fn painted(mesh: &Mesh, triangles: impl IntoIterator<Item = u32>) -> Painting {
    let mut paint = Paint::default();
    triangles.into_iter().filter(|t| *t < mesh.triangles().len() as u32).for_each(|t| paint.set(t, 1));
    Painting { seam: paint.into(), ..Default::default() }
}

fn painted_area(object: &Object) -> f64 {
    let mut area = 0.0;
    for part in &object.parts {
        for patch in part.paint.seam.patches(&part.mesh) {
            let mesh = patch.mesh.transformed(&part.transform).unwrap();
            area += (0..mesh.triangles().len()).map(|t| 0.5 * mesh.area_vector(t).length()).sum::<f64>();
        }
    }
    area
}

// ---- Splitting. Orca: test_model.cpp ----

#[test]
fn splitting_a_part_drops_flat_pieces() {
    let (mut document, plate, _) = project(1);
    let mut part = Part::new("Cubes", triangle_then_cubes(&[0.0, 30.0]));
    part.paint = painted(&part.mesh, [0, 1, 13]);
    let id = document.insert(standing("Cubes", [part], plate, [100.0, 100.0]));
    let object = document.object(id).unwrap();
    let before = first_bounds(object);
    let split = split_part(object, object.parts[0].id).unwrap();
    assert_eq!(split.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Cubes_1", "Cubes_2"]);
    assert_eq!(split.parts[0].id, object.parts[0].id);
    assert!(
        split.parts.iter().all(|p| p.mesh.triangles().len() == 12 && p.paint.seam.triangles().len() == 1)
    );
    assert_eq!(first_bounds(&split).max, before.max);
    assert!(split_part(&split, split.parts[0].id).is_none());

    // With a single solid piece, only the flat one goes.
    let object = Object::new("Cube", [Part::new("Cube", triangle_then_cubes(&[0.0]))]);
    let split = split_part(&object, object.parts[0].id).unwrap();
    assert_eq!((split.parts.len(), split.parts[0].name.as_str()), (1, "Cube"));
    assert_eq!(split.parts[0].mesh.triangles().len(), 12);
    let object = Object::new("Flat", [Part::new("Flat", triangle_then_cubes(&[]))]);
    assert!(split_part(&object, object.parts[0].id).is_none());
}

#[test]
fn splitting_to_objects_keeps_everything_in_place() {
    let (mut document, plate, _) = project(2);
    let modifier = Part::new("Modifier", cube_at([4.0; 3], [28.0, 0.0, 0.0])).with_kind(PartKind::Modifier);
    let mut cubes = Part::new("Cubes", triangle_then_cubes(&[0.0, 30.0]));
    cubes.settings.set(keys::WALL_LOOPS, 5);
    let mut object = standing("Cubes", [cubes, modifier], plate, [100.0, 100.0]);
    object.settings.set(keys::LAYER_HEIGHT, 0.3);
    object.instances.at_mut(0).transform *= DAffine3::from_rotation_z(0.5);
    let id = document.insert(object);
    let object = document.object(id).unwrap();
    let pieces = split_to_objects(object).unwrap();
    assert_eq!(pieces.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Cubes_1", "Cubes_2"]);
    assert_eq!(
        pieces.iter().map(|p| p.parts.len()).collect::<Vec<_>>(),
        [1, 2],
        "the modifier reaches the second"
    );
    for piece in &pieces {
        assert_eq!(piece.settings.get(keys::WALL_LOOPS), Some(5));
        assert_eq!(piece.settings.get(keys::LAYER_HEIGHT), Some(0.3));
        assert!(piece.parts[0].settings.is_empty());
        // Turning the frame back shows that the piece is where it was in the object.
        let back = object.instances[0].transform.inverse() * piece.instances[0].transform;
        assert_near(piece.bounds(&back).size(), [10.0; 3], 1e-4);
        let own = piece.bounds(&DAffine3::IDENTITY);
        assert_near(own.center().with_z(own.min.z), [0.0; 3], 1e-4);
    }
    let ids = document.replace_object(id, pieces);
    assert_eq!((ids.len(), document.objects.len()), (2, 3));
}

#[test]
fn separated_parts_are_objects_of_their_own() {
    let (mut document, _, id) = project(1);
    let part = Part::new("Tower", cube_at([5.0, 5.0, 40.0], [30.0, 0.0, 0.0]));
    let tower = document.add_part(id, part).unwrap();
    let object = document.object(id).unwrap();
    let [rest, moved] = separate(object, &[tower]).unwrap();
    assert_eq!((rest.id, moved.name.as_str()), (id, "Tower"));
    assert_near(first_bounds(&rest).max, [110.0, 110.0, 20.0], 1e-4);
    assert_near(first_bounds(&moved).size(), [5.0, 5.0, 40.0], 1e-4);
    let all: Vec<_> = object.parts.iter().map(|p| p.id).collect();
    assert_eq!(separate(object, &all).unwrap_err(), EditError::NothingLeft);
}

#[test]
fn assembling_keeps_places_and_settings() {
    let (mut document, plate, id) = project(2);
    let mut tower = standing("Tower", [Part::new("Tower", cube(5.0, 5.0, 40.0))], plate, [140.0, 100.0]);
    tower.settings.set(keys::WALL_LOOPS, 5);
    tower.settings.set(keys::LAYER_HEIGHT, 0.3);
    document.object_mut(id).unwrap().settings.set(keys::LAYER_HEIGHT, 0.3);
    let tower = document.insert(tower);
    let [a, b] = [id, tower].map(|id| document.object(id).unwrap().clone());
    let merged = assemble("Both", &[(&a, &a.instances[0]), (&b, &b.instances[0])]).unwrap();
    assert_eq!(merged.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Cube", "Tower"]);
    assert_eq!(merged.settings.get(keys::LAYER_HEIGHT), Some(0.3));
    assert_eq!(merged.parts[1].settings.get(keys::WALL_LOOPS), Some(5));
    assert_eq!(
        (merged.settings.len(), merged.parts[0].settings.len(), merged.parts[1].settings.len()),
        (1, 0, 1)
    );
    let bounds = first_bounds(&merged);
    assert_near(bounds.min, [90.0, 90.0, 0.0], 1e-4);
    assert_near(bounds.max, [142.5, 110.0, 40.0], 1e-4);
    assert_eq!(assemble("None", &[]).unwrap_err(), EditError::NothingToCombine);
}

// ---- Combining ----

fn two_cubes(kind: PartKind) -> Object {
    let (document, _, id) = project(1);
    let mut document = document;
    let mut second = Part::new("Second", cube_at([10.0, 10.0, 30.0], [-5.0, -5.0, 0.0])).with_kind(kind);
    second.paint = painted(&second.mesh, 0..12);
    document.add_part(id, second);
    Object::clone(document.object(id).unwrap())
}

#[test]
fn booleans_combine_parts() {
    let object = two_cubes(PartKind::Solid);
    let ids: Vec<_> = object.parts.iter().map(|p| p.id).collect();
    let run = |op| boolean(&object, op, &ids[..1], &ids[1..], Monitor::NONE).unwrap();
    let (cube, hole) = (8000.0, 2000.0);
    for (op, volume, paint) in [
        // The painted tower sticks out by 10 mm; its hole keeps the painting of the walls.
        (BooleanOp::Union, cube + 1000.0, 400.0 + 100.0 + 0.0),
        (BooleanOp::Difference, cube - hole, 800.0),
        (BooleanOp::Intersection, hole, 800.0),
    ] {
        let result = run(op);
        assert_eq!(result.parts.len(), 1);
        assert_eq!(result.parts[0].id, ids[0]);
        assert!((result.volume() - volume).abs() < 0.1, "{op:?}: {}", result.volume());
        let area = painted_area(&result);
        // Where both surfaces coincide at the bottom either may win.
        assert!((area - paint).abs() < 1.0 || (area - paint - 100.0).abs() < 1.0, "{op:?}: {area} painted");
        assert_near(first_bounds(&result).min, first_bounds(&result).min.with_z(0.0), 1e-4);
    }
    assert_eq!(
        boolean(&object, BooleanOp::Union, &ids[..1], &[], Monitor::NONE),
        Err(EditError::NothingToCombine)
    );
    assert_eq!(
        boolean(&object, BooleanOp::Union, &[PartId(9999), ids[0]], &[], Monitor::NONE),
        Err(EditError::NoSuchPart(PartId(9999)))
    );
}

#[test]
fn negative_parts_are_carved_out() {
    let object = two_cubes(PartKind::Negative);
    let carved = carve(&object, Monitor::NONE).unwrap().unwrap();
    assert_eq!(carved.parts.len(), 1);
    assert!((carved.volume() - 6000.0).abs() < 0.1);
    assert_near(first_bounds(&carved).max, [110.0, 110.0, 20.0], 1e-4);
    assert!(carve(&carved, Monitor::NONE).unwrap().is_none());
}

// Orca: test_model.cpp "An object's raw mesh keeps the triangles of each part on its own vertices"
#[test]
fn merged_parts_stay_separate_bodies() {
    let mut object = two_cubes(PartKind::Solid);
    // Mirrored parts are wound the other way, and their painting has to follow.
    let part = object.parts.at_mut(1);
    part.transform = DAffine3::from_scale(DVec3::new(-1.0, 1.0, 1.0)) * part.transform;
    let ids: Vec<_> = object.parts.iter().map(|p| p.id).collect();
    let merged = merge_parts(&object, &ids).unwrap();
    assert_eq!((merged.parts.len(), merged.parts[0].mesh.stats().bodies), (1, 2));
    assert!((merged.volume() - 11000.0).abs() < 0.1);
    assert!((painted_area(&merged) - painted_area(&object)).abs() < 1.0);
}

#[test]
fn repairing_replaces_only_broken_meshes() {
    let good = cube_at([10.0; 3], [30.0, 0.0, 0.0]);
    let (vertices, mut triangles) = cube(10.0, 10.0, 10.0).into_parts();
    triangles[0].swap(1, 2);
    let broken = Mesh::new(vertices, triangles).unwrap();
    let mut part = Part::new("Broken", broken);
    part.paint = painted(&part.mesh, 0..12);
    let (mut document, plate, _) = project(1);
    let id = document.insert(standing("Both", [part, Part::new("Good", good)], plate, [50.0, 50.0]));
    let object = document.object(id).unwrap();
    let (repaired, reports) = repair(object, Monitor::NONE).unwrap().unwrap();
    assert_eq!(reports.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [object.parts[0].id]);
    assert!((repaired.parts[0].mesh.volume() - 1000.0).abs() < 1e-3);
    assert!((painted_area(&repaired) - 600.0).abs() < 1.0);
    assert!(repaired.parts[1].mesh.is_same(&object.parts[1].mesh));
    assert!(repair(&repaired, Monitor::NONE).unwrap().is_none());
}

// ---- Units and meshes ----

#[test]
fn simplifying_keeps_the_shape() {
    let mut ball = Part::new("Ball", rslicer_mesh::shapes::sphere(10.0, 100));
    ball.transform = DAffine3::from_scale(DVec3::splat(2.0));
    let object = Object::new("Ball", [ball]);
    let limits = Simplify { triangles: 1000, ..Default::default() };
    let simple = simplify(&object, object.parts[0].id, limits, Monitor::NONE).unwrap();
    assert!(simple.parts[0].mesh.triangles().len() <= 1000);
    assert!((simple.volume() / object.volume() - 1.0).abs() < 0.02);
}

#[test]
fn tiny_objects_are_in_other_units() {
    let sized = |size: f64| Object::new("Cube", [Part::new("Cube", cube(size, size, size))]);
    assert_eq!(guess_unit(&sized(0.02)), Unit::Meter);
    assert_eq!(guess_unit(&sized(1.0)), Unit::Inch);
    assert_eq!(guess_unit(&sized(20.0)), Unit::Millimeter);
    let inch = rescale_unit(&sized(1.0), Unit::Inch);
    assert_near(inch.bounds(&DAffine3::IDENTITY).max, [12.7, 12.7, 25.4], 1e-4);
    assert_eq!(rescale_unit(&inch, Unit::Inch), inch);
    let back = rescale_unit(&inch, Unit::Millimeter);
    assert_near(back.bounds(&DAffine3::IDENTITY).size(), [1.0; 3], 1e-6);
}

#[test]
fn baking_keeps_the_looks() {
    let (mut document, plate, id) = project(1);
    let turn = DAffine3::from_translation(DVec3::new(20.0, 30.0, 0.0))
        * DAffine3::from_rotation_z(0.3)
        * DAffine3::from_scale(DVec3::new(-1.0, 2.0, 1.0));
    document.add_instances(id, [Instance::new(plate, turn)]);
    let first = document.object(id).unwrap().instances[0].id;
    document.transform_instances(&[first], about(DVec3::new(100.0, 100.0, 0.0), DMat3::from_rotation_z(0.7)));
    let object = document.object(id).unwrap();
    let baked = bake(object).unwrap();
    assert!(baked.instances[0].transform.matrix3.abs_diff_eq(DMat3::IDENTITY, 1e-9));
    for (old, new) in object.instances.iter().zip(&baked.instances) {
        let (old, new) = (object.bounds(&old.transform), baked.bounds(&new.transform));
        assert_near(old.min, new.min, 1e-4);
        assert_near(old.max, new.max, 1e-4);
    }
}

#[test]
fn replaced_meshes_stay_where_the_old_ones_were() {
    let (document, _, id) = project(1);
    let object = document.object(id).unwrap();
    let new =
        replace_mesh(object, object.parts[0].id, cube_at([10.0; 3], [500.0, 0.0, 0.0]), Origin::default())
            .unwrap();
    assert_near(first_bounds(&new).center(), [100.0, 100.0, 10.0], 1e-4);
    assert_near(first_bounds(&new).size(), [10.0; 3], 1e-4);
}

// ---- Placing. Orca: test_lay_on_face.cpp ----

fn turned(euler: [f64; 3]) -> DAffine3 {
    DAffine3::from_mat3(rotation_from_euler(euler.into()))
}

fn boxed(size: [f64; 3]) -> Object {
    Object::new("Box", [Part::new("Box", cube(size[0], size[1], size[2]))])
}

fn ribbed_plate() -> Object {
    let mut parts = vec![Part::new("Plate", cube(30.0, 30.0, 2.0))];
    parts.extend([5.0, 14.5, 24.0].map(|x| Part::new("Rib", cube_at([1.0, 30.0, 20.0], [x, 0.0, 2.0]))));
    Object::new("Plate", parts)
}

fn lay_on_largest(object: &Object, transform: &DAffine3) -> DAffine3 {
    let faces = faces(object, transform);
    place_on_face(object, transform, largest_resting_face(&faces).unwrap().normal)
}

#[track_caller]
fn assert_stands(object: &Object, transform: &DAffine3, size: [f64; 3]) {
    let bounds = object.bounds(transform);
    assert_near(bounds.size(), size, 1e-3);
    assert!(bounds.min.z.abs() < 1e-3);
}

#[test]
fn a_tilted_box_is_laid_on_its_largest_face() {
    let object = boxed([40.0, 20.0, 10.0]);
    let mut tilted = turned([0.3, 0.5, 0.2]);
    tilted.translation.z = 50.0;
    let all = faces(&object, &tilted);
    assert_eq!(all.len(), 6);
    assert!((all[0].area - 800.0).abs() < 1e-2);
    assert_eq!(all[0].outline.len(), 4);
    let laid = lay_on_largest(&object, &tilted);
    assert!((object.bounds(&laid).size().z - 10.0).abs() < 1e-3);
    assert!(object.bounds(&laid).min.z.abs() < 1e-3);
}

#[test]
fn a_box_on_its_largest_face_is_not_flipped() {
    let object = boxed([40.0, 20.0, 10.0]);
    for x in [0.0, PI] {
        let before = turned([x, 0.0, 0.0]);
        let after = lay_on_largest(&object, &before);
        assert!(after.matrix3.abs_diff_eq(before.matrix3, 1e-6));
    }
}

#[test]
fn faces_follow_turned_parts() {
    let mut object = boxed([40.0, 20.0, 10.0]);
    let part = object.parts.at_mut(0);
    part.transform = DAffine3::from_rotation_x(PI / 2.0) * part.transform;
    object.recenter();
    let upright = DAffine3::IDENTITY;
    assert_stands(&object, &upright, [40.0, 10.0, 20.0]);
    assert_stands(&object, &lay_on_largest(&object, &upright), [40.0, 20.0, 10.0]);
    let all = faces(&object, &upright);
    let side = resting_face_towards(&all, DVec3::X).unwrap();
    assert_near(side.normal, DVec3::X, 1e-6);
    assert_stands(&object, &place_on_face(&object, &upright, side.normal), [20.0, 10.0, 40.0]);
}

#[test]
fn parallel_inner_faces_do_not_add_up() {
    let object = ribbed_plate();
    let on_side = turned([0.0, PI / 2.0, 0.0]);
    assert_near(object.bounds(&on_side).size(), [22.0, 30.0, 30.0], 1e-3);
    let all = faces(&object, &on_side);
    let best = largest_resting_face(&all).unwrap();
    assert!((best.area - 900.0).abs() < 1e-2);
    assert_stands(&object, &place_on_face(&object, &on_side, best.normal), [30.0, 30.0, 22.0]);
}

#[test]
fn a_box_laid_on_its_top_turns_over_about_x() {
    let object = boxed([40.0, 20.0, 10.0]);
    let laid = place_on_face(&object, &DAffine3::IDENTITY, DVec3::Z);
    assert_stands(&object, &laid, [40.0, 20.0, 10.0]);
    assert!(laid.matrix3.abs_diff_eq(DMat3::from_diagonal(DVec3::new(1.0, -1.0, -1.0)), 1e-9));
}

#[test]
fn small_objects_have_no_faces() {
    assert!(faces(&boxed([2.0; 3]), &DAffine3::IDENTITY).is_empty());
}

#[test]
fn moving_settles_on_the_plate() {
    let (mut document, _, id) = project(1);
    let instance = document.objects[0].instances[0].id;
    let z = |d: &Document| first_bounds(&d.objects[0]).min.z;
    for (by, expected) in [(7.0, 0.0), (-5.0, -5.0), (-30.0, -30.0)] {
        document.transform_instances(&[instance], DAffine3::from_translation(DVec3::Z * by));
        document.settle(&[instance]);
        assert!((z(&document) - expected).abs() < 1e-9, "{by}: {}", z(&document));
        document.rest(&[instance]);
    }
    document.object_mut(id).unwrap().floats = true;
    document.transform_instances(&[instance], DAffine3::from_translation(DVec3::Z * 7.0));
    document.settle(&[instance]);
    assert!((z(&document) - 7.0).abs() < 1e-9);
}

#[test]
fn scaling_to_a_size_keeps_the_place() {
    let (document, _, id) = project(1);
    let object = document.object(id).unwrap();
    let at = object.instances[0].transform * DAffine3::from_rotation_z(PI / 2.0);
    let scaled = scaled_to(object, &at, DVec3::new(40.0, 0.0, 5.0));
    let bounds = object.bounds(&scaled);
    assert_near(bounds.size(), [20.0, 40.0, 5.0], 1e-4);
    assert_near(bounds.center(), [100.0, 100.0, 2.5], 1e-4);
}

#[test]
fn parts_move_as_seen_in_a_copy() {
    let (mut document, plate, id) = project(1);
    let part =
        document.add_part(id, Part::new("Tower", cube_at([5.0, 5.0, 40.0], [20.0, 0.0, 0.0]))).unwrap();
    let turn = DAffine3::from_translation(DVec3::new(50.0, 50.0, 0.0)) * DAffine3::from_rotation_z(PI / 2.0);
    let copy = document.add_instances(id, [Instance::new(plate, turn)])[0];
    let seen = |d: &Document, copy: InstanceId| {
        let (object, instance) = d.instance(copy).unwrap();
        let part = object.parts.get(part).unwrap();
        part.mesh.extent(&(instance.transform * part.transform)).center()
    };
    let before = seen(&document, copy);
    let first = document.object(id).unwrap().instances[0].id;
    let first_before = seen(&document, first);
    assert!(document.transform_parts(copy, &[part], DAffine3::from_translation(DVec3::X * 10.0)));
    assert_near(seen(&document, copy), before + DVec3::X * 10.0, 1e-4);
    assert_near(seen(&document, first), first_before - DVec3::Y * 10.0, 1e-4);
}

// ---- Cutting. Orca: test_cut_connectors.cpp ----

/// A cube of 25 mm centered on the origin of the plate, with its copy turned and stretched in different ways.
fn centered_cube(by: DAffine3) -> (Object, Instance) {
    let mut object = Object::new("Cube", [Part::new("Cube", cube(25.0, 25.0, 25.0))]);
    let mut instance = Instance::new(PlateId(1), by * DAffine3::from_translation(DVec3::Z * -12.5));
    instance.id = InstanceId(1);
    object.instances.push(instance.clone());
    (object, instance)
}

fn planes() -> [DAffine3; 2] {
    let tilt = rotation_from_euler(DVec3::new(0.4, 0.3, 0.0));
    [DAffine3::IDENTITY, DAffine3 { matrix3: tilt, translation: DVec3::new(1.0, 2.0, 3.0) }]
}

/// Heights over the cut plane of the parts that a filter picks, before the pieces are moved apart.
fn heights(object: &Object, frame: &DAffine3, pick: impl Fn(&Part) -> bool) -> [f64; 2] {
    let to_frame = frame.inverse();
    let parts = object.parts.iter().filter(|p| pick(p));
    let bounds =
        parts.map(|p| p.mesh.bounds_transformed(&(to_frame * object.instances[0].transform * p.transform)));
    let all = bounds.reduce(|a, b| a.union(b)).unwrap();
    [all.min.z, all.max.z]
}

fn is_connector(part: &Part) -> bool {
    part.cut.is_some_and(|c| c.connector.is_some())
}

#[track_caller]
fn assert_heights(found: [f64; 2], expected: [f64; 2]) {
    let same = found.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-3);
    assert!(same, "{found:?} is not {expected:?}");
}

#[test]
fn connectors_fit_their_holes() {
    let stretched = DAffine3::from_rotation_y(0.2) * DAffine3::from_scale(DVec3::new(1.5, 1.0, -1.2));
    for (frame, by) in planes().into_iter().flat_map(|f| [(f, DAffine3::IDENTITY), (f, stretched)]) {
        for kind in [ConnectorKind::Plug, ConnectorKind::Snap, ConnectorKind::Dowel] {
            for tolerance in [0.0, 0.1, 1.0] {
                let (object, instance) = centered_cube(by);
                let shape = Connector {
                    kind,
                    depth: 3.0,
                    depth_tolerance: tolerance,
                    radius: 2.0,
                    ..Default::default()
                };
                let place = PlacedConnector { shape, position: DVec2::ZERO, angle: 0.0 };
                // As parts, nothing is moved apart.
                let options = Cut { connectors: vec![place], as_parts: true, ..Cut::new(frame) };
                let result = cut(&object, &instance, &options, Monitor::NONE).unwrap();
                let is_dowel = kind == ConnectorKind::Dowel;
                assert_eq!(result.len(), if is_dowel { 2 } else { 1 });
                let on = |upper: bool, connector: bool| {
                    move |p: &Part| p.cut.unwrap().from_upper == upper && is_connector(p) == connector
                };
                let whole = &result[0];
                assert!(heights(whole, &frame, on(true, false))[0].abs() < 1e-3);
                assert!(heights(whole, &frame, on(false, false))[1].abs() < 1e-3);
                if is_dowel {
                    let hole = 3.0 + 0.5 * tolerance;
                    assert_heights(heights(whole, &frame, on(true, true)), [-HOLE_OVERLAP, hole]);
                    assert_heights(heights(whole, &frame, on(false, true)), [-hole, HOLE_OVERLAP]);
                    assert!((result[1].bounds(&DAffine3::IDENTITY).size().z - 6.0).abs() < 1e-4);
                } else {
                    assert_heights(heights(whole, &frame, on(true, true)), [-HOLE_OVERLAP, 3.0 + tolerance]);
                    assert_heights(heights(whole, &frame, on(false, true)), [0.0, 3.0]);
                }
            }
        }
    }
}

#[test]
fn a_cut_makes_two_objects_side_by_side() {
    let (mut document, _, id) = project(1);
    let object = document.object_mut(id).unwrap();
    object.parts.at_mut(0).paint = painted(&cube(1.0, 1.0, 1.0), 0..12);
    object
        .parts
        .push(Part::new("Modifier", cube_at([4.0; 3], [0.0, 0.0, 1.0])).with_kind(PartKind::Modifier));
    let object = document.object(id).unwrap().clone();
    let frame = DAffine3::from_translation(DVec3::new(100.0, 100.0, 12.0));
    let pieces = cut(&object, &object.instances[0], &Cut::new(frame), Monitor::NONE).unwrap();
    let [lower, upper] = &pieces[..] else { panic!() };
    assert_eq!((lower.id, lower.name.as_str(), upper.name.as_str()), (id, "Cube_B", "Cube_A"));
    assert_eq!((lower.parts.len(), upper.parts.len()), (2, 1), "the modifier is below the cut");
    let (low, high) = (first_bounds(lower), first_bounds(upper));
    assert_near(low.max, [110.0, 110.0, 12.0], 1e-4);
    assert_near(high.size(), [20.0, 20.0, 8.0], 1e-4);
    assert!(high.min.z.abs() < 1e-9 && high.min.x > low.max.x);
    assert_eq!(lower.cut, upper.cut);
    assert_eq!(lower.cut.as_ref().unwrap().pieces, 2);
    // Everything was painted, and the cut faces are not.
    assert!((painted_area(lower) + painted_area(upper) - 2400.0).abs() < 1.0);
    let ids = document.replace_object(id, pieces);
    assert_eq!(ids[0], id);
}

#[test]
fn sides_can_be_turned() {
    let (object, instance) = centered_cube(DAffine3::IDENTITY);
    for frame in planes() {
        for (on_cut, flipped) in [(true, false), (false, true), (true, true)] {
            let options = Some(SideOptions { on_cut, flipped });
            let pieces = cut(
                &object,
                &instance,
                &Cut { upper: options, lower: options, ..Cut::new(frame) },
                Monitor::NONE,
            );
            for piece in pieces.unwrap() {
                assert!(first_bounds(&piece).min.z.abs() < 1e-6);
                if on_cut {
                    // The cut face is a face of the hull that points down, or up when flipped.
                    let all = faces(&piece, &piece.instances[0].transform);
                    let down = if flipped { -1.0 } else { 1.0 };
                    let face = all.iter().max_by(|a, b| (a.downward * down).total_cmp(&(b.downward * down)));
                    let face = face.unwrap();
                    assert!((face.downward * down - 1.0).abs() < 1e-4);
                    assert!(face.area > 600.0);
                }
            }
        }
    }
    let half = Cut { upper: None, ..Cut::new(planes()[0]) };
    assert_eq!(cut(&object, &instance, &half, Monitor::NONE).unwrap().len(), 1);
}

#[test]
fn dovetails_slide_together() {
    let (object, instance) = centered_cube(DAffine3::from_rotation_z(0.4));
    let options = Cut { dovetail: Some(Dovetail::default()), ..Cut::new(planes()[0]) };
    let pieces = cut(&object, &instance, &options, Monitor::NONE).unwrap();
    assert_eq!(pieces.len(), 2);
    let volume: f64 = pieces.iter().map(Object::volume).sum();
    let whole = 25.0f64.powi(3);
    assert!(volume < whole && volume > 0.98 * whole, "{volume}");
}

#[test]
fn a_plane_beside_the_object_is_refused() {
    let (object, instance) = centered_cube(DAffine3::IDENTITY);
    let beside = Cut::new(DAffine3::from_translation(DVec3::Z * 50.0));
    assert_eq!(cut(&object, &instance, &beside, Monitor::NONE), Err(EditError::Missed));
    let flat = Instance { transform: DAffine3::from_scale(DVec3::new(1.0, 1.0, 0.0)), ..instance };
    assert_eq!(cut(&object, &flat, &Cut::new(planes()[0]), Monitor::NONE), Err(EditError::Missed));
}
