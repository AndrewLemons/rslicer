/// A uniform cubic B-spline in `D` dimensions, fitted to weighted samples.
// Orca: Geometry/Curves.hpp::fit_cubic_bspline
#[derive(Clone, Debug)]
pub struct CubicSpline<const D: usize> {
    controls: Vec<[f64; D]>,
    start: f64,
    step: f64,
}

/// Control points that influence one parameter.
const SPAN: usize = 4;

impl<const D: usize> CubicSpline<D> {
    /// Fits `segments` equal segments between the first and last parameter by weighted least squares. Fewer segments give
    /// a smoother curve.
    ///
    /// Returns `None` unless the slices have equal length, parameters increase over a positive range, weights are
    /// positive and `segments` is not zero.
    pub fn fit(parameters: &[f64], samples: &[[f64; D]], weights: &[f64], segments: usize) -> Option<Self> {
        let (&start, &end) = (parameters.first()?, parameters.last()?);
        let valid = samples.len() == parameters.len()
            && weights.len() == parameters.len()
            && end > start
            && parameters.is_sorted()
            && weights.iter().all(|&w| w > 0.0)
            && segments > 0;
        if !valid {
            return None;
        }
        let step = (end - start) / segments as f64;
        let count = segments + 1;
        // Normal equations. Each sample touches four neighbouring controls, so the matrix has four diagonals:
        // `matrix[i][k]` couples controls i and i + k.
        let mut matrix = vec![[0.0; SPAN]; count];
        let mut right = vec![[0.0; D]; count];
        for ((&x, sample), &weight) in parameters.iter().zip(samples).zip(weights) {
            let basis = basis(x, start, step, count);
            for (i, bi) in basis {
                for (j, bj) in basis {
                    if j >= i {
                        matrix[i][j - i] += weight * bi * bj;
                    }
                }
                for (r, s) in right[i].iter_mut().zip(sample) {
                    *r += weight * bi * s;
                }
            }
        }
        // Pull undetermined controls towards the mean, too weakly to be seen where there is data.
        let total: f64 = weights.iter().sum();
        let ridge = 1e-9 * matrix.iter().map(|row| row[0]).fold(0.0, f64::max);
        for d in 0..D {
            let mean = samples.iter().zip(weights).map(|(s, w)| s[d] * w).sum::<f64>() / total;
            right.iter_mut().for_each(|r| r[d] += ridge * mean);
        }
        matrix.iter_mut().for_each(|row| row[0] += ridge);
        solve_banded(&mut matrix, &mut right);
        Some(Self { controls: right, start, step })
    }

    pub fn eval(&self, parameter: f64) -> [f64; D] {
        let mut value = [0.0; D];
        for (i, b) in basis(parameter, self.start, self.step, self.controls.len()) {
            for (v, c) in value.iter_mut().zip(&self.controls[i]) {
                *v += b * c;
            }
        }
        value
    }
}

/// The four controls that shape the curve at `x`, with weights that add up to 1. Controls beyond an end repeat the last.
fn basis(x: f64, start: f64, step: f64, count: usize) -> [(usize, f64); SPAN] {
    let at = ((x - start) / step).clamp(-1.0, count as f64);
    let t = at - at.floor();
    let left = at.floor() as isize;
    let (t2, t3, s) = (t * t, t * t * t, 1.0 - t);
    let weights = [
        s * s * s / 6.0,
        (3.0 * t3 - 6.0 * t2 + 4.0) / 6.0,
        (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0) / 6.0,
        t3 / 6.0,
    ];
    std::array::from_fn(|k| ((left - 1 + k as isize).clamp(0, count as isize - 1) as usize, weights[k]))
}

/// Solves a symmetric positive definite banded system in place by LDLᵀ. The solution replaces `right`.
fn solve_banded<const D: usize>(matrix: &mut [[f64; SPAN]], right: &mut [[f64; D]]) {
    let n = matrix.len();
    for i in 0..n {
        let pivot = matrix[i];
        for k in 1..SPAN.min(n - i) {
            let factor = pivot[k] / pivot[0];
            for m in k..SPAN {
                matrix[i + k][m - k] -= factor * pivot[m];
            }
            let known = right[i];
            right[i + k].iter_mut().zip(known).for_each(|(r, v)| *r -= factor * v);
        }
    }
    for i in (0..n).rev() {
        for k in 1..SPAN.min(n - i) {
            let known = right[i + k];
            right[i].iter_mut().zip(known).for_each(|(r, v)| *r -= matrix[i][k] * v);
        }
        right[i].iter_mut().for_each(|r| *r /= matrix[i][0]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_smooth_data_and_removes_noise() {
        let xs: Vec<f64> = (0..400).map(|i| f64::from(i) * 0.05).collect();
        let truth = |x: f64| [100.0 + 5.0 * (x * 0.5).sin(), 0.3 * x];
        let noisy: Vec<[f64; 2]> = xs
            .iter()
            .enumerate()
            .map(|(i, &x)| truth(x).map(|v| v + if i % 2 == 0 { 0.2 } else { -0.2 }))
            .collect();
        let spline = CubicSpline::fit(&xs, &noisy, &vec![1.0; xs.len()], 20).unwrap();
        for &x in &xs[20..380] {
            let (got, want) = (spline.eval(x), truth(x));
            assert!(
                (got[0] - want[0]).abs() < 0.05 && (got[1] - want[1]).abs() < 0.03,
                "{x}: {got:?} {want:?}"
            );
        }
    }

    #[test]
    fn weights_and_gaps() {
        let spline =
            CubicSpline::fit(&[0.0, 0.0, 10.0], &[[1.0], [5.0], [3.0]], &[3.0, 1.0, 1.0], 8).unwrap();
        assert!((spline.eval(0.0)[0] - 2.0).abs() < 1e-3);
        assert!((spline.eval(10.0)[0] - 3.0).abs() < 1e-3);
        assert!((0..=100).all(|i| spline.eval(f64::from(i) / 10.0)[0].abs() < 10.0));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(CubicSpline::<1>::fit(&[], &[], &[], 1).is_none());
        assert!(CubicSpline::fit(&[0.0, 0.0], &[[1.0], [2.0]], &[1.0, 1.0], 1).is_none());
        assert!(CubicSpline::fit(&[0.0, 1.0], &[[1.0], [2.0]], &[1.0, 0.0], 1).is_none());
        assert!(CubicSpline::fit(&[0.0, 1.0], &[[1.0]], &[1.0, 1.0], 1).is_none());
    }
}
