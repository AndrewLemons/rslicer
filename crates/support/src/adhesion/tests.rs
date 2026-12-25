//! Orca: tests/fff_print/test_skirt_brim.cpp

use std::sync::{Arc, Mutex};

use rslicer_geometry::{AreaOps, MultiPolygon, Point, Ring, UNITS_PER_MM, Vector, glam::DVec2};
use rslicer_print::{CancelToken, FilamentId, LayerId, Listener, Role, SupportLayer, Toolpaths, Warning};

use super::auto_width::bodies;
use super::*;
use crate::tests::{Model, job, rect};

const SKIRT: [(&str, &str); 4] = [
    ("skirt_loops", "1"),
    ("skirt_height", "1"),
    ("skirt_distance", "3"),
    ("initial_layer_line_width", "0.5"),
];
const BRIM: [(&str, &str); 4] = [
    ("skirt_loops", "0"),
    ("initial_layer_line_width", "0.5"),
    ("brim_type", "outer_only"),
    ("brim_width", "5"),
];

fn cube(size: f64) -> impl Fn(f64) -> MultiPolygon {
    move |_| rect(0.0, 0.0, size, size)
}

fn model(shape: impl Fn(f64) -> MultiPolygon, common: &[(&str, &str)], own: &[(&str, &str)]) -> Model {
    Model::new(10.0, shape, &[common, own].concat())
}

fn placed<'a>(model: &'a Model, copies: &'a [Vector]) -> PlacedObject<'a> {
    PlacedObject {
        context: &model.object,
        islands: &model.islands,
        outlines: &model.outlines,
        support: &[],
        copies,
        ears: &[],
        has_parts: false,
    }
}

