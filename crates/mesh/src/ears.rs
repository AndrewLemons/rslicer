//! An exact triangulation for the outlines that the fast one gets wrong.
//!
//! The fast one never fails, but where many points lie in line or outlines touch themselves it now and then covers a corner
//! twice or an area outside. This one takes longer and decides everything with exact arithmetic.

use rslicer_geometry::{Point, cross3};

/// The time grows with the square of the number of points or faster.
const MAX_POINTS: usize = 3000;

/// Triangulates an outline with holes. The triangles number the points through all rings.
///
/// The first ring is counter-clockwise and the holes are clockwise. `None` if the rings cross.
pub(crate) fn clip_ears(rings: &[&[Point]]) -> Option<Vec<[u32; 3]>> {
    let points = rings.concat();
    if points.len() > MAX_POINTS || rings.first()?.len() < 3 {
        return None;
    }
    let at = |i: u32| points[i as usize];
    let mut first = rings[0].len() as u32;
    let mut outline: Vec<u32> = (0..first).collect();
    let mut holes: Vec<Vec<u32>> = Vec::new();
    for ring in &rings[1..] {
        holes.push((first..first + ring.len() as u32).collect());
        first += ring.len() as u32;
    }
    // From right to left, so that the way to the outline is not blocked by a hole that has no bridge yet.
    let right = |i: &u32| (at(*i).x, at(*i).y);
    holes.sort_by_key(|hole| hole.iter().map(right).max());
    while let Some(hole) = holes.pop() {
        let mut starts: Vec<usize> = (0..hole.len()).collect();
        starts.sort_by_key(|&i| std::cmp::Reverse(right(&hole[i])));
        // The first will do, unless the hole touches something.
        let (start, end) = starts.into_iter().find_map(|start| {
            let from = at(hole[start]);
            let mut ends: Vec<usize> = (0..outline.len()).collect();
            ends.sort_by_key(|&i| at(outline[i]).distance_sq(from));
            let end = ends.into_iter().find(|&i| {
                let to = at(outline[i]);
                let clear = |ring: &[u32]| {
                    (0..ring.len()).all(|j| !blocks(from, to, at(ring[j]), at(ring[(j + 1) % ring.len()])))
                };
                opens_to(&outline, i, from, at)
                    && opens_to(&hole, start, to, at)
                    && clear(&outline)
                    && clear(&hole)
                    && holes.iter().all(|h| clear(h))
            })?;
            Some((start, end))
        })?;
        // There along the bridge, around the hole and back.
        let tour = (0..=hole.len()).map(|i| hole[(start + i) % hole.len()]);
        let bridged: Vec<u32> =
            outline[..=end].iter().copied().chain(tour).chain(outline[end..].iter().copied()).collect();
        outline = bridged;
    }

    let mut triangles = Vec::with_capacity(outline.len());
    let mut last = 0;
    while outline.len() > 3 {
        let count = outline.len();
        let corner = |i: usize| [(i + count - 1) % count, i, (i + 1) % count].map(|j| outline[j]);
        let flat = |i: usize| {
            let [a, b, c] = corner(i).map(at);
            cross3(a, b, c) == 0
        };
        // Not next to the last one, for rounder triangles.
        let order = || (0..count).map(|i| (last + 1 + i) % count);
        // There and back again, as at the ends of bridges.
        let spike = |i: usize| at(corner(i)[0]) == at(corner(i)[2]);
        let ear = order()
            .find(|&i| spike(i))
            .or_else(|| order().find(|&i| is_ear(&outline, i, at, true)))
            .or_else(|| order().find(|&i| flat(i)))
            .or_else(|| order().find(|&i| is_ear(&outline, i, at, false)))?;
        triangles.push(corner(ear));
        outline.remove(ear);
        last = ear;
    }
    triangles.push([outline[0], outline[1], outline[2]]);
    Some(triangles)
}

