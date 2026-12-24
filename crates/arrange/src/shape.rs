//! Outlines as convex pieces, and the regions that keep two of them apart.

use std::f64::consts::PI;

use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{
    AreaOps, MultiPolygon, Point, Polygon, UNITS_PER_MM, Vector, convex_hull, cross3, triangulate,
};
use rustc_hash::FxHashMap;

/// Curved outlines are replaced by coarser ones around them, at most this far away.
const TOLERANCE: f64 = 0.1 * UNITS_PER_MM;
/// Outlines that fill their hull this well are packed as the hull.
const FILLS_HULL: f64 = 0.9;
/// Sides of the polygon that stands for a circle.
const SIDES: usize = 16;

/// A counter-clockwise convex polygon that starts at its lowest point, leftmost first. The edges thereby go around by angle,
/// starting from the direction of +x.
#[derive(Clone, Debug)]
pub struct Convex {
    start: Point,
    edges: Vec<Vector>,
}

impl Convex {
    /// `None` when the points span no area.
    pub fn new(points: impl IntoIterator<Item = Point>) -> Option<Self> {
        let hull = convex_hull(points);
        if hull.len() < 3 {
            return None;
        }
        let first = (0..hull.len()).min_by_key(|&i| (hull[i].y, hull[i].x))?;
        let edges = (first..first + hull.len()).map(|i| hull.segment(i % hull.len()).vector()).collect();
        Some(Self { start: hull[first], edges })
    }

    pub fn len(&self) -> usize {
        self.edges.len()
    }

    pub fn points(&self) -> impl Iterator<Item = Point> + '_ {
        self.edges.iter().scan(self.start, |at, &edge| Some(std::mem::replace(at, *at + edge)))
    }

    fn circle(radius: f64) -> Self {
        let corner = radius / (PI / SIDES as f64).cos();
        let at = |i: usize| {
            let angle = (2 * i) as f64 * PI / SIDES as f64 - PI / 2.0 - PI / SIDES as f64;
            Point::from_f64(DVec2::from_angle(angle) * corner)
        };
        Self { start: at(0), edges: (0..SIDES).map(|i| at((i + 1) % SIDES) - at(i)).collect() }
    }
}

/// Everywhere the origin of a shape may not be if it is to stay `gap` away from `fixed`; `mirrored` is the shape reflected at
/// its origin. This is their Minkowski sum, whose edges are those of both, sorted by direction.
pub fn no_fit(fixed: &Convex, mirrored: &Convex, gap: f64) -> Polygon {
    let circle = (gap >= 1.0).then(|| Convex::circle(gap));
    let parts = [Some(fixed), Some(mirrored), circle.as_ref()];
    let mut rest = parts.map(|p| p.map_or(&[][..], |c| &c.edges[..]));
    let mut at = parts.iter().flatten().fold(Point::ZERO, |sum, c| sum + (c.start - Point::ZERO));
    let mut points = Vec::with_capacity(rest.iter().map(|r| r.len()).sum());
    let mut last = Vector::ZERO;
    loop {
        let mut next: Option<usize> = None;
        for i in 0..rest.len() {
            if let Some(&edge) = rest[i].first()
                && next.is_none_or(|n| comes_before(edge, rest[n][0]))
            {
                next = Some(i);
            }
        }
        let Some(i) = next else { break };
        let edge = rest[i][0];
        rest[i] = &rest[i][1..];
        // Parallel edges join into one.
        if points.is_empty() || last.cross(edge) != 0 {
            points.push(at);
        }
        at += edge;
        last = edge;
    }
    Polygon { points }
}

/// Orders directions counter-clockwise from +x.
fn comes_before(a: Vector, b: Vector) -> bool {
    let lower = |v: Vector| v.y < 0 || (v.y == 0 && v.x < 0);
    match (lower(a), lower(b)) {
        (false, true) => true,
        (true, false) => false,
        _ => a.cross(b) > 0,
    }
}

/// Whether an outline is dented enough to pack others into it.
pub fn is_dented(outline: &MultiPolygon, hull: &Polygon) -> bool {
    outline.area() < FILLS_HULL * hull.area()
}

/// Convex pieces that cover the outline and little more, or just the hull if that takes more than `limit`.
pub fn cover(outline: &MultiPolygon, hull: &Polygon, limit: usize) -> Vec<Vec<Point>> {
    if limit > 1 && is_dented(outline, hull) {
        let mut tolerance = TOLERANCE;
        for _ in 0..4 {
            // Simplifying moves outlines either way, so grow them first.
            let pieces = convex_pieces(&outline.offset(tolerance).simplify(tolerance));
            if pieces.len() <= limit {
                return pieces;
            }
            tolerance *= 2.0;
        }
    }
    vec![simpler_hull(hull)]
}

