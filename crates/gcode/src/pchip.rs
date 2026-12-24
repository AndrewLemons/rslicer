/// A smooth curve through points that never overshoots them (piecewise cubic Hermite interpolation).
// Orca: GCode/PchipInterpolatorHelper.cpp
#[derive(Clone, Debug)]
pub(crate) struct Pchip {
    points: Vec<[f64; 2]>,
    slopes: Vec<f64>,
}

impl Pchip {
    /// `None` for fewer than two points, or if two have the same x.
    pub fn new(mut points: Vec<[f64; 2]>) -> Option<Self> {
        points.sort_by(|a, b| a[0].total_cmp(&b[0]));
        if points.len() < 2 || points.array_windows().any(|[a, b]| b[0] - a[0] <= 0.0) {
            return None;
        }
        let pieces: Vec<[f64; 2]> =
            points.array_windows().map(|[a, b]| [b[0] - a[0], (b[1] - a[1]) / (b[0] - a[0])]).collect();
        let mut slopes = vec![pieces[0][1]];
        slopes.extend(pieces.array_windows().map(|[[h0, d0], [h1, d1]]| {
            if d0 * d1 <= 0.0 {
                return 0.0;
            }
            let (w0, w1) = (2.0 * h1 + h0, h1 + 2.0 * h0);
            (w0 + w1) / (w0 / d0 + w1 / d1)
        }));
        slopes.push(pieces[pieces.len() - 1][1]);
        Some(Self { points, slopes })
    }

    /// The largest x that has a point.
    pub fn end(&self) -> f64 {
        self.points[self.points.len() - 1][0]
    }

    /// Outside of the points, the curve is flat.
    pub fn at(&self, x: f64) -> f64 {
        let next = self.points.partition_point(|p| p[0] < x);
        if next == 0 {
            return self.points[0][1];
        }
        let Some(&[x1, y1]) = self.points.get(next) else { return self.points[next - 1][1] };
        let [x0, y0] = self.points[next - 1];
        let h = x1 - x0;
        let t = (x - x0) / h;
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * y0
            + (t3 - 2.0 * t2 + t) * h * self.slopes[next - 1]
            + (3.0 * t2 - 2.0 * t3) * y1
            + (t3 - t2) * h * self.slopes[next]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_through_points_without_overshooting() {
        let curve = Pchip::new(vec![[2.0, 1.0], [0.0, 0.0], [1.0, 0.9], [4.0, 1.0]]).unwrap();
        for (x, y) in [(-1.0, 0.0), (0.0, 0.0), (1.0, 0.9), (2.0, 1.0), (3.0, 1.0), (9.0, 1.0)] {
            assert!((curve.at(x) - y).abs() < 1e-12, "{x}: {}", curve.at(x));
        }
        let mut last = 0.0;
        for i in 0..=200 {
            let y = curve.at(f64::from(i) * 0.01);
            assert!((last..=1.0).contains(&y));
            last = y;
        }
        assert!(Pchip::new(vec![[0.0, 1.0]]).is_none());
        assert!(Pchip::new(vec![[0.0, 1.0], [0.0, 2.0]]).is_none());
    }
}
