//! Ported from the reference's test_mesh_repair.cpp, plus damage of other kinds.

use crate::common;

use std::sync::Mutex;

use common::{assert_near, at, merge};
use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::{Mesh, MeshError, Monitor, NONE, Repaired, Topology, intersects_itself, repair, shapes};

fn cube(size: f64) -> Mesh {
    shapes::cuboid(size, size, size)
}

/// Every triangle with its own three vertices, as some exporters write meshes.
fn soup(mesh: &Mesh) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let count = mesh.triangles().len();
    let vertices = (0..count).flat_map(|t| mesh.corners(t)).collect();
    (vertices, (0..count as u32).map(|t| [3 * t, 3 * t + 1, 3 * t + 2]).collect())
}

fn soup_mesh(mesh: &Mesh) -> Mesh {
    let (vertices, triangles) = soup(mesh);
    Mesh::new(vertices, triangles).unwrap()
}

#[track_caller]
fn repaired(mesh: &Mesh) -> Repaired {
    let out = repair(mesh, Monitor::NONE).unwrap().expect("nothing was repaired");
    assert_eq!(out.sources.len(), out.mesh.triangles().len());
    assert!(Topology::new(&out.mesh).is_manifold());
    assert_eq!(repair(&out.mesh, Monitor::NONE).unwrap(), None, "the result is not valid");
    out
}

#[track_caller]
fn repairs_to(mesh: &Mesh, volume: f64) -> Repaired {
    let out = repaired(mesh);
    assert_near(out.mesh.volume(), volume, 1e-4 * volume);
    assert!(!intersects_itself(&out.mesh).unwrap());
    out
}

#[test]
fn soup_becomes_the_solid_it_describes() {
    let out = repairs_to(&soup_mesh(&cube(20.0)), 8000.0);
    assert_eq!((out.mesh.vertices().len(), out.report.welded_vertices), (8, 28));
    assert_eq!(out.sources, (0..12).collect::<Vec<u32>>());
}

#[test]
fn flipped_triangles_follow_their_neighbors() {
    let (vertices, mut triangles) = cube(20.0).into_parts();
    triangles[1].swap(1, 2);
    triangles[5].swap(1, 2);
    let out = repairs_to(&Mesh::new(vertices, triangles).unwrap(), 8000.0);
    assert_eq!(out.report.flipped_triangles, 2);
}

#[test]
fn inside_out_meshes_are_turned() {
    let out = repairs_to(&cube(20.0).flipped(), 8000.0);
    assert_eq!(out.report.reversed_shells, 1);
}

#[test]
fn holes_are_filled() {
    let out = repairs_to(&cube(20.0).subset(3..12), 8000.0);
    assert!(out.report.filled_holes > 0);
    assert!(out.sources.contains(&NONE));
}

#[test]
fn cracks_are_closed() {
    let (mut vertices, triangles) = soup(&cube(20.0));
    for v in &mut vertices[..6] {
        *v += Vec3::new(1e-5, -1e-5, 1e-5);
    }
    let out = repairs_to(&Mesh::new(vertices, triangles).unwrap(), 8000.0);
    assert_eq!(out.mesh.vertices().len(), 8);
}

#[test]
fn t_junctions_are_closed() {
    let vertices = [
        [0, 0, 0],
        [20, 0, 0],
        [20, 20, 0],
        [0, 20, 0],
        [0, 0, 20],
        [20, 0, 20],
        [20, 20, 20],
        [0, 20, 20],
        [10, 0, 20],
    ]
    .map(|v| Vec3::from_array(v.map(|c| c as f32)));
    let triangles = vec![
        [0, 2, 1],
        [0, 3, 2],
        [4, 8, 7],
        [8, 6, 7],
        [8, 5, 6],
        [0, 1, 5],
        [0, 5, 4],
        [1, 2, 6],
        [1, 6, 5],
        [2, 3, 7],
        [2, 7, 6],
        [3, 0, 4],
        [3, 4, 7],
    ];
    let out = repairs_to(&Mesh::new(vertices.to_vec(), triangles).unwrap(), 8000.0);
    assert_eq!((out.report.split_edges, out.report.filled_holes), (1, 0));
}

#[test]
fn crossing_shells_stay_separate() {
    let mesh = merge(&[&cube(20.0), &at(&cube(20.0), 10.0, 10.0, 10.0).flipped()]);
    let out = repaired(&mesh);
    assert_eq!(out.report.reversed_shells, 1);
    assert_near(out.mesh.volume(), 16000.0, 1e-2);
    assert_eq!(out.mesh.split().len(), 2);
}

#[test]
fn walls_between_touching_solids_vanish() {
    let left = cube(10.0);
    let mirror =
        DAffine3::from_translation(DVec3::X * 20.0) * DAffine3::from_scale(DVec3::new(-1.0, 1.0, 1.0));
    let mesh = soup_mesh(&merge(&[&left, &left.transformed(&mirror).unwrap()]));
    let out = repairs_to(&mesh, 2000.0);
    assert_eq!(out.mesh.split().len(), 1);
}

#[test]
fn shells_inside_a_solid_follow_the_winding_rule() {
    let inner = at(&cube(10.0), 5.0, 5.0, 5.0);
    let out = repairs_to(&merge(&[&cube(20.0), &inner]), 8000.0);
    assert_eq!((out.mesh.triangles().len(), out.report.removed_shells), (12, 1));
    let cavity = merge(&[&cube(20.0), &inner.flipped()]);
    assert_eq!(repair(&cavity, Monitor::NONE).unwrap(), None);
    // An island in the cavity is solid again.
    let island = merge(&[&cavity, &at(&cube(2.0), 9.0, 9.0, 9.0).flipped()]);
    let out = repairs_to(&island, 7008.0);
    assert_eq!(out.report.reversed_shells, 1);
}

