//! Cutting the triangles of a surface to a flat shape, exactly.
//!
//! Seen along the text, both the triangles and the shape are polygons on our grid. The shape counts as moved by (ε, ε²) for
//! an infinitely small ε. Then no corner of one ever lies on an edge of the other, and every question about their position
//! has a definite answer that is the same for all triangles that ask it. So neighbours always agree about the points on the
//! edge between them, and the pieces join without gaps, whatever the input.

use std::cmp::Ordering;
use std::ops::ControlFlow;

use rayon::prelude::*;
use rslicer_geometry::glam::{DVec2, DVec3};
use rslicer_geometry::{MultiPolygon, Point, Rect, SegmentTree, Vector};
use rslicer_mesh::{MeshError, Monitor, NONE, triangulate_loops};
use rustc_hash::FxHashMap;

/// The triangles of a surface that face the viewer, seen along Z.
pub(crate) struct Facing {
    /// All vertices of the mesh.
    pub points: Vec<DVec3>,
    /// The same on the grid.
    grid: Vec<Point>,
    /// Counter-clockwise.
    triangles: Vec<[u32; 3]>,
}

/// The part of a surface above a shape, seen along Z.
#[derive(Default)]
pub(crate) struct Clipped {
    pub points: Vec<DVec3>,
    pub triangles: Vec<[u32; 3]>,
    /// For each triangle the outline of the shape that cuts it, or [`NONE`] if it lies wholly inside.
    pub islands: Vec<u32>,
}

/// Steeper triangles than this are left out: cos 89.9°. (Orca: CutSurface.cpp, `max_angle`.)
const MIN_FACING: f64 = 0.001_745_328_4;

const CHUNK: usize = 1024;

/// With no more outlines than this it pays to leave out the triangles away from all of them first.
const MAX_TESTED: usize = 64;

impl Facing {
    /// Finds the triangles that face Z and may meet `bounds`. `flip` tells that `points` are mirrored.
    pub fn new(points: Vec<DVec3>, triangles: &[[u32; 3]], flip: bool, bounds: Rect) -> Self {
        let grid: Vec<Point> =
            points.par_iter().with_min_len(8192).map(|p| Point::from_mm(p.truncate())).collect();
        // The infinitely small move can carry the shape over an edge on its bounds.
        let bounds = bounds.inflated(1.0);
        let faces = |t: &[u32; 3]| {
            let [a, b, c] = if flip { [t[0], t[2], t[1]] } else { *t };
            let flat = [a, b, c].map(|v| grid[v as usize]);
            if !Rect::from_points(flat).intersects(bounds)
                || (flat[1] - flat[0]).cross(flat[2] - flat[0]) <= 0
            {
                return None;
            }
            let [p, q, r] = [a, b, c].map(|v| points[v as usize]);
            let normal = (q - p).cross(r - p);
            (normal.z > MIN_FACING * normal.length()).then_some([a, b, c])
        };
        let triangles = triangles.par_iter().with_min_len(8192).filter_map(faces).collect();
        Self { points, grid, triangles }
    }
}

/// Where a mesh edge crosses the outline of the shape.
#[derive(Clone, Copy)]
struct Crossing {
    /// By its first point.
    segment: u32,
    /// The way along the edge, from its lower vertex, is `numerator / denominator`, and the latter positive.
    numerator: i64,
    denominator: i128,
    /// The direction of the segment, negated together with the fraction.
    direction: Vector,
    /// Whether the outline crosses from right to left.
    to_left: bool,
}

impl Crossing {
    fn way(&self) -> f64 {
        self.numerator as f64 / self.denominator as f64
    }

    /// The order along the edge.
    fn compare(&self, other: &Self) -> Ordering {
        let fraction =
            |a: i64, b: i64| (i128::from(a) * other.denominator).cmp(&(i128::from(b) * self.denominator));
        fraction(self.numerator, other.numerator)
            // Then what the move by (ε, ε²) adds.
            .then_with(|| fraction(self.direction.y, other.direction.y))
            .then_with(|| fraction(-self.direction.x, -other.direction.x))
            .then(self.segment.cmp(&other.segment))
    }
}

