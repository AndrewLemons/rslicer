use crate::common;

use common::{assert_near, at, merge};
use rslicer_geometry::glam::{DAffine3, DMat3, DVec3, Vec3};
use rslicer_geometry::{Aabb, rotation_from_euler};
use rslicer_mesh::*;

const TAU: f64 = std::f64::consts::TAU;

#[test]
fn shapes_are_closed_solids_of_the_right_size() {
    let circle = |n: usize, r: f64| 0.5 * n as f64 * r * r * (TAU / n as f64).sin();
    for (name, mesh, volume) in [
        ("cuboid", shapes::cuboid(1.0, 2.0, 3.0), 6.0),
        ("prism", shapes::prism(2.0, 3.0, 4.0), 12.0),
        ("pyramid", shapes::pyramid(3.0, 4.0), 12.0),
        ("cylinder", shapes::cylinder(2.0, 5.0, 90), circle(90, 2.0) * 5.0),
        ("frustum", shapes::frustum(2.0, 3.0, 90), circle(90, 2.0) * 3.0 * (1.0 + 0.5 + 0.25) / 3.0),
        ("cone", shapes::cone(2.0, 3.0, 90), circle(90, 2.0)),
        ("double cone", shapes::double_cone(2.0, 3.0, 4), circle(4, 2.0) * 2.0),
        ("sphere", shapes::sphere(5.0, 200), 4.0 / 3.0 * std::f64::consts::PI * 125.0),
        ("torus", shapes::torus(10.0, 2.0, 200, 100), 2.0 * std::f64::consts::PI.powi(2) * 10.0 * 4.0),
    ] {
        let stats = mesh.stats();
        assert!(stats.is_manifold(), "{name}");
        assert_eq!(stats.bodies, 1, "{name}");
        assert!((stats.volume / volume - 1.0).abs() < 2e-3, "{name}: {} is not {volume}", stats.volume);
    }
    let snap = shapes::snap(5.0, 10.0, 0.25, 0.125);
    assert!(snap.stats().is_manifold());
    assert_eq!(snap.stats().bodies, 2);
    assert!(snap.split().iter().all(|half| half.volume() > 100.0));
    // The bulge is at half height.
    assert!(snap.bounds().max.x > 5.5, "{:?}", snap.bounds());
    assert_near(shapes::disc(2.0, 90).stats().area, circle(90, 2.0), 1e-4);
    assert_eq!(shapes::disc(2.0, 90).normal(0), Vec3::Z);
}

#[test]
fn rejects_bad_data() {
    let v = vec![Vec3::ZERO, Vec3::X, Vec3::Y];
    assert_eq!(Mesh::new(v.clone(), vec![[0, 1, 3]]), Err(MeshError::IndexOutOfRange { triangle: 0 }));
    assert_eq!(Mesh::new(vec![Vec3::NAN], vec![]), Err(MeshError::NotFinite { vertex: 0 }));
    let mesh = Mesh::new(v, vec![[0, 1, 2]]).unwrap();
    assert!(mesh.transformed(&DAffine3::from_scale(DVec3::splat(1e300))).is_err());
    assert_eq!(mesh.stats().open_edges, 3);
}

#[test]
fn split_finds_bodies() {
    assert!(Mesh::default().split().is_empty());
    let cube = shapes::cuboid(10.0, 10.0, 10.0);
    let parts = cube.split();
    assert_eq!(parts.len(), 1);
    assert_eq!((parts[0].vertices().len(), parts[0].triangles().len()), (8, 12));

    let (vertices, mut triangles) = cube.clone().into_parts();
    triangles.pop();
    let open = Mesh::new(vertices, triangles).unwrap();
    let parts = merge(&[&at(&open, -5.0, 0.0, 0.0), &at(&open, 5.0, 0.0, 0.0)]).split();
    assert_eq!(
        parts.iter().map(|p| (p.vertices().len(), p.triangles().len())).collect::<Vec<_>>(),
        [(8, 11); 2]
    );

    // Cubes that touch at a corner, or along an edge, are separate.
    for (x, y, z) in [(10.0, 10.0, 10.0), (10.0, 10.0, 0.0)] {
        let touching = merge(&[&cube, &at(&cube, x, y, z)]).welded();
        assert!(touching.vertices().len() < 16);
        let parts = touching.split();
        assert_eq!(
            parts.iter().map(|p| (p.vertices().len(), p.triangles().len())).collect::<Vec<_>>(),
            [(8, 12); 2]
        );
    }
    assert_eq!(merge(&[&cube, &at(&cube, 10.0, 10.0, 0.0)]).welded().stats().crowded_edges, 4);
}

#[test]
fn soup_is_welded() {
    let cube = shapes::cuboid(10.0, 10.0, 10.0);
    let soup: Vec<_> = (0..12).map(|i| cube.corners(i)).collect();
    let mesh = Mesh::from_soup(&soup).unwrap();
    assert_eq!(mesh.vertices().len(), 8);
    assert!(mesh.stats().is_manifold());
}

