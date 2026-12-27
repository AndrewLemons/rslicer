//! Input that broke other implementations or earlier versions of this one, and the parts of the interface.

use crate::common;

use common::Input;
use rslicer_primitives::glam::DVec2;
use rslicer_primitives::{MAX_COORD, Point};
use rslicer_voronoi::{Builder, Error, Source};

fn segments(list: &[[i32; 4]]) -> Input {
    let segments = list.iter().map(|&[a, b, c, d]| [Point::new(a, b), Point::new(c, d)]).collect();
    Input { points: Vec::new(), segments }
}

fn check(input: &Input) {
    match input.build() {
        Ok(diagram) => input.check(&diagram),
        Err(e) => assert!(!input.is_valid(), "{e}"),
    }
}

// Orca: tests/libslic3r/test_voronoi.cpp
#[test]
fn orca_cases() {
    let text = include_str!("../data/orca.txt");
    let mut valid = 0;
    for case in text.split("\n= ").skip(1) {
        let mut all = Input { points: Vec::new(), segments: Vec::new() };
        for row in case.lines().skip(1) {
            let mut words = row.split(' ');
            let kind = words.next().unwrap();
            let numbers: Vec<i32> = words.map(|w| w.parse().unwrap()).collect();
            let p: Vec<Point> = numbers.chunks(2).map(|c| Point::new(c[0], c[1])).collect();
            let mut one = Input { points: Vec::new(), segments: Vec::new() };
            match kind {
                "points" => one.points = p,
                "ring" => one.segments = (0..p.len()).map(|i| [p[i], p[(i + 1) % p.len()]]).collect(),
                _ => one.segments = p.chunks(2).map(|c| [c[0], c[1]]).collect(),
            }
            check(&one);
            all.points.extend(one.points);
            all.segments.extend(one.segments);
        }
        check(&all);
        valid += u32::from(all.is_valid());
    }
    assert!(valid >= 12, "only {valid} valid cases");
}

/// Circles of a huge radius that end within 10⁻⁷ units of each other or of a site.
#[test]
fn close_events_happen_in_order() {
    for list in [
        &[[0, 0, 1, 1257], [2, 3770, 2, 5026]][..],
        &[[19999999, -5027, 20000000, -3770], [20000000, -2513, 20000000, -1257]],
        &[[-811325690, 0, 611778193, -1], [990213440, -3, 492907604, 1], [477197349, -1, 85388386, -3]],
        &[[523, 224, 465, 223], [-852, -312, 853, 292], [277, 267, 369, 449]],
    ] {
        let input = segments(list);
        input.check(&input.build().unwrap());
    }
}

/// The arc of the long segment lies on both sides of the others, so their circle turns up twice.
#[test]
fn circle_touches_in_order() {
    let mut input = segments(&[
        [335667696, 651104060, -570457981, 902949179],
        [181383531, 780618425, -50431824, 834075691],
    ]);
    input.points.push(Point::new(164759249, 944829204));
    input.check(&input.build().unwrap());
}

#[test]
fn crossing_segments_are_an_error() {
    for list in [
        &[[-10, 0, 10, 0], [0, -10, 0, 10]][..],
        &[[0, 6, 10, -16], [0, 1, 11, -5]],
        &[[2, -1, -2, 0], [0, 1, 0, 1], [0, 2, 0, 0], [-2, -1, -2, -2], [-2, 1, 2, 1]],
    ] {
        let input = segments(list);
        assert!(!input.is_valid());
        assert_eq!(input.build().unwrap_err(), Error::Unsound);
    }
}

#[test]
fn out_of_range_is_an_error() {
    let p = Point::new(0, MAX_COORD + 1);
    assert_eq!(Builder::new().build([p], []).unwrap_err(), Error::OutOfRange(p));
    assert_eq!(Builder::new().build([], [[Point::ZERO, p]]).unwrap_err(), Error::OutOfRange(p));
}

#[test]
fn tiny_input() {
    let p = Point::new(3, 4);
    for (points, cells) in [(vec![], 0), (vec![p], 1), (vec![p, p], 1), (vec![p, Point::ZERO], 2)] {
        let input = Input { points, segments: Vec::new() };
        let d = input.build().unwrap();
        assert_eq!(d.cell_count(), cells);
        input.check(&d);
    }
    let input = segments(&[[3, 4, 3, 4]]);
    let d = input.build().unwrap();
    assert_eq!(d.cells().map(|c| d.source(c)).collect::<Vec<_>>(), [Source::SegmentStart(0)]);
}

#[test]
fn square_in_square() {
    let input =
        Input::rings(&[&[(0, 0), (100, 0), (100, 100), (0, 100)], &[(30, 30), (30, 70), (70, 70), (70, 30)]]);
    let d = input.build().unwrap();
    input.check(&d);
    // Walls between the squares, met at the corners by the diagonals.
    let at = |x: f64, y: f64| d.vertices().any(|v| d.position(v).distance(DVec2::new(x, y)) < 1e-9);
    assert!(at(15.0, 30.0) && at(15.0, 70.0) && at(50.0, 50.0));

    for cell in d.cells() {
        let Source::Segment(i) = d.source(cell) else { continue };
        let [from, to] = input.segments[i];
        for (from, to) in [(from, to), (to, from)] {
            let (first, last) = d.segment_side(cell, from, to).unwrap();
            assert_eq!(d.position(d.origin(first).unwrap()), to.as_f64());
            assert_eq!(d.position(d.target(last).unwrap()), from.as_f64());
            // All of it is on the left.
            let mut e = first;
            while e != last {
                if let Some(v) = d.target(e) {
                    assert!((to - from).as_f64().perp_dot(d.position(v) - from.as_f64()) >= 0.0);
                }
                e = d.next(e);
            }
        }
    }
}

#[test]
fn many_edges_meet_in_one_vertex() {
    // Twelve integer points on a circle of radius 25.
    let points = [(25, 0), (24, 7), (20, 15), (15, 20), (7, 24), (0, 25)]
        .iter()
        .flat_map(|&(x, y)| [Point::new(x, y), Point::new(-x, -y)])
        .collect();
    let input = Input { points, segments: Vec::new() };
    let d = input.build().unwrap();
    input.check(&d);
    assert_eq!((d.vertex_count(), d.edge_count()), (1, 24));
    assert_eq!(d.vertex_edges(d.vertices().next().unwrap()).count(), 12);
}

#[test]
fn builder_is_reusable_and_deterministic() {
    let list: Vec<[Point; 2]> = (0..200)
        .map(|i| [Point::new(i * 50, (i * i) % 97), Point::new(i * 50 + 30, (i * 31) % 89)])
        .collect();
    let fingerprint = |d: &rslicer_voronoi::Diagram| {
        let edges: Vec<_> = d.edges().map(|e| (d.next(e), d.cell(e), d.origin(e))).collect();
        (edges, d.positions().iter().map(|p| p.to_array().map(f64::to_bits)).collect::<Vec<_>>())
    };
    let mut builder = Builder::new();
    let first = fingerprint(&builder.build([], list.iter().copied()).unwrap());
    assert!(
        builder
            .build([], [[Point::new(0, 0), Point::new(9, 9)], [Point::new(0, 9), Point::new(9, 0)]])
            .is_err()
    );
    assert_eq!(first, fingerprint(&builder.build([], list.iter().copied()).unwrap()));
    // The order of the input changes only the sources.
    assert_eq!(first, fingerprint(&builder.build([], list.iter().rev().copied()).unwrap()));
}
