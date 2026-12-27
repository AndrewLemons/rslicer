use crate::common;

use common::{Rng, distance, edges, filled, slices, winding};
use rslicer_clipper::{Cut, FillRule, Keep, PathClipper, Pieces};
use rslicer_primitives::Point;

fn ring(points: &[(i32, i32)]) -> Vec<Point> {
    points.iter().map(|&p| p.into()).collect()
}

fn square(x: i32, y: i32, s: i32) -> Vec<Point> {
    ring(&[(x, y), (x + s, y), (x + s, y + s), (x, y + s)])
}

type Found = Vec<Vec<(i32, i32)>>;

fn points(pieces: &Pieces) -> Found {
    pieces.iter().map(|(_, p)| p.iter().map(|p| (p.x, p.y)).collect()).collect()
}

/// Inside and outside pieces of one line.
fn clip(rings: &[Vec<Point>], line: &[(i32, i32)], closed: bool) -> (Found, Found) {
    let mut clipper = PathClipper::new(FillRule::NonZero, slices(rings));
    let line = ring(line);
    let mut cut = |keep| {
        let mut out = Pieces::default();
        if closed {
            clipper.clip_loops([&line[..]], keep, &mut out);
        } else {
            clipper.clip_lines([&line[..]], keep, &mut out);
        }
        points(&out)
    };
    (cut(Keep::Inside), cut(Keep::Outside))
}

/// Orders cuts along the line without losing the last digits of `t`.
fn position(cut: Cut) -> (u32, f64) {
    (cut.segment, cut.t)
}

fn fuzz(seed: u64, cases: i32) {
    let mut rng = Rng(seed);
    let mut out = Pieces::default();
    for case in 0..cases {
        let style = case % 5;
        let size = [30, 1000, 100_000, 100_000_000][rng.below(4) as usize];
        let (region_count, line_count) = (rng.below(4), 1 + rng.below(3));
        let max_points = if rng.below(10) == 0 { 80 } else { 12 };
        let region = rng.rings(style, size, max_points, region_count);
        let lines = rng.rings(style, size, 10, line_count);
        let fill = [FillRule::EvenOdd, FillRule::NonZero, FillRule::Positive, FillRule::Negative]
            [rng.below(4) as usize];
        let closed = rng.below(2) == 0;
        let mut clipper = PathClipper::new(fill, slices(&region));
        let r = edges(slices(&region));
        // Length in segments of all pieces of each line, which must add up to the whole.
        let mut total = vec![0.0; lines.len()];

        for keep in [Keep::Inside, Keep::Outside] {
            if closed {
                clipper.clip_loops(slices(&lines), keep, &mut out);
            } else {
                clipper.clip_lines(slices(&lines), keep, &mut out);
            }
            let context = || {
                format!("seed {seed} case {case}: {keep:?} {fill:?} {closed}\n{region:?}\n{lines:?}\n{out:?}")
            };
            for (piece, points) in out.iter() {
                let line = &lines[piece.path as usize];
                assert!(points.len() >= 2 && points.windows(2).all(|w| w[0] != w[1]), "{}", context());
                let (start, end) = (position(piece.start), position(piece.end));
                let wraps = start >= end;
                assert!(!wraps || closed, "{}", context());
                total[piece.path as usize] += end.0 as f64 - start.0 as f64 + end.1 - start.1
                    + if wraps { line.len() as f64 } else { 0.0 };
                for (cut, p) in [(piece.start, points[0]), (piece.end, points[points.len() - 1])] {
                    let (a, b) = (line[cut.segment as usize], line[(cut.segment as usize + 1) % line.len()]);
                    if piece.closed {
                        continue;
                    }
                    assert!(a.lerp(b, cut.t).distance_sq(p) <= 2, "{cut:?} {p:?} {}", context());
                    if let Some(ring) = cut.ring {
                        let on = distance(&edges([&region[ring as usize][..]]), (p.x as f64, p.y as f64));
                        assert!(on < 1.5, "{cut:?} {on} {}", context());
                    }
                }
            }
            for (i, line) in lines.iter().enumerate() {
                let segments = line.len() - !closed as usize;
                for _ in 0..20 {
                    let at = rng.unit() * segments as f64;
                    let (a, b) = (line[at as usize], line[(at as usize + 1) % line.len()]);
                    let t = at.fract();
                    let p = (a.x as f64 + (b.x - a.x) as f64 * t, a.y as f64 + (b.y - a.y) as f64 * t);
                    if a == b || distance(&r, p) < 1.5 {
                        continue;
                    }
                    let at = (at as u32, t);
                    let covered = out.iter().filter(|(piece, _)| {
                        let (start, end) = (position(piece.start), position(piece.end));
                        let within =
                            if start < end { start <= at && at <= end } else { at >= start || at <= end };
                        piece.path == i as u32 && within
                    });
                    let expected = filled(fill, winding(&r, p)) == (keep == Keep::Inside);
                    assert_eq!(covered.count(), expected as usize, "at {at:?} {p:?} {}", context());
                }
            }
        }
        // Stretches shorter than a unit may be dropped, which is a noticeable part of a segment only on small inputs.
        if size >= 100_000 && style != 3 && style != 4 {
            for (line, total) in lines.iter().zip(total) {
                let whole = (line.len() - !closed as usize) as f64;
                let has_repeats =
                    (0..line.len()).any(|i| line[i].distance_sq(line[(i + 1) % line.len()]) < 1_000_000);
                assert!(
                    has_repeats || (total - whole).abs() < 0.05,
                    "seed {seed} case {case}: {total} of {whole}"
                );
            }
        }
    }
}

