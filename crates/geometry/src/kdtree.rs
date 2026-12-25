/// A coordinate type for [`KdTree`].
pub trait Coordinate: Copy + PartialOrd {
    fn to_f64(self) -> f64;
}

impl Coordinate for i32 {
    #[inline]
    fn to_f64(self) -> f64 {
        self.into()
    }
}

impl Coordinate for f32 {
    #[inline]
    fn to_f64(self) -> f64 {
        self.into()
    }
}

/// A static index over points: 2D `[i32; 2]` (from [`crate::Point`]) or 3D `[f32; 3]` (from `Vec3`).
///
/// The tree is implicit in the order of the points, so it costs four bytes per point on top of them.
// Orca: KDTreeIndirect.hpp
#[derive(Clone, Debug)]
pub struct KdTree<T, const D: usize> {
    points: Vec<[T; D]>,
    ids: Vec<u32>,
}

impl<T: Coordinate, const D: usize> KdTree<T, D> {
    pub fn new(points: impl IntoIterator<Item = impl Into<[T; D]>>) -> Self {
        let mut items: Vec<([T; D], u32)> = points.into_iter().map(Into::into).zip(0..).collect();
        Self::arrange(&mut items, 0);
        let (points, ids) = items.into_iter().unzip();
        Self { points, ids }
    }

    /// Moves the median along `axis` to the middle, then does the same for both halves on the next axis.
    fn arrange(items: &mut [([T; D], u32)], axis: usize) {
        if items.len() < 2 {
            return;
        }
        let middle = items.len() / 2;
        items.select_nth_unstable_by(middle, |a, b| {
            a.0[axis].to_f64().total_cmp(&b.0[axis].to_f64()).then(a.1.cmp(&b.1))
        });
        let (left, right) = items.split_at_mut(middle);
        let next = (axis + 1) % D;
        Self::arrange(left, next);
        Self::arrange(&mut right[1..], next);
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Index of the nearest point and its squared distance.
    pub fn nearest(&self, p: impl Into<[T; D]>) -> Option<(usize, f64)> {
        self.nearest_where(p, |_| true)
    }

    /// The nearest point that `accept` allows. Ties go to the lowest index.
    pub fn nearest_where(
        &self,
        p: impl Into<[T; D]>,
        mut accept: impl FnMut(usize) -> bool,
    ) -> Option<(usize, f64)> {
        let mut best: Option<(usize, f64)> = None;
        self.search(
            &p.into(),
            &mut |id, distance_sq| {
                let id = id as usize;
                if best.is_none_or(|(best_id, d)| (distance_sq, id) < (d, best_id)) && accept(id) {
                    best = Some((id, distance_sq));
                }
                best.map_or(f64::INFINITY, |b| b.1)
            },
            f64::INFINITY,
            &|_| true,
        );
        best
    }

    /// Calls `found` with the index and squared distance of every point within `radius`, in no useful order.
    pub fn within(&self, p: impl Into<[T; D]>, radius: f64, mut found: impl FnMut(usize, f64)) {
        let limit = radius * radius;
        self.search(
            &p.into(),
            &mut |id, distance_sq| {
                if distance_sq <= limit {
                    found(id as usize, distance_sq);
                }
                limit
            },
            limit,
            &|_| true,
        );
    }

    /// Visits points until everything left is farther than the limit returned by `visit`. Subtrees, named by the slot of
    /// their root, are skipped when `occupied` is false.
    fn search(
        &self,
        p: &[T; D],
        visit: &mut impl FnMut(u32, f64) -> f64,
        limit: f64,
        occupied: &impl Fn(usize) -> bool,
    ) {
        self.search_range(p, 0, self.points.len(), 0, [0.0; D], visit, limit, occupied);
    }

    /// `gap` is how far away the part of space with these points is along each axis.
    fn search_range(
        &self,
        p: &[T; D],
        lo: usize,
        hi: usize,
        axis: usize,
        mut gap: [f64; D],
        visit: &mut impl FnMut(u32, f64) -> f64,
        mut limit: f64,
        occupied: &impl Fn(usize) -> bool,
    ) -> f64 {
        let middle = lo + (hi - lo) / 2;
        if lo == hi || !occupied(middle) {
            return limit;
        }
        let q = &self.points[middle];
        let distance_sq = (0..D).map(|k| (p[k].to_f64() - q[k].to_f64()).powi(2)).sum();
        limit = limit.min(visit(self.ids[middle], distance_sq));
        let offset = p[axis].to_f64() - q[axis].to_f64();
        let next = (axis + 1) % D;
        let (near, far) =
            if offset < 0.0 { ((lo, middle), (middle + 1, hi)) } else { ((middle + 1, hi), (lo, middle)) };
        limit = self.search_range(p, near.0, near.1, next, gap, visit, limit, occupied);
        gap[axis] = offset;
        if gap.iter().map(|d| d * d).sum::<f64>() <= limit {
            limit = self.search_range(p, far.0, far.1, next, gap, visit, limit, occupied);
        }
        limit
    }
}

/// A [`KdTree`] whose points can be removed. Queries skip emptied subtrees, so they stay fast to the last point.
pub(crate) struct ShrinkingKdTree<T, const D: usize> {
    tree: KdTree<T, D>,
    /// Points left in the subtree rooted at each slot.
    left: Vec<u32>,
    removed: Vec<bool>,
    slots: Vec<u32>,
}

impl<T: Coordinate, const D: usize> ShrinkingKdTree<T, D> {
    pub fn new(points: impl IntoIterator<Item = impl Into<[T; D]>>) -> Self {
        let tree = KdTree::new(points);
        let n = tree.len();
        let mut slots = vec![0; n];
        for (slot, &id) in (0..).zip(&tree.ids) {
            slots[id as usize] = slot;
        }
        let mut left = vec![0; n];
        let mut ranges = vec![(0, n)];
        while let Some((lo, hi)) = ranges.pop() {
            if lo < hi {
                let middle = lo + (hi - lo) / 2;
                left[middle] = (hi - lo) as u32;
                ranges.extend([(lo, middle), (middle + 1, hi)]);
            }
        }
        Self { tree, left, removed: vec![false; n], slots }
    }

