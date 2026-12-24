//! Smooth curves through scattered values.

use rslicer_geometry::glam::DVec2;

/// Each value depends on this many control points.
const SPAN: usize = 4;
/// Keeps control points without values near them in place, relative to the others.
const RIDGE: f64 = 1e-9;

/// A cubic B-spline with evenly spaced control points.
// Orca: Curves.hpp::PiecewiseFittedCurve
pub(super) struct Spline {
    points: Vec<DVec2>,
    start: f64,
    step: f64,
}

/// Weights of the control points around `x`, and the index of the first.
fn weights(x: f64, start: f64, step: f64, count: usize) -> [(usize, f64); SPAN] {
    let kernel = |x: f64| match x.abs() {
        x if x < 1.0 => (4.0 + x * x * (3.0 * x - 6.0)) / 6.0,
        x if x < 2.0 => (2.0 - x).powi(3) / 6.0,
        _ => 0.0,
    };
    let at = (x - start) / step;
    let first = at.floor() as i64 - SPAN as i64 / 2 + 1;
    std::array::from_fn(|i| {
        let index = first + i as i64;
        (index.clamp(0, count as i64 - 1) as usize, kernel(index as f64 - at))
    })
}

impl Spline {
    /// The curve of `segments` pieces that is closest to all values. Each is `(x, value, weight)`, sorted by `x`.
    // Orca: Curves.hpp::fit_curve
    pub fn fit(values: &[(f64, DVec2, f64)], segments: usize) -> Self {
        let (Some(first), Some(last)) = (values.first(), values.last()) else {
            return Self { points: vec![DVec2::ZERO], start: 0.0, step: 1.0 };
        };
        let mean = values.iter().map(|v| v.1).sum::<DVec2>() / values.len() as f64;
        let step = ((last.0 - first.0) / segments.max(1) as f64).max(f64::MIN_POSITIVE);
        let count = segments.max(1) + 1;
        // The normal equations are symmetric and have few diagonals: `rows[i][j]` belongs to column i + j.
        let mut rows = vec![[0.0; SPAN]; count];
        let mut sums = vec![DVec2::ZERO; count];
        for &(x, value, weight) in values {
            let near = weights(x, first.0, step, count);
            for (i, a) in near {
                sums[i] += (value - mean) * (a * weight);
                for (j, b) in near.into_iter().filter(|n| n.0 >= i) {
                    rows[i][j - i] += a * b * weight;
                }
            }
        }
        let ridge = RIDGE * rows.iter().map(|r| r[0]).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
        // Cholesky decomposition.
        for i in 0..count {
            let pivot = (rows[i][0] + ridge).sqrt();
            rows[i][0] = pivot;
            for value in &mut rows[i][1..] {
                *value /= pivot;
            }
            let row = rows[i];
            for j in 1..SPAN.min(count - i) {
                for k in j..SPAN {
                    rows[i + j][k - j] -= row[j] * row[k];
                }
            }
        }
        for i in 0..count {
            for j in 1..SPAN.min(i + 1) {
                let before = sums[i - j];
                sums[i] -= before * rows[i - j][j];
            }
            sums[i] /= rows[i][0];
        }
        for i in (0..count).rev() {
            for j in 1..SPAN.min(count - i) {
                let after = sums[i + j];
                sums[i] -= after * rows[i][j];
            }
            sums[i] /= rows[i][0];
        }
        sums.iter_mut().for_each(|p| *p += mean);
        Self { points: sums, start: first.0, step }
    }

    pub fn at(&self, x: f64) -> DVec2 {
        weights(x, self.start, self.step, self.points.len()).iter().map(|&(i, w)| self.points[i] * w).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_smooth_values() {
        let value = |x: f64| DVec2::new((x * 0.3).sin() * 5.0, 100.0 + x * 0.1);
        let values: Vec<_> = (0..200).map(|i| (f64::from(i) * 0.2, value(f64::from(i) * 0.2), 1.0)).collect();
        let curve = Spline::fit(&values, 20);
        // The ends are stiff, as control points outside of the range are those at its ends.
        for x in [8.0, 15.3, 20.0, 31.9] {
            assert!(curve.at(x).distance(value(x)) < 0.05, "{x}: {} {}", curve.at(x), value(x));
        }
    }

    #[test]
    fn smooths_out_jumps() {
        let values: Vec<_> =
            (0..50).map(|i| (f64::from(i), DVec2::X * if i % 2 == 0 { 1.0 } else { -1.0 }, 1.0)).collect();
        let curve = Spline::fit(&values, 2);
        assert!((0..50).all(|i| curve.at(f64::from(i)).length() < 0.15));
        // More control points than values.
        let curve = Spline::fit(&values[..6], 12);
        assert!(curve.at(2.0).is_finite());
    }
}
