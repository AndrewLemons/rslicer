//! Ported from the reference's test_measure.cpp and test_lay_on_face.cpp, plus distances of all kinds.

use crate::common;

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};
use std::sync::Arc;

use common::{assert_near, at, merge};
use rslicer_geometry::glam::{DAffine3, DMat3, DVec3, EulerRot, Vec3};
use rslicer_mesh::*;

fn features(mesh: Mesh) -> Features {
    Features::new(Arc::new(mesh))
}

fn all(features: &Features) -> Vec<Feature> {
    (0..features.face_count()).flat_map(|f| features.of_face(f)).collect()
}

fn circles(mesh: Mesh) -> Vec<(DVec3, DVec3, f64)> {
    let circle = |f| {
        if let Feature::Circle { center, normal, radius } = f { Some((center, normal, radius)) } else { None }
    };
    all(&features(mesh)).into_iter().filter_map(circle).collect()
}

fn edge(a: [f64; 3], b: [f64; 3]) -> Feature {
    Feature::Edge { ends: [DVec3::from_array(a), DVec3::from_array(b)], center: None }
}

fn circle(center: [f64; 3], normal: [f64; 3], radius: f64) -> Feature {
    let normal = DVec3::from_array(normal).normalize();
    Feature::Circle { center: DVec3::from_array(center), normal, radius }
}

fn face(normal: DVec3, point: DVec3) -> Feature {
    Feature::Face { normal, point, edges: Arc::new([]) }
}

#[track_caller]
fn check_nearest(a: &Feature, b: &Feature, length: f64) {
    let there = measure(a, b).nearest.unwrap();
    assert_near(there.length(), length, 1e-7);
    let back = measure(b, a).nearest.unwrap();
    assert_near(back.length(), length, 1e-7);
}

#[test]
fn features_follow_transformations() {
    let stretch = DAffine3::from_scale(DVec3::new(2.0, 3.0, 4.0));
    let slope = face(DVec3::new(1.0, 0.0, 1.0).normalize(), DVec3::ZERO);
    let Feature::Face { normal, .. } = slope.transformed(&stretch) else { panic!() };
    assert_near(normal.dot(stretch.transform_vector3(DVec3::new(1.0, 0.0, -1.0))), 0.0, 1e-12);
    assert_near(normal.length(), 1.0, 1e-12);

    let round = circle([1.0, 2.0, 3.0], [0.0, 0.0, 1.0], 5.0);
    let scaled = round.transformed(&DAffine3::from_scale(DVec3::new(2.0, 2.0, 4.0)));
    assert_eq!(scaled, circle([2.0, 4.0, 12.0], [0.0, 0.0, 1.0], 10.0));
}

#[test]
fn circles_are_found_only_where_the_mesh_is_round() {
    let radii = |stretch: DVec3, noisy: bool| {
        let (mut vertices, triangles) = shapes::cylinder(10.0, 20.0, 180).into_parts();
        for v in &mut vertices {
            let angle = (v.y as f64).atan2(v.x as f64);
            if noisy && (angle.to_degrees() / 2.0).round() as i64 % 2 == 0 {
                *v *= Vec3::new(1.0005, 1.0005, 1.0);
            }
        }
        let mesh = Mesh::new(vertices, triangles).unwrap();
        circles(mesh.transformed(&DAffine3::from_scale(stretch)).unwrap())
            .iter()
            .map(|c| c.2)
            .collect::<Vec<_>>()
    };
    for (stretch, noisy, radius) in
        [(DVec3::ONE, false, 10.0), (DVec3::ONE, true, 10.0), (DVec3::new(2.0, 2.0, 1.0), false, 20.0)]
    {
        let found = radii(stretch, noisy);
        assert_eq!(found.len(), 2);
        found.iter().for_each(|r| assert_near(*r, radius, 0.01));
    }
    assert!(radii(DVec3::new(2.0, 1.0, 1.0), false).is_empty());
}