/// The outlines of a shape, ready for questions.
struct Shape<'a> {
    points: &'a [Point],
    next: Vec<u32>,
    /// The outline that each point belongs to.
    islands: Vec<u32>,
    /// First point, end and bounds of each ring.
    rings: Vec<(u32, u32, Rect)>,
    tree: SegmentTree,
    bounds: Rect,
    smallest: Vector,
}

impl<'a> Shape<'a> {
    fn new(area: &'a MultiPolygon) -> Self {
        let points = area.points();
        let mut next = Vec::with_capacity(points.len());
        let mut islands = Vec::with_capacity(points.len());
        let mut rings = Vec::new();
        for (island, outline) in area.iter().enumerate() {
            for ring in outline.rings() {
                let first = next.len() as u32;
                let end = first + ring.len() as u32;
                next.extend((first + 1..end).chain([first]));
                islands.resize(end as usize, island as u32);
                rings.push((first, end, ring.bounds()));
            }
        }
        let extent = |f: fn(Vector) -> i64| rings.iter().map(|r| f(r.2.size())).min().unwrap_or(0);
        Self {
            points,
            next,
            islands,
            smallest: Vector::new(extent(|v| v.x), extent(|v| v.y)),
            rings,
            tree: SegmentTree::from_rings(area.rings()),
            bounds: area.bounds().inflated(1.0),
        }
    }

    /// Whether the shape contains a point that is not part of it.
    fn contains(&self, p: Point) -> bool {
        if !self.bounds.contains(p) {
            return false;
        }
        let ray = Rect::new(p, Point::new(self.bounds.max.x, p.y)).inflated(1.0);
        let mut inside = false;
        let _ = self.tree.visit_in_rect(ray, |_, s| {
            // Moved by ε² a point of the shape at the same height is above.
            let up = s.b.y >= p.y;
            if (s.a.y >= p.y) != up && left_of_segment(p, s.a, s.b) == up {
                inside = !inside;
            }
            ControlFlow::Continue(())
        });
        inside
    }

    fn crossings(&self, a: Point, b: Point) -> Vec<Crossing> {
        let mut found = Vec::new();
        let around = Rect::new(a, b).inflated(1.0);
        if !around.intersects(self.bounds) {
            return found;
        }
        let _ = self.tree.visit_in_rect(around, |segment, s| {
            let to_left = left_of_edge(s.b, a, b);
            if left_of_edge(s.a, a, b) != to_left
                && left_of_segment(a, s.a, s.b) != left_of_segment(b, s.a, s.b)
            {
                let direction = s.b - s.a;
                let numerator = direction.cross(a - s.a);
                let denominator = i128::from(numerator) - i128::from(direction.cross(b - s.a));
                let positive = denominator > 0;
                found.push(Crossing {
                    segment: segment as u32,
                    numerator: if positive { numerator } else { -numerator },
                    denominator: denominator.abs(),
                    direction: if positive { direction } else { -direction },
                    to_left,
                });
            }
            ControlFlow::Continue(())
        });
        found.sort_unstable_by(Crossing::compare);
        found
    }
}

/// Whether a point of the shape lies to the left of a mesh edge.
#[inline]
fn left_of_edge(p: Point, a: Point, b: Point) -> bool {
    let edge = b - a;
    let side = edge.cross(p - a);
    side > 0 || side == 0 && (edge.y < 0 || edge.y == 0 && edge.x > 0)
}

/// Whether a mesh vertex lies to the left of a segment of the shape.
#[inline]
fn left_of_segment(v: Point, p: Point, q: Point) -> bool {
    let segment = q - p;
    let side = segment.cross(v - p);
    side > 0 || side == 0 && (segment.y > 0 || segment.y == 0 && segment.x < 0)
}

