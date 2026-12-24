//! How far lines of bridges over infill hang free.

use rayon::prelude::*;

use crate::gcode::{Extrusion, Point, Print};
use crate::score::{Row, Status, row, worst};

pub const BRIDGE: &str = "Internal Bridge";
/// Shorter moves in mm link the lines of a bridge rather than span anything.
const LINK: f64 = 1.5;

/// The free pieces of bridge lines, cut wherever they cross a line of the layer below.
#[derive(Clone, Copy, Default, Debug)]
pub struct Spans {
    length: f64,
    squares: f64,
}

impl Spans {
    /// How long the piece is that a bit of line belongs to, on average over all bits, in mm. Counting each piece once
    /// would let many short ones hide a long one, which is the one that sags.
    pub fn mean(&self) -> f64 {
        if self.length > 0.0 { self.squares / self.length } else { 0.0 }
    }

    fn add(&mut self, other: Spans) {
        self.length += other.length;
        self.squares += other.squares;
    }

    fn of(line: &Extrusion, below: &[Extrusion]) -> Spans {
        let mut cuts = vec![0.0, 1.0];
        cuts.extend(below.iter().filter_map(|b| crossing(line, b)));
        cuts.sort_by(f64::total_cmp);
        let length = line.length();
        let squares = cuts.windows(2).map(|w| ((w[1] - w[0]) * length).powi(2)).sum();
        Spans { length, squares }
    }
}

/// How far along `line` it crosses `other`, from 0 to 1.
fn crossing(line: &Extrusion, other: &Extrusion) -> Option<f64> {
    let apart = |of: fn(Point) -> f64| {
        let ([a, b], [c, d]) = ([line.from, line.to].map(of), [other.from, other.to].map(of));
        a.max(b) < c.min(d) || c.max(d) < a.min(b)
    };
    if apart(|p| p.x) || apart(|p| p.y) {
        return None;
    }
    let vector = |from: Point, to: Point| (to.x - from.x, to.y - from.y);
    let cross = |a: (f64, f64), b: (f64, f64)| a.0 * b.1 - a.1 * b.0;
    let (u, v, w) = (vector(line.from, line.to), vector(other.from, other.to), vector(line.from, other.from));
    let area = cross(u, v);
    let (along, across) = (cross(w, v) / area, cross(w, u) / area);
    // Not finite for parallel lines, which is outside as well.
    ((0.0..=1.0).contains(&along) && (0.0..=1.0).contains(&across)).then_some(along)
}

/// The spans on each layer.
pub fn measure(print: &Print) -> Vec<Spans> {
    let of_layer = |i: usize| {
        let mut spans = Spans::default();
        let Some(below) = i.checked_sub(1).map(|i| &print.layers[i].extrusions) else { return spans };
        let is_line = |e: &&Extrusion| e.length() >= LINK && print.feature(e.feature) == BRIDGE;
        print.layers[i].extrusions.iter().filter(is_line).for_each(|e| spans.add(Spans::of(e, below)));
        spans
    };
    (0..print.layers.len()).into_par_iter().map(of_layer).collect()
}

/// Tells how the spans compare, if there are any. For information: other rows judge the bridges.
pub fn span_row(reference: &[Spans], candidate: &[Spans], pairs: &[(usize, usize)]) -> Option<Row> {
    let total = |spans: &[Spans]| {
        let mut sum = Spans::default();
        spans.iter().for_each(|s| sum.add(*s));
        sum
    };
    let (theirs, ours) = (total(reference), total(candidate));
    if theirs.length + ours.length == 0.0 {
        return None;
    }
    let longer = pairs.iter().filter_map(|&(i, j)| {
        let (a, b) = (reference[i], candidate[j]);
        let excess = b.mean() / a.mean();
        (a.length > 0.0 && excess > 1.1)
            .then(|| (excess * b.length, format!("layer {i}: {:.2} vs {:.2} mm", b.mean(), a.mean())))
    });
    Some(row(
        "Bridge spans",
        format!("{:.2} vs {:.2} mm free on average", ours.mean(), theirs.mean()),
        "",
        Status::Info,
        worst(longer.collect()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_end_at_the_lines_below() {
        let mut text = String::from("M83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;TYPE:Sparse infill\n");
        for x in [0, 10, 14] {
            text += &format!("G1 X{x} Y-5 F9000\nG1 X{x} Y5 E1 F3000\n");
        }
        // The second line passes beside those below.
        text += ";LAYER_CHANGE\n;Z:0.4\n;HEIGHT:0.2\n;TYPE:Internal Bridge\n";
        text += "G1 X0 Y0 F9000\nG1 X14 Y0 E1 F3000\nG1 X14 Y1 E.1\nG1 X14 Y6 F9000\nG1 X8 Y6 E1 F3000\n";
        let spans = measure(&Print::parse(&text));
        assert_eq!(spans[0].length, 0.0);
        assert!((spans[1].length - 20.0).abs() < 1e-9, "{spans:?}");
        assert!((spans[1].mean() - (100.0 + 16.0 + 36.0) / 20.0).abs() < 1e-9, "{spans:?}");
        let row = span_row(&spans, &spans, &[(0, 0), (1, 1)]).unwrap();
        assert!(row.worst.is_empty() && row.value.starts_with("7.60 vs 7.60"), "{row:?}");
        assert!(span_row(&spans[..1], &spans[..1], &[(0, 0)]).is_none());
    }
}
