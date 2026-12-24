//! How far lines of bridges over infill hang free.

use rayon::prelude::*;

use crate::gcode::{Extrusion, Layer, Point, Print};
use crate::holding;
use crate::raster::{Bitmap, Bounds, RESOLUTION};
use crate::score::{Row, SPARSE, Status, direction_difference, row, worst};

const BRIDGE: &str = "Internal Bridge";
/// What moves with a bridge that turns: its lines end elsewhere, so there is more or less room for the others.
pub const MOVED_BY_TURNS: [&str; 3] = [BRIDGE, "Internal solid infill", SPARSE];
/// A bridge is looked for where infill is hollow almost as deep as a thread is thick, so one that turns moves those on this
/// many layers above.
const LAYERS_ABOVE: usize = 3;
/// How much of the length of the lines has to run another way for a bridge that turned.
const TURNED: f64 = 0.1;
/// How much longer our lines may hang free than those of the reference if they run another way.
const LONGER: f64 = 1.1;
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

/// Whether a turned bridge of ours does as well as that of the reference: lines hang free at most 10% longer, and both
/// cover the same area but for their ends.
///
/// The lines end where they find hold, so the area they cover beyond what they have to depends on their direction. An end
/// is no longer than about half a mean span. What lies farther inside, and three quarters of the whole, has to be solid on the
/// other side as well. A bridge so narrow that it is nothing but ends proves nothing, and gets no exemption.
fn is_as_good(layers: [(&Print, &Layer); 2], spans: [Spans; 2]) -> bool {
    if spans[1].mean() > LONGER * spans[0].mean() {
        return false;
    }
    let Some(bounds) = Bounds::of(layers.iter().flat_map(|(_, l)| &l.extrusions)) else { return false };
    let draw = |(print, layer): (&Print, &Layer), is_drawn: fn(&str) -> bool| {
        let mut out = Bitmap::new(bounds, RESOLUTION);
        layer.extrusions.iter().filter(|e| is_drawn(print.feature(e.feature))).for_each(|e| out.draw(e));
        out
    };
    let bridges = layers.map(|l| draw(l, |f| f == BRIDGE));
    let solid = layers.map(|l| draw(l, |f| holding::is_object(f) && f != SPARSE));
    let covers = |solid: &Bitmap, bridge: &Bitmap, share: f64| {
        bridge.count() > 0 && bridge.matched(solid) as f64 >= share * bridge.count() as f64
    };
    // Lines leave gaps of a few pixels, which have to close first.
    const GAPS: usize = 5;
    let end = (spans[0].mean() / 2.0 / RESOLUTION).round() as usize;
    let inside = |bridge: &Bitmap| bridge.grown(GAPS).inverted().grown(GAPS + end).inverted();
    [(0, 1), (1, 0)].iter().all(|&(own, other)| {
        covers(&solid[other], &bridges[own], 0.75) && covers(&solid[other], &inside(&bridges[own]), 0.99)
    })
}

