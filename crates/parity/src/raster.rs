//! Bitmap coverage of extruded lines, for comparing where plastic goes regardless of how the path is cut up.

use crate::gcode::{Extrusion, Point};

/// Pixel size in mm.
pub const RESOLUTION: f64 = 0.05;

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub min: Point,
    pub max: Point,
}

impl Bounds {
    pub fn of<'a>(moves: impl Iterator<Item = &'a Extrusion>) -> Option<Bounds> {
        moves.fold(None, |bounds, e| {
            let r = e.width / 2.0;
            let min = Point { x: e.from.x.min(e.to.x) - r, y: e.from.y.min(e.to.y) - r };
            let max = Point { x: e.from.x.max(e.to.x) + r, y: e.from.y.max(e.to.y) + r };
            Some(bounds.map_or(Bounds { min, max }, |b: Bounds| b.union(Bounds { min, max })))
        })
    }

    pub fn union(self, o: Bounds) -> Bounds {
        Bounds {
            min: Point { x: self.min.x.min(o.min.x), y: self.min.y.min(o.min.y) },
            max: Point { x: self.max.x.max(o.max.x), y: self.max.y.max(o.max.y) },
        }
    }
}

#[derive(Clone)]
pub struct Bitmap {
    origin: Point,
    resolution: f64,
    pub width: usize,
    pub height: usize,
    stride: usize,
    words: Vec<u64>,
}

impl Bitmap {
    pub fn new(bounds: Bounds, resolution: f64) -> Bitmap {
        // One pixel of margin on each side, so dilation never needs clipping. The grid is fixed in space.
        let x0 = (bounds.min.x / resolution).floor() - 1.0;
        let y0 = (bounds.min.y / resolution).floor() - 1.0;
        let width = ((bounds.max.x / resolution).ceil() - x0) as usize + 1;
        let height = ((bounds.max.y / resolution).ceil() - y0) as usize + 1;
        let stride = width.div_ceil(64);
        Bitmap {
            origin: Point { x: x0 * resolution, y: y0 * resolution },
            resolution,
            width,
            height,
            stride,
            words: vec![0; stride * height],
        }
    }

    pub fn clear(&mut self) {
        self.words.fill(0);
    }

    pub fn empty_like(other: &Bitmap) -> Bitmap {
        Bitmap { words: vec![0; other.words.len()], ..*other }
    }

    /// Everything that is not marked.
    pub fn inverted(mut self) -> Bitmap {
        for row in self.words.chunks_exact_mut(self.stride) {
            row.iter_mut().for_each(|w| *w = !*w);
            if !self.width.is_multiple_of(64) {
                row[self.stride - 1] &= (1 << (self.width % 64)) - 1;
            }
        }
        self
    }

    /// All that are marked, row by row.
    pub fn pixels(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let stride = self.stride;
        self.words.iter().enumerate().flat_map(move |(i, &word)| {
            let mut rest = word;
            std::iter::from_fn(move || {
                let bit = rest.trailing_zeros() as usize;
                (rest != 0).then(|| {
                    rest &= rest - 1;
                    (i % stride * 64 + bit, i / stride)
                })
            })
        })
    }