#[test]
fn mass_properties() {
    let solid = at(&shapes::cuboid(10.0, 20.0, 30.0), 1000.0, 2000.0, 300.0).mass_properties();
    assert_near(solid.volume, 6000.0, 1e-3);
    assert!((solid.center - DVec3::new(1005.0, 2010.0, 315.0)).length() < 1e-6);
    let spread = DMat3::from_diagonal(DVec3::new(100.0, 400.0, 900.0) / 12.0);
    assert!(solid.spread.abs_diff_eq(spread, 1e-6));

    let cone = shapes::cone(10.0, 40.0, 360);
    let solid = cone.mass_properties();
    assert_near(solid.center.z, 10.0, 1e-4);
    assert_near(solid.spread.z_axis.z, 3.0 * 1600.0 / 80.0, 1e-2);

    let cavity = at(&shapes::cuboid(10.0, 10.0, 8.0), 5.0, 5.0, 10.0).flipped();
    let hollow = merge(&[&shapes::cuboid(20.0, 20.0, 20.0), &cavity]).mass_properties();
    assert_near(hollow.volume, 7200.0, 1e-6);
    assert_near(hollow.center.z, (80000.0 - 800.0 * 14.0) / 7200.0, 1e-6);

    let by = DAffine3::from_mat3_translation(
        rotation_from_euler(DVec3::new(0.3, -0.5, 1.2)) * DMat3::from_diagonal(DVec3::new(2.0, 0.5, 1.5)),
        DVec3::new(50.0, -20.0, 7.0),
    );
    let (moved, expected) = (cone.transformed(&by).unwrap().mass_properties(), solid.transformed(&by));
    assert_near(moved.volume, expected.volume, 0.1);
    assert!((moved.center - expected.center).length() < 1e-4);
    assert!(moved.spread.abs_diff_eq(expected.spread, 1e-3));

    let flipped = cone.flipped();
    assert!(flipped.volume() < 0.0);
    assert_eq!(flipped.mass_properties().volume, solid.volume);
}

#[test]
fn mirroring_keeps_the_outside_outside() {
    let mirrored =
        shapes::cone(2.0, 3.0, 30).transformed(&DAffine3::from_scale(DVec3::new(-1.0, 1.0, 1.0))).unwrap();
    assert!(mirrored.volume() > 0.0);
}

#[test]
fn bounds() {
    let cube = shapes::cuboid(10.0, 10.0, 10.0);
    let turned = DAffine3::from_rotation_y(TAU / 8.0);
    let exact = cube.bounds_transformed(&turned);
    assert_near(exact.max.x, 200f64.sqrt(), 1e-5);
    let above = shapes::cone(10.0, 10.0, 360).bounds_above(&DAffine3::IDENTITY, 5.0);
    assert_near(above.max.x, 5.0, 1e-4);
    assert_near(above.min.z, 5.0, 1e-9);
}

#[test]
fn bounds_are_those_of_all_vertices_for_any_transform() {
    let scaled = |x, y, z| DAffine3::from_scale(DVec3::new(x, y, z));
    let sheared = DMat3::from_cols(DVec3::X, DVec3::new(0.3, 1.0, 0.0), DVec3::Z);
    let transforms = [
        DAffine3::IDENTITY,
        DAffine3::from_translation(DVec3::new(0.1, -70.3, 1e3)),
        scaled(-1.0, 1.0, 1.0),
        scaled(0.1, -2.7, 1.0 / 3.0),
        scaled(1.0, 1.0, 0.0),
        DAffine3::from_rotation_x(0.4) * scaled(2.0, 1.0, 1.0),
        DAffine3::from_rotation_z(TAU / 4.0),
        DAffine3::from_mat3(sheared),
    ];
    let ball = at(&shapes::sphere(7.7, 40), 3.3, -1.7, 0.1);
    for mesh in [ball, shapes::disc(3.0, 20), Mesh::default()] {
        for by in transforms {
            let mut expected = Aabb::EMPTY;
            for v in mesh.vertices() {
                expected = expected.including(by.transform_point3(v.as_dvec3()));
            }
            assert_eq!(mesh.bounds_transformed(&by), expected, "{by:?}");
        }
    }
}

#[test]
fn hulls() {
    let cube = shapes::cuboid(10.0, 10.0, 10.0);
    let hull = merge(&[&cube, &at(&cube, 20.0, 0.0, 0.0)]).convex_hull();
    assert_near(hull.volume(), 3000.0, 1e-3);
    assert!(hull.stats().is_manifold());
    assert!(shapes::disc(3.0, 20).convex_hull().is_empty());
    assert!(convex_hull([]).is_empty());
}

