//! The outline of the tower: a rectangle, held up by ribs or a cone if wanted, with gaps and a brim.

use std::f64::consts::{PI, SQRT_2, TAU};
use std::ops::Range;

use rslicer_config::enums::WipeTowerWallType;
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{AreaOps, MITER, MultiPolygon, Point, Polygon, UNITS_PER_MM, units_to_mm};

/// Least depth in mm that a tower of some height needs to stand.
// Orca: WipeTower.cpp::WipeTower::min_depth_per_height
const DEPTHS: [(f64, f64); 4] = [(5.0, 5.0), (100.0, 20.0), (250.0, 40.0), (350.0, 60.0)];
const FILLET: f64 = 2.0;
const FILLET_STEPS: usize = 20;
/// Turns below this stay as they are.
const FILLET_TURN: f64 = PI / 6.0;
const CONE_STEPS: usize = 40;
/// Share of the width of the tower that its cone counts on.
const CONE_WIDTH: f64 = 0.66;

// Orca: WipeTower.cpp::WipeTower::get_limit_depth_by_height
pub(super) fn min_depth(height: f64) -> f64 {
    let next = DEPTHS.partition_point(|(h, _)| *h <= height);
    match next {
        0 => DEPTHS[0].1,
        n if n == DEPTHS.len() => DEPTHS[n - 1].1,
        n => {
            let ((h0, d0), (h1, d1)) = (DEPTHS[n - 1], DEPTHS[n]);
            d0 + (height - h0) / (h1 - h0) * (d1 - d0)
        }
    }
}

// Orca: WipeTower.cpp::WipeTower::get_auto_brim_by_height
pub(super) fn auto_brim(height: f64) -> f64 {
    (height / 100.0 * 8.0).clamp(0.0, 8.0)
}

/// The size of a tower, in mm. Its box starts at the origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Body {
    pub wall: WipeTowerWallType,
    pub width: f64,
    pub depth: f64,
    pub height: f64,
    /// From tip to tip.
    pub rib_length: f64,
    pub rib_width: f64,
    pub fillet: bool,
    /// Radians, half of the angle at the apex.
    pub cone: f64,
}

fn rectangle(a: DVec2, b: DVec2) -> Polygon {
    [a, DVec2::new(b.x, a.y), b, DVec2::new(a.x, b.y)].into_iter().map(Point::from_mm).collect()
}

fn largest(area: &MultiPolygon) -> Polygon {
    let biggest = area.iter().max_by(|a, b| a.contour().area().total_cmp(&b.contour().area()));
    biggest.map(|a| a.contour().to_polygon()).unwrap_or_default()
}

/// Rounds the corners of an outline, those that point inwards too.
// Orca: WipeTower.cpp::rounding_polygon
fn round_corners(polygon: &Polygon, radius: f64) -> Polygon {
    let n = polygon.len();
    let mut out = vec![];
    for i in 0..n {
        let [before, at, after] = [(i + n - 1) % n, i, (i + 1) % n].map(|i| polygon[i].to_mm());
        let (a, b) = (before - at, after - at);
        let turn = PI - a.angle_to(b).abs();
        if turn < FILLET_TURN {
            out.push(at);
            continue;
        }
        let half_tan = (turn / 2.0).tan();
        let reach = (radius * half_tan).min(a.length().min(b.length()) / 2.1);
        let radius = reach / half_tan;
        let (start, end) = (at + a.normalize() * reach, at + b.normalize() * reach);
        let inward = (a.normalize() + b.normalize()).normalize();
        let center = at + inward * radius.hypot(reach);
        let (from, sweep) = (start - center, (start - center).angle_to(end - center));
        out.extend(
            (0..=FILLET_STEPS)
                .map(|k| center + DVec2::from_angle(sweep * k as f64 / FILLET_STEPS as f64).rotate(from)),
        );
    }
    let mut out: Polygon = out.into_iter().map(Point::from_mm).collect();
    out.remove_duplicates();
    out
}

impl Body {
    fn center(&self) -> DVec2 {
        DVec2::new(self.width, self.depth) / 2.0
    }

    /// Radius of the cone at the bed, and how much narrower than round it is in X, so that it stays within the width.
    // Orca: WipeTower2.cpp::WipeTower2::get_wipe_tower_cone_base
    fn cone_base(&self) -> (f64, f64) {
        let radius = self.cone.tan() * self.height;
        let width = CONE_WIDTH * self.width;
        let diagonal = (width / 2.0).hypot(self.depth / 2.0);
        if radius <= diagonal || self.depth <= 0.0 {
            return (radius, 1.0);
        }
        let sin = 0.5 * self.depth / diagonal;
        let tan = self.depth / width;
        let t = (radius - diagonal) * sin;
        (radius, (0.5 * width + t / tan + t * tan) / (0.5 * width))
    }

