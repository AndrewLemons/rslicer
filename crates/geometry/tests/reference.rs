//! Compares area algorithms with the reference on sliced models, through `tools/oracle`.
//!
//! Needs the oracle build and the stage dumps of three parity cases:
//! `cargo nextest run -p rslicer-geometry --test reference --run-ignored all --no-capture`

use std::fmt::Write as _;
use std::path::{Path as FilePath, PathBuf};
use std::process::Command;
use std::time::Instant;

use rslicer_geometry::*;

const MM: f64 = UNITS_PER_MM;
const CASES: [&str; 3] = ["benchy-x1c", "idler-x1c-arcs", "bunny-organic"];

fn root() -> PathBuf {
    FilePath::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn points(text: &str) -> Vec<Point> {
    let number = |s: &str| s.parse::<f64>().unwrap();
    let pairs = text.split_whitespace().map(|p| p.split_once(',').unwrap());
    pairs.map(|(x, y)| Point::from_mm(glam::DVec2::new(number(x), number(y)))).collect()
}

/// Reads "contour" and "hole" lines, starting a new set at every line that `split` accepts.
fn read(text: &str, split: impl Fn(&str) -> bool) -> Vec<MultiPolygon> {
    let mut sets: Vec<Vec<Vec<Polygon>>> = Vec::new();
    for line in text.lines().map(str::trim) {
        if split(line) {
            sets.push(Vec::new());
        } else if let Some(contour) = line.strip_prefix("contour ") {
            sets.last_mut().unwrap().push(vec![points(contour).into()]);
        } else if let Some(hole) = line.strip_prefix("hole ") {
            sets.last_mut().unwrap().last_mut().unwrap().push(points(hole).into());
        }
    }
    let area = |rings: &Vec<Polygon>| ExPolygon::from_rings(rings.iter().map(|r| &**r));
    sets.iter()
        .map(|set| {
            let mut out = MultiPolygon::new();
            set.iter().for_each(|rings| out.push(area(rings).as_ref()));
            out
        })
        .collect()
}

/// The islands of every layer.
fn layers(case: &str) -> Vec<MultiPolygon> {
    let path = root().join(format!(".reference/cases/{case}/stages/object0-1-slices.txt"));
    let text = std::fs::read_to_string(&path).expect("run tools/oracle/dump.sh for the case");
    // Each layer lists its islands, then the same split by region.
    let mut islands = String::new();
    let mut keep = false;
    for line in text.lines() {
        match line.split_whitespace().next() {
            Some("islands") => keep = true,
            Some("contour" | "hole") => {}
            _ => {
                keep = false;
                continue;
            }
        }
        if keep {
            islands.push_str(line);
            islands.push('\n');
        }
    }
    read(&islands, |line| line == "islands")
}

fn write(out: &mut String, areas: &MultiPolygon) {
    for area in areas.iter() {
        for (i, ring) in area.rings().enumerate() {
            out.push_str(if i == 0 { "contour" } else { "hole" });
            for p in ring.iter() {
                let mm = p.to_mm();
                write!(out, " {:.5},{:.5}", mm.x, mm.y).unwrap();
            }
            out.push('\n');
        }
    }
}

/// Output of the reference for each case, and the time it took without reading and printing.
fn reference(operation: &str, cases: &[(MultiPolygon, MultiPolygon)]) -> (Vec<String>, f64) {
    let mut input = String::new();
    for (first, second) in cases {
        input.push_str("case\n");
        write(&mut input, first);
        input.push_str("second\n");
        write(&mut input, second);
    }
    let file = std::env::temp_dir().join(format!("rslicer-geometry-{operation}-{}.txt", std::process::id()));
    std::fs::write(&file, input).unwrap();
    let output = Command::new(root().join("tools/oracle/run.sh"))
        .arg(root().join("crates/geometry/tests/reference.cpp"))
        .arg(operation)
        .arg(&file)
        .output()
        .unwrap();
    std::fs::remove_file(&file).unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).unwrap();
    let (cases_text, seconds) = text.rsplit_once("seconds ").unwrap();
    let results = cases_text.split("case\n").skip(1).map(str::to_owned).collect();
    (results, seconds.trim().parse().unwrap())
}

fn areas(text: &str) -> MultiPolygon {
    read(&format!("case\n{text}"), |line| line == "case").pop().unwrap()
}

