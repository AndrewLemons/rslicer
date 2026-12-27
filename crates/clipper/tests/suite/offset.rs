use crate::common;

use common::{Rng, area, assert_valid, distance, edges, slices, winding};
use rslicer_clipper::{Cap, Clipper, FillRule, Join, Regions, Rings};
use rslicer_primitives::{MAX_COORD, Point, Rect};
use std::f64::consts::PI;

const ROUND: Join = Join::Round { tolerance: 0.0 };
const MITER: Join = Join::Miter { limit: 3.0 };

fn ring(points: &[(i32, i32)]) -> Vec<Point> {
    points.iter().map(|&p| p.into()).collect()
}

fn bounds(out: &Regions) -> (i32, i32, i32, i32) {
    let b = Rect::from_points(out.rings().points().iter().copied());
    (b.min.x, b.min.y, b.max.x, b.max.y)
}

fn square(s: i32) -> Vec<Point> {
    ring(&[(0, 0), (s, 0), (s, s), (0, s)])
}

/// Slack for rounding, chords and merged vertices.
fn slack(d: f64) -> f64 {
    2.0 + 0.008 * d.abs()
}

/// How far a join may reach, as a multiple of the distance.
fn reach(join: Join) -> f64 {
    match join {
        Join::Round { .. } => 1.0,
        Join::Square => 2f64.sqrt(),
        Join::Miter { limit } => limit.max(2f64.sqrt()),
    }
}

fn joins(rng: &mut Rng) -> Join {
    match rng.below(3) {
        0 => ROUND,
        1 => Join::Square,
        _ => Join::Miter { limit: 1.0 + rng.unit() * 4.0 },
    }
}

fn fuzz_offset(seed: u64, cases: i32) {
    let mut rng = Rng(seed);
    let mut clipper = Clipper::new();
    let (mut source, mut out) = (Regions::default(), Regions::default());
    for case in 0..cases {
        let size = [300, 10_000, 1_000_000, 100_000_000][rng.below(4) as usize];
        let count = 1 + rng.below(3);
        let rings = rng.rings(case % 6, size, 16, count);
        clipper.union(FillRule::NonZero, slices(&rings), &mut source);
        let d = size as f64 * 0.2 * rng.unit().powi(2) * if rng.below(2) == 0 { 1.0 } else { -1.0 };
        let join = joins(&mut rng);
        clipper.offset(source.rings().iter(), d, join, &mut out);
        assert_valid(&out);

        let (s, o) = (edges(source.rings().iter()), edges(out.rings().iter()));
        for _ in 0..60 {
            let p = ((rng.unit() * 1.6 - 0.3) * size as f64, (rng.unit() * 1.6 - 0.3) * size as f64);
            // Distance to the part of the plane that grows.
            let from = if (winding(&s, p) != 0) == (d > 0.0) { 0.0 } else { distance(&s, p) };
            let covered = (winding(&o, p) != 0) == (d > 0.0);
            let context =
                || format!("seed {seed} case {case}: {join:?} by {d} at {p:?}, {from} away\n{source:?}");
            if from < d.abs() - slack(d) {
                assert!(covered, "{}", context());
            } else if from > d.abs() * reach(join) + slack(d) {
                assert!(!covered, "{}", context());
            }
        }
    }
}

fn fuzz_stroke(seed: u64, cases: i32) {
    let mut rng = Rng(seed);
    let mut clipper = Clipper::new();
    let mut out = Regions::default();
    for case in 0..cases {
        let size = [300, 10_000, 1_000_000, 100_000_000][rng.below(4) as usize];
        let count = 1 + rng.below(3);
        let paths = rng.rings(case % 6, size, 10, count);
        let r = 1.0 + size as f64 * 0.1 * rng.unit().powi(2);
        let join = joins(&mut rng);
        let cap = [Cap::Butt, Cap::Square, Cap::Round { tolerance: 0.0 }, Cap::Closed][rng.below(4) as usize];
        clipper.stroke(slices(&paths), r, join, cap, &mut out);
        assert_valid(&out);

        let (mut s, o) = (edges(slices(&paths)), edges(out.rings().iter()));
        if cap != Cap::Closed {
            let mut end = 0;
            for path in &paths {
                end += path.len();
                s[end - 1].1 = s[end - 1].0;
            }
        }
        let butts: Vec<_> =
            paths.iter().flat_map(|p| [(p[0], p[0]), (p[p.len() - 1], p[p.len() - 1])]).collect();
        for _ in 0..60 {
            let p = ((rng.unit() * 1.4 - 0.2) * size as f64, (rng.unit() * 1.4 - 0.2) * size as f64);
            let (from, covered) = (distance(&s, p), winding(&o, p) != 0);
            let context = || {
                format!("seed {seed} case {case}: {join:?} {cap:?} by {r} at {p:?}, {from} away\n{paths:?}")
            };
            let near_butt = cap == Cap::Butt && distance(&butts, p) < r + slack(r);
            if from < r - slack(r) && !near_butt {
                assert!(covered, "{}", context());
            } else if from > r * reach(join).max(reach(Join::Square)) + slack(r) {
                assert!(!covered, "{}", context());
            }
        }
    }
}

