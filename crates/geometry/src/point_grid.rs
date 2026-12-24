use rustc_hash::FxHashMap;

use crate::{Coord, Point};

/// Values at points, for finding what lies within a fixed radius while inserting and removing.
///
/// For a set that does not change use [`crate::KdTree`].
// Orca: Point.hpp::ClosestPointInRadiusLookup
#[derive(Clone, Debug)]
pub struct PointGrid<T> {
    radius: Coord,
    /// Cells are two radii wide, so a query needs only the four around the nearest cell corner.
    cells: FxHashMap<(Coord, Coord), Vec<(Point, T)>>,
}

impl<T> PointGrid<T> {
    /// # Panics
    /// If `radius` is not positive or above 5 m.
    pub fn new(radius: Coord) -> Self {
        assert!((1..=crate::MAX_COORD / 2).contains(&radius));
        Self { radius, cells: FxHashMap::default() }
    }

    fn cell(&self, p: Point) -> (Coord, Coord) {
        (p.x.div_euclid(2 * self.radius), p.y.div_euclid(2 * self.radius))
    }

    pub fn insert(&mut self, p: Point, value: T) {
        self.cells.entry(self.cell(p)).or_default().push((p, value));
    }

    /// Removes the first value inserted at exactly `p` that `matches`.
    pub fn remove(&mut self, p: Point, mut matches: impl FnMut(&T) -> bool) -> Option<T> {
        let key = self.cell(p);
        let cell = self.cells.get_mut(&key)?;
        let found = cell.iter().position(|(at, value)| *at == p && matches(value))?;
        let (_, value) = cell.remove(found);
        if cell.is_empty() {
            self.cells.remove(&key);
        }
        Some(value)
    }

    /// Everything within the radius, borders included, with its point. The order is deterministic.
    pub fn within(&self, p: Point) -> impl Iterator<Item = (Point, &T)> {
        let corner = |c: Coord| {
            ((i64::from(c) + i64::from(self.radius)).div_euclid(2 * i64::from(self.radius))) as Coord
        };
        let (x, y) = (corner(p.x), corner(p.y));
        let radius_sq = i64::from(self.radius).pow(2);
        [(x - 1, y - 1), (x, y - 1), (x - 1, y), (x, y)]
            .into_iter()
            .filter_map(|key| self.cells.get(&key))
            .flatten()
            .filter(move |(at, _)| at.distance_sq(p) <= radius_sq)
            .map(|(at, value)| (*at, value))
    }

    /// The nearest value within the radius.
    pub fn nearest(&self, p: Point) -> Option<(Point, &T)> {
        self.within(p).min_by_key(|(at, _)| at.distance_sq(p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_neighbours_across_cells() {
        let mut grid = PointGrid::new(10);
        let points: Vec<Point> = (0..900).map(|i| Point::new(i % 30 * 3 - 45, i / 30 * 3 - 45)).collect();
        for (i, &p) in points.iter().enumerate() {
            grid.insert(p, i);
        }
        for q in (-60..60).step_by(7).flat_map(|x| (-60..60).step_by(11).map(move |y| Point::new(x, y))) {
            let mut got: Vec<usize> = grid.within(q).map(|(_, &i)| i).collect();
            got.sort_unstable();
            let expected: Vec<usize> = (0..900).filter(|&i| points[i].distance_sq(q) <= 100).collect();
            assert_eq!(got, expected);
            let nearest = expected.iter().map(|&i| points[i].distance_sq(q)).min();
            assert_eq!(grid.nearest(q).map(|(p, _)| p.distance_sq(q)), nearest);
        }
        assert_eq!(grid.remove(points[5], |&i| i == 5), Some(5));
        assert_eq!(grid.remove(points[5], |_| true), None);
    }
}
