//! Where a new site falls on the beach line.
//!
//! The beach line at sweep position `x` is a chain of arcs, each the set of points equidistant from a site and the line.
//! Two neighbouring arcs meet at a break point. All questions here are decided exactly: `f64` first, integers when the
//! difference is within its error.

use rslicer_primitives::{Point, Vector};

use crate::exact::{Int, root3};
use crate::site::{Site, SiteRecord, SiteRef};

/// Relative error bound of the `f64` distances below, with a generous margin.
const RELATIVE_ERROR: f64 = 32.0 * f64::EPSILON;

/// Whether the break point between arcs `left` and `right` comes before the arc hit by a horizontal ray that runs left from
/// the new site at `p`.
pub fn break_is_before(sites: &[SiteRecord], left: SiteRef, right: SiteRef, p: Point) -> bool {
    let newer = &sites[left.index().max(right.index()) as usize];
    if newer.start.x < p.x {
        return ray_hits_right(&left.load(sites), &right.load(sites), p);
    }
    // The newer site sits on the sweep line too: its arc is still a horizontal ray, so compare heights.
    let (y, starts_segment) = if left.index() > right.index() {
        // Break above the newer site. A vertical segment covers a range of heights, known from its lower end up.
        (if newer.is_segment() && newer.start.x == newer.end.x { newer.end.y } else { newer.start.y }, false)
    } else {
        (newer.start.y, left != right)
    };
    if y != p.y {
        return y < p.y;
    }
    starts_segment && !newer.is_segment()
}

fn ray_hits_right(left: &Site, right: &Site, p: Point) -> bool {
    match (left.is_segment(), right.is_segment()) {
        (false, false) => {
            // The ray crosses the bisector of the infinite parabolas twice; rule out the wrong crossing first.
            if left.a.x > right.a.x && p.y <= left.a.y {
                return false;
            }
            if left.a.x < right.a.x && p.y >= right.a.y {
                return true;
            }
            if left.a.x == right.a.x {
                return i64::from(left.a.y) + i64::from(right.a.y) < 2 * i64::from(p.y);
            }
            is_closer(left, right, p)
        }
        (false, true) => point_segment(left, right, p, false).unwrap_or_else(|| is_closer(left, right, p)),
        (true, false) => point_segment(right, left, p, true).unwrap_or_else(|| is_closer(left, right, p)),
        (true, true) if left.index == right.index => left.direction().cross(p - left.a) > 0,
        (true, true) => is_closer(left, right, p),
    }
}

/// The cases of a point and a segment arc in which distances do not decide, because the ray misses the segment's arc or the
/// parabolas cross twice. `segment_first` tells that the segment is the left arc.
fn point_segment(point: &Site, segment: &Site, p: Point, segment_first: bool) -> Option<bool> {
    let d = segment.direction();
    if d.cross(p - segment.a) >= 0 {
        return Some(!segment.reversed);
    }
    let to_p = p - point.a;
    if segment.is_vertical() {
        return match segment_first {
            false if to_p.y < 0 => Some(false),
            true if to_p.y > 0 => Some(true),
            _ => None,
        };
    }
    if d.cross(to_p) > 0 {
        return match (segment.reversed, segment_first) {
            (false, true) => Some(true),
            (true, false) => Some(false),
            _ => None,
        };
    }
    let (dx, dy) = (i128::from(to_p.x), i128::from(to_p.y));
    let l = i128::from(d.x) * (dy * dy - dx * dx);
    let r = 2 * i128::from(d.y) * dx * dy;
    if l != r && (l > r) != segment_first { Some(segment_first) } else { None }
}

/// Compares the distances from `p` to both arcs along the ray.
fn is_closer(left: &Site, right: &Site, p: Point) -> bool {
    let (l, r) = (arc_distance(left, p), arc_distance(right, p));
    if (l - r).abs() > RELATIVE_ERROR * (l.abs() + r.abs()) {
        return l < r;
    }
    let (l, r) = (Fraction::new(left, p), Fraction::new(right, p));
    // l.n / (l.whole + l.root √l.square) < r.n / (r.whole + r.root √r.square), denominators positive.
    let difference = root3(
        [
            &(&l.numerator * r.root),
            &-(&r.numerator * l.root),
            &(&l.numerator * r.whole - &r.numerator * l.whole),
        ],
        [&Int::from(r.square), &Int::from(l.square), &Int::from(1i64)],
    );
    difference.signum() < 0
}

/// Signed distance from `p` to the arc of `site`, measured along the horizontal ray; negative towards the left.
fn arc_distance(site: &Site, p: Point) -> f64 {
    let to_site = site.a - p;
    if !site.is_segment() {
        return to_site.length_sq() as f64 / (2 * to_site.x) as f64;
    }
    if site.is_vertical() {
        return to_site.x as f64 * 0.5;
    }
    let d = site.direction();
    let length = d.length();
    // 1 / (d.y + length), without cancellation.
    let k = if d.y >= 0 { 1.0 / (d.y as f64 + length) } else { (length - d.y as f64) / (d.x * d.x) as f64 };
    k * d.cross(p - site.a) as f64
}

/// The same distance in exact form: `numerator / (whole + root √square)`.
struct Fraction {
    numerator: Int,
    whole: i64,
    root: i64,
    square: i64,
}

impl Fraction {
    fn new(site: &Site, p: Point) -> Self {
        let to_site: Vector = site.a - p;
        let (numerator, whole, root, square) = if !site.is_segment() {
            (-to_site.length_sq(), -2 * to_site.x, 0, 0)
        } else if site.is_vertical() {
            (to_site.x, 2, 0, 0)
        } else {
            let d = site.direction();
            (d.cross(p - site.a), d.y, 1, d.length_sq())
        };
        Self { numerator: numerator.into(), whole, root, square }
    }
}
