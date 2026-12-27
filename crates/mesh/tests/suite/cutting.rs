//! Plane cuts, connectors and dovetails.

use crate::common;

use common::{assert_near, at, merge};
use rslicer_geometry::glam::{DAffine3, DMat3, DVec3};
use rslicer_mesh::{
    Connector, ConnectorKind, Dovetail, Mesh, Monitor, NONE, Plane, Topology, cut, cut_dovetail, repair,
    shapes,
};

fn check_halves(mesh: &Mesh, plane: Plane) -> (f64, f64) {
    let parts = cut(mesh, plane);
    for (part, sign) in [(&parts.upper, 1.0), (&parts.lower, -1.0)] {
        let topology = Topology::new(&part.mesh);
        assert_eq!((topology.open_edges, topology.crowded_edges), (0, 0), "{plane:?} side {sign}");
        assert_eq!(part.sources.len(), part.mesh.triangles().len());
        for v in part.mesh.vertices() {
            assert!(plane.height(v.as_dvec3()) * sign > -2e-4);
        }
        for (t, &source) in part.sources.iter().enumerate() {
            let normal = part.mesh.area_vector(t);
            if source == NONE {
                assert!(normal.dot(plane.normal) * sign <= 1e-3);
            } else {
                let original = mesh.area_vector(source as usize);
                assert!(normal.dot(original) >= -1e-3);
            }
        }
    }
    let (upper, lower) = (parts.upper.mesh.volume(), parts.lower.mesh.volume());
    let volume = mesh.volume();
    assert!((upper + lower - volume).abs() < 1e-4 * volume.abs().max(1.0), "{upper} + {lower} != {volume}");
    (upper, lower)
}

// Orca: test_trianglemesh.cpp "TriangleMesh: Cut" (cube cut at its bottom and through its middle)
#[test]
fn cube_has_the_expected_triangles() {
    let cube = shapes::cuboid(20.0, 20.0, 20.0);
    let parts = cut(&cube, Plane::horizontal(0.0));
    assert_eq!((parts.upper.mesh.triangles().len(), parts.lower.mesh.triangles().len()), (12, 0));
    let parts = cut(&cube, Plane::horizontal(10.0));
    assert_eq!((parts.upper.mesh.triangles().len(), parts.lower.mesh.triangles().len()), (20, 20));
    check_halves(&cube, Plane::horizontal(10.0));
}

#[test]
fn halves_are_closed_and_add_up() {
    let hollow = merge(&[
        &shapes::cuboid(20.0, 20.0, 20.0),
        &at(&shapes::cuboid(10.0, 10.0, 10.0).flipped(), 5.0, 5.0, 5.0),
        &at(&shapes::sphere(2.0, 20), 10.0, 10.0, 10.0),
    ]);
    let meshes =
        [shapes::sphere(10.0, 60), shapes::torus(10.0, 3.0, 48, 24), shapes::cylinder(5.0, 12.0, 64), hollow];
    for mesh in &meshes {
        let bounds = mesh.bounds();
        let center = (bounds.min + bounds.max).as_dvec3() * 0.5;
        for normal in [
            DVec3::Z,
            DVec3::X,
            DVec3::Y,
            DVec3::NEG_Z,
            DVec3::new(1.0, 2.0, 3.0),
            DVec3::new(-1.0, 0.1, 0.0),
        ] {
            for step in -4..=4 {
                let plane = Plane::through(center, normal).shifted(step as f64 * 1.25);
                check_halves(mesh, plane);
            }
        }
    }
    let (upper, _) = check_halves(&meshes[3], Plane::horizontal(10.0));
    assert_near(upper, 4000.0 - 500.0 + 0.5 * shapes::sphere(2.0, 20).volume(), 1e-2);
}

#[test]
fn open_meshes_do_not_break_the_cut() {
    let sphere = shapes::sphere(10.0, 60);
    let keep: Vec<u32> = (0..sphere.triangles().len() as u32).filter(|t| t % 17 != 0).collect();
    let open = sphere.subset(keep.iter().copied());
    let parts = cut(&open, Plane::through(DVec3::ZERO, DVec3::new(0.2, 0.1, 1.0)));
    let volume = sphere.volume();
    assert!((parts.upper.mesh.volume() - 0.5 * volume).abs() < 0.2 * volume);
    assert!((parts.lower.mesh.volume() - 0.5 * volume).abs() < 0.2 * volume);
}