/// Runs an operation that returns areas on both sides and prints how much they differ. Returns the total difference
/// relative to the total area of the reference.
fn compare(
    operation: &str,
    name: &str,
    cases: &[(MultiPolygon, MultiPolygon)],
    ours: impl Fn(&MultiPolygon, &MultiPolygon) -> MultiPolygon,
) -> f64 {
    let (theirs, reference_seconds) = reference(operation, cases);
    assert_eq!(theirs.len(), cases.len());
    let start = Instant::now();
    let ours: Vec<MultiPolygon> = cases.iter().map(|(a, b)| ours(a, b)).collect();
    let seconds = start.elapsed().as_secs_f64();
    let (mut total, mut different, mut worst) = (0.0, 0.0, (0.0, 0));
    for (i, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
        let theirs = areas(theirs);
        let difference = ours.xor(&theirs).area();
        total += theirs.area();
        different += difference;
        if difference > worst.0 {
            worst = (difference, i);
        }
    }
    println!(
        "{operation} {name}: {:.1} mm², difference {:.4}% (worst {:.3} mm² in case {}), {:.1} ms, reference {:.1} ms",
        total / MM.powi(2),
        100.0 * different / total,
        worst.0 / MM.powi(2),
        worst.1,
        seconds * 1e3,
        reference_seconds * 1e3,
    );
    different / total
}

#[test]
#[ignore = "needs the reference"]
fn elephant_foot() {
    for name in CASES {
        let cases: Vec<_> = layers(name).into_iter().map(|l| (l, MultiPolygon::new())).collect();
        let difference = compare("elephant_foot", name, &cases, |areas, _| {
            compensate_elephant_foot(areas, 0.8 * MM, 0.2 * MM)
        });
        assert!(difference < 1e-3, "{difference}");
    }
}

#[test]
#[ignore = "needs the reference"]
fn expansion() {
    for name in CASES {
        // Top surfaces grow into the rest of their layer.
        let layers: Vec<_> = layers(name).iter().map(|l| l.offset(-0.4 * MM)).collect();
        let cases: Vec<_> = layers
            .windows(2)
            .map(|w| (w[0].difference(&w[1].snug()).opened(0.05 * MM), &w[0]))
            .map(|(top, layer)| (layer.difference(&top.snug()), top))
            .map(|(rest, top)| (top, rest))
            .filter(|(top, rest)| !top.is_empty() && !rest.is_empty())
            .collect();
        let difference = compare("expansion", name, &cases, |sources, boundaries| {
            let steps = ExpansionSteps::new(2.0 * MM, 0.2 * MM, 10);
            expand_by_source(sources, boundaries, steps).merged()
        });
        assert!(difference < 0.01, "{difference}");
    }
}

#[test]
#[ignore = "needs the reference"]
fn layer_operations() {
    for name in CASES {
        let cases: Vec<_> = layers(name).windows(2).map(|w| (w[0].clone(), w[1].clone())).collect();
        let difference = compare("layer_ops", name, &cases, |layer, above| {
            let inset = layer.offset(-0.4 * MM);
            let top = inset.difference(above).opened(0.1 * MM);
            top.union(&inset.intersection(above)).offset_with(0.4 * MM, ROUND)
        });
        assert!(difference < 1e-3, "{difference}");
    }
}

#[test]
#[ignore = "needs the reference"]
fn bridges() {
    for name in CASES {
        let cases: Vec<_> = layers(name)
            .windows(2)
            .flat_map(|w| {
                let overhangs = w[1].difference(&w[0].snug()).opened(0.3 * MM);
                overhangs.iter().map(|o| (o.to_owned().into(), w[0].clone())).collect::<Vec<_>>()
            })
            .collect();
        let (theirs, _) = reference("bridge", &cases);
        let (mut found, mut same_angle, mut same_direction, mut total, mut different) = (0, 0, 0, 0.0, 0.0);
        let mut lost = 0.0;
        for ((area, lower), theirs) in cases.iter().zip(&theirs) {
            let mut angles =
                theirs.lines().next().unwrap().split(' ').skip(1).map(|a| a.parse::<f64>().unwrap());
            let [angle, direction, unsupported] = [(); 3].map(|()| angles.next().unwrap());
            let detector = BridgeDetector::new(area, lower, 0.2 * MM);
            let best = detector.best_angle();
            let near = |a: f64, b: f64| (a - b).sin().abs() < 0.02;
            let ours = bridging_direction(area, lower);
            same_direction += usize::from(near(ours.angle, direction));
            // Directions can tie, but none may leave more of the outline unsupported.
            assert!(ours.unsupported / MM <= unsupported + 1e-3, "{name}: {ours:?}, reference {unsupported}");
            if best.is_some() != (angle >= 0.0) {
                // Whether a test line happens to skirt the edge of a single anchor. That bridges nothing.
                let covered = detector.coverage(best.unwrap_or(angle)).area() / MM.powi(2);
                assert!(covered < 1e-3, "{name}: {best:?}, reference {angle}, covers {covered} mm²");
                continue;
            }
            if let Some(best) = best {
                found += 1;
                same_angle += usize::from(near(best, angle));
                let theirs = areas(theirs);
                total += theirs.area();
                let at_their_angle = detector.coverage(angle);
                different += at_their_angle.xor(&theirs).area();
                // Where hardly anything can be bridged the best angle is up to chance; what counts is how much it covers.
                lost += (at_their_angle.area() - detector.coverage(best).area()).max(0.0);
            }
        }
        println!(
            "bridge {name}: {} overhangs, same direction {same_direction}; {found} anchored, same angle {same_angle}, \
             coverage {:.1} mm², difference {:.2}%, \
             lost by other angles {:.2}%",
            cases.len(),
            total / MM.powi(2),
            100.0 * different / total,
            100.0 * lost / total,
        );
        assert!(different <= 0.01 * total && lost <= 0.01 * total);
    }
}

