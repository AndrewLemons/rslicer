use crate::{EPSILON, Point, Polygon, Vector, mm_to_units};

/// A ring under edit: a circular doubly linked list over a growing array.
struct LinkedRing {
    points: Vec<Point>,
    next: Vec<usize>,
    previous: Vec<usize>,
    done: Vec<bool>,
    len: usize,
}

impl LinkedRing {
    fn new(points: Vec<Point>) -> Self {
        let n = points.len();
        Self {
            points,
            next: (0..n).map(|i| (i + 1) % n).collect(),
            previous: (0..n).map(|i| (i + n - 1) % n).collect(),
            done: vec![false; n],
            len: n,
        }
    }

    /// Removes a corner and returns the next one.
    fn remove(&mut self, i: usize) -> usize {
        let (previous, next) = (self.previous[i], self.next[i]);
        self.next[previous] = next;
        self.previous[next] = previous;
        self.len -= 1;
        next
    }

    /// Inserts a finished corner before `i`.
    fn insert_before(&mut self, i: usize, p: Point) {
        let (new, previous) = (self.points.len(), self.previous[i]);
        self.points.push(p);
        self.previous.push(previous);
        self.next.push(i);
        self.done.push(true);
        self.next[previous] = new;
        self.previous[i] = new;
        self.len += 1;
    }

    fn collect(&self, from: usize) -> Vec<Point> {
        std::iter::successors(Some(from), |&i| Some(self.next[i]))
            .take(self.len)
            .map(|i| self.points[i])
            .collect()
    }
}

/// How far a side of a crack has been followed.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Open,
    /// Going on would cut into the area.
    Blocked,
    /// The next corner is more than the width away.
    Wide,
}

/// Bridges sharp inward corners and cracks narrower than `width` units with short edges. The area only grows, by filling.
///
/// Works on contours; on holes it closes narrow outward spikes. A hole that is narrow everywhere becomes empty.
// Orca: MutablePolygon.cpp::smooth_outward, after Cura's ConstPolygonRef::smooth_outward
pub fn fill_narrow_corners(polygon: &mut Polygon, width: f64) {
    let width_sq = width * width;
    let slightly_wider_sq = (width + f64::from(EPSILON)).powi(2);
    let mut points = std::mem::take(&mut polygon.points);
    let duplicate_sq = i64::from(mm_to_units(0.01)).pow(2);
    points.dedup_by(|b, a| a.distance_sq(*b) < duplicate_sq);
    while points.len() > 1 && points[0].distance_sq(points[points.len() - 1]) < duplicate_sq {
        points.pop();
    }
    if points.len() < 3 {
        return;
    }

    let mut ring = LinkedRing::new(points);
    let mut corner = 0;
    while ring.len > 2 && !ring.done[corner] {
        ring.done[corner] = true;
        let (before, after) = (ring.previous[corner], ring.next[corner]);
        let p = ring.points[corner];
        let (v, w) = (ring.points[before] - p, ring.points[after] - p);
        let current = std::mem::replace(&mut corner, after);
        let (dot, v_sq, w_sq) = (v.dot(w) as f64, v.length_sq() as f64, w.length_sq() as f64);
        // Leave corners that turn outwards, and those wider than 135°.
        if v.cross(w) <= 0 || !(dot > 0.0 || 2.0 * dot * dot < v_sq * w_sq) {
            continue;
        }
        let gap_sq = ring.points[before].distance_sq(ring.points[after]) as f64;
        ring.remove(current);
        if gap_sq < width_sq {
            match fill_crack(&mut ring, p, before, after, width) {
                Some(next) => corner = next,
                None => break,
            }
        } else if gap_sq > slightly_wider_sq {
            for q in cut_corner(p, v, w, width).into_iter().flatten() {
                ring.insert_before(after, q);
            }
        }
    }
    let points = ring.collect(corner);
    let filled = match points[..] {
        [a, b, c] => is_narrow_hole([a, b, c], width_sq),
        _ => points.len() < 3,
    };
    if !filled {
        polygon.points = points;
    }
}