/// Whether two segments cross in the middle of both.
fn cross(a: Point, b: Point, p: Point, q: Point) -> bool {
    let apart = |s: i64, t: i64| s.signum() * t.signum() < 0;
    apart(cross3(a, b, p), cross3(a, b, q)) && apart(cross3(p, q, a), cross3(p, q, b))
}

/// Whether an edge is in the way of a bridge. Bridges may begin and end in the middle of an edge, as holes can touch it.
fn blocks(from: Point, to: Point, a: Point, b: Point) -> bool {
    let between = |p: Point| cross3(from, to, p) == 0 && (p - from).dot(p - to) < 0;
    cross(from, to, a, b) || between(a) || between(b)
}

/// Whether the way from a corner of an outline to a point begins inside.
fn opens_to(outline: &[u32], i: usize, to: Point, at: impl Fn(u32) -> Point) -> bool {
    let count = outline.len();
    let [a, b, c] = [(i + count - 1) % count, i, (i + 1) % count].map(|j| at(outline[j]));
    let (left_in, left_out) = (cross3(a, b, to) > 0, cross3(b, c, to) > 0);
    if cross3(a, b, c) >= 0 { left_in && left_out } else { left_in || left_out }
}

/// Whether the triangle at a corner can be cut off. `strict` forbids that it touches the rest anywhere else.
fn is_ear(outline: &[u32], i: usize, at: impl Fn(u32) -> Point, strict: bool) -> bool {
    let count = outline.len();
    let ends = [(i + count - 1) % count, i, (i + 1) % count];
    let [a, b, c] = ends.map(|j| at(outline[j]));
    if cross3(a, b, c) <= 0 {
        return false;
    }
    (0..count).all(|j| {
        let p = at(outline[j]);
        let sides = [cross3(a, b, p), cross3(b, c, p), cross3(c, a, p)];
        let free = p == a || p == b || p == c || sides.iter().any(|&s| if strict { s < 0 } else { s <= 0 });
        let q = at(outline[(j + 1) % count]);
        free && !cross(a, c, p, q)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covers(rings: &[&[(i32, i32)]]) {
        let rings: Vec<Vec<Point>> =
            rings.iter().map(|r| r.iter().map(|&(x, y)| Point::new(x, y)).collect()).collect();
        let rings: Vec<&[Point]> = rings.iter().map(Vec::as_slice).collect();
        let points = rings.concat();
        let triangles = clip_ears(&rings).unwrap();
        assert_eq!(triangles.len(), points.len() + 2 * (rings.len() - 1) - 2);
        let sizes: Vec<i64> = triangles
            .iter()
            .map(|t| t.map(|i| points[i as usize]))
            .map(|[a, b, c]| cross3(a, b, c))
            .collect();
        assert!(sizes.iter().all(|&s| s >= 0));
        let expected: i128 = rings.iter().map(|r| rslicer_geometry::Ring::new(r).twice_area()).sum();
        assert_eq!(i128::from(sizes.iter().sum::<i64>()), expected);
    }

    #[test]
    fn covers_awkward_outlines_once() {
        covers(&[&[(0, 0), (4, 0), (4, 4), (0, 4)]]);
        // The fast triangulation covers the notch in this one.
        covers(&[&[
            (-175_000, 200_000),
            (-150_000, 249_000),
            (-157_143, 200_000),
            (-100_000, 200_000),
            (-100_000, 242_858),
            (-102_985, 243_284),
            (-115_384, 284_615),
            (-200_000, 200_000),
        ]]);
        // Holes, one of which touches the outline and another hole.
        covers(&[
            &[(0, 0), (30, 0), (30, 30), (0, 30)],
            &[(5, 5), (5, 15), (15, 15), (15, 5)],
            &[(15, 15), (15, 25), (30, 20)],
            &[(20, 2), (18, 4), (20, 6), (22, 4)],
        ]);
    }

    #[test]
    fn gives_up_on_crossing_outlines() {
        let line = [Point::new(0, 0), Point::new(1, 0)];
        assert!(clip_ears(&[&line]).is_none());
        assert!(clip_ears(&[]).is_none());
    }
}
