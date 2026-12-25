//! The order in which the walls of an island are printed.

use rslicer_geometry::{Path, Point, PointGrid, PointPool, Rect, RectIndex, SegmentTree, UNITS_PER_MM};

use crate::context::Wall;

/// How far apart, in multiples of their spacing, the vertices of neighbours may be, as at corners.
const DIAGONAL: f64 = 1.9;

/// Puts walls of variable width in an order in which each comes after its neighbour on the inside, or with `outer_first`
/// on the outside, with short ways in between.
// Orca: PerimeterGenerator.cpp::process_arachne and Arachne/WallToolPaths.cpp::getRegionOrder
pub fn by_neighbours(mut walls: Vec<Wall>, outer_first: bool) -> Vec<Wall> {
    walls.sort_by_key(|wall| if outer_first { i64::from(wall.inset) } else { -i64::from(wall.inset) });
    // Open lines win ties, so they come first.
    let Some(mut at) = walls.first().map(|wall| wall.points[0]) else { return walls };
    let (mut waiting_for, followers) = constraints(&walls, outer_first);
    let mut ranked: Vec<usize> = (0..walls.len()).collect();
    ranked.sort_by_key(|&i| walls[i].closed);
    let mut rank = vec![0; walls.len()];
    ranked.iter().enumerate().for_each(|(slot, &i)| rank[i] = slot);
    let mut open = PointPool::new(ranked.iter().map(|&i| walls[i].points[0]));
    (0..walls.len()).filter(|&i| waiting_for[i] == 0).for_each(|i| open.insert(rank[i]));
    let mut order = Vec::with_capacity(walls.len());
    while let Some(nearest) = open.nearest(at) {
        open.remove(nearest);
        let next = ranked[nearest];
        order.push(next);
        for &follower in &followers[next] {
            waiting_for[follower] -= 1;
            if waiting_for[follower] == 0 {
                open.insert(rank[follower]);
            }
        }
        at = walls[next].points[walls[next].points.len() - 1];
    }
    pick(walls, &order)
}

/// For each wall, how many have to come before it, and which have to come after.
fn constraints(walls: &[Wall], outer_first: bool) -> (Vec<usize>, Vec<Vec<usize>>) {
    let mut before = vec![0; walls.len()];
    let mut after: Vec<Vec<usize>> = vec![Vec::new(); walls.len()];
    let widest = walls.iter().flat_map(|w| w.widths.iter().flatten()).copied().fold(0.0, f32::max);
    if widest <= 0.0 || walls.iter().all(|wall| wall.inset == walls[0].inset) {
        return (before, after);
    }
    let mut grid = PointGrid::new((f64::from(widest) * DIAGONAL).ceil() as i32);
    let vertices = |i: usize| {
        let wall: &Wall = &walls[i];
        wall.points.iter().copied().zip(wall.widths.iter().flatten().copied())
    };
    for i in 0..walls.len() {
        for (p, width) in vertices(i) {
            grid.insert(p, (i, width));
        }
    }
    for i in 0..walls.len() {
        for (p, width) in vertices(i) {
            for (q, &(other, other_width)) in grid.within(p) {
                let follows = if outer_first {
                    walls[other].inset == walls[i].inset + 1
                } else {
                    walls[other].inset + 1 == walls[i].inset
                };
                let reach = f64::from(width + other_width) / 2.0 * DIAGONAL;
                if follows && after[i].last() != Some(&other) && p.distance(q) < reach {
                    after[i].push(other);
                }
            }
        }
        after[i].sort_unstable();
        after[i].dedup();
        after[i].iter().for_each(|&other| before[other] += 1);
    }
    (before, after)
}

fn pick(walls: Vec<Wall>, order: &[usize]) -> Vec<Wall> {
    debug_assert_eq!(order.len(), walls.len());
    let mut walls: Vec<_> = walls.into_iter().map(Some).collect();
    order.iter().filter_map(|&i| walls[i].take()).collect()
}

