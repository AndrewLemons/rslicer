use std::cell::OnceCell;

use crate::{Point, Rect, RectIndex, Ring, SegmentTree};

/// Rings with fewer points are asked directly.
const SMALL: usize = 64;

/// Finds the rings around a point without a look at all rings, nor at all points of a long one.
///
/// A plate with thousands of holes has as many rings inside of one outline that goes around them all.
pub struct RingIndex<'a> {
    rings: Vec<&'a Ring>,
    boxes: RectIndex,
    trees: Vec<OnceCell<SegmentTree>>,
}

impl<'a> RingIndex<'a> {
    pub fn new(rings: impl IntoIterator<Item = &'a Ring>) -> Self {
        let rings: Vec<&Ring> = rings.into_iter().collect();
        let boxes = RectIndex::new(rings.iter().map(|r| r.bounds()).collect());
        let trees = rings.iter().map(|_| OnceCell::new()).collect();
        Self { rings, boxes, trees }
    }

    /// The indices of the rings that have `p` inside or on their outline, in ascending order.
    pub fn around(&self, p: Point) -> impl Iterator<Item = usize> {
        self.boxes.near(Rect::new(p, p)).into_iter().filter(move |&i| self.contains(i, p))
    }

    fn contains(&self, i: usize, p: Point) -> bool {
        let ring = self.rings[i];
        if ring.len() < SMALL {
            return ring.contains(p);
        }
        self.trees[i].get_or_init(|| SegmentTree::from_rings([ring])).contains(p)
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec2;

    use super::*;
    use crate::Polygon;

    #[test]
    fn it_finds_what_a_look_at_all_rings_finds() {
        let ring = |i: i32| -> Polygon {
            let count = 3 + i * 3 % 100;
            let center = DVec2::new(f64::from(i * 7919 % 1000), f64::from(i * 104_729 % 1000));
            let corner = |k: i32| DVec2::from_angle(f64::from(k) / f64::from(count) * std::f64::consts::TAU);
            (0..count).map(|k| Point::from_f64(center + corner(k) * f64::from(10 + i % 90))).collect()
        };
        let rings: Vec<Polygon> = (0..200).map(ring).collect();
        let index = RingIndex::new(rings.iter().map(|r| &**r));
        for p in
            (0..2000).map(|i| Point::new(i * 7307 % 1000, i * 3571 % 1000)).chain(rings.iter().map(|r| r[0]))
        {
            let all: Vec<usize> = (0..rings.len()).filter(|&i| rings[i].contains(p)).collect();
            assert_eq!(index.around(p).collect::<Vec<_>>(), all);
        }
    }
}