    pub fn contains(&self, id: usize) -> bool {
        !self.removed[id]
    }

    pub fn remove(&mut self, id: usize) {
        if !std::mem::replace(&mut self.removed[id], true) {
            self.count_way(id, |left| *left -= 1);
        }
    }

    /// Changes the count of every subtree that holds a point.
    fn count_way(&mut self, id: usize, change: impl Fn(&mut u32)) {
        let slot = self.slots[id] as usize;
        let (mut lo, mut hi) = (0, self.tree.len());
        loop {
            let middle = lo + (hi - lo) / 2;
            change(&mut self.left[middle]);
            match slot.cmp(&middle) {
                std::cmp::Ordering::Less => hi = middle,
                std::cmp::Ordering::Greater => lo = middle + 1,
                std::cmp::Ordering::Equal => return,
            }
        }
    }

    /// Brings a removed point back.
    fn restore(&mut self, id: usize) {
        if std::mem::replace(&mut self.removed[id], false) {
            self.count_way(id, |left| *left += 1);
        }
    }

    pub fn nearest_where(
        &self,
        p: impl Into<[T; D]>,
        mut accept: impl FnMut(usize) -> bool,
    ) -> Option<(usize, f64)> {
        let mut best: Option<(usize, f64)> = None;
        self.tree.search(
            &p.into(),
            &mut |id, distance_sq| {
                let id = id as usize;
                let better = best.is_none_or(|(best_id, d)| (distance_sq, id) < (d, best_id));
                if better && !self.removed[id] && accept(id) {
                    best = Some((id, distance_sq));
                }
                best.map_or(f64::INFINITY, |b| b.1)
            },
            f64::INFINITY,
            &|slot| self.left[slot] > 0,
        );
        best
    }
}

/// Known points that become available one after the other, for always taking the nearest.
///
/// Keeping them in a list and looking at all of it each time takes a time that grows with the square of their number.
pub struct PointPool {
    tree: ShrinkingKdTree<i32, 2>,
}

impl PointPool {
    /// None of the points is available at first.
    pub fn new(points: impl IntoIterator<Item = crate::Point>) -> Self {
        let mut tree = ShrinkingKdTree::new(points);
        tree.removed.fill(true);
        tree.left.fill(0);
        Self { tree }
    }

    pub fn insert(&mut self, point: usize) {
        self.tree.restore(point);
    }

    pub fn remove(&mut self, point: usize) {
        self.tree.remove(point);
    }

    /// The nearest available point. Ties go to the lowest index.
    pub fn nearest(&self, p: crate::Point) -> Option<usize> {
        self.tree.nearest_where(p, |_| true).map(|(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::Point;

    fn cloud(n: i32) -> Vec<Point> {
        (0..n).map(|i| Point::new(i.wrapping_mul(7919) % 1009, i.wrapping_mul(104_729) % 997)).collect()
    }

    #[test]
    fn a_pool_knows_what_is_available() {
        let points = cloud(300);
        let mut pool = PointPool::new(points.iter().copied());
        let mut available = vec![false; points.len()];
        for (step, q) in cloud(900).into_iter().enumerate() {
            let i = step * 101 % points.len();
            available[i] = !available[i];
            if available[i] {
                pool.insert(i)
            } else {
                pool.remove(i)
            }
            let brute =
                (0..points.len()).filter(|&i| available[i]).min_by_key(|&i| (points[i].distance_sq(q), i));
            assert_eq!(pool.nearest(q), brute);
        }
    }

    // Orca: test_kdtree.cpp
    #[test]
    fn matches_brute_force() {
        for n in [1, 2, 3, 100, 777] {
            let points = cloud(n);
            let tree = KdTree::new(points.iter().copied());
            let mut shrinking = ShrinkingKdTree::new(points.iter().copied());
            for (removed, q) in cloud(n + 50).into_iter().map(|p| Point::new(p.y, p.x)).enumerate() {
                let brute = |from: usize| {
                    (from..points.len())
                        .map(|i| (points[i].distance_sq(q), i))
                        .min()
                        .map(|(d, i)| (i, d as f64))
                };
                assert_eq!(tree.nearest(q), brute(0));
                let from = removed.min(points.len());
                assert_eq!(shrinking.nearest_where(q, |_| true), brute(from));
                assert_eq!(shrinking.nearest_where(q, |i| i > from), brute((from + 1).min(points.len())));
                let mut near = Vec::new();
                tree.within(q, 100.0, |i, _| near.push(i));
                near.sort_unstable();
                let expected: Vec<_> =
                    (0..points.len()).filter(|&i| points[i].distance_sq(q) <= 10_000).collect();
                assert_eq!(near, expected);
                if from < points.len() {
                    shrinking.remove(from);
                    assert!(!shrinking.contains(from));
                }
            }
        }
    }

    #[test]
    fn three_dimensions() {
        let points: Vec<Vec3> =
            (0..50).map(|i| Vec3::new(i as f32, (i * i % 17) as f32, (i % 5) as f32)).collect();
        let tree = KdTree::new(points.iter().copied());
        assert_eq!(tree.nearest(points[31]), Some((31, 0.0)));
        assert!(KdTree::<f32, 3>::new(Vec::<Vec3>::new()).nearest(Vec3::ZERO).is_none());
    }
}