/// Groups walls that were ordered from the outside in, so that each run of outer walls is followed by the walls next to
/// them and then all others.
pub fn outer_first_groups(walls: &mut Vec<Wall>) {
    let mut deeper = Vec::new();
    let mut out = Vec::with_capacity(walls.len());
    for wall in walls.drain(..) {
        if wall.inset > 1 {
            deeper.push(wall);
            continue;
        }
        if wall.inset == 0 {
            out.append(&mut deeper);
        }
        out.push(wall);
    }
    out.append(&mut deeper);
    *walls = out;
}

/// Orders walls so that each outer wall is followed by those that touch it, directly or through others, from the outside
/// in. `reach` is the distance at which an outer and an inner wall, and two inner walls, touch at least.
// Orca: PerimeterGenerator.cpp::reorderPerimetersByProximity
pub fn by_proximity(mut walls: Vec<Wall>, reach: [f64; 2]) -> Vec<Wall> {
    let is_outer_contour = |wall: &Wall| wall.closed && !wall.hole && wall.inset == 0;
    walls.sort_by_key(|wall| !is_outer_contour(wall));
    let shapes: Vec<Shape<'_>> = walls.iter().map(Shape::new).collect();
    let boxes = RectIndex::new(shapes.iter().map(|s| s.bounds).collect());
    // Walls that touch themselves do not count, and those in `from` have another inset.
    let touching = |from: &[usize], inset: u32| -> Vec<usize> {
        let mut found: Vec<usize> = Vec::new();
        for &f in from {
            let outer = inset == 0 || walls[f].inset == 0;
            let reach = reach[usize::from(!outer)];
            let near = boxes.near(shapes[f].bounds.inflated(reach)).into_iter();
            found.extend(near.filter(|&i| walls[i].inset == inset && shapes[f].touches(&shapes[i], reach)));
        }
        found.sort_unstable();
        found.dedup();
        found
    };
    let longest = |list: &[usize]| {
        (0..list.len())
            .max_by(|&a, &b| shapes[list[a]].length.total_cmp(&shapes[list[b]].length).then(b.cmp(&a)))
    };
    let mut done = vec![false; walls.len()];
    let mut order = Vec::with_capacity(walls.len());
    let mut in_group = vec![false; walls.len()];
    let add = |done: &mut [bool], order: &mut Vec<usize>, list: &[usize]| {
        for &i in list {
            if !std::mem::replace(&mut done[i], true) {
                order.push(i);
            }
        }
    };
    for first in 0..walls.len() {
        if walls[first].inset != 0 || done[first] {
            continue;
        }
        // Outer walls that share a neighbour belong together.
        let (mut outer, mut level) = (vec![first], Vec::new());
        in_group[first] = true;
        let mut next = 0;
        while next < outer.len() {
            for inner in touching(&outer[next..=next], 1) {
                if !std::mem::replace(&mut in_group[inner], true) {
                    level.push(inner);
                    for other in touching(&[inner], 0) {
                        if !done[other] && !std::mem::replace(&mut in_group[other], true) {
                            outer.push(other);
                        }
                    }
                }
            }
            next += 1;
        }
        outer.iter().chain(&level).for_each(|&i| in_group[i] = false);
        outer.sort_by_key(|&i| !walls[i].hole);
        if let Some(longest) = longest(&level) {
            let end = level.len() - 1;
            level.swap(longest, end);
        }
        add(&mut done, &mut order, &outer);
        add(&mut done, &mut order, &level);
        for inset in 2.. {
            level = touching(&level, inset);
            if level.is_empty() {
                break;
            }
            level.retain(|&i| !done[i]);
            if let Some(longest) = longest(&level) {
                level.swap(longest, 0);
            }
            add(&mut done, &mut order, &level);
        }
    }
    add(&mut done, &mut order, &(0..walls.len()).collect::<Vec<_>>());
    drop(shapes);
    pick(walls, &order)
}