/// On a smooth body every vertex is on the hull. An exact one of these would have 480 000 triangles, and that of a scan
/// takes gigabytes.
#[test]
fn hulls_of_dense_round_bodies_are_reduced() {
    let turn = DAffine3::from_axis_angle(DVec3::new(0.3, 0.5, 1.0).normalize(), 0.37);
    let ball = shapes::sphere(50.0, 700);
    let shapes = [
        (DVec3::ONE, DAffine3::IDENTITY),
        // Thin bodies, straight and at an angle.
        (DVec3::new(2.0, 1.0, 0.005), DAffine3::IDENTITY),
        (DVec3::new(3.0, 0.02, 0.02), turn),
    ];
    for (scale, turn) in shapes {
        let mesh = ball.transformed(&(turn * DAffine3::from_scale(scale))).unwrap();
        let hull = mesh.convex_hull();
        assert!(hull.stats().is_manifold());
        assert!(hull.triangles().len() < 300_000, "{} triangles for {scale}", hull.triangles().len());
        assert_eq!(hull.bounds(), mesh.bounds());
        let allowed = f64::from(mesh.bounds().size().max_element()) * 2e-5 + 1e-5;
        for i in 0..20 {
            let (z, angle) = (f64::from(i) / 10.0 - 0.95, f64::from(i) * 2.4);
            let side = (1.0 - z * z).sqrt();
            let direction = DVec3::new(side * angle.cos(), side * angle.sin(), z);
            let reach = |mesh: &Mesh| {
                mesh.vertices().iter().map(|v| v.as_dvec3().dot(direction)).fold(f64::MIN, f64::max)
            };
            let missing = reach(&mesh) - reach(&hull);
            assert!((0.0..=allowed).contains(&missing), "{missing} for {scale} toward {direction}");
        }
    }
}

#[test]
fn reduced_hulls_keep_flat_faces_and_corners() {
    let turn = DAffine3::from_axis_angle(DVec3::new(0.3, 0.5, 1.0).normalize(), 0.37);
    // A dense ball pressed into a cube, and half a ball.
    let ball = shapes::sphere(50.0, 700);
    let pressed = |low: f32, high: f32| {
        let (mut vertices, triangles) = ball.clone().into_parts();
        vertices
            .iter_mut()
            .for_each(|v| *v = (*v * 2.0).clamp(Vec3::new(-high, -high, low), Vec3::splat(high)));
        Mesh::new(vertices, triangles).unwrap().transformed(&turn).unwrap()
    };
    let cube = pressed(-40.0, 40.0).convex_hull();
    assert_near(cube.volume(), 80f64.powi(3), 1.0);
    assert_eq!(resting_faces(cube.vertices().iter().map(|v| v.as_dvec3()), &turn).len(), 6);
    let half = pressed(0.0, 100.0).convex_hull();
    let faces = resting_faces(half.vertices().iter().map(|v| v.as_dvec3()), &DAffine3::IDENTITY);
    let down = turn.transform_vector3(DVec3::NEG_Z);
    let angle = faces.iter().map(|f| f.normal.angle_between(down)).fold(f64::MAX, f64::min);
    assert!(angle < 1e-6, "{angle}");
    let (mut vertices, triangles) = ball.into_parts();
    vertices.iter_mut().for_each(|v| v.z = 0.0);
    assert!(Mesh::new(vertices, triangles).unwrap().convex_hull().is_empty());
}

#[test]
fn corner_normals_keep_sharp_edges() {
    let cube = shapes::cuboid(1.0, 1.0, 1.0);
    for (t, normals) in cube.corner_normals(0.5).iter().enumerate() {
        assert_eq!(normals, &[cube.normal(t); 3]);
    }
    let sphere = shapes::sphere(1.0, 60);
    for (t, normals) in sphere.corner_normals(1.0).iter().enumerate() {
        for (n, v) in normals.iter().zip(sphere.corners(t)) {
            assert!(n.dot(v) > 0.999);
        }
    }
}

fn volume_of(op: BooleanOp, a: &Mesh, b: &Mesh) -> f64 {
    let result = boolean(op, a, b, Monitor::NONE).unwrap();
    if !result.is_empty() {
        assert_eq!(result.stats().open_edges, 0);
    }
    result.volume()
}

#[test]
fn booleans() {
    use BooleanOp::*;
    let cube = shapes::cuboid(10.0, 10.0, 10.0);
    // Overlapping with four coplanar faces, touching at a face, identical, and apart.
    for (shift, union, difference, intersection) in [
        (5.0, 1500.0, 500.0, 500.0),
        (10.0, 2000.0, 1000.0, 0.0),
        (0.0, 1000.0, 0.0, 1000.0),
        (11.0, 2000.0, 1000.0, 0.0),
    ] {
        let other = at(&cube, shift, 0.0, 0.0);
        assert_near(volume_of(Union, &cube, &other), union, 1e-3);
        assert_near(volume_of(Difference, &cube, &other), difference, 1e-3);
        assert_near(volume_of(Intersection, &cube, &other), intersection, 1e-3);
    }
    assert_eq!(boolean(Union, &cube, &at(&cube, 10.0, 0.0, 0.0), Monitor::NONE).unwrap().stats().bodies, 1);
}