/// Points replacing corner `p` with arms `v` and `w`, so that the new edge is `width` long and leans equally on both
/// arms. A short arm goes entirely and the long one is cut to match.
fn cut_corner(p: Point, v: Vector, w: Vector, width: f64) -> [Option<Point>; 2] {
    let (v, w) = (v.as_f64(), w.as_f64());
    let swapped = v.length_squared() > w.length_squared();
    let (short, long) = if swapped { (w, v) } else { (v, w) };
    let (short_length, long_length) = (short.length(), long.length());
    let bisector = short / short_length + long / long_length;
    // Distance of the end of the short arm to the bisector.
    let reach_sq = short_length * short_length - short.dot(bisector).powi(2) / bisector.length_squared();
    let on = |arm: glam::DVec2, t: f64| Some(Point::from_f64(p.as_f64() + arm * t));
    if reach_sq < f64::from(EPSILON).powi(2) {
        return [None, None];
    }
    if reach_sq < 0.25 * width * width + f64::from(EPSILON) {
        // The second point of the long arm at `width` from the end of the short one.
        let b = short.dot(long);
        let a = long_length * long_length;
        let root = (b * b - a * (short_length * short_length - width * width)).max(0.0).sqrt();
        return [on(long, ((b + root) / a).clamp(0.0, 1.0)), None];
    }
    let t = (0.25 * width * width / reach_sq).sqrt();
    let (on_short, on_long) = (on(short, t), on(long, t * short_length / long_length));
    if swapped { [on_long, on_short] } else { [on_short, on_long] }
}

/// Follows a crack outwards from a removed tip while the sides stay closer than `width`, dropping their corners, then
/// trims the opening to that width. Returns the corner to go on with, or `None` when nothing is left to simplify.
fn fill_crack(
    ring: &mut LinkedRing,
    tip: Point,
    mut left: usize,
    mut right: usize,
    width: f64,
) -> Option<usize> {
    let width_sq = width * width;
    let nearly_sq = (width - f64::from(EPSILON)).powi(2);
    let mut gap_sq = ring.points[left].distance_sq(ring.points[right]) as f64;
    let mut wider_gap_sq = 0.0;
    let (mut backward, mut forward) = (Side::Open, Side::Open);
    while ring.len >= 3 {
        let (p, q) = (ring.points[left], ring.points[right]);
        let (p_next, q_next) = (ring.points[ring.previous[left]], ring.points[ring.next[right]]);
        if forward == Side::Wide && backward == Side::Wide {
            // Each side alone is too far, but stepping both can still be narrow.
            let d = p_next.distance_sq(q_next) as f64;
            if d > width_sq {
                wider_gap_sq = d;
                break;
            }
            left = step_back(ring, left);
            right = ring.remove(right);
            if ring.len <= 2 {
                return None;
            }
            (backward, forward, gap_sq) = (Side::Open, Side::Open, d);
        } else if forward != Side::Open && backward != Side::Open {
            break;
        } else if forward == Side::Open && (backward != Side::Open || q.distance_sq(tip) < p.distance_sq(tip))
        {
            let d = q_next.distance_sq(p) as f64;
            if (q - p).cross(q_next - p) > 0 {
                forward = Side::Blocked;
            } else if d > width_sq {
                (forward, wider_gap_sq) = (Side::Wide, d);
            } else {
                right = ring.remove(right);
                gap_sq = d;
            }
        } else {
            let d = p_next.distance_sq(q) as f64;
            if (p_next - q).cross(p - q) > 0 {
                backward = Side::Blocked;
            } else if d > width_sq {
                (backward, wider_gap_sq) = (Side::Wide, d);
            } else {
                left = step_back(ring, left);
                gap_sq = d;
            }
        }
    }
    if ring.len <= 3 {
        if ring.len < 3 || (forward == Side::Wide && backward == Side::Wide) {
            ring.len = 0;
        }
        return None;
    }

    if (forward == Side::Blocked && backward == Side::Blocked) || gap_sq > nearly_sq {
        // The last bridge is the right one.
    } else if wider_gap_sq < nearly_sq {
        if backward == Side::Wide {
            ring.remove(left);
        }
        if forward == Side::Wide {
            right = ring.remove(right);
        }
        if ring.len <= 2 {
            return None;
        }
    } else {
        let (p, q) = (ring.points[left], ring.points[right]);
        let (p_next, q_next) = (ring.points[ring.previous[left]], ring.points[ring.next[right]]);
        if forward == Side::Wide && backward == Side::Wide {
            // The crack widens on both sides: move both ends out until they are `width` apart.
            let gap = gap_sq.sqrt();
            let t = ((width - gap) / (wider_gap_sq.sqrt() - gap)).clamp(0.0, 1.0);
            ring.points[left] = p.lerp(p_next, t);
            ring.points[right] = q.lerp(q_next, t);
        } else if forward == Side::Wide {
            ring.points[right] = q.lerp(q_next, exit_parameter(q, q_next, p, width));
        } else {
            ring.points[left] = p.lerp(p_next, exit_parameter(p, p_next, q, width));
        }
    }
    Some(right)
}

/// Removes `left` and returns the corner before it.
fn step_back(ring: &mut LinkedRing, left: usize) -> usize {
    let next = ring.remove(left);
    ring.previous[next]
}

