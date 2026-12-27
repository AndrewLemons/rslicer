//! Random input of the nastiest kinds: small grids make everything collinear, cocircular, touching or repeated.

use crate::common;

use common::{Input, Random};
use rslicer_primitives::{MAX_COORD, Point};
use rslicer_voronoi::Error;

/// Adds random segments as long as the input stays valid.
fn valid_segments(
    random: &mut Random,
    count: usize,
    mut segment: impl FnMut(&mut Random) -> [Point; 2],
) -> Input {
    let mut input = Input { points: Vec::new(), segments: Vec::new() };
    for _ in 0..count {
        input.segments.push(segment(random));
        if !input.is_valid() {
            input.segments.pop();
        }
    }
    input
}

/// Fails with the smallest part of the input that still fails.
fn verify(name: &str, seed: u64, input: &Input) {
    let fails = |i: &Input| {
        std::panic::catch_unwind(|| match i.build() {
            Ok(diagram) => i.check(&diagram),
            Err(_) => assert!(!i.is_valid(), "valid input rejected"),
        })
        .is_err()
    };
    if !fails(input) {
        return;
    }
    let mut smallest = Input { points: input.points.clone(), segments: input.segments.clone() };
    let mut i = 0;
    while i < smallest.points.len() + smallest.segments.len() {
        let mut part = Input { points: smallest.points.clone(), segments: smallest.segments.clone() };
        if i < part.points.len() {
            part.points.remove(i);
        } else {
            part.segments.remove(i - part.points.len());
        }
        if fails(&part) {
            (smallest, i) = (part, 0);
        } else {
            i += 1;
        }
    }
    panic!("{name}, seed {seed}: points {:?}, segments {:?}", smallest.points, smallest.segments);
}

fn rounds() -> u64 {
    std::env::var("FUZZ_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500)
}

const SEED: u64 = 0x9E37_79B9_7F4A_7C15;

#[test]
fn points() {
    for seed in 1..=rounds() {
        let mut r = Random(seed.wrapping_mul(SEED));
        let size = [2, 5, 20, 1000, 1_000_000, MAX_COORD][r.below(6) as usize];
        let points = (0..r.below(30)).map(|_| r.point(size)).collect();
        verify("points", seed, &Input { points, segments: Vec::new() });
    }
}

#[test]
fn segments() {
    for seed in 1..=rounds() {
        let mut r = Random(seed.wrapping_mul(SEED));
        let size = [2, 3, 5, 10, 50, 1000, 1_000_000, MAX_COORD][r.below(8) as usize];
        let mut input = valid_segments(&mut r, 25, |r| [r.point(size), r.point(size)]);
        for _ in 0..r.below(6) {
            input.points.push(r.point(size));
            if !input.is_valid() {
                input.points.pop();
            }
        }
        verify("segments", seed, &input);
    }
}

/// Dense networks: every new segment starts where another one ends.
#[test]
fn networks() {
    for seed in 1..=rounds() / 2 {
        let mut r = Random(seed.wrapping_mul(SEED));
        let (size, step) =
            [(4, 2), (10, 3), (30, 8), (100_000, 40_000), (MAX_COORD, MAX_COORD / 3)][r.below(5) as usize];
        let mut ends = vec![r.point(size)];
        let input = valid_segments(&mut r, 80, |r| {
            let a = ends[r.below(ends.len() as i32) as usize];
            let b = a + r.point(step).to_vector();
            let b = Point::new(b.x.clamp(-size, size), b.y.clamp(-size, size));
            ends.push(b);
            [a, b]
        });
        verify("networks", seed, &input);
    }
}

/// Chains of long, almost parallel segments, whose vertices are far away.
#[test]
fn slivers() {
    for seed in 1..=rounds() {
        let mut r = Random(seed.wrapping_mul(SEED));
        let (length, width) = ([1000, 1_000_000, MAX_COORD][r.below(3) as usize], 1 + r.below(8));
        let swap = r.below(2) == 0;
        let input = valid_segments(&mut r, 20, |r| {
            [0, 0].map(|_| {
                let (x, y) = (r.within(length), r.within(width));
                if swap { Point::new(y, x) } else { Point::new(x, y) }
            })
        });
        verify("slivers", seed, &input);
    }
}

/// Steps of a unit along a long curve, as slicing a fine mesh gives them.
#[test]
fn fine_curves() {
    for seed in 1..=rounds() / 4 {
        let mut r = Random(seed.wrapping_mul(SEED));
        let n = 20 + r.below(100);
        let radius = [30.0, 1e3, 2e5, 1e7, 9e8][r.below(5) as usize];
        let turn = [1.0, 0.1, 0.001][r.below(3) as usize] * std::f64::consts::TAU / f64::from(n);
        let start = f64::from(r.below(4)) * std::f64::consts::FRAC_PI_2;
        let mut p: Vec<Point> = (0..n)
            .map(|i| start + turn * f64::from(i))
            .map(|a| Point::new((radius * a.cos()).round() as i32, (radius * a.sin()).round() as i32))
            .collect();
        p.dedup();
        let mut input = Input { points: Vec::new(), segments: Vec::new() };
        for pair in p.windows(2) {
            input.segments.push([pair[0], pair[1]]);
            if !input.is_valid() {
                input.segments.pop();
            }
        }
        verify("fine curves", seed, &input);
    }
}

/// Anything else must give an error or a sound diagram.
#[test]
fn invalid_input() {
    let mut rejected = 0;
    for seed in 1..=rounds() {
        let mut r = Random(seed.wrapping_mul(SEED));
        let size = [2, 5, 20, 1_000_000, MAX_COORD][r.below(5) as usize];
        let input = Input {
            points: (0..r.below(5)).map(|_| r.point(size)).collect(),
            segments: (0..r.below(30)).map(|_| [r.point(size), r.point(size)]).collect(),
        };
        // Whatever is accepted must be a correct diagram.
        verify("invalid input", seed, &input);
        rejected += u32::from(matches!(input.build(), Err(Error::Unsound)));
    }
    assert!(rejected > 0);
}
