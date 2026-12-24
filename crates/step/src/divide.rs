//! Turns edges into straight pieces, once for all faces that share them.

use rslicer_geometry::glam::DVec3;

use crate::budget::Budget;
use crate::curve::Curve;
use crate::error::{StepError, What};
use crate::limits;

/// How closely triangles follow surfaces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    /// The largest distance in mm.
    pub deflection: f64,
    /// The largest angle between neighbours, in radians.
    pub angle: f64,
}

impl Default for Quality {
    /// Orca: STEP.hpp::load_step
    fn default() -> Self {
        Self { deflection: 0.003, angle: 0.5 }
    }
}

impl Quality {
    /// For edges that have to be closer to their curves, as their faces are very thin.
    pub fn finer(self, level: u8) -> Self {
        Self {
            deflection: self.deflection * 0.25f64.powi(i32::from(level)),
            angle: self.angle * 0.5f64.powi(i32::from(level)),
        }
    }

    /// The angle that a piece of a circle may cover.
    pub fn arc(&self, radius: f64) -> f64 {
        let by_distance = 2.0 * (1.0 - self.deflection / radius).clamp(-1.0, 1.0).acos();
        by_distance.clamp(1e-6, self.angle)
    }
}

/// Points between the ends of an edge.
pub fn divide(
    curve: Option<&(std::sync::Arc<Curve>, [f64; 2])>,
    ends: [DVec3; 2],
    quality: Quality,
    level: u8,
    budget: &Budget,
) -> Result<Result<Vec<DVec3>, What>, StepError> {
    let points = inner(curve, ends, quality, level);
    if let Ok(points) = &points {
        budget.edge_points(points.len())?;
    }
    Ok(points)
}

fn inner(
    curve: Option<&(std::sync::Arc<Curve>, [f64; 2])>,
    ends: [DVec3; 2],
    quality: Quality,
    level: u8,
) -> Result<Vec<DVec3>, What> {
    let quality = quality.finer(level);
    let least = 1usize << level;
    let evenly = |count: usize, at: &dyn Fn(f64) -> DVec3| {
        if count > limits::CURVE_POINTS {
            return Err(What::TooLarge("the number of points of an edge at this deflection"));
        }
        Ok((1..count).map(|i| at(i as f64 / count as f64)).collect())
    };
    let Some((curve, [start, end])) = curve else {
        return evenly(least, &|t| ends[0].lerp(ends[1], t));
    };
    let (start, end) = (*start, *end);
    if let Curve::Ellipse { radii: [a, b], .. } = **curve
        && a == b
    {
        // At least three pieces for a whole circle, whatever the quality.
        let count = ((end - start).abs() / quality.arc(a).min(2.0) - 1e-9).ceil().max(1.0) as usize;
        return evenly(count.max(least), &|t| curve.eval(start + (end - start) * t).0);
    }
    let period = curve.period();
    let mut breaks = vec![start];
    let mut smooth = Vec::new();
    let (low, high) = (start.min(end), start.max(end));
    // Those of the turn before and after too, as an edge can cross where a closed curve starts.
    for turn in [-1.0, 0.0, 1.0] {
        if turn != 0.0 && period.is_none() {
            continue;
        }
        for (t, sharp) in curve.breaks() {
            let t = t + turn * period.unwrap_or(0.0);
            let margin = 1e-9 * (high - low);
            if t > low + margin && t < high - margin {
                if sharp { breaks.push(t) } else { smooth.push(t) }
            }
        }
    }
    breaks.push(end);
    let order = |a: &f64, b: &f64| if start < end { a.total_cmp(b) } else { b.total_cmp(a) };
    breaks.sort_by(order);
    breaks.dedup();
    smooth.sort_by(f64::total_cmp);
    let between = |a: f64, b: f64| {
        let count = |t: f64| smooth.partition_point(|s| *s < t);
        count(a.max(b)) - count(a.min(b))
    };

    let mut points = Vec::new();
    for (index, piece) in breaks.windows(2).enumerate() {
        if index > 0 {
            points.push(curve.eval(piece[0]).0);
        }
        // Parts still to do, the next one last.
        let first = least.max(if ends[0] == ends[1] { 3 } else { 1 });
        let step = (piece[1] - piece[0]) / first as f64;
        let at = |i: usize| if i == first { piece[1] } else { piece[0] + step * i as f64 };
        let mut parts: Vec<(f64, f64, u8)> = (0..first).rev().map(|i| (at(i), at(i + 1), 0)).collect();
        while let Some((a, b, depth)) = parts.pop() {
            if depth < 40 && !is_straight(curve, a, b, between(a, b), &quality) {
                let middle = (a + b) / 2.0;
                parts.push((middle, b, depth + 1));
                parts.push((a, middle, depth + 1));
                continue;
            }
            if b != piece[1] {
                points.push(curve.eval(b).0);
            }
            if points.len() > limits::CURVE_POINTS {
                return Err(What::TooLarge("the number of points of an edge at this deflection"));
            }
        }
    }
    Ok(points)
}

fn is_straight(curve: &Curve, a: f64, b: f64, bends: usize, quality: &Quality) -> bool {
    let ((p, from), (q, to)) = (curve.eval(a), curve.eval(b));
    let chord = q - p;
    let probes = (2 * bends + 3).min(33);
    // Whether the curve goes back and forth, or is longer than it seems.
    let mut farthest = chord.length();
    for i in 1..=probes {
        let r = curve.eval(a + (b - a) * i as f64 / (probes + 1) as f64).0 - p;
        let along = (r.dot(chord) / chord.length_squared().max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
        if (r - chord * along).length() > quality.deflection {
            return false;
        }
        farthest = farthest.max(r.length());
    }
    // Tiny pieces can turn as they like.
    farthest < quality.deflection
        || from.angle_between(to) <= quality.angle
        || !from.angle_between(to).is_finite()
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::sync::Arc;

    use super::*;
    use crate::curve::Frame;

    #[test]
    fn pieces_stay_close_and_are_no_more_than_needed() {
        let ellipse = Curve::Ellipse { frame: Frame::WORLD, radii: [10.0, 4.0] };
        let circle = Curve::Ellipse { frame: Frame::WORLD, radii: [10.0, 10.0] };
        for (curve, most) in [(ellipse, 260), (circle, 129)] {
            let edge = (Arc::new(curve), [TAU, 0.0]);
            let end = edge.0.eval(0.0).0;
            let points = inner(Some(&edge), [end; 2], Quality::default(), 0).unwrap();
            assert!((100..most).contains(&points.len()), "{}", points.len());
            let all: Vec<_> = std::iter::once(end).chain(points).chain([end]).collect();
            for pair in all.windows(2) {
                let middle = (pair[0] + pair[1]) / 2.0;
                let near = edge.0.eval(edge.0.nearest(middle)).0;
                assert!((near - middle).length() < 0.0031);
            }
        }
    }

    #[test]
    fn asks_for_too_much_are_refused() {
        let edge = (Arc::new(Curve::Ellipse { frame: Frame::WORLD, radii: [1e6, 1e6] }), [0.0, TAU]);
        let quality = Quality { deflection: 1e-9, angle: 0.5 };
        assert!(inner(Some(&edge), [DVec3::X; 2], quality, 0).is_err());
        let edge = (Arc::new(Curve::Hyperbola { frame: Frame::WORLD, radii: [1e6, 1e6] }), [-10.0, 10.0]);
        assert!(inner(Some(&edge), [DVec3::X, DVec3::Y], quality, 0).is_err());
    }
}
