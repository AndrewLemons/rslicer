use rslicer_geometry::{Coord, Segment};

/// Equidistant upright lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scan {
    pub start: i64,
    pub step: i64,
    pub count: usize,
}

impl Scan {
    pub fn x(&self, line: usize) -> i64 {
        self.start + line as i64 * self.step
    }

    /// The first line at or right of `x`.
    fn first_from(&self, x: Coord) -> i64 {
        (i64::from(x) - self.start + self.step - 1).div_euclid(self.step).clamp(0, self.count as i64)
    }

    /// Calls `f` with every line that the segment crosses and the height there, in order along the segment.
    ///
    /// A segment owns its left end but not its right one, so a closed outline crosses each line an even number of times,
    /// whether or not there are corners on it.
    pub fn crossings(&self, segment: Segment, mut f: impl FnMut(usize, f64)) {
        let Segment { a, b } = segment;
        let (from, to) = (self.first_from(a.x), self.first_from(b.x));
        if from == to {
            return;
        }
        let slope = (f64::from(b.y) - f64::from(a.y)) / (f64::from(b.x) - f64::from(a.x));
        let mut at = |line: i64| {
            let dx = (self.start + line * self.step - i64::from(a.x)) as f64;
            f(line as usize, f64::from(a.y) + dx * slope);
        };
        if from < to { (from..to).for_each(&mut at) } else { (to..from).rev().for_each(&mut at) }
    }
}

/// Values sorted into scan lines. Within a line they are sorted by height.
#[derive(Default)]
pub(crate) struct ByLine {
    starts: Vec<u32>,
    items: Vec<(f64, u32)>,
}

impl ByLine {
    /// Sorts crossings, given as line and height, which are numbered in the order of the iterator.
    pub fn sort(&mut self, lines: usize, crossings: impl Iterator<Item = (usize, f64)> + Clone) {
        self.starts.clear();
        self.starts.resize(lines + 1, 0);
        // Counts, shifted by one so that filling moves each start to where it belongs.
        for (line, _) in crossings.clone() {
            if line + 2 <= lines {
                self.starts[line + 2] += 1;
            }
        }
        for i in 1..=lines {
            self.starts[i] += self.starts[i - 1];
        }
        self.items.clear();
        self.items.resize(crossings.clone().count(), (0.0, 0));
        for (id, (line, height)) in crossings.enumerate() {
            let next = &mut self.starts[line + 1];
            self.items[*next as usize] = (height, id as u32);
            *next += 1;
        }
        for line in 0..lines {
            let range = self.starts[line] as usize..self.starts[line + 1] as usize;
            self.items[range].sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        }
    }

    /// Sorts where segments cross the lines of `scan`.
    pub fn sort_segments(&mut self, scan: Scan, segments: impl Iterator<Item = Segment>) {
        let mut crossings = Vec::new();
        segments.for_each(|s| scan.crossings(s, |line, y| crossings.push((line, y))));
        self.sort(scan.count, crossings.iter().copied());
    }

    /// Heights and numbers of the crossings of a line, from the bottom.
    pub fn of(&self, line: usize) -> &[(f64, u32)] {
        &self.items[self.starts[line] as usize..self.starts[line + 1] as usize]
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Point, Polygon};

    use super::*;

    #[test]
    fn closed_outlines_cross_evenly() {
        // Corners, an edge along a line, and a spike that only touches one.
        let points = [(0, 0), (10, 0), (10, 20), (20, 20), (20, 5), (30, 30), (0, 30)];
        let polygon = Polygon::new(points.iter().map(|&(x, y)| Point::new(x, y)).collect());
        let scan = Scan { start: 0, step: 10, count: 4 };
        let mut found = Vec::new();
        polygon.segments().for_each(|s| scan.crossings(s, |line, y| found.push((line, y))));
        let mut by_line = ByLine::default();
        by_line.sort(4, found.iter().copied());
        let heights = |line| by_line.of(line).iter().map(|&(y, _)| y).collect::<Vec<_>>();
        assert_eq!(heights(0), [0.0, 30.0]);
        assert_eq!(heights(1), [20.0, 30.0]);
        assert_eq!(heights(2), [5.0, 30.0]);
        assert!(heights(3).is_empty());
        for (line, scan_line) in (0..4).map(|l| (l, by_line.of(l))) {
            assert!(scan_line.iter().all(|&(y, id)| found[id as usize] == (line, y)));
        }
    }
}
