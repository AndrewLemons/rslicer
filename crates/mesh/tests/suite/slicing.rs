use crate::common;

use common::{assert_near, at, merge};
use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_geometry::{BooleanOp, ExPolygonRef, Join, MultiPolygon, Workspace, mm_to_units_f64};
use rslicer_mesh::*;

fn cut(mesh: &Mesh, zs: &[f32]) -> Vec<MultiPolygon> {
    slice(mesh, zs, &SliceParams::default(), Monitor::NONE).unwrap()
}

fn cut_with(mesh: &Mesh, z: f32, params: SliceParams) -> MultiPolygon {
    slice(mesh, &[z], &params, Monitor::NONE).unwrap().remove(0)
}

/// In mm².
fn area(area: &MultiPolygon) -> f64 {
    area.area() / mm_to_units_f64(1.0).powi(2)
}

fn shape(area: &MultiPolygon) -> Vec<(usize, Vec<usize>)> {
    area.iter().map(|a: ExPolygonRef| (a.contour().len(), a.holes().map(|h| h.len()).collect())).collect()
}

#[test]
fn slices_a_cube() {
    let cube = shapes::cuboid(20.0, 20.0, 20.0);
    let zs = [1e-4, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 14.0, 16.0, 18.0, 20.0];
    for layer in cut(&cube, &zs) {
        // Points on the diagonals of the triangulated sides are gone.
        assert_eq!(shape(&layer), [(4, vec![])]);
        assert_eq!(area(&layer), 400.0);
    }
    // The bottom face is not part of the solid above it, the top face is part of the one below.
    let ends = cut(&cube, &[-1.0, 0.0, 20.0, 20.1]);
    assert_eq!(ends.iter().map(area).collect::<Vec<_>>(), [0.0, 0.0, 400.0, 0.0]);
    assert!(cut(&cube, &[]).is_empty());
    assert_eq!(cut(&Mesh::default(), &[1.0]), [MultiPolygon::default()]);
}

/// Ported from "Slice behavior" in test_trianglemesh.cpp.
#[test]
fn includes_top_surfaces_exactly_on_the_plane() {
    let vertices = [
        [0, 0, 0],
        [0, 0, 20],
        [0, 5, 0],
        [0, 5, 20],
        [50, 0, 0],
        [50, 0, 20],
        [15, 5, 0],
        [35, 5, 0],
        [15, 20, 0],
        [50, 5, 0],
        [35, 20, 0],
        [15, 5, 10],
        [50, 5, 20],
        [35, 5, 10],
        [35, 20, 10],
        [15, 20, 10],
    ];
    let triangles = [
        [0, 1, 2],
        [2, 1, 3],
        [1, 0, 4],
        [5, 1, 4],
        [0, 2, 4],
        [4, 2, 6],
        [7, 6, 8],
        [4, 6, 7],
        [9, 4, 7],
        [7, 8, 10],
        [2, 3, 6],
        [11, 3, 12],
        [7, 12, 9],
        [13, 12, 7],
        [6, 3, 11],
        [11, 12, 13],
        [3, 1, 5],
        [12, 3, 5],
        [5, 4, 9],
        [12, 5, 9],
        [13, 7, 10],
        [14, 13, 10],
        [8, 15, 10],
        [10, 15, 14],
        [6, 11, 8],
        [8, 11, 15],
        [15, 11, 13],
        [14, 15, 13],
    ];
    let mesh =
        Mesh::new(vertices.iter().map(|v| Vec3::from(v.map(|c| c as f32))).collect(), triangles.to_vec())
            .unwrap();
    let layers = cut(&mesh, &[5.0, 10.0, 10.001]);
    let expected = 50.0 * 5.0 + 20.0 * 15.0;
    assert_eq!([area(&layers[0]), area(&layers[1])], [expected; 2]);
    assert_near(area(&layers[2]), 250.0, 1e-9);
    // Upside down, the same face is a bottom.
    let mirror =
        SliceParams { transform: DAffine3::from_scale(DVec3::new(1.0, 1.0, -1.0)), ..Default::default() };
    let layers = slice(&mesh, &[-10.0, -5.0], &mirror, Monitor::NONE).unwrap();
    assert_eq!([area(&layers[0]), area(&layers[1])], [250.0, expected]);
}