// Orca: test_cut_connectors.cpp
#[test]
fn connectors_leave_the_requested_play() {
    let plug =
        Connector { depth: 4.0, depth_tolerance: 0.2, radius_tolerance: 0.1, sides: 4, ..Default::default() };
    let z = |mesh: &Mesh| (mesh.bounds().min.z as f64, mesh.bounds().max.z as f64);
    let expect = |mesh: &Mesh, low: f64, high: f64| {
        assert_near(z(mesh).0, low, 1e-5);
        assert_near(z(mesh).1, high, 1e-5);
        assert!(Topology::new(mesh).is_manifold());
    };
    expect(&plug.body(), 0.0, 4.0);
    expect(&plug.upper_hole(), -0.05, 4.2);
    assert!(plug.lower_hole().is_none());
    for tapered in [false, true] {
        let dowel = Connector { kind: ConnectorKind::Dowel, tapered, ..plug };
        expect(&dowel.body(), -4.0, 4.0);
        expect(&dowel.upper_hole(), -0.05, 4.1);
        expect(&dowel.lower_hole().unwrap(), -4.1, 0.05);
    }
    let snap = Connector { kind: ConnectorKind::Snap, sides: 180, ..plug };
    expect(&snap.upper_hole(), -0.05, 4.2);
    assert_near(z(&snap.body()).1, 4.0, 1e-5);
}

#[test]
fn dovetail_parts_fit_with_play() {
    let block = at(&shapes::cuboid(60.0, 40.0, 20.0), -30.0, -20.0, -10.0);
    for count in [1, 2] {
        for taper in [0.0, 0.05] {
            let joint = Dovetail { depth: 4.0, width: 8.0, count, taper, gap: 2.0, ..Default::default() };
            let [upper, lower] = cut_dovetail(&block, &DAffine3::IDENTITY, &joint, Monitor::NONE).unwrap();
            assert!(Topology::new(&upper).is_manifold() && Topology::new(&lower).is_manifold());
            assert_near(upper.bounds().min.z as f64, -1.9, 1e-4);
            assert_near(lower.bounds().max.z as f64, 2.0, 1e-4);
            let missing = block.volume() - upper.volume() - lower.volume();
            assert!(missing > 0.0 && missing < 0.01 * block.volume(), "{count} {taper}: {missing}");
            let overlap =
                rslicer_mesh::boolean(rslicer_mesh::BooleanOp::Intersection, &upper, &lower, Monitor::NONE)
                    .unwrap();
            assert!(overlap.volume().abs() < 1e-3);
            assert_eq!((upper.split().len(), lower.split().len()), (1, 1));
        }
    }
    // Without play the parts fill the block, also in a turned frame.
    let joint = Dovetail { depth_tolerance: 0.0, width_tolerance: 0.0, ..Default::default() };
    let frame = DAffine3::from_mat3_translation(DMat3::from_rotation_x(0.7), DVec3::new(1.0, 2.0, 3.0));
    let [upper, lower] = cut_dovetail(&block, &frame, &joint, Monitor::NONE).unwrap();
    assert_near(upper.volume() + lower.volume(), block.volume(), 0.1);
}

#[test]
#[ignore = "needs the reference's models"]
fn cuts_the_reference_models() {
    let mut cuts = 0;
    for name in
        ["frog_legs.obj", "extruder_idler.obj", "ipadstand.obj", "bridge.obj", "A.obj", "sloping_hole.obj"]
    {
        let mesh = common::model(name);
        let mesh = repair(&mesh, Monitor::NONE).unwrap().map_or(mesh, |r| r.mesh);
        let bounds = mesh.bounds();
        let (center, size) = ((bounds.min + bounds.max).as_dvec3() * 0.5, bounds.size().as_dvec3().length());
        for i in 0..150 {
            // Every third along an axis, where faces and edges lie in the plane.
            let normal = match i % 6 {
                0 => DVec3::Z,
                2 => DVec3::X,
                4 => DVec3::NEG_Y,
                _ => {
                    DVec3::new((i * 7 % 13) as f64 - 6.0, (i * 5 % 11) as f64 - 5.0, (i * 3 % 7) as f64 - 2.9)
                }
            };
            let on_vertex = mesh.vertices()[i * 997 % mesh.vertices().len()].as_dvec3();
            let at =
                if i % 4 < 2 { on_vertex } else { center + DVec3::splat(size * (i as f64 / 1000.0 - 0.07)) };
            check_halves(&mesh, Plane::through(at, normal));
            cuts += 1;
        }
    }
    println!("{cuts} cuts");
}