#[test]
#[ignore = "needs the reference"]
fn center_lines() {
    for name in CASES {
        // What an opening removes: thin walls and the tips of corners.
        let cases: Vec<_> = layers(name)
            .iter()
            .map(|l| (l.difference(&l.opened(0.5 * MM).snug()).opened(0.02 * MM), MultiPolygon::new()))
            .filter(|(thin, _)| !thin.is_empty())
            .collect();
        let (theirs, reference_seconds) = reference("medial_axis", &cases);
        let start = Instant::now();
        let ours: Vec<Vec<ThickPolyline>> = cases
            .iter()
            .map(|(thin, _)| thin.iter().flat_map(|a| medial_axis(a, 0.1 * MM, 1.2 * MM)).collect())
            .collect();
        let seconds = start.elapsed().as_secs_f64();
        // Length, and the area that lines of that width cover.
        let measure = |line: &ThickPolyline| {
            let covered = line.segments().map(|(s, [a, b])| s.length() * (a + b) / 2.0).sum::<f64>();
            [line.length() / MM, covered / MM.powi(2)]
        };
        let near = Cap::Round { tolerance: 1000.0 };
        let (mut sums, mut missed, mut extra) = ([[0.0; 2]; 2], 0.0, 0.0);
        let mut worst = (0.0, 0);
        for (i, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
            let mut lines = theirs.lines();
            let mut parsed = Vec::new();
            while let (Some(line), Some(widths)) = (lines.next(), lines.next()) {
                let widths: Vec<f64> =
                    widths.split(' ').skip(1).map(|w| w.parse::<f64>().unwrap() * MM).collect();
                let mut thick = ThickPolyline::uniform(points(&line["line ".len()..]), 0.0);
                thick.widths = widths.chunks(2).map(|w| w[0]).chain(widths.last().copied()).collect();
                parsed.push(thick);
            }
            for (sum, lines) in sums.iter_mut().zip([ours, &parsed]) {
                for m in lines.iter().map(measure) {
                    sum[0] += m[0];
                    sum[1] += m[1];
                }
            }
            // Which stretches have no counterpart within 0.03 mm.
            let without = |lines: &[ThickPolyline], others: &[ThickPolyline]| -> f64 {
                let near = stroke(others.iter().map(ThickPolyline::path), 0.03 * MM, ROUND, near);
                near.clip_paths(lines.iter().map(ThickPolyline::path), Keep::Outside)
                    .iter()
                    .map(|p| p.length())
                    .sum()
            };
            let m = without(&parsed, ours) / MM;
            if m > worst.0 {
                worst = (m, i);
            }
            missed += m;
            extra += without(ours, &parsed) / MM;
        }
        let [[length, covered], [their_length, their_covered]] = sums;
        println!(
            "medial_axis {name}: {length:.1} mm covering {covered:.2} mm², reference {their_length:.1} mm covering \
             {their_covered:.2} mm²; {missed:.2} mm missed (worst {:.2} in case {}), {extra:.2} mm extra; {:.1} ms, reference {:.1} ms",
            worst.0,
            worst.1,
            seconds * 1e3,
            reference_seconds * 1e3,
        );
        assert!(missed + extra < 0.03 * their_length);
    }
}