/// Leaves out edges of a convex polygon by extending their neighbours until they meet.
fn simpler_hull(hull: &Polygon) -> Vec<Point> {
    let mut points: Vec<DVec2> = hull.iter().map(|p| p.as_f64()).collect();
    while points.len() > 4 {
        let n = points.len();
        let tip = |i: usize| {
            let [a, b, c, d] = [0, 1, 2, 3].map(|k| points[(i + k) % n]);
            let (u, v) = (b - a, c - d);
            let turn = u.perp_dot(v);
            // The outer edges only meet beyond the middle one when they turn by less than half a circle.
            if turn >= 0.0 {
                return None;
            }
            let meet = a + u * ((d - a).perp_dot(v) / turn);
            let height = (meet - b).perp_dot(c - b) / (c - b).length();
            (height <= TOLERANCE && (meet - b).dot(u) >= 0.0).then_some((height, meet))
        };
        let best = (0..n).filter_map(|i| Some((i, tip(i)?))).min_by(|a, b| a.1.0.total_cmp(&b.1.0));
        let Some((i, (_, meet))) = best else { break };
        points[(i + 1) % n] = meet;
        points.remove((i + 2) % n);
    }
    points.into_iter().map(Point::from_f64).collect()
}

/// Cuts an area into convex pieces: triangles, joined again where the result stays convex.
pub fn convex_pieces(area: &MultiPolygon) -> Vec<Vec<Point>> {
    let mut pieces = Vec::new();
    for region in area.iter() {
        let points = region.points();
        let triangles = triangulate(region);
        let edges = |t: usize| {
            let [a, b, c] = triangles[t];
            [(a, b), (b, c), (c, a)]
        };
        let sides: FxHashMap<(u32, u32), usize> =
            (0..triangles.len()).flat_map(|t| edges(t).map(|e| (e, t))).collect();
        let mut rings: Vec<Vec<u32>> = triangles.iter().map(|t| t.to_vec()).collect();
        // Triangles that became part of another one point to it.
        let mut owner: Vec<usize> = (0..rings.len()).collect();
        for t in 0..rings.len() {
            for (a, b) in edges(t) {
                let Some(&other) = sides.get(&(b, a)) else { continue };
                let find = |mut i: usize| {
                    while owner[i] != i {
                        i = owner[i];
                    }
                    i
                };
                let (one, two) = (find(t), find(other));
                if one == two {
                    continue;
                }
                let Some(joined) = join(&rings[one], &rings[two], (a, b), points) else { continue };
                rings[one] = joined;
                rings[two].clear();
                owner[two] = one;
            }
        }
        pieces.extend(
            rings
                .into_iter()
                .filter(|r| !r.is_empty())
                .map(|r| r.into_iter().map(|i| points[i as usize]).collect::<Vec<_>>()),
        );
    }
    pieces
}

/// Joins two rings along the edge from `a` to `b` of the first if the corners there stay convex.
fn join(one: &[u32], two: &[u32], (a, b): (u32, u32), points: &[Point]) -> Option<Vec<u32>> {
    // `one` from b around to a, then `two` between a and b.
    let from = |ring: &[u32], v: u32| {
        let i = ring.iter().position(|&r| r == v)?;
        Some(ring[i..].iter().chain(&ring[..i]).copied().collect::<Vec<_>>())
    };
    let (mut ring, other) = (from(one, b)?, from(two, a)?);
    if ring.last() != Some(&a) || other.last() != Some(&b) {
        return None;
    }
    let corner = ring.len() - 1;
    ring.extend_from_slice(&other[1..other.len() - 1]);
    let convex_at = |i: usize| {
        let at = |k: usize| points[ring[k % ring.len()] as usize];
        cross3(at(i + ring.len() - 1), at(i), at(i + 1)) >= 0
    };
    (convex_at(0) && convex_at(corner)).then_some(ring)
}

/// The convex hull of a plate as half-planes, to find where a shape lies inside it.
#[derive(Clone, Debug, Default)]
pub struct Bed {
    /// Unit normals pointing inwards, and how far along them the plate begins.
    sides: Vec<(DVec2, f64)>,
    /// A rectangle that no position leaves.
    limits: [DVec2; 2],
}

impl Bed {
    pub fn new(hull: &Polygon) -> Self {
        let bounds = hull.bounds();
        let size = bounds.size().as_f64();
        Self {
            sides: hull
                .segments()
                .map(|edge| {
                    let normal = edge.vector().normalized().perp();
                    (normal, normal.dot(edge.a.as_f64()))
                })
                .collect(),
            limits: [bounds.min.as_f64() - size, bounds.max.as_f64() + size],
        }
    }

    pub fn side_count(&self) -> usize {
        self.sides.len()
    }

    /// How far a move goes inwards from a side.
    pub fn along(&self, side: usize, by: Vector) -> f64 {
        self.sides[side].0.dot(by.as_f64())
    }

