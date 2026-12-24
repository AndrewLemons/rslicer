//! What makes support good, for trees whose branches need not be where those of the reference are: it stands on something,
//! stays clear of the object, and holds the overhangs.

use rayon::prelude::*;

use crate::gcode::{Layer, Print};
use crate::raster::{Bitmap, Bounds};
use crate::score::{Row, Status};

/// Pixel size in mm.
const PIXEL: f64 = 0.1;
/// Pieces of support smaller than this, in mm², may be specks of rounding.
const PIECE: f64 = 0.05;
/// Support holds what is this far beside it, in mm.
const REACH: f64 = 0.5;
/// An overhang is steep if it sticks out this much further than the layer is high.
const STEEP: f64 = 1.8;
/// How much of a line may be in the object, in mm: edges are only known to a pixel.
const TOUCH: f64 = 0.2;
/// Layers below support on which the object may carry it.
const FOOT: usize = 4;
/// What all of a print may have inside of the object or in the air, in mm², before it counts as more than rounding.
const NOTHING: f64 = 1.0;

/// Whether the settings of a print ask for organic support.
// The same rule as Orca: SupportParameters.hpp::SupportParameters.
pub fn is_organic(print: &Print) -> bool {
    let of = |key: &str| print.config.get(key).map_or("", String::as_str);
    of("enable_support") == "1"
        && of("support_type").starts_with("tree")
        && matches!(of("support_style"), "organic" | "default" | "grid" | "snug" | "")
}

pub fn is_support(feature: &str) -> bool {
    matches!(feature, "Support" | "Support interface" | "Support transition")
}

pub fn is_object(feature: &str) -> bool {
    !is_support(feature) && !matches!(feature, "Skirt" | "Brim" | "Prime tower" | "Custom")
}

