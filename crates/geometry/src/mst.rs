use crate::Point;

/// Edges of a minimum spanning tree as index pairs `(connected, new)`, in the order Prim's algorithm from point 0 adds
/// them.
// Orca: MinimumSpanningTree.cpp
pub fn minimum_spanning_tree(points: &[Point]) -> Vec<(u32, u32)> {
    let Some((&first, rest)) = points.split_first() else { return Vec::new() };
    // (distance to the tree, nearest tree node, index) for every point still outside.
    let mut outside: Vec<(i64, u32, u32)> =
        rest.iter().zip(1..).map(|(&p, i)| (p.distance_sq(first), 0, i)).collect();
    let mut edges = Vec::with_capacity(rest.len());
    while let Some(nearest) = (0..outside.len()).min_by_key(|&k| (outside[k].0, outside[k].2)) {
        let (_, from, added) = outside.swap_remove(nearest);
        edges.push((from, added));
        let p = points[added as usize];
        for (distance_sq, node, i) in &mut outside {
            let d = points[*i as usize].distance_sq(p);
            if d < *distance_sq {
                (*distance_sq, *node) = (d, added);
            }
        }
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
}