#[test]
fn random_offsets() {
    fuzz_offset(1, 4000);
}

#[test]
fn random_strokes() {
    fuzz_stroke(1, 4000);
}

#[test]
#[ignore = "takes minutes"]
fn random_offsets_long() {
    (100..120).for_each(|seed| fuzz_offset(seed, 20_000));
}

#[test]
#[ignore = "takes minutes"]
fn random_strokes_long() {
    (100..120).for_each(|seed| fuzz_stroke(seed, 20_000));
}

#[test]
fn square_by_each_join() {
    let mut clipper = Clipper::new();
    let mut out = Regions::default();
    let s = square(10_000);
    clipper.offset([&s[..]], 1000.0, MITER, &mut out);
    assert_eq!((bounds(&out), area(out.rings().iter())), ((-1000, -1000, 11_000, 11_000), 144e6));
    clipper.offset([&s[..]], 1000.0, Join::Square, &mut out);
    assert_eq!(out.region(0).outer().len(), 8);
    let corner = 1000.0 * (2.0 - 2f64.sqrt());
    assert!((area(out.rings().iter()) - (144e6 - 2.0 * corner * corner)).abs() < 3e4);
    clipper.offset([&s[..]], 1000.0, ROUND, &mut out);
    assert!((area(out.rings().iter()) - (140e6 + PI * 1e6)).abs() < 2e4);
    for join in [MITER, Join::Square, ROUND] {
        clipper.offset([&s[..]], -1000.0, join, &mut out);
        assert_eq!((bounds(&out), area(out.rings().iter())), ((1000, 1000, 9000, 9000), 64e6));
        clipper.offset([&s[..]], -5000.0, join, &mut out);
        assert!(out.is_empty());
    }
}

#[test]
fn holes_shrink_and_vanish_when_growing() {
    let mut hole: Vec<_> = square(2000).iter().map(|p| Point::new(p.x + 4000, p.y + 4000)).collect();
    hole.reverse();
    let outer = square(10_000);
    let region = [&outer[..], &hole[..]];
    let mut clipper = Clipper::new();
    let mut out = Regions::default();
    clipper.offset(region, 500.0, MITER, &mut out);
    assert_eq!(area(out.rings().iter()), 121e6 - 1e6);
    clipper.offset(region, 1100.0, MITER, &mut out);
    assert_eq!(out.region(0).holes().len(), 0);
    clipper.offset(region, -1000.0, MITER, &mut out);
    assert_eq!(area(out.rings().iter()), 64e6 - 16e6);
}

#[test]
fn sharp_miters_are_squared_beyond_the_limit() {
    let spike = ring(&[(0, -1000), (20_000, 0), (0, 1000)]);
    let mut clipper = Clipper::new();
    let mut out = Regions::default();
    let mut tip = |limit| {
        clipper.offset([&spike[..]], 100.0, Join::Miter { limit }, &mut out);
        bounds(&out).2
    };
    assert_eq!(tip(3.0), 20_100);
    let full = 20_000.0 + 100.0 / (0.05f64.atan()).sin();
    assert!((tip(30.0) as f64 - full).abs() <= 1.0);
}

#[test]
fn round_tolerance_bounds_the_deviation() {
    let mut clipper = Clipper::new();
    let mut out = Rings::default();
    let mut previous = usize::MAX;
    for tolerance in [1.0, 10.0, 100.0] {
        let join = Join::Round { tolerance };
        clipper.stroke([&[Point::ZERO][..]], 10_000.0, join, Cap::Round { tolerance }, &mut out);
        let e = edges(out.iter());
        assert!(e.len() < previous);
        previous = e.len();
        assert!(distance(&e, (0.0, 0.0)) > 10_000.0 - tolerance * 1.2 - 1.0);
    }
}