#[test]
fn mirrored_meshes_keep_their_normals() {
    let mirror = DAffine3::from_scale(DVec3::new(-1.0, 1.0, 1.0));
    let found = circles(shapes::cylinder(10.0, 20.0, 180).transformed(&mirror).unwrap());
    assert_eq!(found.len(), 2);
    for (center, normal, _) in found {
        assert!(normal.dot(center - DVec3::Z * 10.0) > 0.0);
    }
    for mesh in [shapes::pyramid(10.0, 10.0).transformed(&mirror).unwrap(), shapes::cuboid(10.0, 20.0, 30.0)]
    {
        let features = features(mesh.clone());
        for t in 0..mesh.triangles().len() as u32 {
            let Feature::Face { normal, .. } = features.of_face(features.face_of(t)).pop().unwrap() else {
                panic!()
            };
            assert_near(normal.dot(mesh.normal(t as usize).as_dvec3()), 1.0, 1e-5);
        }
    }
}

#[test]
fn outlines_become_edges_arcs_and_polygons() {
    // A slab with a rounded side: half a disc joined to a rectangle.
    let slab = boolean(
        BooleanOp::Union,
        &shapes::cylinder(5.0, 2.0, 60),
        &at(&shapes::cuboid(20.0, 10.0, 2.0), 0.0, -5.0, 0.0),
        Monitor::NONE,
    )
    .unwrap();
    let found = features(slab);
    let top = (0..found.face_count())
        .map(|f| found.of_face(f))
        .find(|list| matches!(list.last(), Some(Feature::Face { normal, .. }) if normal.z > 0.9));
    let top = top.unwrap();
    let edges = |list: &[Feature]| list.iter().filter(|f| matches!(f, Feature::Edge { .. })).count();
    let Feature::Circle { center, radius, .. } = top[0] else { panic!("{top:?}") };
    assert_near(center.distance(DVec3::Z * 2.0), 0.0, 1e-3);
    assert_near(radius, 5.0, 1e-3);
    assert!((3..=5).contains(&edges(&top)), "{top:?}");

    let hexagon = features(shapes::cylinder(5.0, 2.0, 6));
    let sides = all(&hexagon).into_iter().filter(
        |f| matches!(f, Feature::Edge { center: Some(c), .. } if c.x.abs() < 1e-5 && c.y.abs() < 1e-5),
    );
    assert_eq!(sides.count(), 12);
    // Edges of finely divided faces are whole.
    let cube = features(shapes::cuboid(10.0, 10.0, 10.0));
    assert_eq!(cube.face_count(), 6);
    assert_eq!((0..6).map(|f| edges(&cube.of_face(f))).collect::<Vec<_>>(), [4; 6]);
}

#[test]
fn the_pointer_picks_corners_edges_and_faces() {
    let mesh = shapes::cuboid(10.0, 10.0, 10.0);
    let top = (0..12).find(|&t| mesh.normal(t).z > 0.9).unwrap() as u32;
    let features = features(mesh);
    assert_eq!(features.at(top, DVec3::new(0.1, 0.2, 10.0)), Feature::Point(DVec3::Z * 10.0));
    let Feature::Edge { ends, .. } = features.at(top, DVec3::new(5.0, 0.2, 10.0)) else { panic!() };
    assert!(ends.iter().all(|p| p.y == 0.0));
    let Feature::Face { edges, .. } = features.at(top, DVec3::new(5.0, 5.0, 10.0)) else { panic!() };
    assert_eq!(edges.len(), 4);
}