#[test]
fn slices_through_vertices_and_edges() {
    // Planes through the equator, through vertices, and just touching the poles.
    let ball = shapes::sphere(10.0, 40);
    let mut heights: Vec<f32> = ball.vertices().iter().map(|v| v.z).collect();
    heights.sort_by(f32::total_cmp);
    heights.dedup();
    let layers = cut(&ball, &heights);
    for (z, layer) in heights.iter().zip(&layers) {
        let r_sq = 100.0 - (*z as f64).powi(2);
        let sides = 0.5 * 40.0 * (std::f64::consts::TAU / 40.0).sin();
        assert_near(area(layer), sides * r_sq.max(0.0), 1e-2);
        assert!(layer.len() <= 1);
    }
    // A cone standing on its tip.
    let tip =
        shapes::cone(5.0, 5.0, 30).transformed(&DAffine3::from_scale(DVec3::new(1.0, 1.0, -1.0))).unwrap();
    assert!(cut(&tip, &[-5.0])[0].is_empty());
}

#[test]
fn keeps_holes_and_nesting() {
    let outer = shapes::cuboid(20.0, 20.0, 20.0);
    let cavity = at(&shapes::cuboid(10.0, 10.0, 10.0), 5.0, 5.0, 5.0);
    let core = at(&shapes::cuboid(2.0, 2.0, 2.0), 9.0, 9.0, 9.0);
    let hollow = merge(&[&outer, &cavity.flipped(), &core]);
    let mode = |mode| SliceParams { mode, ..Default::default() };
    assert_eq!(area(&cut_with(&hollow, 10.0, mode(SliceMode::Regular))), 304.0);
    assert_eq!(area(&cut_with(&hollow, 10.0, mode(SliceMode::CloseHoles))), 400.0);
    assert_eq!(
        area(&cut_with(&hollow, 10.0, SliceParams { resolution: 0.0025, ..Default::default() })),
        304.0
    );
    // Shells that all face outwards.
    let nested = merge(&[&outer, &cavity, &core]);
    assert_eq!(area(&cut_with(&nested, 10.0, mode(SliceMode::Regular))), 400.0);
    assert_eq!(area(&cut_with(&nested, 10.0, mode(SliceMode::EvenOdd))), 304.0);
    let separate = merge(&[&hollow, &at(&core, 30.0, 0.0, 0.0)]);
    let largest = cut_with(&separate, 10.0, mode(SliceMode::LargestContour));
    assert_eq!(shape(&largest), [(4, vec![])]);
    assert_eq!(area(&largest), 400.0);
    // The first layers may differ, as in spiral vases with a solid base.
    let vase = SliceParams { first_layers: Some((1, SliceMode::Regular)), ..mode(SliceMode::LargestContour) };
    let layers = slice(&separate, &[9.5, 10.0], &vase, Monitor::NONE).unwrap();
    assert_eq!([area(&layers[0]), area(&layers[1])], [308.0, 400.0]);
}

#[test]
fn closes_gaps_and_offsets() {
    let half = shapes::cuboid(10.0, 10.0, 10.0);
    let split = merge(&[&half, &at(&half, 10.08, 0.0, 0.0)]);
    let params = SliceParams { closing_radius: 0.049, ..Default::default() };
    assert_eq!(cut_with(&split, 5.0, SliceParams::default()).len(), 2);
    let closed = cut_with(&split, 5.0, params);
    assert_eq!(closed.len(), 1);
    assert_near(area(&closed), 200.8, 0.01);
    assert_near(area(&cut_with(&half, 5.0, SliceParams { offset: 0.1, ..params })), 10.2f64.powi(2), 1e-6);
    assert_near(area(&cut_with(&half, 5.0, SliceParams { offset: -0.1, ..params })), 9.8f64.powi(2), 1e-6);
    let round = cut_with(&shapes::cylinder(10.0, 10.0, 720), 5.0, SliceParams { resolution: 0.05, ..params });
    assert!(shape(&round)[0].0 < 100, "{:?}", shape(&round));
}

