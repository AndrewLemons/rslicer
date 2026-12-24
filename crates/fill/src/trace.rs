//! Turns stretches of parallel lines back into areas.

use rslicer_geometry::{Point, Polygon};

/// Joins the sections of neighbouring lines to polygons.
pub(crate) struct Tracer {
    step: i64,
    /// Outlines that move by more than this between two lines make a step instead of a slope.
    max_jump: f64,
    open: Vec<Trace>,
    done: Vec<Polygon>,
}

struct Trace {
    low: Vec<Point>,
    high: Vec<Point>,
}

impl Trace {
    fn close(mut self, x: f64) -> Polygon {
        for side in [&mut self.low, &mut self.high] {
            let last = side[side.len() - 1];
            side.push(point(x, f64::from(last.y)));
        }
        self.low.extend(self.high.iter().rev());
        Polygon::new(self.low)
    }
}

fn point(x: f64, y: f64) -> Point {
    Point::from_f64(rslicer_geometry::glam::DVec2::new(x, y))
}

impl Tracer {
    /// `step` is the distance between lines.
    pub fn new(step: i64, max_jump: f64) -> Self {
        Self { step, max_jump, open: Vec::new(), done: Vec::new() }
    }

    /// Adds a line at `x` with its sections, from the lowest to the highest.
    pub fn advance(&mut self, x: i64, sections: &[[f64; 2]]) {
        let (x, half) = (x as f64, self.step as f64 / 2.0);
        let mut used = vec![false; sections.len()];
        for mut trace in std::mem::take(&mut self.open) {
            let (low, high) = (trace.low[trace.low.len() - 1], trace.high[trace.high.len() - 1]);
            let next = (0..sections.len()).find(|&i| {
                !used[i] && sections[i][1] > f64::from(low.y) && sections[i][0] <= f64::from(high.y)
            });
            let Some(i) = next else {
                self.done.push(trace.close(f64::from(low.x) + half));
                continue;
            };
            used[i] = true;
            for (side, last, y) in
                [(&mut trace.low, low, sections[i][0]), (&mut trace.high, high, sections[i][1])]
            {
                if (f64::from(last.y) - y).hypot(f64::from(last.x) - x) >= self.max_jump {
                    side.push(point(f64::from(last.x) + half, f64::from(last.y)));
                    side.push(point(x - half, y));
                }
                side.push(point(x, y));
            }
            self.open.push(trace);
        }
        for (section, _) in sections.iter().zip(used).filter(|(_, used)| !used) {
            let side = |y| vec![point(x - half, y), point(x, y)];
            self.open.push(Trace { low: side(section[0]), high: side(section[1]) });
        }
    }

    pub fn finish(mut self) -> Vec<Polygon> {
        for trace in std::mem::take(&mut self.open) {
            let x = f64::from(trace.low[trace.low.len() - 1].x) + self.step as f64 / 2.0;
            self.done.push(trace.close(x));
        }
        self.done
    }
}
