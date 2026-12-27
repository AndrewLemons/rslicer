use crate::common;

use common::{Rng, area, assert_valid, distance, edges, filled, slices, winding};
use rslicer_clipper::{BooleanOp, Clipper, FillRule, Regions, Rings};
use rslicer_primitives::{MAX_COORD, Point, Rect};

const OPS: [BooleanOp; 4] =
    [BooleanOp::Union, BooleanOp::Intersection, BooleanOp::Difference, BooleanOp::Xor];
const FILLS: [FillRule; 4] = [FillRule::EvenOdd, FillRule::NonZero, FillRule::Positive, FillRule::Negative];

fn ring(points: &[(i32, i32)]) -> Vec<Point> {
    points.iter().map(|&p| p.into()).collect()
}

fn square(x: i32, y: i32, s: i32) -> Vec<Point> {
    ring(&[(x, y), (x + s, y), (x + s, y + s), (x, y + s)])
}

fn combines(op: BooleanOp, s: bool, c: bool) -> bool {
    match op {
        BooleanOp::Union => s || c,
        BooleanOp::Intersection => s && c,
        BooleanOp::Difference => s && !c,
        BooleanOp::Xor => s != c,
    }
}

/// Random inputs of every degenerate style: the result is valid and covers what the fill rule says it should.
fn fuzz(seed: u64, cases: i32) {
    let mut rng = Rng(seed);
    let mut clipper = Clipper::new();
    let (mut out, mut flat, mut again) = (Regions::default(), Rings::default(), Regions::default());
    for case in 0..cases {
        let style = case % 5;
        let size = [30, 1000, 100_000, 5_000_000, MAX_COORD][rng.below(5) as usize];
        let points = if rng.below(10) == 0 { 60 } else { 12 };
        let counts = (1 + rng.below(4), rng.below(4));
        let subject = rng.rings(style, size, points, counts.0);
        let clip = rng.rings(style, size, points, counts.1);
        let (op, fill) = (OPS[rng.below(4) as usize], FILLS[rng.below(4) as usize]);

        clipper.boolean(op, fill, slices(&subject), slices(&clip), &mut out);
        assert_valid(&out);
        clipper.boolean(op, fill, slices(&subject), slices(&clip), &mut flat);
        assert_eq!(area(flat.iter()), area(out.rings().iter()));
        Clipper::new().boolean(op, fill, slices(&subject), slices(&clip), &mut again);
        assert_eq!(out, again, "depends on earlier calls");

        let (s, c, o) = (edges(slices(&subject)), edges(slices(&clip)), edges(out.rings().iter()));
        for _ in 0..40 {
            let p = (rng.unit() * size as f64, rng.unit() * size as f64);
            if distance(&s, p).min(distance(&c, p)) < 2.5 {
                continue;
            }
            let expected = combines(op, filled(fill, winding(&s, p)), filled(fill, winding(&c, p)));
            assert_eq!(
                winding(&o, p),
                expected as i32,
                "case {case}: {op:?} {fill:?} at {p:?}\n{subject:?}\n{clip:?}"
            );
        }
    }
}

#[test]
fn random_input() {
    fuzz(1, 4000);
}

#[test]
#[ignore = "takes minutes"]
fn random_input_long() {
    for seed in 100..140 {
        fuzz(seed, 20_000);
    }
}

#[test]
fn nests_islands_as_regions() {
    let rings: Vec<_> = (0..5)
        .map(|i| {
            let mut r = square(i * 10, i * 10, 100 - i * 20);
            if i % 2 == 1 {
                r.reverse();
            }
            r
        })
        .collect();
    let mut out = Regions::default();
    Clipper::new().union(FillRule::NonZero, slices(&rings), &mut out);
    assert_valid(&out);
    let mut holes: Vec<_> = out.iter().map(|r| r.holes().len()).collect();
    holes.sort();
    assert_eq!(holes, [0, 1, 1]);
}