/// Counts the inset of walls from the outer walls instead of from the edge of a top surface that they run along. Those
/// that lie as deep as their inset says keep it, and others lie one deeper than the deepest of their neighbours. `reach`
/// is as for [`by_proximity`].
// Orca: PerimeterGenerator.cpp::renumber_inner_walls_by_depth
pub fn number_by_depth(walls: &mut [Wall], reach: [f64; 2]) {
    /// Walls exactly at the limit still touch.
    const SLACK: f64 = 0.001 * UNITS_PER_MM;
    let mut depths: Vec<Option<u32>> = walls.iter().map(|wall| (wall.inset == 0).then_some(0)).collect();
    let shapes: Vec<Shape<'_>> = walls.iter().map(Shape::new).collect();
    let touch = |a: usize, b: usize| {
        let outer = walls[a].inset == 0 || walls[b].inset == 0;
        shapes[a].touches(&shapes[b], reach[usize::from(!outer)] + SLACK)
    };
    let boxes = RectIndex::new(shapes.iter().map(|s| s.bounds).collect());
    let farthest = reach[0].max(reach[1]) + SLACK;
    // Walls without a number that may touch some of these, in ascending order.
    let around = |level: &[usize], depths: &[Option<u32>]| {
        let near = |&f: &usize| boxes.near(shapes[f].bounds.inflated(farthest));
        let mut found: Vec<(usize, usize)> =
            level.iter().flat_map(|f| near(f).into_iter().map(|i| (i, *f))).collect();
        found.retain(|&(i, _)| depths[i].is_none());
        found.sort_unstable();
        found
    };
    let mut level: Vec<usize> = (0..walls.len()).filter(|&i| walls[i].inset == 0).collect();
    let mut numbered = Vec::new();
    for depth in 1.. {
        let mut near = around(&level, &depths);
        near.retain(|&(i, f)| walls[i].inset == depth && touch(f, i));
        near.dedup_by_key(|(i, _)| *i);
        level = near.into_iter().map(|(i, _)| i).collect();
        if level.is_empty() {
            break;
        }
        level.iter().for_each(|&i| depths[i] = Some(depth));
        numbered.extend_from_slice(&level);
    }
    while !numbered.is_empty() {
        let near = around(&numbered, &depths);
        let next: Vec<(usize, u32)> = near
            .chunk_by(|a, b| a.0 == b.0)
            .filter_map(|same| {
                let neighbours = same.iter().filter(|&&(i, f)| touch(f, i));
                Some((same[0].0, neighbours.filter_map(|&(_, f)| depths[f]).max()? + 1))
            })
            .collect();
        next.iter().for_each(|&(i, depth)| depths[i] = Some(depth));
        numbered = next.into_iter().map(|(i, _)| i).collect();
    }
    drop(shapes);
    for (wall, depth) in walls.iter_mut().zip(depths) {
        wall.inset = depth.unwrap_or(wall.inset);
    }
}

struct Shape<'a> {
    wall: &'a Wall,
    bounds: Rect,
    length: f64,
    segments: std::cell::OnceCell<SegmentTree>,
}

impl<'a> Shape<'a> {
    fn new(wall: &'a Wall) -> Self {
        let path = Path::new(&wall.points);
        let widest = wall.widths.iter().flatten().copied().fold(0.0, f32::max);
        Self {
            wall,
            bounds: path.bounds().inflated(f64::from(widest)),
            length: path.length(),
            segments: std::cell::OnceCell::new(),
        }
    }

    // Orca: PerimeterGenerator.cpp::arachne_lines_touch
    fn touches(&self, other: &Self, reach: f64) -> bool {
        self.bounds.inflated(reach).intersects(other.bounds)
            && (self.reaches(other, reach) || other.reaches(self, reach))
    }

    /// Whether any vertex is close to the other line.
    fn reaches(&self, other: &Self, reach: f64) -> bool {
        let tree = other.segments.get_or_init(|| SegmentTree::from_paths([Path::new(&other.wall.points)]));
        let width = |i: usize| other.wall.widths.as_ref().map_or(0.0, |w| f64::from(w[i]));
        self.wall.points.iter().enumerate().any(|(i, &p)| {
            let own = self.wall.widths.as_ref().map_or(0.0, |w| f64::from(w[i]));
            tree.nearest_within(p, reach.max(1.5 * own)).is_some_and(|near| {
                let there = f64::midpoint(width(near.segment), width(near.segment + 1));
                distance(p, near.point) <= reach.max((own + there) / 2.0)
            })
        })
    }
}