    /// The outline at height `z` of the tower, whose box is printed for a part of its depth.
    pub fn outline(&self, rows: Range<f64>, z: f64) -> Polygon {
        let part = rectangle(DVec2::new(0.0, rows.start), DVec2::new(self.width, rows.end));
        match self.wall {
            WipeTowerWallType::Rectangle => part,
            WipeTowerWallType::Rib => self.ribs(part, z),
            WipeTowerWallType::Cone => self.with_cone(part, z),
        }
    }

    /// Ribs run along both diagonals, and get shorter towards the top.
    // Orca: WipeTower.cpp::WipeTower::generate_rib_polygon, generate_support_rib_wall
    fn ribs(&self, part: Polygon, z: f64) -> Polygon {
        let (center, half) = (self.center(), self.center());
        let left = if self.height > 0.0 { ((self.height - z) / self.height).clamp(0.0, 1.0) } else { 0.0 };
        let extra = (self.rib_length - 2.0 * half.length()).max(0.0) / 2.0 * left;
        let bar = |along: DVec2| {
            let along = along.normalize();
            let (long, wide) = (along * (half.length() + extra), along.perp() * self.rib_width / 2.0);
            let corners = [-long - wide, long - wide, long + wide, -long + wide];
            corners.into_iter().map(|c| Point::from_mm(center + c)).collect::<Polygon>()
        };
        let bars = [bar(half), bar(DVec2::new(-half.x, half.y))];
        let outline = largest(&part.union(&bars));
        if !self.fillet {
            return outline;
        }
        largest(&round_corners(&outline, FILLET).union(&part))
    }

    // Orca: WipeTower2.cpp::WipeTower2::generate_support_cone_wall
    fn with_cone(&self, part: Polygon, z: f64) -> Polygon {
        let (_, scale) = self.cone_base();
        let radius = self.cone.tan() * (self.height - z);
        if radius <= self.depth / 2.0 + 0.01 {
            return part;
        }
        let ellipse: Polygon = (0..CONE_STEPS)
            .map(|i| DVec2::from_angle(TAU * i as f64 / CONE_STEPS as f64) * radius)
            .map(|p| Point::from_mm(self.center() + DVec2::new(p.x / scale, p.y)))
            .collect();
        let strip = rectangle(DVec2::new(0.0, -radius), DVec2::new(self.width, self.depth + radius));
        largest(&part.union(&ellipse.intersection(&strip)))
    }
}

/// Length of ribs from tip to tip, for a box.
// Orca: WipeTower.cpp::WipeTower::plan_tower_new, WipeTower2.cpp::WipeTower2::plan_tower
pub(super) fn rib_length(width: f64, depth: f64, height: f64, extra: f64) -> f64 {
    let diagonal = width.hypot(depth);
    let length = (diagonal + extra).max(diagonal);
    let min = min_depth(height);
    if width.min(depth) + rslicer_geometry::EPSILON_MM < min { length.max(min * SQRT_2) } else { length }
}

/// Loops around an outline, from the inside. `spacing` is in mm.
pub(super) fn brim(outline: &Polygon, count: usize, spacing: f64) -> Vec<Polygon> {
    let grow = |i: usize| largest(&outline.offset_with(i as f64 * spacing * UNITS_PER_MM, MITER));
    (1..=count).map(grow).collect()
}

