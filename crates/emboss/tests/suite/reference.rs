//! Comparisons with OrcaSlicer's own code, which `tools/oracle` compiles. Run with `--run-ignored all`.

use crate::common;

use std::process::Command;

use common::*;
use rslicer_emboss::{Emboss, Horizontal, Shaping, Svg, TextStyle, Vertical, emboss, lay_out};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{AreaOps, FillRule, MITER, MultiPolygon, Point, Polygon, UNITS_PER_MM, Workspace};
use rslicer_mesh::Monitor;

fn oracle(snippet: &str, args: &[String]) -> String {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let output = Command::new(format!("{root}/tools/oracle/run.sh"))
        .arg(format!("{}/tests/oracle/{snippet}", env!("CARGO_MANIFEST_DIR")))
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

/// Reads one ring per line.
fn area<'a>(lines: impl Iterator<Item = &'a str>) -> MultiPolygon {
    let rings: Vec<Polygon> = lines
        .map(|line| {
            let numbers: Vec<f64> = line.split_whitespace().map(|n| n.parse().unwrap()).collect();
            Polygon::new(numbers.chunks(2).map(|p| Point::from_mm(DVec2::new(p[0], p[1]))).collect())
        })
        .collect();
    let mut area = MultiPolygon::default();
    Workspace::default().merge(&rings, FillRule::NonZero, &mut area);
    area
}

fn theirs(text: &str, style: &TextStyle) -> MultiPolygon {
    let numbers = [style.size, style.char_gap.into(), style.line_gap.into(), style.boldness, style.skew];
    let mut args = vec![font_path().to_string_lossy().into_owned(), text.to_owned()];
    args.extend(numbers.map(|v| v.to_string()));
    args.extend([style.horizontal as u8, style.vertical as u8].map(|v| v.to_string()));
    area(oracle("text.cpp", &args).lines())
}

/// Where two areas differ by more than the tolerance, in mm².
fn difference(a: &MultiPolygon, b: &MultiPolygon, tolerance: f64) -> f64 {
    mm2(&a.xor(b).offset_with(-tolerance * UNITS_PER_MM, MITER))
}

#[test]
#[ignore = "needs the reference and tools/oracle"]
fn sets_text_like_the_reference() {
    let plain = TextStyle { shaping: Shaping::Plain, ..TextStyle::default() };
    let text = "AVA fi Wört\tq8&\n@Ty.\nlonger line, too";
    let mut styles = vec![
        plain.clone(),
        TextStyle { size: 3.5, char_gap: 40, line_gap: -120, ..plain.clone() },
        TextStyle { size: 25.0, boldness: 60.0, skew: 0.25, ..plain.clone() },
        TextStyle { boldness: -20.0, skew: -0.4, ..plain.clone() },
    ];
    for horizontal in [Horizontal::Left, Horizontal::Center, Horizontal::Right] {
        for vertical in [Vertical::Top, Vertical::Center, Vertical::Bottom] {
            styles.push(TextStyle { horizontal, vertical, ..plain.clone() });
        }
    }
    for style in styles {
        let ours = lay_out(&font(), text, &style, 0.01).unwrap().drawing.merged();
        let theirs = theirs(text, &style);
        // Curves may differ by the tolerances of both, and the rounding of theirs to whole font units.
        let tolerance = 0.012 + style.size / 1000.0;
        let off = difference(&ours, &theirs, tolerance);
        println!(
            "{style:?}: {off} of {}, {} and {} points",
            mm2(&ours),
            ours.points().len(),
            theirs.points().len()
        );
        assert!(off < 1e-3 * mm2(&ours), "{style:?}: {off} of {}", mm2(&ours));
    }
}

#[test]
#[ignore = "needs the reference and tools/oracle"]
fn draws_svg_files_like_the_reference() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.reference/orca-v2.5.4/resources/images");
    let mut files: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path().to_string_lossy().into_owned())
        .filter(|path| path.ends_with(".svg"))
        .collect();
    files.sort();
    // The reference takes seconds for some.
    let files: Vec<String> = files.into_iter().step_by(5).collect();
    let output = oracle("svg.cpp", &files);
    let (mut same, mut different) = (0, Vec::new());
    for theirs in output.split("file ").skip(1) {
        let mut lines = theirs.lines();
        let path = lines.next().unwrap();
        let mut theirs = area(lines);
        let svg = match Svg::parse(&std::fs::read(path).unwrap()) {
            Ok(svg) => svg,
            Err(error) => {
                different.push(format!("{path}: {error}"));
                continue;
            }
        };
        let drawing = svg.drawing(0.001, Monitor::NONE).unwrap();
        let ours = drawing.merged();
        if !ours.is_empty() {
            let solid = emboss(&drawing, &Emboss::default(), None, Monitor::NONE).unwrap();
            assert_closed(&solid);
        }
        if !theirs.is_empty() {
            theirs.translate(-(theirs.bounds().center() - Point::ZERO));
        }
        let off = difference(&ours, &theirs, 0.015);
        if off <= 1e-3 * mm2(&theirs) {
            same += 1;
        } else {
            let sizes = [&ours, &theirs].map(|a| a.bounds().size().to_mm());
            let name = path.rsplit('/').next().unwrap();
            different.push(format!(
                "{name}: {off:.3} of {:.3}, ours {:.3}, {sizes:?}",
                mm2(&theirs),
                mm2(&ours)
            ));
        }
    }
    println!("{same} alike, {} not: {different:#?}", different.len());
    // The reference ignores clip paths and fails to heal some outlines that touch themselves.
    assert!(different.len() * 30 <= same);
}
