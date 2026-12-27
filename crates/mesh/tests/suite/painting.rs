//! Ported from the reference's test_triangle_selector.cpp, plus the painting tools.

use crate::common;

use std::sync::Arc;

use common::{assert_near, scaled};
use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::*;

fn area(mesh: &Mesh) -> f64 {
    (0..mesh.triangles().len()).map(|t| 0.5 * mesh.area_vector(t).length()).sum()
}

fn painted_area(painter: &Painter, state: State) -> f64 {
    painter.paint().patches(painter.mesh()).iter().filter(|p| p.state == state).map(|p| area(&p.mesh)).sum()
}

fn painter(mesh: Mesh) -> Painter {
    Painter::new(Arc::new(mesh), &Paint::default())
}

/// Hex text of 4-bit codes in the order in which they are read.
fn hex(digits: &[u32]) -> String {
    digits.iter().rev().map(|&d| char::from_digit(d, 16).unwrap().to_ascii_uppercase()).collect()
}

/// The triangle at which a ray from `eye` through `to` arrives, and where.
fn pick(mesh: &Mesh, eye: DVec3, to: DVec3) -> (u32, DVec3) {
    let tree = rslicer_geometry::TriangleTree::new(mesh.view());
    let hit = tree.cast_ray(mesh.view(), eye, to - eye).unwrap();
    (hit.triangle as u32, eye + (to - eye) * hit.t)
}

#[test]
fn every_state_survives_saving() {
    let mesh = Arc::new(shapes::sphere(5.0, 24));
    let mut painter = Painter::new(mesh.clone(), &Paint::default());
    for state in 1..=MAX_STATE {
        painter.set_triangles([state as u32 - 1], state);
    }
    let paint = painter.paint();
    assert_eq!(paint.states().collect::<Vec<_>>(), (1..=MAX_STATE).collect::<Vec<_>>());
    let restored = Painter::new(mesh, &paint);
    for state in 1..=MAX_STATE {
        assert_eq!(restored.facets().state(state as u32 - 1), state);
    }
    assert_eq!(restored.paint(), paint);
}

#[test]
fn hex_text_matches_the_file_format() {
    for (text, state) in
        [("4", 1), ("8", 2), ("0C", 3), ("5C", 8), ("DC", 16), ("EC", 17), ("0FC", 18), ("EFC", 32)]
    {
        let mut paint = Paint::default();
        paint.set_hex(7, text).unwrap();
        assert_eq!(paint.states().collect::<Vec<_>>(), [state]);
        assert_eq!(paint.hex(7).as_deref(), Some(text));
        let mut same = Paint::default();
        same.set(7, state);
        assert_eq!(same, paint);
        assert_eq!(paint.hex(6), None);
    }
}

#[test]
fn nested_divisions_survive_loading_and_saving() {
    let mesh = Arc::new(shapes::sphere(5.0, 24));
    let nested = hex(&[3, 0b1001, 0b1000, 0b0100, 0b0110, 0b1100, 15, 2, 0, 0b1100, 5, 0b1000, 0b0100]);
    let mut paint = Paint::default();
    paint.set_hex(5, "0C").unwrap();
    paint.set_hex(0, &nested).unwrap();
    let painter = Painter::new(mesh.clone(), &paint);
    let count =
        |state| (0..painter.facets().len() as u32).filter(|&f| painter.facets().state(f) == state).count();
    assert_eq!((count(20), count(3), count(8), count(1), count(2)), (1, 1, 1, 2, 2));
    let saved = painter.paint();
    assert_eq!(saved, paint);
    assert_eq!((saved.hex(0), saved.hex(5)), (Some(nested), Some("0C".into())));
    // The pieces cover the triangles exactly.
    let whole: f64 = [0, 5].iter().map(|&t| 0.5 * mesh.area_vector(t).length()).sum();
    let unpainted = (0..painter.facets().len() as u32)
        .filter(|&f| painter.facets().source(f) == 0 && painter.facets().state(f) == 0)
        .map(|f| {
            let [a, b, c] = painter.facets().corners(f).map(Vec3::as_dvec3);
            0.5 * (b - a).cross(c - a).length()
        })
        .sum::<f64>();
    let painted: f64 = paint.patches(&mesh).iter().map(|p| area(&p.mesh)).sum();
    assert_near(painted + unpainted, whole, 1e-6);
}