/// Walls with gaps near some points, through which the nozzle comes in. Each is an open line, or one closed loop that
/// starts near `start` if there are no gaps. In mm.
// Orca: WipeTower.cpp::contrust_gap_for_skip_points, remove_points_from_polygon
pub(super) fn with_gaps(outline: &Polygon, entries: &[DVec2], gap: f64, start: DVec2) -> Vec<Vec<DVec2>> {
    let points: Vec<DVec2> = outline.iter().map(|p| p.to_mm()).collect();
    let n = points.len();
    if n < 3 {
        return vec![];
    }
    let middle = units_to_mm(outline.bounds().center().x);
    // Distance along the outline up to each corner.
    let mut at = vec![0.0];
    for i in 0..n {
        at.push(at[i] + points[i].distance(points[(i + 1) % n]));
    }
    let length = at[n];
    let mut gaps: Vec<[f64; 2]> = vec![];
    for entry in entries {
        let side = if entry.x < middle { -1.0 } else { 1.0 };
        let hits = (0..n).filter_map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            if (a.y > entry.y) == (b.y > entry.y) {
                return None;
            }
            let t = (entry.y - a.y) / (b.y - a.y);
            let distance = side * (a.x + t * (b.x - a.x) - entry.x);
            (distance > -gap).then_some((distance, at[i] + t * (at[i + 1] - at[i])))
        });
        if let Some((_, s)) = hits.min_by(|a, b| a.0.total_cmp(&b.0)) {
            let [a, b] = [s - gap / 2.0, s + gap / 2.0];
            // Cut at the seam.
            if a < 0.0 {
                gaps.extend([[a + length, length], [0.0, b]]);
            } else if b > length {
                gaps.extend([[a, length], [0.0, b - length]]);
            } else {
                gaps.push([a, b]);
            }
        }
    }
    if gaps.is_empty() {
        let first = (0..n)
            .min_by(|a, b| points[*a].distance_squared(start).total_cmp(&points[*b].distance_squared(start)));
        let first = first.unwrap_or(0);
        return vec![(0..=n).map(|i| points[(first + i) % n]).collect()];
    }
    gaps.sort_by(|a, b| a[0].total_cmp(&b[0]));
    gaps.dedup_by(|next, last| {
        let joins = next[0] <= last[1];
        if joins {
            last[1] = last[1].max(next[1]);
        }
        joins
    });
    let point_at = |s: f64| {
        let i = at.partition_point(|a| *a <= s).clamp(1, n) - 1;
        let t = (s - at[i]) / (at[i + 1] - at[i]).max(1e-9);
        points[i].lerp(points[(i + 1) % n], t)
    };
    let count = gaps.len();
    let line = |i: usize| {
        let from = gaps[i][1];
        let to = if i + 1 < count { gaps[i + 1][0] } else { gaps[0][0] + length };
        if to - from < 0.1 {
            return None;
        }
        let mut out = vec![point_at(from % length)];
        let corners = (0..2 * n).map(|k| (at[k % n] + if k < n { 0.0 } else { length }, points[k % n]));
        out.extend(corners.filter(|(s, _)| *s > from + 1e-6 && *s < to - 1e-6).map(|(_, p)| p));
        out.push(point_at(to % length));
        Some(out)
    };
    (0..count).filter_map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(wall: WipeTowerWallType) -> Body {
        Body {
            wall,
            width: 35.0,
            depth: 20.0,
            height: 100.0,
            rib_length: 50.0,
            rib_width: 8.0,
            fillet: false,
            cone: 12.5f64.to_radians(),
        }
    }

    fn size(p: &Polygon) -> DVec2 {
        p.bounds().size().to_mm()
    }

    #[test]
    fn depth_follows_the_height() {
        assert_eq!([1.0, 5.0, 100.0, 175.0, 900.0].map(min_depth), [5.0, 5.0, 20.0, 30.0, 60.0]);
        assert_eq!([-1.0, 50.0, 300.0].map(auto_brim), [0.0, 4.0, 8.0]);
    }

    #[test]
    fn cone_bulges_over_the_depth_only() {
        let body = body(WipeTowerWallType::Cone);
        let base = body.outline(0.0..20.0, 0.0);
        let size0 = size(&base);
        assert!((size0.y - 44.3).abs() < 0.3 && (size0.x - 35.0).abs() < 0.01, "{size0}");
        assert_eq!(body.outline(0.0..20.0, 99.0).len(), 4);
    }

    #[test]
    fn ribs_taper_off() {
        let body = body(WipeTowerWallType::Rib);
        let areas = [0.0, 50.0, 100.0].map(|z| body.outline(0.0..20.0, z).area());
        assert!(areas[0] > areas[1] && areas[1] > areas[2]);
        let round = Body { fillet: true, ..body }.outline(0.0..20.0, 0.0);
        assert!(round.len() > 40 && round.area().is_finite());
        assert!((round.area() / areas[0] - 1.0).abs() < 0.05);
    }

    #[test]
    fn gaps_open_the_wall() {
        let square = rectangle(DVec2::ZERO, DVec2::splat(20.0));
        let whole = with_gaps(&square, &[], 2.0, DVec2::splat(19.0));
        assert_eq!((whole.len(), whole[0].len(), whole[0][0]), (1, 5, DVec2::splat(20.0)));
        let length = |lines: &[Vec<DVec2>]| -> f64 {
            lines.iter().flat_map(|l| l.windows(2)).map(|w| w[0].distance(w[1])).sum()
        };
        let one = with_gaps(&square, &[DVec2::new(1.0, 5.0)], 2.0, DVec2::ZERO);
        assert_eq!(one.len(), 1);
        assert!((length(&one) - 78.0).abs() < 1e-6);
        // One of two gaps lies across the corner that the outline starts at, and two overlap.
        let entries = [DVec2::new(0.5, 0.2), DVec2::new(19.0, 9.0), DVec2::new(19.0, 10.0)];
        let two = with_gaps(&square, &entries, 2.0, DVec2::ZERO);
        assert_eq!(two.len(), 2);
        assert!((length(&two) - 75.0).abs() < 1e-6, "{}", length(&two));
    }

    #[test]
    fn short_towers_need_short_ribs() {
        // Orca: test_wipe_tower_estimate.cpp
        let side = |w: f64, d: f64, h: f64| rib_length(w, d, h, 0.0) / SQRT_2 + 8.0 / SQRT_2;
        assert!((side(30.0, 30.0, 5.0) - (30.0 + 8.0 / SQRT_2)).abs() < 1e-9);
        assert!((side(5.0, 5.0, 90.0) - (min_depth(90.0) + 8.0 / SQRT_2)).abs() < 1e-9);
    }
}