#[test]
fn holes_are_matched_among_many_rings() {
    // Rings with an island, inside of a frame.
    let mut rings = vec![square(-100, -100, 40_200), {
        let mut hole = square(-50, -50, 40_100);
        hole.reverse();
        hole
    }];
    for (x, y) in (0..200).flat_map(|x| (0..200).map(move |y| (x * 200, y * 200))) {
        let mut hole = square(x + 10, y + 10, 80);
        hole.reverse();
        rings.extend([square(x, y, 100), hole, square(x + 20, y + 20, 60)]);
    }
    let start = std::time::Instant::now();
    let mut out = Regions::default();
    Clipper::new().offset(slices(&rings), 2.0, rslicer_clipper::Join::Miter { limit: 3.0 }, &mut out);
    assert!(start.elapsed().as_secs() < 10);
    assert_eq!(out.len(), 1 + 2 * 40_000);
    assert_eq!(out.iter().filter(|r| r.holes().len() == 1).count(), 1 + 40_000);
    let fits = |r: rslicer_clipper::Region| {
        let around = Rect::from_points(r.outer().iter().copied());
        r.holes().all(|h| h.iter().all(|p| around.contains(*p)))
    };
    assert!(out.iter().all(fits));
}

#[test]
fn corner_contact_separates_regions() {
    let rings = [square(0, 0, 10), square(10, 10, 10)];
    let mut out = Regions::default();
    Clipper::new().union(FillRule::NonZero, slices(&rings), &mut out);
    assert_eq!(out.len(), 2);
}

#[test]
fn hole_touching_the_boundary_stays_a_hole() {
    let outer = square(0, 0, 100);
    let diamond = ring(&[(0, 50), (30, 20), (60, 50), (30, 80)]);
    let mut out = Regions::default();
    Clipper::new().boolean(BooleanOp::Difference, FillRule::NonZero, [&outer[..]], [&diamond[..]], &mut out);
    assert_valid(&out);
    assert_eq!(out.len(), 1);
    assert_eq!(out.region(0).holes().len(), 1);
}

