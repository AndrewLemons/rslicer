//! Random inputs and slow but obviously correct reference checks.
#![allow(dead_code)]

use rslicer_clipper::{FillRule, Regions};
use rslicer_primitives::{MAX_COORD, Point, cross3, segments_intersect};

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// In `0..n`.
    pub fn below(&mut self, n: i32) -> i32 {
        ((self.next() >> 33) % n as u64) as i32
    }

    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A ring in `0..size`, in one of several styles chosen to provoke degenerate cases.
    pub fn ring(&mut self, style: i32, size: i32, max_points: i32) -> Vec<Point> {
        let n = 3 + self.below(max_points - 2);
        let mut p = Point::new(self.below(size), self.below(size));
        (0..n)
            .map(|_| {
                match style {
                    // Anything.
                    0 => p = Point::new(self.below(size), self.below(size)),
                    // Axis-parallel edges.
                    1 if self.below(2) == 0 => p.x = self.below(size),
                    1 => p.y = self.below(size),
                    // A random walk.
                    2 => {
                        p.x = (p.x + self.below(size / 5 + 2) - size / 10).clamp(-MAX_COORD, MAX_COORD);
                        p.y = (p.y + self.below(size / 5 + 2) - size / 10).clamp(-MAX_COORD, MAX_COORD);
                    }
                    // Vertices within a unit of a coarse grid: many nearly coincident edges.
                    3 => {
                        p.x = self.below(6) * (size / 6) + self.below(2);
                        p.y = self.below(6) * (size / 6) + self.below(2);
                    }
                    // Exactly on a coarse grid: shared edges and vertices.
                    _ => p = Point::new(self.below(5) * (size / 5), self.below(5) * (size / 5)),
                }
                p
            })
            .collect()
    }

    /// A finely divided wavy blob, like a slice of a curved model.
    pub fn blob(&mut self, size: i32) -> Vec<Point> {
        let n = 20 + self.below(180);
        let (waves, depth, phase) = (1 + self.below(12), 0.4 * self.unit(), self.unit() * 6.0);
        let center = 0.5 * size as f64 + (self.unit() - 0.5) * 0.4 * size as f64;
        let radius = 0.3 * size as f64 * self.unit();
        let point = |i: i32| {
            let angle = i as f64 / n as f64 * std::f64::consts::TAU;
            let r = radius * (1.0 + depth * (waves as f64 * angle + phase).sin());
            Point::from_f64((center + r * angle.cos(), center + r * angle.sin()).into())
        };
        (0..n).map(point).collect()
    }

    pub fn rings(&mut self, style: i32, size: i32, max_points: i32, count: i32) -> Vec<Vec<Point>> {
        (0..count)
            .map(|_| if style == 5 { self.blob(size) } else { self.ring(style, size, max_points) })
            .collect()
    }
}

pub fn slices(rings: &[Vec<Point>]) -> impl Iterator<Item = &[Point]> + Clone {
    rings.iter().map(Vec::as_slice)
}

pub fn edges<'a>(rings: impl IntoIterator<Item = &'a [Point]>) -> Vec<(Point, Point)> {
    rings.into_iter().flat_map(|r| (0..r.len()).map(|i| (r[i], r[(i + 1) % r.len()]))).collect()
}

pub fn area<'a>(rings: impl IntoIterator<Item = &'a [Point]>) -> f64 {
    edges(rings).iter().map(|(a, b)| a.x as i128 * b.y as i128 - a.y as i128 * b.x as i128).sum::<i128>()
        as f64
        / 2.0
}

pub fn winding(edges: &[(Point, Point)], p: (f64, f64)) -> i32 {
    edges
        .iter()
        .map(|(a, b)| {
            let (ax, ay, bx, by) = (a.x as f64, a.y as f64, b.x as f64, b.y as f64);
            if (ay > p.1) == (by > p.1) || ax + (p.1 - ay) / (by - ay) * (bx - ax) < p.0 {
                0
            } else if by > ay {
                1
            } else {
                -1
            }
        })
        .sum()
}

pub fn filled(fill: FillRule, w: i32) -> bool {
    match fill {
        FillRule::EvenOdd => w % 2 != 0,
        FillRule::NonZero => w != 0,
        FillRule::Positive => w > 0,
        FillRule::Negative => w < 0,
    }
}

pub fn distance(edges: &[(Point, Point)], p: (f64, f64)) -> f64 {
    let d2 = edges.iter().map(|(a, b)| {
        let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
        let (px, py) = (p.0 - a.x as f64, p.1 - a.y as f64);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 { ((px * dx + py * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        (px - t * dx).powi(2) + (py - t * dy).powi(2)
    });
    d2.fold(f64::INFINITY, f64::min).sqrt()
}

/// Panics unless the regions are what the crate documentation promises.
pub fn assert_valid(regions: &Regions) {
    let mut all = Vec::new();
    for region in regions.iter() {
        assert!(area([region.outer()]) > 0.0, "outer ring is not counter-clockwise");
        let outer = edges([region.outer()]);
        for hole in region.holes() {
            assert!(area([hole]) < 0.0, "hole is not clockwise");
            // A hole may touch the outer ring at vertices, so go by one that is clear of it.
            if let Some(p) =
                hole.iter().map(|p| (p.x as f64, p.y as f64)).find(|&p| distance(&outer, p) > 1e-3)
            {
                assert_ne!(
                    winding(&outer, p),
                    0,
                    "hole {hole:?} outside its outer ring {:?}",
                    region.outer()
                );
            }
        }
        for ring in region.rings() {
            assert!(ring.len() >= 3);
            for i in 0..ring.len() {
                let (a, b, c) = (ring[i], ring[(i + 1) % ring.len()], ring[(i + 2) % ring.len()]);
                assert_ne!(cross3(a, b, c), 0, "collinear vertices {a:?} {b:?} {c:?}");
            }
            all.extend(edges([ring]));
        }
    }
    for (i, &(a0, a1)) in all.iter().enumerate() {
        for &(b0, b1) in &all[..i] {
            assert!(
                !segments_intersect(a0, a1, b0, b1) || !crosses(a0, a1, b0, b1),
                "output edges {a0:?}-{a1:?} and {b0:?}-{b1:?} cross"
            );
        }
    }
}

/// For segments that meet: whether they do more than touch at a point.
fn crosses(a0: Point, a1: Point, b0: Point, b1: Point) -> bool {
    let sides = [cross3(a0, a1, b0), cross3(a0, a1, b1), cross3(b0, b1, a0), cross3(b0, b1, a1)];
    if sides == [0; 4] {
        // On one line: they overlap unless they lie end to end.
        let along = a1 - a0;
        let at = |p: Point| (p - a0).dot(along) as i128;
        let (low, high) = (at(b0).min(at(b1)), at(b0).max(at(b1)));
        return low.max(0) < high.min(at(a1));
    }
    !sides.contains(&0)
}
