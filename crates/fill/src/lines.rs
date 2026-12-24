use rslicer_geometry::{Keep, Path, PathClipper, PathEnds, Pieces, Point, Polyline, order_paths};

/// Many lines in one buffer.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Lines {
    points: Vec<Point>,
    /// End of each line in `points`.
    ends: Vec<u32>,
}

impl Lines {
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    pub fn clear(&mut self) {
        self.points.clear();
        self.ends.clear();
    }

    pub fn get(&self, i: usize) -> &Path {
        Path::new(&self.points[self.start(i)..self.ends[i] as usize])
    }

    fn start(&self, i: usize) -> usize {
        i.checked_sub(1).map_or(0, |i| self.ends[i] as usize)
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &Path> + DoubleEndedIterator + Clone {
        (0..self.len()).map(|i| self.get(i))
    }

    pub fn points_mut(&mut self) -> &mut [Point] {
        &mut self.points
    }

    /// The points of line `first` and all after it.
    pub fn points_from_mut(&mut self, first: usize) -> &mut [Point] {
        let start = self.start(first);
        &mut self.points[start..]
    }

    /// Continues the line that is being written. Repeated points are left out.
    pub fn push_point(&mut self, p: Point) {
        if self.open().last() != Some(&p) {
            self.points.push(p);
        }
    }

    pub fn extend_points(&mut self, points: impl IntoIterator<Item = Point>) {
        points.into_iter().for_each(|p| self.push_point(p));
    }

    /// The line that is being written.
    pub fn open(&self) -> &[Point] {
        &self.points[self.start(self.len())..]
    }

    /// Replaces the last point of the line that is being written.
    pub fn replace_last(&mut self, p: Point) {
        let start = self.start(self.len());
        if self.points.len() > start {
            self.points.pop();
        }
        self.push_point(p);
    }

    /// Finishes the line that is being written. A single point is no line.
    pub fn end_line(&mut self) {
        let start = self.start(self.len());
        if self.points.len() < start + 2 {
            self.points.truncate(start);
        } else {
            self.ends.push(self.points.len() as u32);
        }
    }

    /// Continues the last line again.
    pub fn reopen(&mut self) {
        self.ends.pop();
    }

    pub fn push(&mut self, line: &[Point]) {
        self.extend_points(line.iter().copied());
        self.end_line();
    }

    pub fn append(&mut self, other: &Lines) {
        let offset = self.points.len() as u32;
        self.points.extend_from_slice(&other.points);
        self.ends.extend(other.ends.iter().map(|end| end + offset));
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&Path) -> bool) {
        let (mut start, mut points, mut lines) = (0, 0, 0);
        for i in 0..self.len() {
            let range = start..self.ends[i] as usize;
            start = range.end;
            if keep(Path::new(&self.points[range.clone()])) {
                let count = range.len();
                self.points.copy_within(range, points);
                points += count;
                self.ends[lines] = points as u32;
                lines += 1;
            }
        }
        self.points.truncate(points);
        self.ends.truncate(lines);
    }

    /// Cuts the lines, in order.
    pub fn clip(&self, clipper: &mut PathClipper, keep: Keep, pieces: &mut Pieces, out: &mut Lines) {
        clipper.clip_lines(self.iter().map(|l| &**l), keep, pieces);
        pieces.iter().for_each(|(_, points)| out.push(points));
    }

    /// Orders and turns the lines for short travel.
    pub fn chained(&self) -> Lines {
        let ends: Vec<PathEnds> =
            self.iter().map(|l| PathEnds { first: l[0], last: l[l.len() - 1], reversible: true }).collect();
        let mut out =
            Lines { points: Vec::with_capacity(self.points.len()), ends: Vec::with_capacity(self.len()) };
        for step in order_paths(&ends, None) {
            out.push_turned(self.get(step.index), step.reversed);
        }
        out
    }

    pub fn push_turned(&mut self, line: &[Point], reversed: bool) {
        if reversed {
            self.extend_points(line.iter().rev().copied());
        } else {
            self.extend_points(line.iter().copied());
        }
        self.end_line();
    }

    pub fn to_polylines(&self) -> Vec<Polyline> {
        self.iter().map(|l| l.to_polyline()).collect()
    }

    #[cfg(test)]
    pub fn length(&self) -> f64 {
        self.iter().map(|l| l.length()).sum()
    }
}