/// Ported from "mcut difference handles source splits between cuts".
#[test]
fn difference_goes_on_after_splitting_the_body() {
    let tool = merge(&[
        &at(&shapes::cuboid(2.0, 12.0, 20.0), 14.0, -1.0, -5.0),
        &at(&shapes::cuboid(4.0, 4.0, 20.0), 3.0, 3.0, -5.0),
        &at(&shapes::cuboid(4.0, 4.0, 20.0), 21.0, 3.0, -5.0),
    ]);
    let result =
        boolean(BooleanOp::Difference, &shapes::cuboid(30.0, 10.0, 10.0), &tool, Monitor::NONE).unwrap();
    assert_eq!(result.split().len(), 2);
    assert_near(result.volume(), 2480.0, 1e-2);
}

#[test]
fn booleans_accept_overlapping_bodies_and_crowded_edges() {
    let cube = shapes::cuboid(10.0, 10.0, 10.0);
    let overlapping = merge(&[&cube, &at(&cube, 5.0, 5.0, 5.0)]);
    let tool = at(&shapes::cuboid(2.0, 2.0, 30.0), 6.0, 6.0, -5.0);
    assert_near(volume_of(BooleanOp::Difference, &overlapping, &tool), 1875.0 - 60.0, 1e-2);
    let touching = merge(&[&cube, &at(&cube, 10.0, 10.0, 0.0)]).welded();
    assert_near(volume_of(BooleanOp::Difference, &touching, &tool), 2000.0 - 40.0, 1e-2);

    assert!(intersects_itself(&overlapping).unwrap());
    let union = self_union(&overlapping).unwrap();
    assert_near(union.volume(), 1875.0, 1e-2);
    assert!(!intersects_itself(&union).unwrap());
    // Nested shells of the same orientation dissolve too.
    let nested = merge(&[&cube, &at(&shapes::cuboid(4.0, 4.0, 4.0), 3.0, 3.0, 3.0)]);
    assert_near(self_union(&nested).unwrap().volume(), 1000.0, 1e-2);
}

#[test]
fn booleans_reject_open_meshes() {
    let cube = shapes::cuboid(10.0, 10.0, 10.0);
    let (vertices, mut triangles) = cube.clone().into_parts();
    triangles.pop();
    let open = Mesh::new(vertices, triangles).unwrap();
    let result = boolean(BooleanOp::Union, &cube, &open, Monitor::NONE);
    assert_eq!(result, Err(MeshError::NotClosed { operand: Operand::Second }));
    let canceled = Monitor { canceled: Some(&|| true), progress: None };
    assert_eq!(boolean(BooleanOp::Union, &cube, &cube, canceled), Err(MeshError::Canceled));
}

#[test]
fn boolean_results_know_their_source() {
    let cube = shapes::cuboid(10.0, 10.0, 10.0);
    let tool = at(&shapes::cylinder(2.0, 20.0, 40), 5.0, 5.0, -5.0);
    let (result, sources) = boolean_traced(BooleanOp::Difference, &cube, &tool, Monitor::NONE).unwrap();
    assert_eq!(sources.len(), result.triangles().len());
    let mut seen = [0, 0];
    for (t, source) in sources.iter().enumerate() {
        let (mesh, sign) = match source.operand {
            Operand::First => (&cube, 1.0),
            Operand::Second => (&tool, -1.0),
        };
        seen[(sign < 0.0) as usize] += 1;
        let area = result.area_vector(t);
        if area.length() < 1e-6 {
            continue;
        }
        let normal = mesh.normal(source.triangle as usize).as_dvec3() * sign;
        assert!(area.normalize().dot(normal) > 0.999);
        let [a, ..] = mesh.corners(source.triangle as usize).map(Vec3::as_dvec3);
        for corner in result.corners(t) {
            assert_near((corner.as_dvec3() - a).dot(normal), 0.0, 1e-4);
        }
    }
    assert!(seen[0] > 12 && seen[1] >= 80, "{seen:?}");
}

#[test]
fn booleans_are_repeatable() {
    let ball = shapes::sphere(10.0, 60);
    let other = at(&ball, 3.0, 4.0, 5.0);
    let first = boolean(BooleanOp::Union, &ball, &other, Monitor::NONE).unwrap();
    let single = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let second = single.install(|| boolean(BooleanOp::Union, &ball, &other, Monitor::NONE).unwrap());
    assert_eq!(first, second);
}