fn without(mesh: &Mesh, keep: impl Fn(usize) -> bool) -> Mesh {
    mesh.subset((0..mesh.triangles().len()).filter(|&t| keep(t)).map(|t| t as u32))
}

#[test]
fn bridges_holes_in_the_mesh() {
    // A missing strip of a cylinder's wall, narrower than the largest gap that is bridged.
    let cylinder = shapes::cylinder(10.0, 10.0, 90);
    let wall = |t: usize| cylinder.normal(t).z.abs() < 0.5;
    let first = (0..cylinder.triangles().len()).find(|&t| wall(t)).unwrap();
    let open = without(&cylinder, |t| t / 2 != first / 2);
    assert!(open.stats().open_edges > 0);
    let whole = area(&cut(&cylinder, &[5.0])[0]);
    assert_near(area(&cut(&open, &[5.0])[0]), whole, 0.5);

    // Triangles that face the wrong way.
    let (vertices, mut triangles) = cylinder.clone().into_parts();
    for t in (0..triangles.len()).filter(|&t| wall(t)).step_by(7) {
        triangles[t].swap(0, 1);
    }
    let twisted = Mesh::new(vertices, triangles).unwrap();
    assert_near(area(&cut(&twisted, &[5.0])[0]), whole, 0.5);
}

/// A plate with a big part of its rim missing cannot be closed.
#[test]
fn drops_what_cannot_be_closed() {
    let cube = shapes::cuboid(10.0, 10.0, 10.0);
    let open = without(&cube, |t| cube.normal(t) != Vec3::X);
    assert!(cut(&open, &[5.0])[0].is_empty());
}

#[test]
fn segments_tell_their_triangle() {
    let ball = shapes::sphere(10.0, 60);
    let zs: Vec<f32> = (-9..=9).map(|z| z as f32).collect();
    let counts = slice_segments(&ball, &zs, &DAffine3::IDENTITY, Monitor::NONE, |layer, segments| {
        for s in segments {
            let normal = ball.normal(s.triangle as usize).as_dvec3().truncate();
            // The outside is on the right.
            let right = -(s.b.to_mm() - s.a.to_mm()).perp();
            assert!(right.dot(normal) >= 0.0);
            let [low, high] = [f32::min, f32::max]
                .map(|f| ball.corners(s.triangle as usize).iter().map(|c| c.z).reduce(f).unwrap());
            assert!(low < zs[layer] && zs[layer] <= high);
        }
        assert!(segments.is_sorted_by_key(|s| s.triangle));
        segments.len()
    })
    .unwrap();
    assert!(counts.iter().all(|&c| c >= 60));
}

#[test]
fn results_do_not_depend_on_threads() {
    let mesh = common::at(&shapes::torus(20.0, 7.0, 200, 80), 0.0, 0.0, 0.0);
    let turn = DAffine3::from_axis_angle(DVec3::new(0.3, 0.5, 1.0).normalize(), 0.37);
    let zs: Vec<f32> = (-100..100).map(|z| z as f32 * 0.1).collect();
    let params = SliceParams { transform: turn, closing_radius: 0.049, ..Default::default() };
    let run = |threads: usize| {
        rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
            (
                slice(&mesh, &zs, &params, Monitor::NONE).unwrap(),
                slice_slabs(&mesh, &zs, &turn, Monitor::NONE).unwrap(),
            )
        })
    };
    let first = run(1);
    assert!(first.0.iter().all(|a| !a.is_empty()));
    assert!(first == run(3) && first == run(8));
}

