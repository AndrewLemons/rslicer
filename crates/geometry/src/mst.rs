use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::{Point, PointPool};

/// Edges of a minimum spanning tree as index pairs `(connected, new)`, in the order Prim's algorithm from point 0 adds
/// them.
// Orca: MinimumSpanningTree.cpp
pub fn minimum_spanning_tree(points: &[Point]) -> Vec<(u32, u32)> {
    let mut outside = PointPool::new(points.iter().copied());
    (1..points.len()).for_each(|i| outside.insert(i));
    // For every point of the tree, the nearest outside. When that joins the tree through another point, the entry is too
    // near, and gets replaced once it comes up.
    let mut nearest = BinaryHeap::with_capacity(points.len());
    let next = |outside: &PointPool, order: u32, node: u32| {
        let from = points[node as usize];
        let to = outside.nearest(from)?;
        Some(Reverse((points[to].distance_sq(from), to as u32, order, node)))
    };
    let mut is_inside = vec![false; points.len()];
    let mut edges = Vec::with_capacity(points.len().saturating_sub(1));
    if !points.is_empty() {
        nearest.extend(next(&outside, 0, 0));
    }
    while let Some(Reverse((_, to, order, from))) = nearest.pop() {
        if !std::mem::replace(&mut is_inside[to as usize], true) {
            outside.remove(to as usize);
            edges.push((from, to));
            nearest.extend(next(&outside, edges.len() as u32, to));
        }
        nearest.extend(next(&outside, order, from));
    }
    edges
}

#[cfg(test)]
mod tests {
    use super::*;

    // Orca: test_minimum_spanning_tree.cpp
    #[test]
    fn connects_nearest_first() {
        let points = [(0, 0), (100, 0), (10, 0), (30, 0), (10, 5)].map(Point::from);
        assert_eq!(minimum_spanning_tree(&points), [(0, 2), (2, 4), (2, 3), (3, 1)]);
        assert!(minimum_spanning_tree(&[]).is_empty());
        assert!(minimum_spanning_tree(&points[..1]).is_empty());
        assert_eq!(minimum_spanning_tree(&[Point::ZERO; 3]).len(), 2);
    }

    #[test]
    fn takes_the_first_of_equal_ways() {
        // Many equal distances, as between support tips on a grid.
        let points: Vec<Point> = (0..300).map(|i| Point::new(i * 7919 % 23, i * 104_729 % 19)).collect();
        let mut inside = vec![0];
        for (from, to) in minimum_spanning_tree(&points) {
            let outside = || (0..points.len()).filter(|i| !inside.contains(i));
            let ways = outside().flat_map(|to| (0..inside.len()).map(move |order| (to, order)));
            let way =
                ways.min_by_key(|&(to, order)| (points[to].distance_sq(points[inside[order]]), to, order));
            assert_eq!(way.map(|(to, order)| (inside[order], to)), Some((from as usize, to as usize)));
            inside.push(to as usize);
        }
        assert_eq!(inside.len(), points.len());
    }
}