/// A corner of a clipped triangle.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Corner {
    Vertex(u32),
    /// By its number among all crossings.
    Crossing(u32),
    /// Of the outline. It lies in one triangle only.
    Shape(u32),
}

/// Edges with their crossings.
struct Edges {
    index: FxHashMap<[u32; 2], u32>,
    /// The number of the first crossing of each edge.
    starts: Vec<u32>,
    ends: Vec<[u32; 2]>,
    crossings: Vec<Crossing>,
}

impl Edges {
    fn new(
        surface: &Facing,
        triangles: &[[u32; 3]],
        shape: &Shape<'_>,
        monitor: Monitor,
    ) -> Result<Self, MeshError> {
        let mut index = FxHashMap::default();
        index.reserve(triangles.len() * 2);
        let mut ends = Vec::with_capacity(triangles.len() * 2);
        for t in triangles {
            for i in 0..3 {
                let (a, b) = (t[i], t[(i + 1) % 3]);
                index.entry([a.min(b), a.max(b)]).or_insert_with(|| {
                    ends.push([a.min(b), a.max(b)]);
                    ends.len() as u32 - 1
                });
            }
        }
        let found: Vec<Vec<Vec<Crossing>>> = ends
            .par_chunks(CHUNK)
            .map(|chunk| {
                monitor.check()?;
                let on = |v: u32| surface.grid[v as usize];
                Ok(chunk.iter().map(|&[a, b]| shape.crossings(on(a), on(b))).collect())
            })
            .collect::<Result<_, MeshError>>()?;
        let mut starts = Vec::with_capacity(ends.len() + 1);
        let mut crossings = Vec::new();
        for list in found.into_iter().flatten() {
            starts.push(crossings.len() as u32);
            crossings.extend(list);
        }
        starts.push(crossings.len() as u32);
        Ok(Self { index, starts, ends, crossings })
    }

    fn find(&self, a: u32, b: u32) -> u32 {
        self.index[&[a.min(b), a.max(b)]]
    }

    fn range(&self, edge: u32) -> std::ops::Range<u32> {
        self.starts[edge as usize]..self.starts[edge as usize + 1]
    }
}

/// What is left of one triangle.
struct Remnant {
    source: [u32; 3],
    corners: Vec<Corner>,
    triangles: Vec<[u32; 3]>,
}

/// The parts of the triangles above the shape, joined where the surface is.
///
/// The outlines of the shape must not cross or overlap.
pub(crate) fn clip(surface: &Facing, area: &MultiPolygon, monitor: Monitor) -> Result<Clipped, MeshError> {
    if surface.triangles.is_empty() || area.is_empty() {
        return Ok(Clipped::default());
    }
    let shape = Shape::new(area);
    let near;
    let triangles = if area.len() <= MAX_TESTED {
        let bounds: Vec<Rect> = area.iter().map(|outline| outline.bounds().inflated(1.0)).collect();
        let meets = |t: &&[u32; 3]| {
            let around = Rect::from_points(t.map(|v| surface.grid[v as usize]));
            bounds.iter().any(|b| b.intersects(around))
        };
        near = surface.triangles.par_iter().with_min_len(8192).filter(meets).copied().collect::<Vec<_>>();
        &near
    } else {
        &surface.triangles
    };
    let edges = Edges::new(surface, triangles, &shape, monitor)?;
    let remnants: Vec<Vec<Remnant>> = triangles
        .par_chunks(CHUNK)
        .map(|triangles| {
            monitor.check()?;
            let mut out = Vec::new();
            for &t in triangles {
                clip_triangle(surface, &shape, &edges, t, &mut out);
            }
            Ok(out)
        })
        .collect::<Result<_, MeshError>>()?;

    let mut out = Clipped::default();
    let mut vertices = vec![NONE; surface.points.len()];
    let mut crossings = vec![NONE; edges.crossings.len()];
    for remnant in remnants.iter().flatten() {
        let ids: Vec<u32> = remnant
            .corners
            .iter()
            .map(|corner| {
                let known = match *corner {
                    Corner::Vertex(v) => &mut vertices[v as usize],
                    Corner::Crossing(c) => &mut crossings[c as usize],
                    Corner::Shape(_) => &mut { NONE },
                };
                if *known == NONE {
                    *known = out.points.len() as u32;
                    out.points.push(locate(surface, &shape, &edges, remnant.source, *corner));
                }
                *known
            })
            .collect();
        out.triangles.extend(remnant.triangles.iter().map(|t| t.map(|i| ids[i as usize])));
        // One triangle of the surface can hold parts of several outlines.
        let island = |i: &u32| match remnant.corners[*i as usize] {
            Corner::Vertex(_) => None,
            Corner::Crossing(c) => Some(shape.islands[edges.crossings[c as usize].segment as usize]),
            Corner::Shape(p) => Some(shape.islands[p as usize]),
        };
        out.islands.extend(remnant.triangles.iter().map(|t| t.iter().find_map(island).unwrap_or(NONE)));
    }
    Ok(out)
}

