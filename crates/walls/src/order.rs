//! The order in which the walls of an island are printed.

use rslicer_geometry::{Path, Point, PointGrid, Rect, SegmentTree, UNITS_PER_MM};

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
    let mut open: Vec<usize> = (0..walls.len()).filter(|&i| waiting_for[i] == 0).collect();
    let mut order = Vec::with_capacity(walls.len());
    while !open.is_empty() {
        let key = |i: usize| (at.distance_sq(walls[i].points[0]), walls[i].closed, i);
        let nearest = (0..open.len()).min_by_key(|&slot| key(open[slot])).unwrap_or(0);
        let next = open.swap_remove(nearest);
        order.push(next);
        for &follower in &followers[next] {
            waiting_for[follower] -= 1;
            if waiting_for[follower] == 0 {
                open.push(follower);
            }
        }
        at = walls[next].points[walls[next].points.len() - 1];
    }
    pick(walls, &order)
}

/// For each wall, how many have to come before it, and which have to come after.
fn constraints(walls: &[Wall], outer_first: bool) -> (Vec<usize>, Vec<Vec<usize>>) {
    let mut before = vec![0; walls.len()];
    let mut after = vec![Vec::new(); walls.len()];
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
                if follows && p.distance(q) < reach && !after[i].contains(&other) {
                    after[i].push(other);
                    before[other] += 1;
                }
            }
        }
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
    let touching = |from: &[usize], inset: u32| -> Vec<usize> {
        let near = |i: usize| {
            from.iter().any(|&f| {
                let outer = shapes[f].wall.inset == 0 || shapes[i].wall.inset == 0;
                shapes[f].touches(&shapes[i], reach[usize::from(!outer)])
            })
        };
        (0..walls.len()).filter(|&i| walls[i].inset == inset && !from.contains(&i) && near(i)).collect()
    };
    let longest = |list: &[usize]| {
        (0..list.len())
            .max_by(|&a, &b| shapes[list[a]].length.total_cmp(&shapes[list[b]].length).then(b.cmp(&a)))
    };
    let mut done = vec![false; walls.len()];
    let mut order = Vec::with_capacity(walls.len());
    let mut add = |order: &mut Vec<usize>, list: &[usize]| {
        for &i in list {
            if !std::mem::replace(&mut done[i], true) {
                order.push(i);
            }
        }
    };
    for first in 0..walls.len() {
        if walls[first].inset != 0 || order.contains(&first) {
            continue;
        }
        // Outer walls that share a neighbour belong together.
        let (mut outer, mut level) = (vec![first], Vec::new());
        let mut next = 0;
        while next < outer.len() {
            for inner in touching(&outer[next..=next], 1) {
                if !level.contains(&inner) {
                    level.push(inner);
                    for other in touching(&[inner], 0) {
                        if !outer.contains(&other) && !order.contains(&other) {
                            outer.push(other);
                        }
                    }
                }
            }
            next += 1;
        }
        outer.sort_by_key(|&i| !walls[i].hole);
        if let Some(longest) = longest(&level) {
            let end = level.len() - 1;
            level.swap(longest, end);
        }
        add(&mut order, &outer);
        add(&mut order, &level);
        for inset in 2.. {
            level = touching(&level, inset);
            if level.is_empty() {
                break;
            }
            level.retain(|i| !order.contains(i));
            if let Some(longest) = longest(&level) {
                level.swap(longest, 0);
            }
            add(&mut order, &level);
        }
    }
    add(&mut order, &(0..walls.len()).collect::<Vec<_>>());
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
    let mut level: Vec<usize> = (0..walls.len()).filter(|&i| walls[i].inset == 0).collect();
    let mut numbered = Vec::new();
    for depth in 1.. {
        level = (0..walls.len())
            .filter(|&i| depths[i].is_none() && walls[i].inset == depth && level.iter().any(|&f| touch(f, i)))
            .collect();
        if level.is_empty() {
            break;
        }
        level.iter().for_each(|&i| depths[i] = Some(depth));
        numbered.extend_from_slice(&level);
    }
    while !numbered.is_empty() {
        let next: Vec<(usize, u32)> = (0..walls.len())
            .filter(|&i| depths[i].is_none())
            .filter_map(|i| {
                let neighbours = numbered.iter().filter(|&&f| touch(f, i));
                Some((i, neighbours.filter_map(|&f| depths[f]).max()? + 1))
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
    let mut start = 0;
    while start < walls.len() {
        let group = &walls[start..];
        let find = |from: usize, inset: u32| (from..group.len()).find(|&i| group[i].inset == inset);
        let Some(outer) = find(0, 0) else { break };
        let Some(first) = find(outer + 1, 1) else { break };
        let second = find(first + 1, 2);
        let end = find(second.filter(|_| whole).unwrap_or(first) + 1, 0).unwrap_or(group.len());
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