#[test]
fn shared_edges_dissolve() {
    let tiles: Vec<_> = (0..100).map(|i| square(i % 10 * 7, i / 10 * 7, 7)).collect();
    let mut out = Rings::default();
    Clipper::new().union(FillRule::NonZero, slices(&tiles), &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(out.points().len(), 4);
}

#[test]
fn degenerate_and_empty_input_vanishes() {
    let mut clipper = Clipper::new();
    let mut out = Regions::default();
    let rings = [vec![], ring(&[(1, 1)]), ring(&[(0, 0), (5, 5)]), ring(&[(0, 0), (5, 5), (9, 9), (2, 2)])];
    for op in OPS {
        clipper.boolean(op, FillRule::NonZero, slices(&rings), slices(&rings), &mut out);
        assert!(out.is_empty());
        clipper.boolean(op, FillRule::NonZero, [], [], &mut out);
        assert!(out.is_empty());
    }
}

#[test]
fn out_of_range_coordinates_are_clamped() {
    let huge =
        ring(&[(i32::MIN, i32::MIN), (i32::MAX, i32::MIN), (i32::MAX, i32::MAX), (i32::MIN, i32::MAX)]);
    let small = square(-5, -5, 10);
    let mut out = Regions::default();
    let mut clipper = Clipper::new();
    clipper.boolean(BooleanOp::Difference, FillRule::NonZero, [&huge[..]], [&small[..]], &mut out);
    assert_valid(&out);
    assert_eq!(area(out.rings().iter()), 4e18 - 100.0);
}

/// Orca: test_clipper_utils.cpp, "Various Clipper operations - xs/t/11_clipper.t" and "t/clipper.t"
#[test]
fn upstream_cases() {
    let mut clipper = Clipper::new();
    let mut out = Regions::default();
    let outer = ring(&[(200, 100), (200, 200), (100, 200), (100, 100)]);
    let hole = ring(&[(160, 140), (140, 140), (140, 160), (160, 160)]);
    clipper.union(FillRule::EvenOdd, [&outer[..], &hole[..]], &mut out);
    assert_eq!((out.len(), out.region(0).holes().len()), (1, 1));

    let subject = ring(&[(10, 10), (20, 10), (20, 20), (10, 20)]);
    let frame_hole = ring(&[(14, 14), (14, 16), (16, 16), (16, 14)]);
    let clip = ring(&[(5, 12), (25, 12), (25, 18), (5, 18)]);
    let frame = [&subject[..], &frame_hole[..]];
    clipper.boolean(BooleanOp::Intersection, FillRule::NonZero, frame, [&clip[..]], &mut out);
    assert_eq!(area(out.rings().iter()), 60.0 - 4.0);
    clipper.boolean(BooleanOp::Difference, FillRule::NonZero, frame, [&clip[..]], &mut out);
    assert_eq!((out.len(), area(out.rings().iter())), (2, 40.0));
}

/// Results where Clipper2 attaches a hole or an island to the wrong contour, reduced from sliced layers.
/// Orca: test_clipper_utils.cpp, "Every hole of a boolean result belongs to the expolygon around it" and those after it
#[test]
fn nesting_that_clipper2_gets_wrong() {
    let subject = vec![
        ring(&[
            (23000000, 31000000),
            (7500000, 25900000),
            (200000, 26450004),
            (0, 26450004),
            (0, 26550004),
            (-100000, 26550004),
            (-300000, 26600000),
            (13000000, 0),
        ]),
        ring(&[(10200000, 24250000), (10500000, 24250000), (9800000, 24000000)]),
        ring(&[(4500000, 22500000), (5000000, 22000000), (4000000, 22000000)]),
    ];
    let clip = [
        ring(&[(0, 26550004), (-200000, 26550004), (-200000, 26000000)]),
        ring(&[(0, 26450004), (100000, 26450004), (0, 26000000)]),
        ring(&[(10000000, 24000000), (10199999, 24250000), (10500000, 24250000), (8000000, 26500000)]),
    ];
    let mut out = Regions::default();
    // How many regions contain each point, each on its own.
    let mut check = |subject: &[Vec<Point>], clip: &[Vec<Point>], points: &[((i32, i32), usize)]| {
        Clipper::new().boolean(
            BooleanOp::Difference,
            FillRule::NonZero,
            slices(subject),
            slices(clip),
            &mut out,
        );
        assert_valid(&out);
        for &((x, y), expected) in points {
            let contains =
                |r: &rslicer_clipper::Region| winding(&edges(r.rings()), (x as f64, y as f64)) != 0;
            assert_eq!(out.iter().filter(contains).count(), expected, "({x}, {y})");
        }
    };
    check(&subject, &clip, &[((4500000, 22166667), 0), ((8000000, 22000000), 1)]);

    let mut framed = subject.clone();
    framed.push(ring(&[
        (-2000000, -2000000),
        (25000000, -2000000),
        (25000000, 33000000),
        (-2000000, 33000000),
    ]));
    framed.push(ring(&[
        (-1000000, -1000000),
        (-1000000, 32000000),
        (24000000, 32000000),
        (24000000, -1000000),
    ]));
    framed.push(ring(&[(4400000, 22100000), (4600000, 22100000), (4500000, 22300000)]));
    check(&framed, &clip, &[((4500000, 22400000), 0), ((4500000, 22150000), 1)]);

    let mut hugged = subject.clone();
    hugged.push(ring(&[
        (4000020, 22000010),
        (4500000, 22150000),
        (4999980, 22000010),
        (4650000, 22160000),
        (4500000, 22499980),
        (4350000, 22160000),
    ]));
    check(&hugged, &clip, &[((4500000, 22050000), 0), ((4500000, 22300000), 1)]);

    let mut concave = subject;
    concave[0].extend(ring(&[(7000000, 20000000), (20000000, 22000000)]));
    concave[2] = ring(&[
        (1500002, 22999999),
        (20333332, 22999999),
        (19999999, 22000001),
        (6999998, 20000001),
        (12999995, 13),
    ]);
    check(&concave, &clip, &[((10000000, 22500000), 0)]);

    let island = [
        ring(&[(5200000, 700000), (0, 5000000), (0, 0)]),
        ring(&[
            (3100000, 825000),
            (3250000, 900001),
            (3250000, 1000000),
            (4000000, 1500000),
            (3000000, 500000),
        ]),
    ];
    let clip = [
        ring(&[(4500000, 1200000), (4000000, 1000000), (5000000, 800000)]),
        ring(&[
            (3250000, 900001),
            (3250000, 1000000),
            (3000000, 1000000),
            (3500000, 1100000),
            (3100000, 1000000),
            (3183343, 866672),
        ]),
        ring(&[(4000000, 1000000); 3]),
    ];
    check(&island, &clip, &[((3230000, 1020000), 1)]);
}