    /// Those that share an edge with a pixel.
    pub fn neighbours(&self, x: usize, y: usize) -> impl Iterator<Item = (usize, usize)> + use<> {
        let (width, height) = (self.width, self.height);
        [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)]
            .into_iter()
            .filter(move |&(x, y)| x < width && y < height)
    }

    pub fn unset(&mut self, x: usize, y: usize) {
        self.words[y * self.stride + x / 64] &= !(1 << (x % 64));
    }

    pub fn set(&mut self, x: usize, y: usize) {
        self.words[y * self.stride + x / 64] |= 1 << (x % 64);
    }

    pub fn get(&self, x: usize, y: usize) -> bool {
        self.words[y * self.stride + x / 64] >> (x % 64) & 1 == 1
    }

    pub fn count(&self) -> u64 {
        self.words.iter().map(|w| u64::from(w.count_ones())).sum()
    }

    /// Marks pixels whose centre lies within half a line width of the segment.
    pub fn draw(&mut self, e: &Extrusion) {
        let r = e.width / 2.0;
        let (a, b) = (e.from, e.to);
        let length = a.distance(b);
        let normal = if length > 1e-9 {
            Point { x: -(b.y - a.y) / length * r, y: (b.x - a.x) / length * r }
        } else {
            Point::default()
        };
        let corners = [
            Point { x: a.x + normal.x, y: a.y + normal.y },
            Point { x: b.x + normal.x, y: b.y + normal.y },
            Point { x: b.x - normal.x, y: b.y - normal.y },
            Point { x: a.x - normal.x, y: a.y - normal.y },
        ];
        let first = self.index(a.y.min(b.y) - r - self.origin.y).max(0);
        let last = self.index(a.y.max(b.y) + r - self.origin.y).min(self.height as i64 - 1);
        for row in first..=last {
            let y = self.origin.y + (row as f64 + 0.5) * self.resolution;
            // The shape is convex, so its extent on a row is the hull of the extents of its parts.
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for c in [a, b] {
                let h2 = r * r - (y - c.y) * (y - c.y);
                if h2 >= 0.0 {
                    lo = lo.min(c.x - h2.sqrt());
                    hi = hi.max(c.x + h2.sqrt());
                }
            }
            for i in 0..4 {
                let (p, q) = (corners[i], corners[(i + 1) % 4]);
                if (p.y <= y) != (q.y <= y) {
                    let x = p.x + (y - p.y) * (q.x - p.x) / (q.y - p.y);
                    lo = lo.min(x);
                    hi = hi.max(x);
                }
            }
            if lo <= hi {
                let from = ((lo - self.origin.x) / self.resolution - 0.5).ceil().max(0.0) as usize;
                let to = ((hi - self.origin.x) / self.resolution - 0.5).floor();
                if to >= from as f64 {
                    self.fill_row(row as usize, from, (to as usize).min(self.width - 1));
                }
            }
        }
    }

    fn index(&self, offset: f64) -> i64 {
        (offset / self.resolution).floor() as i64
    }

    fn fill_row(&mut self, row: usize, from: usize, to: usize) {
        if from > to {
            return;
        }
        let base = row * self.stride;
        let (first, last) = (from / 64, to / 64);
        let head = u64::MAX << (from % 64);
        let tail = u64::MAX >> (63 - to % 64);
        if first == last {
            self.words[base + first] |= head & tail;
        } else {
            self.words[base + first] |= head;
            self.words[base + first + 1..base + last].fill(u64::MAX);
            self.words[base + last] |= tail;
        }
    }

    pub fn merge(&mut self, other: &Bitmap) {
        for (a, b) in self.words.iter_mut().zip(&other.words) {
            *a |= b;
        }
    }

    /// Leaves only what `other` does not have.
    pub fn remove(&mut self, other: &Bitmap) {
        self.words.iter_mut().zip(&other.words).for_each(|(a, b)| *a &= !b);
    }

    /// Leaves only what `other` has, too.
    pub fn keep(&mut self, other: &Bitmap) {
        self.words.iter_mut().zip(&other.words).for_each(|(a, b)| *a &= b);
    }

    /// What is within `pixels` of `self`, to about 5%.
    pub fn grown(&self, pixels: usize) -> Bitmap {
        let mut grown = self.clone();
        for step in 0..pixels {
            let from = grown.words.clone();
            // Squares and diamonds in turn make an octagon.
            let is_square = step % 5 < 2;
            let row_of = |row: usize| &from[row * self.stride..(row + 1) * self.stride];
            let sideways = |row: &[u64], w: usize| {
                let left = if w > 0 { row[w - 1] >> 63 } else { 0 };
                let right = if w + 1 < row.len() { row[w + 1] << 63 } else { 0 };
                row[w] | row[w] << 1 | left | row[w] >> 1 | right
            };
            for (y, out) in grown.words.chunks_exact_mut(self.stride).enumerate() {
                for (w, out) in out.iter_mut().enumerate() {
                    *out |= sideways(row_of(y), w);
                    for next in
                        [y.checked_sub(1), Some(y + 1).filter(|y| *y < self.height)].into_iter().flatten()
                    {
                        *out |= if is_square { sideways(row_of(next), w) } else { row_of(next)[w] };
                    }
                }
            }
        }
        grown
    }

    /// Pixels of `self` that are within one pixel of a pixel of `other`.
    pub fn matched(&self, other: &Bitmap) -> u64 {
        let spread = |row: usize, word: usize| {
            let at = |w: usize| other.words[row * self.stride + w];
            let here = at(word);
            let left = if word > 0 { at(word - 1) >> 63 } else { 0 };
            let right = if word + 1 < self.stride { at(word + 1) << 63 } else { 0 };
            here | here << 1 | left | here >> 1 | right
        };
        let mut total = 0;
        for row in 0..self.height {
            for word in 0..self.stride {
                let own = self.words[row * self.stride + word];
                if own == 0 {
                    continue;
                }
                let mut near = spread(row, word);
                if row > 0 {
                    near |= spread(row - 1, word);
                }
                if row + 1 < self.height {
                    near |= spread(row + 1, word);
                }
                total += u64::from((own & near).count_ones());
            }
        }
        total
    }

    /// Share of both areas that the other one covers to within a pixel, and the summed area in pixels.
    pub fn overlap(&self, other: &Bitmap) -> (u64, u64) {
        (self.matched(other) + other.matched(self), self.count() + other.count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcode::State;

    fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> Extrusion {
        Extrusion {
            feature: 0,
            tool: 0,
            from: Point { x: x0, y: y0 },
            to: Point { x: x1, y: y1 },
            volume: 1.0,
            width: 0.4,
            height: 0.2,
            starts_path: true,
            state: State::default(),
        }
    }

    fn bitmap(e: &Extrusion) -> Bitmap {
        let bounds = Bounds { min: Point { x: -1.0, y: -1.0 }, max: Point { x: 11.0, y: 11.0 } };
        let mut bitmap = Bitmap::new(bounds, RESOLUTION);
        bitmap.draw(e);
        bitmap
    }

    #[test]
    fn area_is_a_capsule() {
        for e in [line(0.0, 0.0, 10.0, 0.0), line(0.0, 0.0, 0.0, 10.0), line(0.0, 0.0, 7.0, 7.0)] {
            let expected = e.length() * 0.4 + std::f64::consts::PI * 0.04;
            let area = bitmap(&e).count() as f64 * RESOLUTION * RESOLUTION;
            assert!((area / expected - 1.0).abs() < 0.03, "{area} vs {expected}");
        }
    }

    #[test]
    fn grows_evenly() {
        let dot = bitmap(&Extrusion { width: 0.06, ..line(5.025, 5.025, 5.025, 5.025) });
        let grown = dot.grown(20);
        let expected = std::f64::consts::PI * (20.0f64 + 0.5).powi(2);
        assert!((grown.count() as f64 / expected - 1.0).abs() < 0.12, "{} {expected}", grown.count());
        let (mut both, mut rest) = (grown.clone(), grown.clone());
        both.keep(&dot);
        rest.remove(&dot);
        assert_eq!((both.count(), rest.count()), (dot.count(), grown.count() - dot.count()));
    }

    #[test]
    fn overlap_forgives_one_pixel_only() {
        let share = |dy: f64| {
            let (matched, total) =
                bitmap(&line(0.0, 0.0, 10.0, 0.0)).overlap(&bitmap(&line(0.0, dy, 10.0, dy)));
            matched as f64 / total as f64
        };
        assert_eq!(share(0.04), 1.0);
        assert!(share(0.15) < 0.8);
        assert_eq!(share(1.0), 0.0);
    }
}
