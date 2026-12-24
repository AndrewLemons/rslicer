use std::cmp::Ordering;

use rslicer_primitives::{Orientation, Point, Vector, orient};

/// Input geometry in sweep order. A point has equal ends; a segment is stored with `start < end`.
#[derive(Clone, Copy, Debug)]
pub struct SiteRecord {
    pub start: Point,
    pub end: Point,
    /// Packed [`crate::Source`].
    pub source: u32,
}

impl SiteRecord {
    pub fn is_segment(&self) -> bool {
        self.start != self.end
    }

    fn is_vertical(&self) -> bool {
        self.start.x == self.end.x
    }

    pub fn same_geometry(&self, other: &Self) -> bool {
        self.start == other.start && self.end == other.end
    }

    /// The order in which the sweep line meets sites: by x; there, points and vertical segments by y before the others,
    /// which fan out clockwise around their common start.
    pub fn sweep_order(&self, other: &Self) -> Ordering {
        // At one x: a point precedes a vertical segment starting at it, and both precede slanted segments.
        let class = |s: &Self| u8::from(!s.is_vertical());
        self.start
            .x
            .cmp(&other.start.x)
            .then_with(|| class(self).cmp(&class(other)))
            .then_with(|| self.start.y.cmp(&other.start.y))
            .then_with(|| self.is_segment().cmp(&other.is_segment()))
            .then_with(|| match orient(self.end, self.start, other.end) {
                _ if self.is_vertical() => self.end.y.cmp(&other.end.y),
                Orientation::CounterClockwise => Ordering::Less,
                Orientation::Clockwise => Ordering::Greater,
                Orientation::Collinear => self.end.cmp(&other.end),
            })
            .then_with(|| self.source.cmp(&other.source))
    }
}

/// A site as seen from one side: index into the sorted sites, with the direction of a segment in the lowest bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SiteRef(u32);

impl SiteRef {
    pub fn new(index: usize) -> Self {
        Self((index as u32) << 1)
    }

    pub fn index(self) -> u32 {
        self.0 >> 1
    }

    pub fn is_reversed(self) -> bool {
        self.0 & 1 != 0
    }

    #[must_use]
    pub fn reversed(self) -> Self {
        Self(self.0 ^ 1)
    }

    #[inline]
    pub fn load(self, sites: &[SiteRecord]) -> Site {
        let record = &sites[self.index() as usize];
        let (a, b) = if self.is_reversed() { (record.end, record.start) } else { (record.start, record.end) };
        Site { a, b, index: self.index(), reversed: self.is_reversed() }
    }
}

/// A directed site, loaded for a predicate.
#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub a: Point,
    pub b: Point,
    pub index: u32,
    pub reversed: bool,
}

impl Site {
    #[inline]
    pub fn is_segment(&self) -> bool {
        self.a != self.b
    }

    #[inline]
    pub fn is_vertical(&self) -> bool {
        self.a.x == self.b.x
    }

    #[inline]
    pub fn direction(&self) -> Vector {
        self.b - self.a
    }

    pub fn has_end(&self, p: Point) -> bool {
        self.a == p || self.b == p
    }
}