#[test]
fn pipes_get_ring_shaped_caps() {
    let outer = shapes::cylinder(10.0, 20.0, 64);
    let inner = shapes::cylinder(7.0, 20.0, 64).flipped();
    let sides = |mesh: &Mesh| {
        mesh.subset((0..mesh.triangles().len() as u32).filter(|&t| mesh.normal(t as usize).z.abs() < 0.5))
    };
    let out = repairs_to(&merge(&[&sides(&outer), &sides(&inner)]), outer.volume() + inner.volume());
    assert_eq!((out.report.filled_holes, out.mesh.split().len()), (4, 1));
}

#[test]
fn stray_triangles_are_dropped() {
    let (mut vertices, mut triangles) = cube(20.0).into_parts();
    vertices.extend([Vec3::new(30.0, 0.0, 0.0), Vec3::new(40.0, 0.0, 0.0), Vec3::new(30.0, 10.0, 0.0)]);
    triangles.push([8, 9, 10]);
    let out = repairs_to(&Mesh::new(vertices, triangles).unwrap(), 8000.0);
    assert_eq!(out.report.removed_shells, 1);
    assert_eq!(out.mesh.vertices().len(), 8);
}

#[test]
fn two_sided_exports_keep_one_side() {
    let out = repairs_to(&soup_mesh(&merge(&[&cube(20.0), &cube(20.0).flipped()])), 8000.0);
    assert_eq!(out.mesh.triangles().len(), 12);
}

#[test]
fn valid_meshes_are_left_alone() {
    for mesh in [shapes::sphere(10.0, 36), shapes::torus(10.0, 3.0, 30, 20), cube(20.0)] {
        assert_eq!(repair(&mesh, Monitor::NONE).unwrap(), None);
    }
}

#[test]
fn surfaces_without_volume_are_refused() {
    let vertices = vec![Vec3::ZERO, Vec3::X * 10.0, Vec3::new(10.0, 10.0, 0.0), Vec3::Y * 10.0];
    let sheet = Mesh::new(vertices, vec![[0, 1, 2], [0, 2, 3]]).unwrap();
    assert!(matches!(repair(&sheet, Monitor::NONE), Err(MeshError::NoVolume)));
    assert!(matches!(repair(&Mesh::default(), Monitor::NONE), Err(MeshError::NoVolume)));
}

#[test]
fn reports_progress_and_stops_when_told() {
    let mesh = soup_mesh(&cube(20.0));
    let seen = Mutex::new(Vec::new());
    let progress = |done: f32| seen.lock().unwrap().push(done);
    repair(&mesh, Monitor { progress: Some(&progress), canceled: None }).unwrap();
    let seen = seen.into_inner().unwrap();
    assert!(seen.is_sorted() && seen.last() == Some(&1.0));
    let stop = || true;
    assert!(matches!(
        repair(&mesh, Monitor { canceled: Some(&stop), progress: None }),
        Err(MeshError::Canceled)
    ));
}

#[test]
fn solids_touching_along_an_edge_come_apart() {
    let mesh = soup_mesh(&merge(&[&cube(10.0), &at(&cube(10.0), 10.0, 10.0, 0.0)]));
    let out = repaired(&mesh);
    assert_near(out.mesh.volume(), 2000.0, 1e-3);
    assert_eq!((out.mesh.vertices().len(), out.mesh.split().len()), (16, 2));
}

/// Knocks out triangles, turns some over and jiggles the corners of others.
fn damaged(mesh: &Mesh, every: u32) -> Mesh {
    let (mut vertices, triangles) = soup(mesh);
    let mut kept = Vec::new();
    for (i, mut t) in triangles.into_iter().enumerate() {
        match (i as u32).wrapping_mul(2_654_435_761) >> 8 {
            n if n % every == 0 => continue,
            n if n % every == 1 => t.swap(1, 2),
            n if n % every == 2 => vertices[t[0] as usize] += Vec3::splat(1e-5),
            _ => {}
        }
        kept.push(t);
    }
    Mesh::new(vertices, kept).unwrap()
}

#[test]
fn damage_all_over_is_mended() {
    for mesh in [shapes::sphere(10.0, 60), shapes::torus(10.0, 3.0, 48, 24), shapes::cylinder(5.0, 12.0, 64)]
    {
        for every in [100, 20, 7] {
            let out = repaired(&damaged(&mesh, every));
            assert_near(out.mesh.volume(), mesh.volume(), 0.1 * mesh.volume());
            assert_eq!(out.mesh.split().len(), 1);
        }
    }
}

#[test]
#[ignore = "needs the reference's models"]
fn mends_the_reference_models() {
    for name in
        ["frog_legs.obj", "extruder_idler.obj", "ipadstand.obj", "bridge.obj", "A.obj", "small_dorito.obj"]
    {
        let mesh = common::model(name);
        let whole = repair(&mesh, Monitor::NONE).unwrap();
        println!("{name}: {:?}", whole.as_ref().map(|r| r.report));
        let whole = whole.map_or(mesh, |r| r.mesh);
        for every in [100, 20] {
            let out = repaired(&damaged(&whole, every));
            println!("  1/{every}: {:?}, volume {} of {}", out.report, out.mesh.volume(), whole.volume());
        }
    }
}