#[test]
fn damaged_text_spoils_only_its_triangle() {
    let mut paint = Paint::default();
    paint.set(0, 2);
    let intact = paint.clone();
    let deep = [&[3][..], &[15; 16]].concat();
    for digits in [&[3, 8, 8][..], &[12], &[12, 15], &[12, 15, 15], &deep, &[0b1101, 8, 8], &[3; 200], &[]] {
        assert_eq!(paint.set_hex(1, &hex(digits)), Err(BadPaint), "{digits:?}");
        assert_eq!(paint, intact);
    }
    assert_eq!(paint.set_hex(1, "8Z"), Err(BadPaint));
    // Unpainted trees are not kept.
    paint.set_hex(1, "0").unwrap();
    paint.set_hex(2, "00003").unwrap();
    assert_eq!(paint, intact);
}

#[test]
fn states_can_be_changed() {
    let mut paint = Paint::default();
    paint.set(1, 2);
    paint.set(2, 17);
    paint.set(3, 5);
    let shifted = paint.map(|s| if s > 4 { s + 1 } else { s });
    assert_eq!(shifted.states().collect::<Vec<_>>(), [2, 6, 18]);
    assert_eq!(shifted.map(|s| if s > 4 { s - 1 } else { s }), paint);
    assert_eq!(paint.map(|s| if s == 5 { 0 } else { s }).triangles().collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn round_brushes_paint_round_spots() {
    let circle = std::f64::consts::PI * 9.0;
    let top = DVec3::new(10.0, 10.0, 20.0);
    for (brush, expected) in [
        (Brush::Disc { from: top, to: top, eye: top + DVec3::Z * 50.0, radius: 3.0 }, circle),
        (Brush::Ball { from: top, to: top, radius: 3.0 }, circle),
        (
            Brush::Disc { from: top, to: top + DVec3::X * 4.0, eye: top + DVec3::Z * 50.0, radius: 3.0 },
            circle + 24.0,
        ),
        (Brush::Ball { from: top, to: top + DVec3::X * 4.0, radius: 3.0 }, circle + 24.0),
    ] {
        let mut painter = painter(shapes::cuboid(20.0, 20.0, 20.0));
        let (start, _) = pick(painter.mesh(), top + DVec3::new(0.1, 0.0, 5.0), top + DVec3::X * 0.1);
        let stroke = Stroke::new(brush, DAffine3::IDENTITY);
        painter.stroke(start, &stroke, 3);
        assert_near(painted_area(&painter, 3), expected, 0.6);
        // Painting it again changes nothing, and unpainting leaves nothing.
        let paint = painter.paint();
        painter.stroke(start, &stroke, 3);
        assert_eq!(painter.paint(), paint);
        painter.stroke(start, &stroke, 0);
        assert!(painter.paint().is_empty(), "{:?}", painter.paint());
        // Without dividing, both triangles of the face are painted.
        painter.stroke(start, &Stroke { divide: false, ..stroke }, 3);
        assert_near(painted_area(&painter, 3), 400.0, 1e-3);
    }
}

#[test]
fn brushes_follow_the_transformation() {
    // A cube of 20 made from one of 1, evenly or by stretching.
    for (size, scale) in [(1.0, DVec3::splat(20.0)), (10.0, DVec3::new(1.0, 2.0, 2.0))] {
        let to_world = DAffine3::from_scale(scale);
        let mut painter = painter(shapes::cuboid(size, size, size));
        let top = DVec3::new(0.5, 0.5, 1.0) * size;
        let (start, _) = pick(painter.mesh(), top + DVec3::new(0.01, 0.0, 1.0), top + DVec3::X * 0.01);
        painter.stroke(start, &Stroke::new(Brush::Ball { from: top, to: top, radius: 3.0 }, to_world), 1);
        let patch = &painter.paint().patches(painter.mesh())[0];
        assert_near(area(&patch.mesh.transformed(&to_world).unwrap()), std::f64::consts::PI * 9.0, 0.6);
    }
}

#[test]
fn height_ranges_bands_and_overhangs() {
    let mut band = painter(shapes::cylinder(5.0, 20.0, 64));
    let side = area(band.mesh()) - 2.0 * area(&shapes::disc(5.0, 64));
    band.stroke(0, &Stroke::new(Brush::Heights { bottom: 5.0, top: 10.0 }, DAffine3::IDENTITY), 2);
    assert_near(painted_area(&band, 2), side / 4.0, 0.02 * side);

    let ball = shapes::sphere(10.0, 200);
    let mut under = painter(ball);
    let brush = Brush::Ball { from: DVec3::NEG_Z * 10.0, to: DVec3::NEG_Z * 10.0, radius: 50.0 };
    let (start, _) = pick(under.mesh(), DVec3::new(0.1, 0.2, -20.0), DVec3::ZERO);
    let stroke = Stroke { overhangs: Some(45f64.to_radians()), ..Stroke::new(brush, DAffine3::IDENTITY) };
    under.stroke(start, &stroke, 1);
    let cap = std::f64::consts::TAU * 100.0 * (1.0 - 45f64.to_radians().cos());
    assert_near(painted_area(&under, 1), cap, 0.1 * cap);
}

#[test]
fn clipped_and_hidden_surfaces_stay_clean() {
    let mut painter = painter(shapes::cuboid(20.0, 20.0, 20.0));
    let top = DVec3::new(10.0, 10.0, 20.0);
    let (start, _) = pick(painter.mesh(), top + DVec3::new(0.1, 0.0, 5.0), top + DVec3::X * 0.1);
    let brush = Brush::Disc { from: top, to: top, eye: top + DVec3::Z * 50.0, radius: 3.0 };
    let clip = Some(Plane { normal: DVec3::X, offset: 10.0 });
    painter.stroke(start, &Stroke { clip, ..Stroke::new(brush, DAffine3::IDENTITY) }, 1);
    assert_near(painted_area(&painter, 1), std::f64::consts::PI * 4.5, 0.6);
    assert!(painter.paint().patches(painter.mesh())[0].mesh.bounds().max.x <= 10.0);
    // A disc as wide as the cube reaches the top only.
    painter.clear();
    let brush = Brush::Disc { from: top, to: top, eye: top + DVec3::Z * 50.0, radius: 30.0 };
    painter.stroke(start, &Stroke::new(brush, DAffine3::IDENTITY), 1);
    assert_near(painted_area(&painter, 1), 400.0, 1e-3);
}

#[test]
fn fills_stop_at_edges_and_paint() {
    let mut painter = painter(shapes::cuboid(20.0, 20.0, 20.0));
    let top = DVec3::new(10.0, 10.0, 20.0);
    let spot = Brush::Ball { from: top, to: top, radius: 3.0 };
    let (start, _) = pick(painter.mesh(), top + DVec3::new(0.1, 0.0, 5.0), top + DVec3::X * 0.1);
    painter.stroke(start, &Stroke::new(spot, DAffine3::IDENTITY), 1);
    let spot_area = painted_area(&painter, 1);

    let corner = DVec3::new(1.0, 2.0, 20.0);
    let (triangle, at) = pick(painter.mesh(), corner + DVec3::Z, corner);
    let facets = painter.facets();
    let around = facets.fill(facets.at(triangle, at), Fill::SamePaint { max_angle: Some(0.5) }, None);
    let outline: f64 = facets.outline(&around).iter().map(|[a, b]| a.distance(*b) as f64).sum();
    // The sides of the top and the crooked rim of the spot.
    assert!(outline > 80.0 + 18.0 && outline < 80.0 + 30.0, "{outline}");
    painter.apply(&around, 2);
    assert_near(painted_area(&painter, 2), 400.0 - spot_area, 1e-3);
    assert_near(painted_area(&painter, 1), spot_area, 1e-9);

    let facets = painter.facets();
    let inside = facets.at(start, DVec3::new(10.1, 10.0, 20.0));
    assert_eq!(facets.state(inside), 1);
    assert_eq!(facets.fill(inside, Fill::Facet, None).facets(), [inside]);
    let spot = facets.fill(inside, Fill::SamePaint { max_angle: None }, None);
    let all = facets.fill(inside, Fill::Smooth { max_angle: 0.5 }, None);
    painter.apply(&spot, 2);
    assert_near(painted_area(&painter, 2), 400.0, 1e-3);
    // Now nothing is divided any more.
    assert_eq!(painter.facets().len(), 12);
    assert_eq!(all.facets().len(), spot.facets().len() + around.facets().len());

    // With no limit to the angle, the unpainted rest of the cube is one area.
    let facets = painter.facets();
    let bottom = (0..12).find(|&f| facets.state(f) == 0).unwrap();
    let rest = facets.fill(bottom, Fill::SamePaint { max_angle: None }, None);
    assert_eq!(rest.facets().len(), 10);
}

#[test]
fn joined_patches_fit_together() {
    let mut painter = painter(shapes::sphere(10.0, 30));
    for (i, state) in [(0, 1), (1, 2), (2, 3)] {
        let at = DVec3::from_array([[0.0, 1.0, 10.0], [10.0, 1.0, 0.5], [3.0, 2.0, 9.0]][i]);
        let (start, at) = pick(painter.mesh(), at * 2.0, at);
        painter.stroke(
            start,
            &Stroke::new(Brush::Ball { from: at, to: at, radius: 2.0 }, DAffine3::IDENTITY),
            state,
        );
    }
    let patches: Vec<Patch> = (0..=3).map(|state| painter.facets().joined_patch(state)).collect();
    let mut builder = MeshBuilder::new();
    for patch in &patches {
        assert_eq!(patch.sources.len(), patch.mesh.triangles().len());
        (0..patch.mesh.triangles().len()).for_each(|t| builder.triangle(patch.mesh.corners(t)));
    }
    let whole = builder.build().unwrap();
    assert!(Topology::new(&whole).is_manifold());
    assert_near(whole.volume(), painter.mesh().volume(), 1e-3);
    for patch in &patches[1..] {
        assert_near(area(&patch.mesh), painted_area(&painter, patch.state), 1e-3);
    }
}

#[test]
fn paint_moves_to_changed_meshes() {
    let mesh = shapes::cuboid(20.0, 20.0, 20.0);
    let mut old = painter(mesh.clone());
    let top = DVec3::new(10.0, 10.0, 20.0);
    let (start, _) = pick(&mesh, top + DVec3::new(0.1, 0.0, 5.0), top + DVec3::X * 0.1);
    old.stroke(start, &Stroke::new(Brush::Ball { from: top, to: top, radius: 3.0 }, DAffine3::IDENTITY), 4);
    let before = painted_area(&old, 4);
    // Cut along x = 11, the spot falls into two parts.
    let parts = cut(&mesh, Plane { normal: DVec3::X, offset: 11.0 });
    let mut total = 0.0;
    for part in [parts.upper.mesh, parts.lower.mesh] {
        let mut new = painter(part);
        old.paint().transfer(&mesh, &mut new);
        let after = painted_area(&new, 4);
        assert!(after > 5.0);
        total += after;
    }
    assert_near(total, before, 0.05 * before);
}

#[test]
fn tiny_and_scaled_meshes_do_not_divide_forever() {
    let mesh = scaled(&shapes::cuboid(1.0, 1.0, 1.0), 1e-3);
    let mut painter = painter(mesh);
    let at = DVec3::new(5e-4, 5e-4, 1e-3);
    let to_world = DAffine3::from_scale(DVec3::splat(1e6));
    painter.stroke(0, &Stroke::new(Brush::Ball { from: at, to: at, radius: 1.0 }, to_world), 1);
    painter.stroke(0, &Stroke::new(Brush::Ball { from: at, to: at, radius: 0.0 }, DAffine3::IDENTITY), 1);
}

#[test]
fn colors_can_be_sliced() {
    let mut painter = painter(shapes::cylinder(5.0, 20.0, 64));
    let band = Brush::Heights { bottom: 5.0, top: 10.0 };
    painter.stroke(0, &Stroke::new(band, DAffine3::IDENTITY), 2);
    let paint = painter.paint();
    let patch = &paint.patches(painter.mesh())[0];
    let length = |mesh: &Mesh| {
        let zs = [2.0, 7.0, 12.0];
        slice_segments(mesh, &zs, &DAffine3::IDENTITY, Monitor::NONE, |_, segments| {
            segments.iter().map(|s| s.a.to_mm().distance(s.b.to_mm())).sum::<f64>()
        })
        .unwrap()
    };
    let (whole, painted) = (length(painter.mesh()), length(&patch.mesh));
    assert_eq!((painted[0], painted[2]), (0.0, 0.0));
    assert_near(painted[1], whole[1], 1e-3);
}

/// The painted pieces of the blocks whose stamps are new, kept as a viewport does.
#[derive(Default)]
struct Shown {
    stamps: Vec<u64>,
    blocks: Vec<Vec<([Vec3; 3], State)>>,
}

impl Shown {
    /// Returns how many blocks changed.
    fn update(&mut self, painter: &Painter) -> usize {
        self.stamps.resize(painter.stamps().len(), 0);
        self.blocks.resize(painter.stamps().len(), Vec::new());
        let mut changed = 0;
        for i in (0..self.stamps.len()).filter(|&i| self.stamps[i] != painter.stamps()[i]) {
            self.blocks[i].clear();
            painter.visit_block(i, |corners, state| self.blocks[i].push((corners, state)));
            changed += 1;
        }
        self.stamps.copy_from_slice(painter.stamps());
        changed
    }

    fn assert_complete(&self, painter: &Painter) {
        let facets = painter.facets();
        let all = (0..facets.len() as u32).filter(|&f| facets.state(f) != 0);
        let all: Vec<_> = all.map(|f| (facets.corners(f), facets.state(f))).collect();
        assert_eq!(self.blocks.concat(), all);
    }
}

#[test]
fn strokes_change_only_the_blocks_they_touch() {
    let mesh = shapes::sphere(20.0, 400);
    let blocks = mesh.triangles().len().div_ceil(Painter::BLOCK);
    assert!(blocks >= 8);
    let mut painter = painter(mesh);
    let mut shown = Shown::default();
    assert_eq!(shown.update(&painter), blocks);
    assert_eq!(shown.update(&painter), 0);

    let mut undo = Vec::new();
    for (i, to) in [DVec3::Z, DVec3::new(0.05, 0.0, 1.0), DVec3::new(0.0, 0.1, 1.0)].into_iter().enumerate() {
        undo.push(painter.paint());
        let eye = to.normalize() * 100.0;
        let (triangle, at) = pick(painter.mesh(), eye, DVec3::ZERO);
        let brush = Brush::Disc { from: at, to: at, eye, radius: 1.5 };
        painter.stroke(triangle, &Stroke::new(brush, DAffine3::IDENTITY), i as State % 2 + 1);
        let changed = shown.update(&painter);
        assert!((1..blocks / 2).contains(&changed), "{changed} of {blocks}");
        shown.assert_complete(&painter);
    }
    // Taking a step back is as cheap.
    for paint in undo.iter().rev() {
        painter.set(paint);
        assert!((1..blocks / 2).contains(&shown.update(&painter)));
        shown.assert_complete(&painter);
        assert_eq!(painter.paint(), *paint);
    }
    painter.set(&undo[0]);
    assert_eq!(shown.update(&painter), 0);
    painter.set_triangles([5], 3);
    assert_eq!(shown.update(&painter), 1);
    painter.set_triangles([5], 3);
    assert_eq!(shown.update(&painter), 0);
    // Another painter of the same mesh is not mistaken for this one.
    let other = Painter::new(painter.mesh().clone(), &painter.paint());
    assert_eq!(shown.update(&other), blocks);
}

#[test]
fn areas_without_facets_are_the_same() {
    let mut painter = painter(shapes::cylinder(10.0, 10.0, 24));
    let eye = DVec3::new(100.0, 3.0, 20.0);
    let (triangle, at) = pick(painter.mesh(), eye, DVec3::new(0.0, 0.0, 5.0));
    painter.stroke(
        triangle,
        &Stroke::new(Brush::Disc { from: at, to: at, eye, radius: 2.0 }, DAffine3::IDENTITY),
        1,
    );
    let clip = Plane::through(DVec3::new(0.0, 4.0, 0.0), DVec3::Y);
    for (max_angle, clip) in [(0.1, None), (0.5, None), (0.5, Some(clip)), (2.0, None)] {
        let facets = painter.facets();
        let expected = facets.fill(facets.at(triangle, at), Fill::Smooth { max_angle }, clip);
        let mut expected: Vec<u32> = expected.facets().iter().map(|&f| facets.source(f)).collect();
        expected.dedup();
        assert_eq!(painter.smooth_area(triangle, max_angle, clip), expected);
    }
    for near in [at, at + DVec3::Z, at + DVec3::new(0.0, 0.7, -0.4), at - DVec3::Z * 3.0] {
        let facets = painter.facets();
        let facet = facets.at(triangle, near);
        let (piece, corners) = painter.piece_at(triangle, near);
        assert_eq!((piece, corners), (facet - facets.of_triangle(triangle).start, facets.corners(facet)));
        let chosen = facets.fill(facet, Fill::Facet, None);
        let mut other = Painter::new(painter.mesh().clone(), &painter.paint());
        other.facets();
        other.apply(&chosen, 2);
        painter.set_piece(triangle, piece, 2);
        assert_eq!(painter.paint(), other.paint());
    }
}