#[test]
fn slabs_of_a_cube() {
    let cube = shapes::cuboid(10.0, 10.0, 10.0);
    let slabs = slice_slabs(&cube, &[0.0, 5.0, 10.0, 15.0], &DAffine3::IDENTITY, Monitor::NONE).unwrap();
    // Faces exactly on a plane: the top belongs to its plane, the bottom to the plane above.
    assert_eq!(slabs.top.iter().map(area).collect::<Vec<_>>(), [0.0, 0.0, 100.0, 0.0]);
    assert_eq!(slabs.bottom.iter().map(area).collect::<Vec<_>>(), [0.0, 100.0, 0.0, 0.0]);
    let slabs = slice_slabs(&cube, &[1.0, 5.0], &DAffine3::IDENTITY, Monitor::NONE).unwrap();
    assert_eq!(slabs.top.iter().map(area).collect::<Vec<_>>(), [0.0, 100.0]);
    assert_eq!(slabs.bottom.iter().map(area).collect::<Vec<_>>(), [100.0, 0.0]);
    assert_eq!(slice_slabs(&cube, &[], &DAffine3::IDENTITY, Monitor::NONE).unwrap(), Slabs::default());
}

#[test]
fn slabs_are_the_difference_between_layers() {
    let ball = shapes::sphere(10.0, 72);
    let turn = DAffine3::from_axis_angle(DVec3::new(0.3, 0.5, 1.0).normalize(), 0.37);
    let zs: Vec<f32> = (-49..=49).map(|z| z as f32 * 0.2).collect();
    let params = SliceParams { transform: turn, ..Default::default() };
    let layers = slice(&ball, &zs, &params, Monitor::NONE).unwrap();
    let slabs = slice_slabs(&ball, &zs, &turn, Monitor::NONE).unwrap();
    let areas: Vec<f64> = layers.iter().map(area).collect();
    for i in 0..zs.len() {
        let above = areas.get(i + 1).copied().unwrap_or(0.0);
        let below = if i == 0 { 0.0 } else { areas[i - 1] };
        // The surface near the equator is a little wider than both slices, hence the inequality.
        assert!(area(&slabs.top[i]) >= areas[i] - above - 1e-3);
        assert!(area(&slabs.bottom[i]) >= areas[i] - below - 1e-3);
        if zs[i] > 1.0 {
            assert_near(area(&slabs.top[i]), areas[i] - above, 1e-3);
        }
        if zs[i] < -1.0 {
            assert_near(area(&slabs.bottom[i]), areas[i] - below, 1e-3);
        }
    }
    let [up, down] = project(&ball, &turn, Monitor::NONE).unwrap();
    assert_near(area(&up), area(&down), 1e-6);
    assert_eq!(up.len(), 1);
}