fn locate(surface: &Facing, shape: &Shape<'_>, edges: &Edges, source: [u32; 3], corner: Corner) -> DVec3 {
    match corner {
        Corner::Vertex(v) => surface.points[v as usize],
        Corner::Crossing(c) => {
            let edge = edges.starts.partition_point(|&start| start <= c) - 1;
            let [a, b] = edges.ends[edge].map(|v| surface.points[v as usize]);
            a.lerp(b, edges.crossings[c as usize].way())
        }
        Corner::Shape(p) => {
            let at: DVec2 = shape.points[p as usize].to_mm();
            let [a, b, c] = source.map(|v| surface.points[v as usize]);
            let normal = (b - a).cross(c - a);
            let z = a.z - normal.truncate().dot(at - a.truncate()) / normal.z;
            // Rounding matters on steep triangles.
            at.extend(z.clamp(a.z.min(b.z).min(c.z), a.z.max(b.z).max(c.z)))
        }
    }
}

fn clip_triangle(
    surface: &Facing,
    shape: &Shape<'_>,
    edges: &Edges,
    triangle: [u32; 3],
    out: &mut Vec<Remnant>,
) {
    let on = |v: u32| surface.grid[v as usize];
    // The rim counter-clockwise: corners, and crossings with whether the outline enters there.
    let mut rim: Vec<(Corner, bool)> = Vec::new();
    for i in 0..3 {
        let (a, b) = (triangle[i], triangle[(i + 1) % 3]);
        rim.push((Corner::Vertex(a), false));
        let range = edges.range(edges.find(a, b));
        let enters = |c: u32| edges.crossings[c as usize].to_left == (a < b);
        let push = |c: u32| (Corner::Crossing(c), enters(c));
        if a < b { rim.extend(range.map(push)) } else { rim.extend(range.rev().map(push)) }
    }

    let mut corners: Vec<Corner> = Vec::new();
    let mut loops: Vec<Vec<u32>> = Vec::new();
    let mut curved = false;
    let mut inner: Vec<u32> = Vec::new();
    let bounds = Rect::from_points(triangle.map(on));
    if shape.smallest.x <= bounds.size().x && shape.smallest.y <= bounds.size().y {
        for (ring, &(first, _, around)) in shape.rings.iter().enumerate() {
            if bounds.contains_rect(around)
                && (0..3).all(|i| {
                    left_of_edge(shape.points[first as usize], on(triangle[i]), on(triangle[(i + 1) % 3]))
                })
            {
                inner.push(ring as u32);
            }
        }
    }
    if rim.len() == 3 {
        if shape.contains(on(triangle[0])) {
            loops.push(vec![0, 1, 2]);
            corners.extend(rim.iter().map(|r| r.0));
        }
    } else {
        let segment_at = |i: usize| match rim[i].0 {
            Corner::Crossing(c) => Some(edges.crossings[c as usize].segment),
            _ => None,
        };
        let leaving = |segment: u32| (0..rim.len()).find(|&i| !rim[i].1 && segment_at(i) == Some(segment));
        let mut used = vec![false; rim.len()];
        for start in 0..rim.len() {
            if used[start] || !rim[start].1 {
                continue;
            }
            let mut points = Vec::new();
            let mut at = start;
            loop {
                used[at] = true;
                let mut add = |corner| {
                    points.push(corners.len() as u32);
                    corners.push(corner);
                };
                add(rim[at].0);
                // Along the outline until it leaves,
                let Some(entered) = segment_at(at) else { break };
                let mut segment = entered;
                let exit = loop {
                    if let Some(exit) = leaving(segment) {
                        break exit;
                    }
                    segment = shape.next[segment as usize];
                    if segment == entered {
                        // An outline that enters also leaves, unless the predicates disagree.
                        debug_assert!(false, "an outline does not leave a triangle");
                        return;
                    }
                    curved = true;
                    // The start of the segment lies inside, unless this is another visit of the ring.
                    add(Corner::Shape(segment));
                };
                // then along the rim, which is inside, until it enters again.
                add(rim[exit].0);
                at = (exit + 1) % rim.len();
                while let Corner::Vertex(_) = rim[at].0 {
                    add(rim[at].0);
                    at = (at + 1) % rim.len();
                }
                if used[at] {
                    break;
                }
            }
            loops.push(points);
        }
        // A ring that crosses the triangle can still begin in it.
        inner.retain(|&ring| {
            let (first, end, _) = shape.rings[ring as usize];
            !(0..rim.len()).any(|i| segment_at(i).is_some_and(|s| (first..end).contains(&s)))
        });
    }
    let cut = loops.len();
    for ring in inner {
        let (first, end, _) = shape.rings[ring as usize];
        loops.push((corners.len() as u32..(corners.len() as u32 + end - first)).collect());
        corners.extend((first..end).map(Corner::Shape));
        curved = true;
    }
    if loops.is_empty() {
        return;
    }

    let place = |i: u32| match corners[i as usize] {
        Corner::Vertex(v) => on(v),
        Corner::Shape(p) => shape.points[p as usize],
        corner @ Corner::Crossing(_) => {
            Point::from_mm(locate(surface, shape, edges, triangle, corner).truncate())
        }
    };
    let triangles = match &loops[..] {
        [one] if one.len() == 3 => vec![[one[0], one[1], one[2]]],
        [one] if one.len() == 4 && !curved => {
            // Convex. Avoid the diagonal that leaves a triangle without area.
            let [a, b, c, d] = [one[0], one[1], one[2], one[3]].map(place);
            let least = |x: i64, y: i64| x.min(y);
            let first = least((b - a).cross(c - a), (c - a).cross(d - a));
            let second = least((c - b).cross(d - b), (d - b).cross(a - b));
            if first >= second {
                vec![[one[0], one[1], one[2]], [one[0], one[2], one[3]]]
            } else {
                vec![[one[1], one[2], one[3]], [one[1], one[3], one[0]]]
            }
        }
        _ => fill(loops, cut, place),
    };
    out.push(Remnant { source: triangle, corners, triangles });
}

/// Triangulates outlines and holes, of which the first `cut` are outlines so thin at times that rounding turns them over.
fn fill(mut loops: Vec<Vec<u32>>, cut: usize, place: impl Fn(u32) -> Point) -> Vec<[u32; 3]> {
    let mut triangles = Vec::new();
    let mut number = 0;
    loops.retain(|points| {
        number += 1;
        let origin = place(points[0]);
        let across = |w: &[u32]| i128::from((place(w[0]) - origin).cross(place(w[1]) - origin));
        let keep = number > cut || points.windows(2).map(across).sum::<i128>() > 0;
        if !keep {
            triangles.extend(points[1..].windows(2).map(|w| [points[0], w[0], w[1]]));
        }
        keep
    });
    triangles.extend(triangulate_loops(&loops, place));
    triangles
}