#[test]
fn random_lines() {
    fuzz(1, 10_000);
}

#[test]
#[ignore = "takes minutes"]
fn random_lines_long() {
    (100..120).for_each(|seed| fuzz(seed, 100_000));
}

#[test]
fn crossing_line_is_cut_at_both_sides() {
    let mut clipper = PathClipper::new(FillRule::NonZero, [&square(500, 0, 9)[..], &square(0, 0, 100)[..]]);
    let line = ring(&[(-50, 50), (150, 50)]);
    let mut out = Pieces::default();
    clipper.clip_lines([&[][..], &line[..]], Keep::Inside, &mut out);
    let (piece, points) = out.iter().next().unwrap();
    assert_eq!(points, ring(&[(0, 50), (100, 50)]));
    assert_eq!((out.len(), piece.path, piece.closed), (1, 1, false));
    assert_eq!(piece.start, Cut { segment: 0, t: 0.25, ring: Some(1) });
    assert_eq!(piece.end, Cut { segment: 0, t: 0.75, ring: Some(1) });

    clipper.clip_lines([&line[..]], Keep::Outside, &mut out);
    assert_eq!(self::points(&out), [vec![(-50, 50), (0, 50)], vec![(100, 50), (150, 50)]]);
    let ends: Vec<_> = out.iter().map(|(p, _)| (p.start.ring, p.end.ring)).collect();
    assert_eq!(ends, [(None, Some(1)), (Some(1), None)]);
}

#[test]
fn the_boundary_is_outside() {
    let s = [square(0, 0, 100)];
    let along = [(-10, 0), (110, 0)];
    assert_eq!(clip(&s, &along, false), (vec![], vec![along.to_vec()]));
    let reversed = [(110, 0), (-10, 0)];
    assert_eq!(clip(&s, &reversed, false), (vec![], vec![reversed.to_vec()]));
    // In along the edge, then across.
    let bent = [(20, 0), (50, 0), (50, 60)];
    assert_eq!(clip(&s, &bent, false), (vec![vec![(50, 0), (50, 60)]], vec![vec![(20, 0), (50, 0)]]));
}

#[test]
fn shared_edges_between_rings_are_inside() {
    let s = [square(0, 0, 100), square(100, 0, 100)];
    assert_eq!(clip(&s, &[(100, 10), (100, 90)], false), (vec![vec![(100, 10), (100, 90)]], vec![]));
}

#[test]
fn touching_a_vertex_does_not_cut() {
    let diamond = [ring(&[(0, -10), (10, 0), (0, 10), (-10, 0)])];
    let tangent = [(-20, 10), (20, 10)];
    assert_eq!(clip(&diamond, &tangent, false), (vec![], vec![tangent.to_vec()]));
    let through = [(-20, 0), (20, 0)];
    let (inside, outside) = clip(&diamond, &through, false);
    assert_eq!(inside, [vec![(-10, 0), (10, 0)]]);
    assert_eq!(outside, [vec![(-20, 0), (-10, 0)], vec![(10, 0), (20, 0)]]);
}