/// The outline found without cutting anything is within 1 µm of that of two slabs above and below everything.
#[test]
fn outlines_are_those_of_unlimited_slabs() {
    let bumpy = |n: usize| {
        let (mut vertices, triangles) = shapes::sphere(20.0, n).into_parts();
        for v in &mut vertices {
            *v *= 1.0 + 0.1 * (v.x * 0.9).sin() * (v.y * 0.7).cos() * (v.z * 0.8).sin();
        }
        Mesh::new(vertices, triangles).unwrap()
    };
    // More than a block of triangles, in an order where neighbors are far apart, with some missing and some twice.
    let scattered = |mesh: &Mesh| {
        let all = mesh.triangles();
        let mut triangles: Vec<_> = (0..all.len()).map(|i| all[i * 7919 % all.len()]).collect();
        triangles.truncate(all.len() - 500);
        triangles.extend_from_slice(&all[..300]);
        Mesh::new(mesh.vertices().to_vec(), triangles).unwrap()
    };
    let turn = DAffine3::from_axis_angle(DVec3::new(0.3, 0.5, 1.0).normalize(), 0.37);
    let mirror = DAffine3::from_scale(DVec3::new(-1.0, 1.0, 1.3));
    let mut work = Workspace::new();
    for mesh in [shapes::cuboid(10.0, 20.0, 5.0), bumpy(60), bumpy(300), scattered(&bumpy(300))] {
        for transform in [DAffine3::IDENTITY, turn, turn * mirror] {
            let found = project(&mesh, &transform, Monitor::NONE).unwrap();
            let slabs = slice_slabs(&mesh, &[f32::MIN, f32::MAX], &transform, Monitor::NONE).unwrap();
            for (found, expected) in found.iter().zip([&slabs.top[0], &slabs.bottom[1]]) {
                assert!(area(expected) > 10.0);
                let mut difference = MultiPolygon::default();
                work.boolean(BooleanOp::Xor, found, expected, &mut difference);
                assert!(area(&difference) < 1e-2, "{} of {}", area(&difference), area(expected));
                // No wider than 1 µm anywhere.
                let mut wide = MultiPolygon::default();
                work.offset(&difference, mm_to_units_f64(-0.51e-3), Join::Square, &mut wide);
                assert!(wide.is_empty(), "{} mm² of more", area(&wide));
            }
        }
    }
    assert_eq!(project(&Mesh::default(), &turn, Monitor::NONE).unwrap(), <[MultiPolygon; 2]>::default());
}

#[test]
fn slicing_can_be_canceled() {
    let monitor = Monitor { canceled: Some(&|| true), progress: None };
    let ball = shapes::sphere(1.0, 20);
    assert_eq!(project(&ball, &DAffine3::IDENTITY, monitor), Err(MeshError::Canceled));
    assert_eq!(slice(&ball, &[0.0], &SliceParams::default(), monitor), Err(MeshError::Canceled));
}

/// Two triangles of one sloping face, the second of which is cut so close to its tip that the cut has no length.
#[test]
fn slab_outlines_keep_corners_next_to_tiny_edges() {
    let vertices = [
        [1.9362775, 9.363231, -2.9538157],
        [-21.850517, 16.35326, 8.9513],
        [15.601217, 23.945103, -2.869509],
        [-0.38947597, 10.046596, -1.7898247],
    ];
    let mesh = Mesh::new(vertices.map(Vec3::from).to_vec(), vec![[0, 1, 2], [3, 1, 0]]).unwrap();
    let zs = [-3.050531, -2.850531, -2.650531];
    let slabs = slice_slabs(&mesh, &zs, &DAffine3::IDENTITY, Monitor::NONE).unwrap();
    assert_near(area(&slabs.bottom[2]), 7.3568, 1e-3);
}

#[test]
fn a_lattice_of_countless_crossing_bars_is_refused() {
    let lattice = |count: usize| {
        let bar = |i: usize| {
            let at = i as f32 * 0.2;
            let length = count as f32 * 0.2;
            [[at, 0.0, 0.1, length], [0.0, at, length, 0.1]].map(|[x, y, width, depth]| {
                let mesh = shapes::cuboid(f64::from(width), f64::from(depth), 1.0);
                let by = Vec3::new(x, y, 0.0) - mesh.bounds().min.with_z(0.0);
                mesh.transformed(&DAffine3::from_translation(by.as_dvec3())).unwrap()
            })
        };
        let bars: Vec<Mesh> = (0..count).flat_map(bar).collect();
        merge(&bars.iter().collect::<Vec<_>>())
    };
    let cut = |count| slice(&lattice(count), &[0.5], &SliceParams::default(), Monitor::NONE);
    assert_eq!(cut(50).unwrap()[0].iter().map(|a| a.holes().count()).sum::<usize>(), 49 * 49);
    assert_eq!(cut(400), Err(MeshError::TooManyCrossings));
}
