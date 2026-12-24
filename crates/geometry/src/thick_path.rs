use crate::{Path, Point, Segment};

/// An open path with a width at every point, in units, changing linearly between them.
// Orca: Polyline.hpp::ThickPolyline, which stores two widths per segment
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThickPolyline {
    pub points: Vec<Point>,
    pub widths: Vec<f64>,
    /// Whether the line begins or ends in the open rather than at a junction with others.
    pub free_start: bool,
    pub free_end: bool,
}

impl ThickPolyline {
    /// A path of constant width.
    pub fn uniform(points: Vec<Point>, width: f64) -> Self {
        Self { widths: vec![width; points.len()], points, free_start: false, free_end: false }
    }

    /// Appends a point unless it repeats the last one.
    pub fn push(&mut self, p: Point, width: f64) {
        if self.points.last() != Some(&p) {
            self.points.push(p);
            self.widths.push(width);
        }
    }

    pub fn path(&self) -> &Path {
        Path::new(&self.points)
    }

    pub fn length(&self) -> f64 {
        self.path().length()
    }

    /// Whether it ends where it starts.
    pub fn is_loop(&self) -> bool {
        self.path().is_closed()
    }

    /// Each segment with the widths at its ends.
    pub fn segments(&self) -> impl ExactSizeIterator<Item = (Segment, [f64; 2])> + '_ {
        (1..self.points.len())
            .map(|i| (Segment::new(self.points[i - 1], self.points[i]), [self.widths[i - 1], self.widths[i]]))
    }

    pub fn reverse(&mut self) {
        self.points.reverse();
        self.widths.reverse();
        std::mem::swap(&mut self.free_start, &mut self.free_end);
    }

    /// Makes a loop start and end at another of its points. Does nothing to a line that is not a loop.
    // Orca: Polyline.cpp::ThickPolyline::start_at_index
    pub fn start_at(&mut self, index: usize) {
        if !self.is_loop() || index == 0 || index + 1 >= self.points.len() {
            return;
        }
        self.points.pop();
        self.widths.pop();
        self.points.rotate_left(index);
        self.widths.rotate_left(index);
        self.points.push(self.points[0]);
        self.widths.push(self.widths[0]);
    }

    /// Cuts `distance` units off the end. Clears the line when it is not longer than that.
    pub fn clip_end(&mut self, distance: f64) {
        let mut remaining = distance;
        while remaining > 0.0 {
            let (Some(last), Some(width)) = (self.points.pop(), self.widths.pop()) else { return };
            let (Some(&previous), Some(&previous_width)) = (self.points.last(), self.widths.last()) else {
                return;
            };
            let length = last.distance(previous);
            if length > remaining {
                let t = remaining / length;
                self.push(last.lerp(previous, t), width + (previous_width - width) * t);
                return;
            }
            remaining -= length;
            if remaining <= 0.0 && self.points.len() == 1 {
                self.points.clear();
                self.widths.clear();
            }
        }
    }

    pub fn clip_start(&mut self, distance: f64) {
        self.reverse();
        self.clip_end(distance);
        self.reverse();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_with_interpolated_width() {
        let points = vec![Point::ZERO, Point::new(1000, 0), Point::new(1000, 1000)];
        let mut line =
            ThickPolyline { widths: vec![100.0, 200.0, 400.0], ..ThickPolyline::uniform(points, 0.0) };
        line.clip_end(500.0);
        assert_eq!((line.points[2], line.widths[2]), (Point::new(1000, 500), 300.0));
        line.clip_start(1000.0);
        assert_eq!(line.widths, [200.0, 300.0]);
        line.clip_end(500.0);
        assert!(line.points.is_empty() && line.widths.is_empty());
    }

    #[test]
    fn loops_start_anywhere() {
        let ring = [(0, 0), (10, 0), (10, 10), (0, 0)].map(Point::from).to_vec();
        let mut line =
            ThickPolyline { widths: vec![1.0, 2.0, 3.0, 1.0], ..ThickPolyline::uniform(ring, 0.0) };
        line.start_at(2);
        assert_eq!(line.points[0], line.points[3]);
        assert_eq!(line.widths, [3.0, 1.0, 2.0, 3.0]);
    }
}