#[test]
fn coarse_round_joins_stay_close() {
    let mut clipper = Clipper::new();
    let mut out = Rings::default();
    let (radius, d) = (100_000.0, 40_000.0);
    for sides in [6, 8, 12, 24, 60, 400] {
        let circle: Vec<Point> = (0..sides)
            .map(|i| f64::from(i) / f64::from(sides) * 2.0 * PI)
            .map(|a| Point::from_f64((radius * a.cos(), radius * a.sin()).into()))
            .collect();
        clipper.offset([&circle[..]], d, Join::Round { tolerance: 0.0 }, &mut out);
        let exact = area(out.iter());
        for tolerance in [1_000.0, 5_000.0, 10_000.0] {
            clipper.offset([&circle[..]], d, Join::Round { tolerance }, &mut out);
            let source = edges([&circle[..]]);
            let far =
                out.points().iter().map(|p| distance(&source, (p.x as f64, p.y as f64))).fold(0.0, f64::max);
            assert!(far < d + tolerance / 8.0 + 2.0, "{sides} sides, {tolerance}: reaches {far}");
            let error = area(out.iter()) / exact - 1.0;
            assert!(error < 0.01 && error > -0.06, "{sides} sides, {tolerance}: {error}");
        }
    }
}

#[test]
fn caps() {
    let line = ring(&[(0, 0), (10_000, 0)]);
    let mut clipper = Clipper::new();
    let mut out = Regions::default();
    let mut extent = |cap| {
        clipper.stroke([&line[..]], 100.0, MITER, cap, &mut out);
        (bounds(&out).0, area(out.rings().iter()))
    };
    assert_eq!(extent(Cap::Butt), (0, 2e6));
    assert_eq!(extent(Cap::Square), (-100, 2.04e6));
    let (left, round) = extent(Cap::Round { tolerance: 0.0 });
    assert_eq!(left, -100);
    assert!((round - 2e6 - PI * 1e4).abs() < 300.0);
}

#[test]
fn closed_line_is_a_frame() {
    let mut out = Regions::default();
    let s = square(10_000);
    Clipper::new().stroke([&s[..]], 100.0, MITER, Cap::Closed, &mut out);
    assert_eq!((out.len(), out.region(0).holes().len()), (1, 1));
    assert_eq!(area(out.rings().iter()), 10_200f64.powi(2) - 9_800f64.powi(2));
}

#[test]
fn hostile_input() {
    let mut clipper = Clipper::new();
    let mut out = Regions::default();
    let rings = [vec![], ring(&[(3, 3)]), ring(&[(1, 1), (1, 1), (1, 1)]), ring(&[(0, 0), (9000, 0)])];
    let huge =
        ring(&[(i32::MIN, i32::MIN), (i32::MAX, i32::MIN), (i32::MAX, i32::MAX), (i32::MIN, i32::MAX)]);
    let edge = ring(&[(0, 0), (MAX_COORD, 0), (MAX_COORD, MAX_COORD)]);
    let numbers = [0.0, -0.0, 0.1, 7.0, -7.0, 1e9, -1e9, 1e300, f64::MAX, f64::MIN, f64::NAN, f64::INFINITY];
    // Huge arcs have too many edges to compare them all.
    let check = |out: &Regions| {
        if out.rings().points().len() < 300 {
            assert_valid(out);
        }
    };
    for d in numbers {
        for x in numbers {
            for join in [Join::Square, Join::Miter { limit: x }, Join::Round { tolerance: x }] {
                for source in [&rings[..], std::slice::from_ref(&huge), std::slice::from_ref(&edge)] {
                    clipper.offset(slices(source), d, join, &mut out);
                    check(&out);
                    for cap in [Cap::Butt, Cap::Square, Cap::Round { tolerance: x }, Cap::Closed] {
                        clipper.stroke(slices(source), d, join, cap, &mut out);
                        check(&out);
                    }
                }
            }
        }
    }
}

/// Orca: test_clipper_utils.cpp, "Various Clipper operations - xs/t/11_clipper.t"
#[test]
fn upstream_cases() {
    let outer = ring(&[(200, 100), (200, 200), (100, 200), (100, 100)]);
    let hole = ring(&[(160, 140), (140, 140), (140, 160), (160, 160)]);
    let mut clipper = Clipper::new();
    let (mut grown, mut out) = (Regions::default(), Regions::default());
    clipper.offset([&outer[..], &hole[..]], 5.0, MITER, &mut grown);
    assert_eq!((grown.len(), area(grown.rings().iter())), (1, 110.0 * 110.0 - 100.0));
    clipper.offset(grown.rings().iter(), -2.0, MITER, &mut out);
    assert_eq!((out.len(), area(out.rings().iter())), (1, 106.0 * 106.0 - 14.0 * 14.0));

    let outer = ring(&[(20000000, 20000000), (0, 20000000), (0, 0), (20000000, 0)]);
    let hole = ring(&[(5000000, 15000000), (15000000, 15000000), (15000000, 5000000), (5000000, 5000000)]);
    clipper.offset([&outer[..], &hole[..]], -1.0, MITER, &mut grown);
    clipper.offset(grown.rings().iter(), 1.0, MITER, &mut out);
    assert_eq!((out.len(), area(out.rings().iter())), (1, 3e14));
}