#[test]
fn loops_are_whole_or_joined_across_their_start() {
    let s = [square(0, 0, 100)];
    let within = [(10, 10), (20, 10), (20, 20)];
    let mut clipper = PathClipper::new(FillRule::NonZero, slices(&s));
    let mut out = Pieces::default();
    clipper.clip_loops([&ring(&within)[..]], Keep::Inside, &mut out);
    let (piece, points) = out.iter().next().unwrap();
    assert!(piece.closed);
    assert_eq!(points, ring(&within));

    // Starts inside, leaves twice.
    let star = [(50, 50), (150, 50), (150, 80), (50, 80), (-50, 80), (-50, 50)];
    let (inside, outside) = clip(&s, &star, true);
    assert_eq!(inside, [vec![(100, 80), (50, 80), (0, 80)], vec![(0, 50), (50, 50), (100, 50)]]);
    assert_eq!(
        outside,
        [vec![(100, 50), (150, 50), (150, 80), (100, 80)], vec![(0, 80), (-50, 80), (-50, 50), (0, 50)]]
    );
}

#[test]
fn a_loop_cut_only_at_its_start_stays_one_piece() {
    // The first point lies on the boundary, everything else inside.
    let (inside, outside) = clip(&[square(0, 0, 100)], &[(0, 50), (50, 20), (50, 80)], true);
    assert_eq!(inside, [vec![(0, 50), (50, 20), (50, 80)]]);
    assert!(outside.is_empty());
}

/// Orca: test_clipper_utils.cpp, "Various Clipper operations - xs/t/11_clipper.t"
#[test]
fn upstream_cases() {
    let frame = [
        ring(&[(200, 100), (200, 200), (100, 200), (100, 100)]),
        ring(&[(160, 140), (140, 140), (140, 160), (160, 160)]),
    ];
    let (inside, outside) = clip(&frame, &[(50, 150), (300, 150)], false);
    assert_eq!(inside, [[(100, 150), (140, 150)], [(160, 150), (200, 150)]]);
    assert_eq!(outside, [[(50, 150), (100, 150)], [(140, 150), (160, 150)], [(200, 150), (300, 150)]]);

    // Clipper bug #96 / Slic3r issue #2028
    let subject = [
        (44735000, 31936670),
        (55270000, 31936670),
        (55270000, 25270000),
        (74730000, 25270000),
        (74730000, 44730000),
        (68063296, 44730000),
        (68063296, 55270000),
        (74730000, 55270000),
        (74730000, 74730000),
        (55270000, 74730000),
        (55270000, 68063296),
        (44730000, 68063296),
        (44730000, 74730000),
        (25270000, 74730000),
        (25270000, 55270000),
        (31936670, 55270000),
        (31936670, 44730000),
        (25270000, 44730000),
        (25270000, 25270000),
        (44730000, 25270000),
        (44730000, 31936670),
    ];
    let region =
        ring(&[(75200000, 45200000), (54800000, 45200000), (54800000, 24800000), (75200000, 24800000)]);
    assert_eq!(clip(&[region], &subject, false).0.len(), 1);

    // Clipper bug #122
    let subject = [(1975, 1975), (25, 1975), (25, 25), (1975, 25), (1975, 1975)];
    let region = [
        ring(&[(2025, 2025), (-25, 2025), (-25, -25), (2025, -25)]),
        ring(&[(525, 525), (525, 1475), (1475, 1475), (1475, 525)]),
    ];
    assert_eq!(clip(&region, &subject, false), (vec![subject.to_vec()], vec![]));

    // Clipper bug #126
    let subject = [
        (200000, 19799999),
        (200000, 200000),
        (24304692, 200000),
        (15102879, 17506106),
        (13883200, 19799999),
        (200000, 19799999),
    ];
    let region = ring(&[
        (15257205, 18493894),
        (14350057, 20200000),
        (-200000, 20200000),
        (-200000, -200000),
        (25196917, -200000),
    ]);
    assert_eq!(clip(&[region], &subject, false), (vec![subject.to_vec()], vec![]));
}

#[test]
fn hostile_input() {
    let corner = ring(&[(i32::MIN, i32::MIN), (i32::MAX, i32::MIN), (i32::MAX, i32::MAX)]);
    let dots = ring(&[(5, 5), (5, 5), (5, 5)]);
    let mut out = Pieces::default();
    for rings in [vec![], vec![vec![]], vec![dots.clone()], vec![corner.clone(), vec![], dots.clone()]] {
        let mut clipper = PathClipper::new(FillRule::EvenOdd, slices(&rings));
        for keep in [Keep::Inside, Keep::Outside] {
            clipper.clip_loops([&[][..], &dots, &corner, &corner[..2], &corner[..1]], keep, &mut out);
            clipper.clip_lines([&[][..], &dots, &corner, &corner[..2], &corner[..1]], keep, &mut out);
        }
    }
}