#[test]
fn distances_between_all_kinds() {
    let origin = Feature::Point(DVec3::ZERO);
    check_nearest(&origin, &Feature::Point(DVec3::new(3.0, 4.0, 0.0)), 5.0);
    let line = edge([3.0, 1.0, 0.0], [3.0, 5.0, 0.0]);
    check_nearest(&origin, &line, 10f64.sqrt());
    assert_near(measure(&origin, &line).perpendicular.unwrap().length(), 3.0, 1e-12);
    check_nearest(&origin, &circle([0.0, 0.0, 4.0], [0.0, 0.0, 1.0], 3.0), 5.0);
    check_nearest(&origin, &circle([10.0, 0.0, 0.0], [0.0, 0.0, 1.0], 3.0), 7.0);

    check_nearest(&line, &edge([5.0, 3.0, 7.0], [5.0, 3.0, 1.0]), 5f64.sqrt());
    check_nearest(&line, &edge([4.0, 6.0, 0.0], [4.0, 9.0, 0.0]), 2f64.sqrt());
    check_nearest(&line, &circle([0.0, 3.0, 0.0], [0.0, 0.0, 1.0], 1.0), 2.0);
    // Through a ring, midway between its sides.
    check_nearest(&edge([0.0, 0.0, -5.0], [0.0, 0.0, 5.0]), &circle([0.0; 3], [0.0, 0.0, 1.0], 2.0), 2.0);

    let ring = circle([0.0; 3], [0.0, 0.0, 1.0], 5.0);
    check_nearest(&ring, &circle([0.0, 0.0, 3.0], [0.0, 0.0, 1.0], 5.0), 3.0);
    check_nearest(&ring, &circle([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 2.0), 2.0);
    check_nearest(&ring, &circle([12.0, 0.0, 0.0], [0.0, 0.0, 1.0], 2.0), 5.0);
    // Upright rings: one beside, one linked with the first.
    check_nearest(&ring, &circle([9.0, 0.0, 0.0], [0.0, 1.0, 0.0], 2.0), 2.0);
    check_nearest(&ring, &circle([6.0, 0.0, 0.0], [0.0, 1.0, 0.0], 2.0), 1.0);
    check_nearest(&ring, &circle([9.0, 0.0, 0.0], [1.0, 0.0, 0.0], 2.0), 85f64.sqrt() - 5.0);

    let floor = face(DVec3::Z, DVec3::ZERO);
    let above = measure(&Feature::Point(DVec3::new(1.0, 2.0, 3.0)), &floor).perpendicular.unwrap();
    assert_eq!(above.to, DVec3::new(1.0, 2.0, 0.0));
    assert_eq!(measure(&floor, &edge([0.0, 0.0, 2.0], [5.0, 0.0, 2.0])).perpendicular.unwrap().length(), 2.0);
    assert_eq!(measure(&floor, &face(DVec3::NEG_Z, DVec3::Z * 7.0)).perpendicular.unwrap().length(), 7.0);
    assert_eq!(
        measure(&floor, &circle([1.0, 1.0, 4.0], [0.0, 0.0, 1.0], 1.0)).perpendicular.unwrap().length(),
        4.0
    );
}

#[test]
fn angles_between_edges_and_faces() {
    let along = edge([1.0, 0.0, 0.0], [5.0, 0.0, 0.0]);
    let angle = measure(&along, &edge([4.0, 4.0, 0.0], [1.0, 1.0, 0.0])).angle.unwrap();
    assert_near(angle.radians, FRAC_PI_4, 1e-9);
    assert!(angle.coplanar && angle.apex.length() < 1e-9);
    assert_eq!(angle.arms[1][0], DVec3::new(1.0, 1.0, 0.0));
    let skew = measure(&along, &edge([0.0, 1.0, 2.0], [0.0, 5.0, 2.0])).angle.unwrap();
    assert_near(skew.radians, FRAC_PI_2, 1e-9);
    assert!(!skew.coplanar);
    assert!(measure(&along, &edge([1.0, 3.0, 0.0], [5.0, 3.0, 0.0])).angle.is_none());

    let floor = face(DVec3::Z, DVec3::ZERO);
    for (up, radians) in [(DVec3::new(1.0, 0.0, 1.0), FRAC_PI_4), (DVec3::Z, FRAC_PI_2)] {
        let ends = [DVec3::ONE, DVec3::ONE + up * 3.0].map(|p| p.to_array());
        assert_near(measure(&floor, &edge(ends[0], ends[1])).angle.unwrap().radians, radians, 1e-9);
    }
    let roof = face(DVec3::new(1.0, 0.0, 1.0).normalize(), DVec3::new(-5.0, 1.0, 5.0));
    let angle = measure(&face(DVec3::Z, DVec3::X * -4.0), &roof).angle.unwrap();
    assert_near(angle.radians, FRAC_PI_4, 1e-9);
    assert_near(angle.apex.x.abs() + angle.apex.z.abs(), 0.0, 1e-9);
}

#[test]
fn faces_mate() {
    let floor = face(DVec3::Z, DVec3::ZERO);
    let ceiling = mate(&floor, &face(DVec3::NEG_Z, DVec3::new(1.0, 1.0, 3.0))).unwrap();
    assert_eq!((ceiling.distance, ceiling.radians), (Some(3.0), 0.0));
    let wall = mate(&floor, &face(DVec3::X, DVec3::ZERO)).unwrap();
    assert_eq!(wall.distance, None);
    assert_near(wall.radians, FRAC_PI_2, 1e-12);
    assert!(mate(&floor, &Feature::Point(DVec3::ZERO)).is_none());
}

fn resting(mesh: &Mesh, placement: &DAffine3) -> Vec<RestingFace> {
    resting_faces(mesh.vertices().iter().map(|v| v.as_dvec3()), placement)
}

fn size(mesh: &Mesh, placement: &DAffine3) -> DVec3 {
    mesh.bounds_transformed(placement).size()
}

fn ribbed_plate() -> Mesh {
    let rib = |x| at(&shapes::cuboid(1.0, 30.0, 20.0), x, 0.0, 2.0);
    merge(&[&shapes::cuboid(30.0, 30.0, 2.0), &rib(5.0), &rib(14.5), &rib(24.0)])
}

#[test]
fn boxes_lie_on_their_largest_face() {
    let mesh = shapes::cuboid(40.0, 20.0, 10.0);
    let tilted = DAffine3::from_mat3(DMat3::from_euler(EulerRot::ZYX, 0.2, 0.5, 0.3));
    let faces = resting(&mesh, &tilted);
    assert_eq!(faces.len(), 6);
    assert_near(faces[0].area, 800.0, 1e-2);
    let turned =
        DAffine3::from_mat3(lay_flat(largest_resting_face(&faces).unwrap().normal, &tilted)) * tilted;
    assert_near(size(&mesh, &turned).z, 10.0, 1e-3);

    // One that lies on a large face already stays as it is, either way up.
    for (angle, z) in [(0.0, -1.0), (PI, 1.0)] {
        let placement = DAffine3::from_rotation_x(angle);
        let faces = resting(&mesh, &placement);
        let face = largest_resting_face(&faces).unwrap();
        assert_near(face.normal.z, z, 1e-6);
        assert!(lay_flat(face.normal, &placement).abs_diff_eq(DMat3::IDENTITY, 1e-9));
    }
    let end = resting(&mesh, &DAffine3::IDENTITY);
    let end = resting_face_towards(&end, DVec3::X).unwrap();
    assert_eq!(end.normal, DVec3::X);
    let upright = DAffine3::from_mat3(lay_flat(end.normal, &DAffine3::IDENTITY));
    assert_near(size(&mesh, &upright).z, 40.0, 1e-3);
    assert!(
        lay_flat(DVec3::Z, &DAffine3::IDENTITY)
            .abs_diff_eq(DMat3::from_diagonal(DVec3::new(1.0, -1.0, -1.0)), 1e-9)
    );
    assert!(resting(&shapes::cuboid(2.0, 2.0, 2.0), &DAffine3::IDENTITY).is_empty());
}

#[test]
fn only_the_hull_counts_for_resting() {
    let plate = ribbed_plate();
    let standing = DAffine3::from_rotation_y(FRAC_PI_2);
    let faces = resting(&plate, &standing);
    let largest = largest_resting_face(&faces).unwrap();
    assert_near(largest.area, 900.0, 1e-2);
    assert_near(largest.normal.z, -1.0, 1e-6);
}

#[test]
fn resting_faces_are_found_by_position() {
    let plate = ribbed_plate();
    let mirror = DAffine3::from_scale(DVec3::new(-1.0, 1.0, 1.0));
    for placement in [DAffine3::from_rotation_z(FRAC_PI_2), mirror] {
        let faces = resting(&plate, &placement);
        let at = |p| resting_face_at(&faces, &placement, p, 0.01);
        for face in &faces {
            assert!(std::ptr::eq(at(face.center).unwrap(), face));
        }
        let bottom = at(DVec3::new(15.0, 15.0, 0.0)).unwrap();
        assert_near(bottom.normal.z, -1.0, 1e-6);
        assert!(std::ptr::eq(resting_face_towards(&faces, DVec3::NEG_Z).unwrap(), bottom));
        assert!(at(DVec3::new(15.0, 15.0, 0.5)).is_none());
        assert!(at(DVec3::new(14.5, 15.0, 12.0)).is_none());
    }
}