    /// How far each side of the plate has to move inwards for a shape.
    pub fn insets(&self, hull: &[Point], margin: f64) -> Vec<f64> {
        let reach = |normal: DVec2| hull.iter().map(|p| normal.dot(p.as_f64())).fold(f64::INFINITY, f64::min);
        self.sides.iter().map(|&(normal, _)| margin - reach(normal)).collect()
    }

    /// All positions at which a shape with these insets lies on the plate. `None` when there are none.
    pub fn room(&self, insets: &[f64]) -> Option<Polygon> {
        if self.sides.len() < 3 {
            return None;
        }
        let reach = insets.iter().fold(0.0, |r: f64, i| r.max(i.abs()));
        let (min, max) = (self.limits[0] - reach, self.limits[1] + reach);
        let mut points = vec![min, DVec2::new(max.x, min.y), max, DVec2::new(min.x, max.y)];
        let mut clipped = Vec::new();
        for (&(normal, begin), inset) in self.sides.iter().zip(insets) {
            let depth = |p: DVec2| normal.dot(p) - begin - inset;
            clipped.clear();
            for (i, &a) in points.iter().enumerate() {
                let b = points[(i + 1) % points.len()];
                let (from, to) = (depth(a), depth(b));
                if from >= 0.0 {
                    clipped.push(a);
                }
                if (from >= 0.0) != (to >= 0.0) {
                    clipped.push(a.lerp(b, from / (from - to)));
                }
            }
            std::mem::swap(&mut points, &mut clipped);
            if points.is_empty() {
                return None;
            }
        }
        let room = convex_hull(points.into_iter().map(Point::from_f64));
        (room.len() >= 3).then_some(room)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rslicer_geometry::{ExPolygon, PointsExt, Rect, Rotation};

    fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> Polygon {
        Rect::new(Point::new(x0, y0), Point::new(x1, y1)).into()
    }

    #[test]
    fn no_fit_of_rectangles() {
        let a = Convex::new(rect(0, 0, 100, 50).points).unwrap();
        let b = Convex::new(rect(0, 0, 10, 20).iter().map(|p| Point::new(-p.x, -p.y))).unwrap();
        assert_eq!(*no_fit(&a, &b, 0.0), *rect(-10, -20, 100, 50));
        // A gap moves the sides by exactly that much.
        assert_eq!(
            no_fit(&a, &b, 1000.0).bounds(),
            Rect::new(Point::new(-1010, -1020), Point::new(1100, 1050))
        );
    }

    #[test]
    fn no_fit_is_the_sum_of_all_points() {
        let mut a = Polygon::regular(1_000_000.0, 7);
        a.rotate(Rotation::new(0.3));
        a.translate(Vector::new(50_000, -70_000));
        let b = Polygon::regular(300_000.0, 5);
        let sums = a.iter().flat_map(|&p| b.iter().map(move |&q| p + (q - Point::ZERO)));
        let expected = convex_hull(sums);
        let mut sum =
            no_fit(&Convex::new(a.points.clone()).unwrap(), &Convex::new(b.points.clone()).unwrap(), 0.0);
        let first = sum.iter().enumerate().min_by_key(|(_, p)| **p).unwrap().0;
        sum.points.rotate_left(first);
        assert_eq!(sum, expected);
    }

    #[test]
    fn covers_are_convex_and_complete() {
        let mut ring = ExPolygon::new(Polygon::circle(3_000_000.0, 300.0));
        let mut hole = Polygon::circle(2_000_000.0, 300.0);
        hole.reverse();
        ring.push_hole(&hole);
        let mut outline = MultiPolygon::new();
        outline.push(ring.as_ref());
        let pieces: Vec<Polygon> = cover(&outline, &convex_hull(ring.contour().iter().copied()), 24)
            .into_iter()
            .map(Polygon::from)
            .collect();
        assert!(pieces.len() > 1 && pieces.len() <= 24, "{}", pieces.len());
        assert!(pieces.iter().all(|p| p.is_convex()));
        assert!(outline.difference(&pieces).is_empty());
        assert!(pieces.merged().area() < outline.area() * 1.4);

        let hull = convex_hull(ring.contour().iter().copied());
        let simple = Polygon::from(cover(&outline, &hull, 1).remove(0));
        assert!(simple.len() < 70 && simple.is_convex(), "{}", simple.len());
        assert!(hull.difference(&simple.offset(5.0)).is_empty());
        assert!(simple.area() < hull.area() * 1.01);
    }

    #[test]
    fn room_on_a_plate() {
        let bed = Bed::new(&rect(0, 0, 1000, 800));
        let part = rect(-10, 0, 90, 100);
        let room = bed.room(&bed.insets(&part, 5.0)).unwrap();
        assert_eq!(room.bounds(), Rect::new(Point::new(15, 5), Point::new(905, 695)));
        assert_eq!(bed.room(&bed.insets(&rect(0, 0, 1001, 10), 0.0)), None);
    }
}