/// Where the segment from `a` (inside) to `b` (outside) leaves the circle around `center`.
fn exit_parameter(a: Point, b: Point, center: Point, radius: f64) -> f64 {
    let (v, d) = ((b - a).as_f64(), (a - center).as_f64());
    let (a, b, c) = (v.length_squared(), d.dot(v), d.length_squared() - radius * radius);
    ((-b + (b * b - a * c).max(0.0).sqrt()) / a).clamp(0.0, 1.0)
}

/// Whether a triangle is clockwise and lower than the width over its longest side.
fn is_narrow_hole([a, b, c]: [Point; 3], width_sq: f64) -> bool {
    let twice_area = crate::cross3(a, b, c) as f64;
    let longest_sq = a.distance_sq(b).max(b.distance_sq(c)).max(c.distance_sq(a)) as f64;
    twice_area < 0.0 && twice_area * twice_area / longest_sq < width_sq
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Ring;

    const MM: i32 = 100_000;

    fn smoothed(coords: &[(i32, i32)], width_mm: f64) -> Polygon {
        let mut p: Polygon = coords.iter().map(|&(x, y)| Point::new(x * MM, y * MM)).collect();
        fill_narrow_corners(&mut p, width_mm * f64::from(MM));
        p
    }

    fn area_mm2(ring: &Ring) -> f64 {
        ring.area() / f64::from(MM).powi(2)
    }

    // Orca: test_mutable_polygon.cpp
    #[test]
    fn convex_shapes_do_not_change() {
        let square = smoothed(&[(0, 0), (10, 0), (10, 10), (0, 10)], 2.0);
        assert_eq!((area_mm2(&square), square.len()), (100.0, 4));
        assert_eq!(area_mm2(&smoothed(&[(0, 0), (10, 0), (0, 10)], 10.0)), 50.0);
    }

    #[test]
    fn inner_corner_is_cut_with_an_edge_of_the_width() {
        let l = smoothed(&[(0, 0), (10, 0), (10, 5), (5, 5), (5, 10), (0, 10)], 2.0);
        assert_eq!(l.len(), 7);
        let filled = area_mm2(&l) - 75.0;
        assert!((filled - 1.0).abs() < 1e-3, "right triangle with hypotenuse 2: {filled}");
        assert!(l.segments().any(|s| (s.length() - 2.0 * f64::from(MM)).abs() < 5.0));
    }

    #[test]
    fn cracks_are_filled_to_the_opening() {
        // A slit up to 1 mm wide and 8 mm deep in a 20 mm square.
        let slot = [(0, 0), (20, 0), (20, 20), (11, 20), (10, 12), (10, 20), (0, 20)];
        assert!((area_mm2(&smoothed(&slot, 2.0)) - 400.0).abs() < 1e-3);
        assert!((area_mm2(&smoothed(&slot, 0.5)) - 397.0).abs() < 0.02, "filled up to half of its depth");
        // A wedge is filled up to where it is 2 mm wide.
        let wedge = [(0, 0), (20, 0), (20, 20), (14, 20), (10, 10), (6, 20), (0, 20)];
        let filled = area_mm2(&smoothed(&wedge, 2.0)) - 360.0;
        assert!((filled - 2.5).abs() < 1e-2, "{filled}");
    }

    #[test]
    fn narrow_holes_vanish() {
        assert!(smoothed(&[(0, 0), (0, 5), (10, 0)], 10.0).is_empty());
        assert!(smoothed(&[(0, 0), (5, 1), (10, 0)], 2.0).is_empty());
        assert!(!smoothed(&[(0, 0), (0, 10), (10, 10), (10, 0)], 2.0).is_empty());
        assert!(smoothed(&[(0, 0), (1, 1)], 2.0).is_empty());
    }

    #[test]
    fn never_shrinks_the_area() {
        for seed in 1..300i32 {
            let points: Vec<(i32, i32)> = (0..24)
                .map(|i| {
                    let radius =
                        6 + (seed.wrapping_mul(7919).wrapping_add(i * i * 131 + i * 17)).rem_euclid(14);
                    let p = glam::DVec2::from_angle(f64::from(i) * std::f64::consts::TAU / 24.0)
                        * f64::from(radius);
                    (p.x.round() as i32, p.y.round() as i32)
                })
                .collect();
            let before: Polygon = points.iter().map(|&(x, y)| Point::new(x * MM, y * MM)).collect();
            let after = smoothed(&points, 3.0);
            assert!(after.area() >= before.area() - 1e6, "{seed}: {} {}", before.area(), after.area());
        }
    }
}