/// For each pair of layers, whether a bridge over infill turned there or shortly below and is as good as that of the reference.
pub fn affected_by_turns(
    reference: &Print,
    candidate: &Print,
    pairs: &[(usize, usize)],
    their_spans: &[Spans],
    our_spans: &[Spans],
) -> Vec<bool> {
    let turned = |&(i, j): &(usize, usize)| {
        let layers = [(reference, &reference.layers[i]), (candidate, &candidate.layers[j])];
        let lines = layers
            .map(|(p, l)| l.extrusions.iter().filter(|e| p.feature(e.feature) == BRIDGE).collect::<Vec<_>>());
        lines.iter().all(|l| !l.is_empty())
            && direction_difference(&lines[0], &lines[1]).0 > TURNED
            && is_as_good(layers, [their_spans[i], our_spans[j]])
    };
    let turned: Vec<bool> = pairs.par_iter().map(turned).collect();
    (0..turned.len()).map(|k| turned[k.saturating_sub(LAYERS_ABOVE)..=k].contains(&true)).collect()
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

    /// Six layers of 30 x 30 mm: a grid with lines every `cell` mm, and on the third layer a bridge over `area` along x or y.
    fn bridged(along_x: bool, area: [f64; 4], cell: f64) -> Print {
        let mut text = String::from("M83\n");
        let line = |[x0, y0, x1, y1]: [f64; 4]| {
            let e = (x1 - x0).hypot(y1 - y0) * 0.035;
            format!("G1 X{x0} Y{y0} F9000\nG1 X{x1} Y{y1} E{e} F3000\n")
        };
        for layer in 1..=6 {
            text +=
                &format!(";LAYER_CHANGE\n;Z:{0}\n;HEIGHT:0.2\n;TYPE:Sparse infill\n", f64::from(layer) * 0.2);
            for at in (0..).map(|i| f64::from(i) * cell).take_while(|at| *at <= 30.0) {
                text += &(line([at, 0.0, at, 30.0]) + &line([0.0, at, 30.0, at]));
            }
            if layer == 3 {
                text += ";TYPE:Internal Bridge\n";
                let [x0, y0, x1, y1] = area;
                let (low, high) = if along_x { (y0, y1) } else { (x0, x1) };
                for at in (0..).map(|i| low + f64::from(i) * 0.42).take_while(|at| *at <= high) {
                    text += &line(if along_x { [x0, at, x1, at] } else { [at, y0, at, y1] });
                }
            }
        }
        Print::parse(&text)
    }

    #[test]
    fn turned_bridges_may_end_elsewhere() {
        let affected = |a: &Print, b: &Print| {
            let pairs: Vec<_> = (0..a.layers.len()).map(|i| (i, i)).collect();
            affected_by_turns(a, b, &pairs, &measure(a), &measure(b))
        };
        // The solid area is 18 mm wide, and lines go on to the next line of the grid.
        let reference = bridged(true, [5.0, 6.0, 25.0, 24.0], 5.0);
        let turned = bridged(false, [6.0, 5.0, 24.0, 25.0], 5.0);
        assert_eq!(affected(&reference, &turned), [false, false, true, true, true, true]);
        assert_eq!(affected(&reference, &reference), [false; 6]);
        let row = |candidate: &Print, name: &str| {
            let report = crate::score::compare(&reference, candidate);
            let row = report.rows.into_iter().find(|r| r.name == name).unwrap();
            (row.status, row.value.contains("infill of 4 layers left out"))
        };
        // Solid infill that only one side has on the layer above.
        let mut more = turned.clone();
        let mut extra = more.layers[2].extrusions.clone();
        let solid = more.features.len() as u16;
        more.features.push("Internal solid infill".into());
        extra.iter_mut().for_each(|e| e.feature = solid);
        more.layers[3].extrusions.extend(extra.clone());
        for name in ["Feature sets", "Line directions"] {
            assert_eq!(row(&more, name), (Status::Pass, true), "{name}");
        }
        more.layers[1].extrusions.extend(extra);
        assert_eq!(row(&more, "Feature sets"), (Status::Fail, true));
        // Part of the area is left open.
        assert_eq!(affected(&reference, &bridged(false, [6.0, 5.0, 21.5, 25.0], 5.0)), [false; 6]);
        // Nothing but ends.
        let [a, b] = [bridged(true, [5.0, 8.0, 10.0, 10.0], 5.0), bridged(false, [6.0, 5.0, 8.0, 10.0], 5.0)];
        assert_eq!(affected(&a, &b), [false; 6]);
        // Ours hangs free for longer.
        let mut sagging = turned.clone();
        sagging.layers[1].extrusions.retain(|e| (e.from.y - 15.0).abs() > 0.1 || e.from.y != e.to.y);
        assert_eq!(affected(&reference, &sagging), [false; 6]);
    }
}