/// Whether a wall can have air at its side. Overhanging walls may be outer or inner ones.
fn is_outer(feature: &str) -> bool {
    matches!(feature, "Outer wall" | "Overhang wall")
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quality {
    /// Area in mm² of pieces with nothing below them.
    pub floating: f64,
    /// Area in mm² in the object.
    pub inside: f64,
    /// Area in mm² of steep overhangs, and how much of it is above support.
    pub steep: f64,
    pub held: f64,
    /// In mm³.
    pub volume: f64,
}

impl Quality {
    fn share(&self) -> f64 {
        if self.steep > 0.0 { self.held / self.steep * 100.0 } else { 100.0 }
    }
}

struct Slice {
    object: Bitmap,
    support: Bitmap,
}

/// In mm³.
pub fn support_volume(print: &Print) -> f64 {
    let all = print.layers.iter().flat_map(|l| &l.extrusions);
    all.filter(|e| is_support(print.feature(e.feature))).map(|e| e.volume).sum()
}

pub fn measure(print: &Print) -> Quality {
    let used = |l: &Layer, of: fn(&str) -> bool| {
        let moves = l.extrusions.iter().filter(|e| of(print.feature(e.feature)));
        moves.copied().collect::<Vec<_>>()
    };
    let bounds =
        print.layers.iter().filter_map(|l| Bounds::of(used(l, is_object).iter().chain(&used(l, is_support))));
    let Some(bounds) = bounds.reduce(Bounds::union) else { return Quality::default() };
    let slices: Vec<Slice> = print
        .layers
        .par_iter()
        .map(|layer| {
            let drawn = |of: fn(&str) -> bool| {
                let mut bitmap = Bitmap::new(bounds, PIXEL);
                used(layer, of).iter().for_each(|e| bitmap.draw(e));
                bitmap
            };
            let lines = drawn(is_object);
            Slice { object: solid(lines, &drawn(is_outer)), support: drawn(is_support) }
        })
        .collect();
    let gap = print.config.get("support_top_z_distance").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    let pixels = |mm: f64| (mm / PIXEL).round() as usize;
    let area = |b: &Bitmap| b.count() as f64 * PIXEL * PIXEL;

    let of_layer = |i: usize| {
        let (slice, height) = (&slices[i], print.layers[i].height);
        let mut quality = Quality::default();
        // Eroded, by growing what is around it.
        let mut around = slice.object.grown(1);
        around.remove(&slice.object);
        let mut inside = slice.support.clone();
        inside.keep(&slice.object);
        inside.remove(&around.grown(pixels(TOUCH)));
        quality.inside = area(&inside);
        let volumes = print.layers[i].extrusions.iter().filter(|e| is_support(print.feature(e.feature)));
        quality.volume = volumes.map(|e| e.volume).sum();
        if i == 0 {
            return quality;
        }
        // Lines may cross a hollow trunk or begin in one.
        let mut below = filled(&slices[i - 1].support);
        slices[i.saturating_sub(FOOT)..i].iter().for_each(|s| below.merge(&s.object));
        let alone = |piece: &Vec<(usize, usize)>| {
            piece.len() as f64 * PIXEL * PIXEL > PIECE && !piece.iter().any(|&(x, y)| below.get(x, y))
        };
        let pieces = pieces(&slice.support);
        quality.floating = pieces.iter().filter(|p| alone(p)).map(|p| p.len() as f64 * PIXEL * PIXEL).sum();
        let gap = (gap / height.max(0.01)).round() as usize + 1;
        if i > gap {
            let mut steep = slice.object.clone();
            steep.remove(&slices[i - 1].object.grown(pixels(STEEP * height)));
            quality.steep = area(&steep);
            steep.keep(&slices[i - gap].support.grown(pixels(REACH)));
            quality.held = area(&steep);
        }
        quality
    };
    let qualities: Vec<Quality> = (0..slices.len()).into_par_iter().map(of_layer).collect();
    qualities.into_iter().fold(Quality::default(), |a, b| Quality {
        floating: a.floating + b.floating,
        inside: a.inside + b.inside,
        steep: a.steep + b.steep,
        held: a.held + b.held,
        volume: a.volume + b.volume,
    })
}

/// The row of the report.
pub fn row(reference: &Print, candidate: &Print) -> Row {
    let [theirs, ours] = [reference, candidate].map(measure);
    judge(&theirs, &ours)
}

fn judge(theirs: &Quality, ours: &Quality) -> Row {
    let change = if theirs.volume > 0.0 { (ours.volume / theirs.volume - 1.0) * 100.0 } else { 0.0 };
    let checks = [
        (ours.floating <= NOTHING, "support in the air"),
        (ours.inside <= NOTHING, "support in the object"),
        (ours.share() >= theirs.share() - 1.0, "overhangs that nothing holds"),
        (change.abs() <= 15.0 && (ours.volume > 0.0) == (theirs.volume > 0.0), "another volume of support"),
    ];
    let worst: Vec<String> = checks.iter().filter(|(ok, _)| !ok).map(|(_, what)| (*what).into()).collect();
    Row {
        name: "Support".into(),
        value: format!(
            "holds {:.1}% vs {:.1}% of steep overhangs, {:.2} vs {:.2} mm² in the air, {:.2} vs {:.2} mm² in the object, \
             {change:+.1}% volume",
            ours.share(),
            theirs.share(),
            ours.floating,
            theirs.floating,
            ours.inside,
            theirs.inside,
        ),
        target: "≥ reference − 1, none, none, within 15%".into(),
        status: if worst.is_empty() { Status::Pass } else { Status::Fail },
        worst,
    }
}

/// Connected pixels, sideways and up and down.
fn pieces(of: &Bitmap) -> Vec<Vec<(usize, usize)>> {
    let mut seen = Bitmap::empty_like(of);
    let mut out = Vec::new();
    for start in of.pixels() {
        if !seen.get(start.0, start.1) {
            let mut piece = Vec::new();
            flood(start, &mut seen, |x, y| of.get(x, y), |x, y| piece.push((x, y)));
            out.push(piece);
        }
    }
    out
}

fn flood(
    start: (usize, usize),
    seen: &mut Bitmap,
    belongs: impl Fn(usize, usize) -> bool,
    mut visit: impl FnMut(usize, usize),
) {
    let mut open = vec![start];
    seen.set(start.0, start.1);
    while let Some((x, y)) = open.pop() {
        visit(x, y);
        for (x, y) in seen.neighbours(x, y) {
            if !seen.get(x, y) && belongs(x, y) {
                seen.set(x, y);
                open.push((x, y));
            }
        }
    }
}

/// With all that the lines surround.
fn filled(lines: &Bitmap) -> Bitmap {
    let mut outside = Bitmap::empty_like(lines);
    flood((0, 0), &mut outside, |x, y| !lines.get(x, y), |_, _| ());
    outside.inverted()
}

/// The area that the lines of an object fill: with the gaps between lines and in sparse infill, but not with the holes
/// of the model, which have outer walls all around.
fn solid(lines: Bitmap, outer: &Bitmap) -> Bitmap {
    let mut out = filled(&lines);
    let mut gaps = out.clone();
    gaps.remove(&lines);
    let mut seen = Bitmap::empty_like(&lines);
    for start in gaps.pixels() {
        if seen.get(start.0, start.1) {
            continue;
        }
        let (mut own, mut edge, mut walls) = (Vec::new(), 0u32, 0u32);
        flood(start, &mut seen, |x, y| gaps.get(x, y), |x, y| own.push((x, y)));
        for &(x, y) in &own {
            for (x, y) in lines.neighbours(x, y).filter(|&(x, y)| lines.get(x, y)) {
                edge += 1;
                walls += u32::from(outer.get(x, y));
            }
        }
        if f64::from(walls) >= 0.95 * f64::from(edge) {
            own.iter().for_each(|&(x, y)| out.unset(x, y));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block with a shelf over support, which starts at a layer, and spans a range along X.
    fn shelf(from_layer: usize, support: [f64; 2], flow: f64) -> Print {
        let mut text = String::from("M83\n");
        let fill = |feature: &str, [from, to]: [f64; 2], flow: f64| {
            let mut text = format!(";TYPE:{feature}\n");
            for line in 0..25 {
                let y = f64::from(line) * 0.4;
                text +=
                    &format!("G1 X{from} Y{y} F9000\nG1 X{to} Y{y} E{} F1800\n", (to - from) * 0.034 * flow);
            }
            text
        };
        for layer in 0..14 {
            let z = 0.2 * (layer + 1) as f64;
            text += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n");
            text += &fill("Internal solid infill", [0.0, if layer < 10 { 10.0 } else { 30.0 }], 1.0);
            if (from_layer..9).contains(&layer) {
                text += &fill("Support", support, flow);
            }
        }
        let mut print = Print::parse(&text);
        print.config.insert("support_top_z_distance".into(), "0.2".into());
        print
    }

    #[test]
    fn support_has_to_stand_and_hold() {
        let good = shelf(0, [11.0, 30.0], 1.0);
        let measured = measure(&good);
        assert!(measured.share() > 99.0 && measured.steep > 150.0, "{measured:?}");
        assert_eq!((measured.floating, measured.inside), (0.0, 0.0));
        for (candidate, expected) in [
            (shelf(0, [11.0, 30.0], 1.0), None),
            // Elsewhere, but as good.
            (shelf(0, [11.2, 30.4], 1.1), None),
            (shelf(2, [11.0, 30.0], 1.2), Some("support in the air")),
            (shelf(0, [7.0, 29.9], 0.85), Some("support in the object")),
            (shelf(0, [13.0, 30.0], 1.1), Some("overhangs that nothing holds")),
            (shelf(0, [11.0, 30.0], 1.2), Some("another volume of support")),
            (shelf(0, [11.0, 30.0], 0.8), Some("another volume of support")),
        ] {
            let row = row(&good, &candidate);
            assert_eq!(row.worst.first().map(String::as_str), expected, "{row:?}");
            assert_eq!(row.status == Status::Pass, expected.is_none());
        }
    }

    #[test]
    fn only_organic_support_is_not_compared_by_place() {
        let settings = |mut print: Print, style: &str| {
            for (key, value) in
                [("enable_support", "1"), ("support_type", "tree(auto)"), ("support_style", style)]
            {
                print.config.insert(key.into(), value.into());
            }
            print
        };
        let status = |style, support, moved: f64| {
            let reference = settings(shelf(0, [11.0, 30.0], 1.0), style);
            let mut candidate = settings(shelf(0, support, 1.0), style);
            let object = candidate.features.iter().position(|f| f == "Internal solid infill").unwrap();
            let lines = candidate.layers.iter_mut().flat_map(|l| &mut l.extrusions);
            for e in lines.filter(|e| usize::from(e.feature) == object) {
                (e.from.x, e.to.x) = (e.from.x + moved, e.to.x + moved);
            }
            let report = crate::score::compare(&reference, &candidate);
            ["Coverage", "Coverage by feature"].map(|name| report.row(name).unwrap().status)
        };
        let shifted = [16.0, 35.0];
        assert_eq!(status("organic", shifted, 0.0), [Status::Pass; 2]);
        assert_eq!(status("tree_slim", shifted, 0.0), [Status::Fail; 2]);
        assert_eq!(status("organic", [11.0, 30.0], 2.0), [Status::Fail; 2]);

        // Its amount has limits of its own, and that of all else is as strict as ever.
        let filament = |style, thinner: &str| {
            let reference = settings(shelf(0, [11.0, 30.0], 1.0), style);
            let mut candidate = settings(shelf(0, [11.0, 30.0], 1.0), style);
            let feature = candidate.features.iter().position(|f| f == thinner).unwrap();
            let lines = candidate.layers.iter_mut().flat_map(|l| &mut l.extrusions);
            for e in lines.filter(|e| usize::from(e.feature) == feature) {
                candidate.volume -= 0.1 * e.volume;
                e.volume *= 0.9;
            }
            crate::score::compare(&reference, &candidate).row("Filament").unwrap().status
        };
        let object = "Internal solid infill";
        assert_eq!(filament("organic", "Support"), Status::Pass);
        assert_eq!(filament("tree_slim", "Support"), Status::Fail);
        assert_eq!(filament("organic", object), Status::Fail);
    }

    #[test]
    fn holes_are_no_part_of_an_object() {
        let ring = |feature: &str, from: f64, to: f64| {
            let corners = [(from, from), (to, from), (to, to), (from, to), (from, from)];
            let mut text = format!("G1 X{from} Y{from} F9000\n;TYPE:{feature}\n");
            let amount = (to - from) * 0.034;
            corners[1..].iter().for_each(|(x, y)| text += &format!("G1 X{x} Y{y} E{amount} F1800\n"));
            text
        };
        // Between two walls.
        let fill = ";TYPE:Sparse infill\nG1 X0 Y10 F9000\nG1 X5 Y10 E.17 F1800\nG1 X15 Y10 F9000\nG1 X20 Y10 E.17 F1800\n";
        let start = "M83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n";
        let area = |inner: &str| {
            let print = Print::parse(&format!("{start}{}{inner}{fill}", ring("Outer wall", 0.0, 20.0)));
            let layer = &print.layers[0];
            let bounds = Bounds::of(layer.extrusions.iter()).unwrap();
            let [mut lines, mut outer] = [(); 2].map(|()| Bitmap::new(bounds, PIXEL));
            for e in &layer.extrusions {
                lines.draw(e);
                if is_outer(print.feature(e.feature)) {
                    outer.draw(e);
                }
            }
            solid(lines, &outer).count() as f64 * PIXEL * PIXEL
        };
        let (hole, void) = (area(&ring("Outer wall", 5.0, 15.0)), area(&ring("Sparse infill", 5.0, 15.0)));
        assert!((void - 418.0).abs() < 5.0, "{void}");
        assert!((hole - 327.0).abs() < 5.0, "{hole}");
    }
}