fn run(objects: &[PlacedObject<'_>]) -> Result<Adhesion, SliceError> {
    let tower = MultiPolygon::new();
    let print = &objects[0].context.print;
    adhesion(&job(), &Plate { print, objects, tower: &tower, filaments: &[FilamentId(0)] })
}

fn at(x: f64) -> Vector {
    Vector::from_mm(DVec2::new(x, 50.0))
}

fn brim_loops(model: &Model) -> usize {
    run(&[placed(model, &[at(50.0)])]).unwrap().brims.iter().map(|b| b.loops.chain_count()).sum()
}

#[test]
fn skirts_have_the_configured_loops() {
    let model = model(cube(20.0), &SKIRT, &[("skirt_loops", "2"), ("skirt_distance", "1")]);
    let skirts = run(&[placed(&model, &[at(50.0)])]).unwrap().skirts;
    assert_eq!(skirts.len(), 1);
    assert_eq!(skirts[0].loops.chain_count(), 2);
    // The inner edge of the innermost line is at the distance, and the outermost comes first.
    let spacing = 0.5 - 0.2 * (1.0 - std::f64::consts::FRAC_PI_4);
    let reach = |i: usize| {
        let points = skirts[0].loops.chain_at(i).points();
        Ring::new(points).bounds().size().x as f64 / UNITS_PER_MM - 4.0
    };
    assert!((reach(1) - (18.0 + spacing)).abs() < 0.01);
    assert!((reach(0) - (18.0 + 3.0 * spacing)).abs() < 0.01);
}

#[test]
fn skirts_need_a_height_or_a_shield() {
    for (height, shield, expected) in [("0", "disabled", 0), ("0", "enabled", 1), ("3", "disabled", 1)] {
        let model = model(cube(20.0), &SKIRT, &[("skirt_height", height), ("draft_shield", shield)]);
        assert_eq!(run(&[placed(&model, &[at(50.0)])]).unwrap().skirts.len(), expected);
    }
}

#[test]
fn skirts_are_as_long_as_priming_needs() {
    let model = model(cube(20.0), &SKIRT, &[("min_skirt_length", "50")]);
    let skirt = &run(&[placed(&model, &[at(50.0)])]).unwrap().skirts[0];
    let filament = skirt.loops.volume() / (std::f64::consts::PI * 1.75 * 1.75 / 4.0);
    assert!((50.0..60.0).contains(&filament), "{filament}");
}

#[derive(Default)]
struct Heard(Mutex<Vec<Warning>>);

impl Listener for Heard {
    fn warning(&self, warning: Warning) {
        self.0.lock().unwrap().push(warning);
    }
}

/// A bed of 200 mm, whose left edge is at 0.
#[test]
fn skirts_stay_on_the_bed() {
    let bed = ("printable_area", "0x0,200x0,200x200,0x200");
    let run_at = |x: f64, own: &[(&str, &str)]| {
        let heard = Arc::new(Heard::default());
        let job = Job::new(CancelToken::default(), heard.clone());
        let model = model(cube(20.0), &[&SKIRT[..], &[bed]].concat(), own);
        let (tower, copies) = (MultiPolygon::new(), [at(x)]);
        let objects = [placed(&model, &copies)];
        let print = &model.object.print;
        let plate = Plate { print, objects: &objects, tower: &tower, filaments: &[FilamentId(0)] };
        let skirts = adhesion(&job, &plate).unwrap().skirts;
        let lines = skirts.iter().flat_map(|s| (0..s.loops.chain_count()).map(|i| s.loops.chain_at(i)));
        let points = lines.flat_map(|chain| chain.points().to_vec()).collect::<Vec<_>>();
        let on_bed =
            |p: &Point| p.to_mm().cmpge(DVec2::ZERO).all() && p.to_mm().cmple(DVec2::splat(200.0)).all();
        assert!(points.iter().all(on_bed), "{x} {own:?}");
        (skirts.iter().map(|s| s.loops.chain_count()).sum::<usize>(), heard.0.lock().unwrap().clone())
    };
    let cut = |is_gone| vec![Warning::SkirtCut { is_gone }];
    assert_eq!(run_at(50.0, &[]), (1, vec![]));
    // There is room for it between the object and the edge, but not at the distance.
    assert_eq!(run_at(2.0, &[]), (1, vec![]));
    assert_eq!(run_at(50.0, &[("skirt_distance", "60")]), (1, vec![]));
    assert_eq!(run_at(0.1, &[]), (0, cut(true)));
    let (loops, warnings) = run_at(50.0, &[("skirt_loops", "400")]);
    assert!((50..400).contains(&loops), "{loops}");
    assert_eq!(warnings, cut(false));
    let (loops, _) = run_at(50.0, &[("min_skirt_length", "50000")]);
    assert!((50..400).contains(&loops), "{loops}");
}

#[test]
fn single_skirts_merge_when_close() {
    for (gap, expected) in [(5.0, 1), (60.0, 2)] {
        let model = model(cube(20.0), &SKIRT, &[("skirt_type", "perobject")]);
        let copies = [at(20.0), at(40.0 + gap)];
        let skirts = run(&[placed(&model, &copies)]).unwrap().skirts;
        assert_eq!(skirts.len(), expected);
        assert_eq!(skirts.iter().map(|s| s.copies.len()).sum::<usize>(), 2);
    }
}

#[test]
fn single_skirts_must_fit_between_objects_printed_in_turn() {
    let options = [("skirt_type", "perobject"), ("print_sequence", "by object")];
    let model = model(cube(20.0), &SKIRT, &options);
    assert!(run(&[placed(&model, &[at(20.0), at(45.0)])]).is_err());
    assert!(run(&[placed(&model, &[at(20.0), at(100.0)])]).is_ok());
}

#[test]
fn skirts_go_around_support_and_tower() {
    let model = model(cube(20.0), &SKIRT, &[]);
    let mut toolpaths = Toolpaths::default();
    let style = line(
        &Plate {
            print: &model.object.print,
            objects: &[placed(&model, &[])],
            tower: &MultiPolygon::new(),
            filaments: &[],
        },
        Role::Skirt,
    )
    .unwrap()
    .style;
    let points = [Point::ZERO, Point::from_mm(DVec2::new(40.0, 0.0))];
    toolpaths
        .group(rslicer_print::GroupInfo::without_island(
            rslicer_print::RegionId(0),
            rslicer_print::Order::Any,
        ))
        .line(&style, &points);
    let support = [SupportLayer { print_z: 0.2, height: 0.2, toolpaths, ..SupportLayer::default() }];
    let copies = [at(50.0)];
    let objects = [PlacedObject { support: &support, ..placed(&model, &copies) }];
    let tower = rect(150.0, 50.0, 160.0, 60.0);
    let plate = Plate { print: &model.object.print, objects: &objects, tower: &tower, filaments: &[] };
    let bounds = adhesion(&job(), &plate).unwrap().skirts[0].loops.bounds();
    assert!(bounds.contains_rect(tower.bounds()) && bounds.contains(points[1] + copies[0]));
}

#[test]
fn brims_have_the_configured_loops() {
    for (width, line, expected) in [("6", "1", 6), ("6", "0.5", 12), ("1", "0.5", 2)] {
        let model = model(cube(20.0), &BRIM, &[("brim_width", width), ("initial_layer_line_width", line)]);
        assert_eq!(brim_loops(&model), expected, "{width} mm of {line} mm lines");
    }
}

#[test]
fn touching_brims_can_be_combined() {
    for (gap, combine, expected) in [(5.0, "1", 1), (5.0, "0", 2), (60.0, "1", 2)] {
        let model = model(cube(20.0), &BRIM, &[("combine_brims", combine)]);
        let copies = [at(20.0), at(40.0 + gap)];
        let brims = run(&[placed(&model, &copies)]).unwrap().brims;
        assert_eq!(brims.len(), expected, "gap {gap}");
        assert_eq!(brims.iter().map(|b| b.copies.len()).sum::<usize>(), 2);
        // Nothing is printed twice.
        let lines = |b: &Brim| {
            let paths: Vec<Vec<Point>> = b.loops.paths().map(|p| p.points().to_vec()).collect();
            let paths = paths.iter().map(|p| rslicer_geometry::Path::new(p));
            rslicer_geometry::stroke(
                paths,
                0.2 * UNITS_PER_MM,
                rslicer_geometry::ROUND,
                rslicer_geometry::Cap::Butt,
            )
        };
        if let [a, b] = &brims[..] {
            assert!(lines(a).intersection(&lines(b)).area() < 1e8);
        }
    }
}

#[test]
fn ears_are_in_sharp_corners_only() {
    for (angle, has_ears) in [("91", true), ("90", false), ("89", false)] {
        let options = [("brim_type", "brim_ears"), ("brim_width", "3"), ("brim_ears_max_angle", angle)];
        assert_eq!(brim_loops(&model(cube(20.0), &BRIM, &options)) > 0, has_ears, "{angle}");
    }
}

/// A square with a hole that has a corner of the object pointing into it.
fn notched(_: f64) -> MultiPolygon {
    rect(0.0, 0.0, 40.0, 40.0).difference(&rect(5.0, 5.0, 35.0, 35.0).difference(&rect(5.0, 5.0, 20.0, 20.0)))
}

/// Whether lines of the brim start in the bounds, relative to the object.
fn has_brim_in(adhesion: &Adhesion, area: &MultiPolygon, copy: Vector) -> bool {
    let points = adhesion.brims.iter().flat_map(|b| b.loops.points());
    points.into_iter().any(|p| area.contains(*p - copy))
}

#[test]
fn ears_can_stay_out_of_holes() {
    let hole = rect(5.0, 5.0, 35.0, 35.0);
    for outer_only in ["0", "1"] {
        let options = [("brim_type", "brim_ears"), ("brim_width", "4"), ("brim_ears_outer_only", outer_only)];
        let model = model(notched, &BRIM, &options);
        let adhesion = run(&[placed(&model, &[at(50.0)])]).unwrap();
        assert!(!adhesion.brims.is_empty());
        assert_eq!(has_brim_in(&adhesion, &hole, at(50.0)), outer_only == "0");
    }
}

#[test]
fn painted_ears_have_their_own_size() {
    let options = [("brim_type", "painted"), ("brim_width", "15"), ("brim_ears_outer_only", "1")];
    let model = model(notched, &BRIM, &options);
    let ears = [
        Ear { center: Point::ZERO, radius: 10.0 },
        Ear { center: Point::from_mm(DVec2::new(20.0, 20.0)), radius: 3.0 },
    ];
    let copies = [at(50.0)];
    let adhesion = run(&[PlacedObject { ears: &ears, ..placed(&model, &copies) }]).unwrap();
    let points = adhesion.brims.iter().flat_map(|b| b.loops.points());
    let radius = points.map(|p| (*p - copies[0]).as_f64().length() / UNITS_PER_MM).fold(0.0, f64::max);
    assert!((9.5..10.0).contains(&radius), "{radius}");
    assert!(!has_brim_in(&adhesion, &rect(5.0, 5.0, 35.0, 35.0), copies[0]));
}

#[test]
fn inner_brims_stay_inside_and_outer_ones_outside() {
    let frame = |_: f64| rect(0.0, 0.0, 40.0, 40.0).difference(&rect(10.0, 10.0, 30.0, 30.0));
    let (hole, whole) = (rect(10.0, 10.0, 30.0, 30.0), rect(-9.0, -9.0, 49.0, 49.0));
    for (kind, inner, outer) in
        [("outer_only", false, true), ("inner_only", true, false), ("outer_and_inner", true, true)]
    {
        let model = model(frame, &BRIM, &[("brim_type", kind)]);
        let adhesion = run(&[placed(&model, &[at(50.0)])]).unwrap();
        assert_eq!(has_brim_in(&adhesion, &hole, at(50.0)), inner, "{kind}");
        let around = whole.difference(&rect(0.0, 0.0, 40.0, 40.0));
        assert_eq!(has_brim_in(&adhesion, &around, at(50.0)), outer, "{kind}");
    }
}

#[test]
fn brims_keep_off_the_edge_of_the_bed_and_rafts() {
    let model_ = model(cube(20.0), &BRIM, &[]);
    let adhesion = run(&[placed(&model_, &[Vector::from_mm(DVec2::new(1.0, 1.0))])]).unwrap();
    let bounds = adhesion.brims[0].loops.bounds();
    assert!(bounds.min.x >= 0 && bounds.min.y >= 0, "{bounds:?}");
    let on_raft = model(cube(20.0), &BRIM, &[("raft_layers", "2")]);
    assert!(run(&[placed(&on_raft, &[at(50.0)])]).unwrap().brims.is_empty());
}

/// Wider than what there is around the bed.
#[test]
fn wide_brims_stay_on_the_bed() {
    let bed = ("printable_area", "0x0,200x0,200x200,0x200");
    let model = model(cube(20.0), &BRIM, &[bed, ("brim_width", "90")]);
    let brims = run(&[placed(&model, &[at(10.0)])]).unwrap().brims;
    let bounds = brims.iter().map(|b| b.loops.bounds()).reduce(|a, b| a.union(b)).unwrap();
    assert!(bounds.min.to_mm().x > 0.0, "{:?}", bounds.min.to_mm());
    assert!(bounds.max.to_mm().x > 100.0);
}

#[test]
fn slender_things_get_a_brim_by_themselves() {
    let auto = [("brim_type", "auto_brim"), ("filament_type", "PLA")];
    let of = |size: f64| brim_loops(&Model::new(60.0, cube(size), &[&BRIM[..], &auto].concat()));
    assert!(of(5.0) > 0);
    assert_eq!(of(40.0), 0);
}

#[test]
fn bodies_are_what_stands_apart() {
    // Two posts under a bridge, and a low one.
    let shape = |z: f64| {
        let post = |x: f64| rect(x, 0.0, x + 5.0, 5.0);
        let high = if z < 8.0 { post(0.0).union(&post(20.0)) } else { rect(0.0, 0.0, 25.0, 5.0) };
        if z < 3.0 { high.union(&post(40.0)) } else { high }
    };
    let model = model(shape, &BRIM, &[]);
    let mut all = bodies(&PlacedObject { has_parts: true, ..placed(&model, &[]) });
    all.sort_by(|a, b| a.height.total_cmp(&b.height));
    let sizes: Vec<_> = all.iter().map(|b| (b.islands.len(), (b.height * 10.0).round())).collect();
    assert_eq!(sizes, [(1, 30.0), (2, 100.0)]);
    assert_eq!(model.islands[LayerId::FIRST].areas().len(), 3);
}
