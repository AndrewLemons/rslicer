//! Keeps drawings from taking all memory of the computer.

use rslicer_geometry::Point;

use crate::EmbossError;

/// Points of the outlines of a whole drawing. Its curves can have a thousand each.
pub(crate) const MAX_POINTS: usize = 1 << 21;
/// How often outlines may cross. A few thousand lines across each other make millions of corners.
const MAX_CROSSINGS: f64 = 1e7;
/// Pairs of edges per tested pair, few enough to notice far less than the most crossings.
const PAIRS: u64 = 50_000;
const MAX_TESTS: u64 = 1 << 22;

/// What combining the outlines of a drawing has taken so far.
#[derive(Default)]
pub(crate) struct Effort {
    /// Points of all outlines.
    pub points: usize,
    crossings: f64,
}

impl Effort {
    /// Adds what it takes to combine rings, and fails if the drawing is absurd. The number of crossings is estimated from
    /// random pairs of edges, as it can be found exactly only at the price of what this is to prevent.
    pub fn spend<'a>(&mut self, rings: impl Iterator<Item = &'a [Point]>) -> Result<(), EmbossError> {
        let mut edges: Vec<[Point; 2]> = Vec::new();
        for ring in rings {
            edges.extend(ring.iter().zip(ring.iter().cycle().skip(1)).map(|(a, b)| [*a, *b]));
        }
        let count = edges.len() as u64;
        let pairs = count * count / 2;
        let tests = (pairs / PAIRS).min(MAX_TESTS);
        // The same numbers each time, so that a drawing that works does so always.
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut pick = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            edges[(((state >> 32) * count) >> 32) as usize]
        };
        let found = (0..tests).filter(|_| do_cross(pick(), pick())).count();
        if tests > 0 {
            self.crossings += found as f64 / tests as f64 * pairs as f64;
        }
        match self.crossings > MAX_CROSSINGS {
            true => Err(EmbossError::TooLarge),
            false => Ok(()),
        }
    }
}

/// Whether edges cross other than at their ends.
fn do_cross([a, b]: [Point; 2], [c, d]: [Point; 2]) -> bool {
    let side = |a: Point, b: Point, p: Point| {
        let [a, b, p] = [a, b, p].map(|p| (p.x as i64, p.y as i64));
        ((b.0 - a.0) as i128 * (p.1 - a.1) as i128 - (b.1 - a.1) as i128 * (p.0 - a.0) as i128).signum()
    };
    side(a, b, c) * side(a, b, d) < 0 && side(c, d, a) * side(c, d, b) < 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_absurd_drawings_are_refused() {
        // A star of long lines, all across each other.
        let star = |count: i32| -> Vec<Point> {
            let at = |i: i32| {
                let (y, x) = (std::f64::consts::PI * f64::from(i) * (1.0 + 1.0 / f64::from(count))).sin_cos();
                Point::from_mm(rslicer_geometry::glam::DVec2::new(x, y) * 100.0)
            };
            (0..count).map(at).collect()
        };
        let circle: Vec<Point> = {
            let at = |i: i32| rslicer_geometry::glam::DVec2::from_angle(f64::from(i) * 1e-5) * 1000.0;
            (0..600_000).map(|i| Point::from_mm(at(i))).collect()
        };
        assert!(Effort::default().spend([&star(1001)[..]].into_iter()).is_ok());
        assert!(Effort::default().spend([&circle[..]].into_iter()).is_ok());
        assert!(Effort::default().spend([&star(10_001)[..]].into_iter()).is_err());
        // Many parts add up.
        let part = star(3001);
        let mut effort = Effort::default();
        assert!(effort.spend([&part[..]].into_iter()).is_ok());
        assert!((0..5).any(|_| effort.spend([&part[..]].into_iter()).is_err()));
    }
}
