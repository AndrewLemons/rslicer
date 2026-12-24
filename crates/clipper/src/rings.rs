use rslicer_primitives::Point;

/// Rings stored back to back in one buffer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rings {
    points: Vec<Point>,
    /// End of each ring in `points`.
    ends: Vec<u32>,
}

/// Outer rings with their holes, in flat buffers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Regions {
    rings: Rings,
    /// End of each region in `rings`.
    ends: Vec<u32>,
}

/// One outer ring and its holes, borrowed from [`Regions`].
#[derive(Clone, Copy, Debug)]
pub struct Region<'a> {
    rings: &'a Rings,
    first: usize,
    end: usize,
}

fn range(ends: &[u32], i: usize) -> std::ops::Range<usize> {
    let start = if i == 0 { 0 } else { ends[i - 1] as usize };
    start..ends[i] as usize
}

impl Rings {
    /// Number of rings.
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// All rings' points, back to back.
    pub fn points(&self) -> &[Point] {
        &self.points
    }

    /// Where each ring ends in [`Rings::points`].
    pub fn ends(&self) -> &[u32] {
        &self.ends
    }

    pub fn ring(&self, i: usize) -> &[Point] {
        &self.points[range(&self.ends, i)]
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &[Point]> + Clone {
        (0..self.len()).map(|i| self.ring(i))
    }

    pub fn push(&mut self, ring: impl IntoIterator<Item = Point>) {
        self.points.extend(ring);
        self.ends.push(u32::try_from(self.points.len()).expect("more than 4 billion points"));
    }

    /// Empties the buffers, keeping their memory.
    pub fn clear(&mut self) {
        self.points.clear();
        self.ends.clear();
    }

    /// Bytes held, in use or not.
    pub(crate) fn memory(&self) -> usize {
        self.points.capacity() * size_of::<Point>() + self.ends.capacity() * size_of::<u32>()
    }

    pub fn into_parts(self) -> (Vec<Point>, Vec<u32>) {
        (self.points, self.ends)
    }
}

impl<'a> FromIterator<&'a [Point]> for Rings {
    fn from_iter<I: IntoIterator<Item = &'a [Point]>>(rings: I) -> Self {
        let mut out = Self::default();
        for ring in rings {
            out.push(ring.iter().copied());
        }
        out
    }
}

impl Regions {
    /// Number of regions.
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Every ring, outer rings and holes alike.
    pub fn rings(&self) -> &Rings {
        &self.rings
    }

    /// Where each region ends in [`Regions::rings`].
    pub fn ends(&self) -> &[u32] {
        &self.ends
    }

    pub fn region(&self, i: usize) -> Region<'_> {
        let r = range(&self.ends, i);
        Region { rings: &self.rings, first: r.start, end: r.end }
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = Region<'_>> + Clone {
        (0..self.len()).map(|i| self.region(i))
    }

    /// Empties the buffers, keeping their memory.
    pub fn clear(&mut self) {
        self.rings.clear();
        self.ends.clear();
    }

    pub(crate) fn push_ring(&mut self, ring: impl IntoIterator<Item = Point>) {
        self.rings.push(ring);
    }

    pub(crate) fn finish_region(&mut self) {
        self.ends.push(self.rings.len() as u32);
    }
}

impl<'a> Region<'a> {
    /// The outer boundary, counter-clockwise.
    pub fn outer(self) -> &'a [Point] {
        self.rings.ring(self.first)
    }

    /// The holes, clockwise.
    pub fn holes(self) -> impl ExactSizeIterator<Item = &'a [Point]> + Clone {
        (self.first + 1..self.end).map(move |i| self.rings.ring(i))
    }

    /// The outer boundary followed by the holes.
    pub fn rings(self) -> impl ExactSizeIterator<Item = &'a [Point]> + Clone {
        (self.first..self.end).map(move |i| self.rings.ring(i))
    }
}