fn distance(a: Point, b: Point) -> f64 {
    a.distance(b)
}

/// Within each group of walls, puts the inner ones first, then the outer wall, and the wall next to it last. A group
/// starts at an outer wall and has one next to it. With `whole` it also goes on until a third wall, so that walls around
/// a contour and its holes stay together.
// Orca: PerimeterGenerator.cpp::process_classic and process_arachne, WallSequence::InnerOuterInner
pub fn sandwich(walls: &mut [Wall], whole: bool) {
    // Where the next wall with each of these insets is. Only groups that are done change.
    let mut nexts = [0, 1, 2].map(|_| vec![None; walls.len() + 1]);
    for (inset, next) in (0..).zip(&mut nexts) {
        for i in (0..walls.len()).rev() {
            next[i] = if walls[i].inset == inset { Some(i) } else { next[i + 1] };
        }
    }
    let mut start = 0;
    while start < walls.len() {
        let find = |from: usize, inset: usize| nexts[inset][start + from].map(|i: usize| i - start);
        let Some(outer) = find(0, 0) else { break };
        let Some(first) = find(outer + 1, 1) else { break };
        let second = find(first + 1, 2);
        let end = find(second.filter(|_| whole).unwrap_or(first) + 1, 0).unwrap_or(walls.len() - start);
        if let Some(second) = second.filter(|&second| second < end) {
            // The others are ordered from the outside in.
            let group = &mut walls[start..start + end];
            group[second..].reverse();
            group.rotate_left(second);
        }
        start += end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walls(insets: &[u32]) -> Vec<Wall> {
        insets.iter().map(|&inset| Wall { inset, ..Wall::default() }).collect()
    }

    fn insets(walls: &[Wall]) -> Vec<u32> {
        walls.iter().map(|w| w.inset).collect()
    }

    /// A square around the origin.
    fn square(size: i32, inset: u32) -> Wall {
        let corners = [(size, size), (-size, size), (-size, -size), (size, -size), (size, size)];
        Wall {
            points: corners.map(Point::from).to_vec(),
            widths: Some(vec![40_000.0; 5]),
            inset,
            closed: true,
            ..Wall::default()
        }
    }

    #[test]
    fn outer_walls_go_between_inner_ones() {
        let mut list = walls(&[0, 1, 2, 3, 0, 1, 0, 1, 2]);
        sandwich(&mut list, false);
        assert_eq!(insets(&list), [3, 2, 0, 1, 0, 1, 2, 0, 1]);
        let mut list = walls(&[0, 1, 0, 1, 2]);
        sandwich(&mut list, true);
        assert_eq!(insets(&list), [2, 0, 1, 0, 1]);
        let mut list = walls(&[0, 1, 2, 1, 2, 0, 1]);
        outer_first_groups(&mut list);
        assert_eq!(insets(&list), [0, 1, 1, 2, 2, 0, 1]);
    }

    #[test]
    fn neighbours_in_order() {
        let list = vec![square(500_000, 0), square(420_000, 2), square(460_000, 1)];
        assert_eq!(insets(&by_neighbours(list.clone(), true)), [0, 1, 2]);
        assert_eq!(insets(&by_neighbours(list.clone(), false)), [2, 1, 0]);
        let mut far = list.clone();
        for wall in &mut far {
            wall.points.iter_mut().for_each(|p| p.x += 5_000_000);
        }
        let both = by_proximity(list.into_iter().chain(far).collect(), [40_000.0; 2]);
        assert_eq!(insets(&both), [0, 1, 2, 0, 1, 2]);
        assert!(both[..3].iter().all(|wall| wall.points[0].x < 1_000_000));
    }
}
