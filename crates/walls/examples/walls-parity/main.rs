//! Compares the walls with the stage dumps of the reference. See `tools/oracle/README.md`.
//!
//! `cargo run --profile fast -p rslicer-walls --example walls-parity -- cube idler-mk4s`
//!
//! `BENCH=1` measures time and memory instead. `CASES` is a directory with other cases. `LAYER=12` lists what differs on a layer.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use rslicer_geometry::{AreaOps, Cap, Join, MultiPolygon, Path as RsPath, Point, UNITS_PER_MM, stroke};
use rslicer_print::{CancelToken, Job, LayerId, Role, StrokeWidth};

mod dump;
mod heap;

use dump::Case;

/// The area of lines, given by their points and radius. Ends and joints are round, so that it makes no difference where
/// loops start and how lines are split.
fn covered<'a>(lines: impl Iterator<Item = (&'a [Point], f64)>) -> MultiPolygon {
    let mut by_radius = BTreeMap::<u64, Vec<&RsPath>>::new();
    for (points, radius) in lines {
        let radius = (radius / 100.0).round() as u64;
        by_radius.entry(radius).or_default().push(RsPath::new(points));
    }
    let round = Join::Round { tolerance: 100.0 };
    let parts: Vec<MultiPolygon> = by_radius
        .into_iter()
        .map(|(r, paths)| stroke(paths, r as f64 * 100.0, round, Cap::Round { tolerance: 100.0 }))
        .collect();
    parts.merged()
}

const MM2: f64 = UNITS_PER_MM * UNITS_PER_MM;

fn main() -> Result<()> {
    let filters: Vec<String> = std::env::args().skip(1).collect();
    let root = std::env::var_os("CASES").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.reference/cases"),
        std::path::PathBuf::from,
    );
    let mut dirs: Vec<_> = std::fs::read_dir(root)?.filter_map(|e| Some(e.ok()?.path())).collect();
    dirs.sort();
    for dir in dirs {
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let chosen = filters.is_empty() || filters.iter().any(|f| name.contains(f.as_str()));
        if !chosen || !dir.join("stages/object0-2-perimeters.txt").exists() {
            continue;
        }
        match Case::load(&dir) {
            Ok(case) => compare(&name, &case)?,
            Err(error) => println!("{name}: {error:#}"),
        }
    }
    Ok(())
}

#[derive(Default)]
struct Sums {
    chains: f64,
    length: f64,
    volume: f64,
    area: f64,
}

/// Reference and own sums, and the area covered by only one of them on each layer.
#[derive(Default)]
struct Row {
    sums: [Sums; 2],
    off: Vec<f64>,
}

fn compare(name: &str, case: &Case) -> Result<()> {
    let job = Job::new(CancelToken::default(), Arc::new(()));
    let (islands, outlines) = (case.islands(), case.outlines());
    if std::env::var_os("BENCH").is_some() {
        let run = || rslicer_walls::walls(&job, &case.object, &islands, &outlines, 0.0);
        let mut times = Vec::new();
        for _ in 0..15 {
            let started = Instant::now();
            run()?;
            times.push(started.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(f64::total_cmp);
        let (result, memory) = heap::measure(run);
        result?;
        let [kept, peak] = memory.map(|bytes| bytes as f64 / 1e6);
        println!(
            "{name}: {:.1} ms at best, {:.1} ms median, {kept:.2} MB kept, {peak:.2} MB at most",
            times[0], times[7]
        );
        return Ok(());
    }
    let started = Instant::now();
    let (toolpaths, areas, hazards) = rslicer_walls::walls(&job, &case.object, &islands, &outlines, 0.0)?;
    let elapsed = started.elapsed().as_secs_f64() * 1e3;
    let points: usize = toolpaths.iter().map(|(_, t)| t.points().len()).sum();
    let theirs: usize =
        case.layers.iter().flat_map(|l| &l.chains).flat_map(|c| &c.lines).map(|l| l.points.len()).sum();
    println!("{name}: {elapsed:.1} ms, {points} points, {theirs} in the reference");

    let shown = std::env::var("LAYER").ok().and_then(|l| l.parse::<usize>().ok());
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for (i, layer) in case.layers.iter().enumerate() {
        let id = LayerId::from_index(i);
        let ours = &toolpaths[id];
        let mut add = |name: &str, theirs: Sums, own: Sums, off: f64| {
            let row = rows.entry(name.to_owned()).or_default();
            row.off.resize(i + 1, 0.0);
            row.off[i] = off;
            for (sum, new) in row.sums.iter_mut().zip([theirs, own]) {
                sum.chains += new.chains;
                sum.length += new.length;
                sum.volume += new.volume;
                sum.area += new.area;
            }
        };
        let mut difference = |name: &str, theirs: &MultiPolygon, own: &MultiPolygon, mut sums: [Sums; 2]| {
            let off = theirs.xor(own).area() / MM2;
            if shown == Some(i) && off > 0.0 {
                for (what, pieces) in
                    [("only here", own.difference(theirs)), ("missing", theirs.difference(own))]
                {
                    for piece in pieces.iter().filter(|p| p.area() > 1e-2 * MM2) {
                        let b = piece.bounds();
                        println!(
                            "    {name} {what}: {:.4} mm² in {} {}",
                            piece.area() / MM2,
                            b.min.to_mm(),
                            b.max.to_mm()
                        );
                    }
                }
            }
            sums[0].area = theirs.area() / MM2;
            sums[1].area = own.area() / MM2;
            let [a, b] = sums;
            add(name, a, b, off);
        };
        for role in [Role::OuterWall, Role::InnerWall, Role::OverhangWall, Role::GapFill] {
            let mut sums = [Sums::default(), Sums::default()];
            let lines = layer.chains.iter().flat_map(|c| &c.lines).filter(|l| l.role == role);
            for line in lines.clone() {
                let length = RsPath::new(&line.points).length() / UNITS_PER_MM;
                sums[0].length += length;
                sums[0].volume += length * line.flow;
            }
            sums[0].chains =
                layer.chains.iter().filter(|c| c.lines.first().is_some_and(|l| l.role == role)).count()
                    as f64;
            let paths = ours.paths().filter(|p| p.role() == role);
            for path in paths.clone() {
                sums[1].length += path.length() / UNITS_PER_MM;
                sums[1].volume += path.volume();
            }
            sums[1].chains =
                ours.chains().filter(|c| c.paths().next().is_some_and(|p| p.role() == role)).count() as f64;
            let theirs = covered(lines.map(|l| (&l.points[..], l.width / 2.0 * UNITS_PER_MM)));
            let own = covered(paths.flat_map(|p| p.strokes(StrokeWidth::Line)).map(|s| (s.points, s.radius)));
            if shown == Some(i) {
                for chain in layer.chains.iter().filter(|c| c.lines.iter().any(|l| l.role == role)) {
                    let sum = |f: &dyn Fn(f64, f64) -> f64| {
                        let lengths = chain.lines.iter().map(|l| (RsPath::new(&l.points).length(), l.flow));
                        lengths.map(|(length, flow)| f(length / UNITS_PER_MM, flow)).sum::<f64>()
                    };
                    let (length, volume) = (sum(&|length, _| length), sum(&|length, flow| length * flow));
                    let start = chain.lines[0].points[0].to_mm();
                    println!("    their {role:?} from {start}: {length:.2} mm, {volume:.3} mm³");
                }
                for chain in ours.chains().filter(|c| c.roles().contains(role)) {
                    let widths = chain.paths().filter_map(|p| p.widths()).flatten();
                    let (min, max) = widths.fold((f32::MAX, 0.0), |(a, b), &w| (w.min(a), w.max(b)));
                    println!(
                        "    {role:?} from {}: closed {}, {:.2} mm, {:.3} mm³, widths {min:.2} to {max:.2}",
                        chain.points()[0].to_mm(),
                        chain.is_closed(),
                        chain.length() / UNITS_PER_MM,
                        chain.volume()
                    );
                }
                println!(
                    "  {role:?} {:?} {:?}",
                    [sums[0].chains, sums[1].chains],
                    [sums[0].volume, sums[1].volume]
                );
            }
            difference(role.name(), &theirs, &own, sums);
        }
        let all = layer.chains.iter().flat_map(|c| &c.lines);
        let theirs = covered(all.map(|l| (&l.points[..], l.width / 2.0 * UNITS_PER_MM)));
        let own =
            covered(ours.paths().flat_map(|p| p.strokes(StrokeWidth::Line)).map(|s| (s.points, s.radius)));
        difference("(all)", &theirs, &own, Default::default());
        let empty = || [Sums::default(), Sums::default()];
        let merged = |areas: &rslicer_print::RegionAreas| areas.all().merged();
        difference("(fill)", &merged(&layer.walls.fill), &merged(&areas[id].fill), empty());
        difference(
            "(clean)",
            &merged(&layer.walls.without_overlap),
            &merged(&areas[id].without_overlap),
            empty(),
        );
        let mut curled = empty();
        for (ends, height) in &layer.curled {
            curled[0].chains += 1.0;
            curled[0].length += ends[0].distance(ends[1]) / UNITS_PER_MM;
            curled[0].volume += ends[0].distance(ends[1]) / UNITS_PER_MM * height;
        }
        for (ends, height) in &hazards[id].curled {
            curled[1].chains += 1.0;
            curled[1].length += ends[0].distance(ends[1]) / UNITS_PER_MM;
            curled[1].volume += ends[0].distance(ends[1]) / UNITS_PER_MM * f64::from(*height);
        }
        if shown == Some(i) {
            for (ends, height) in &layer.curled {
                println!("    curled there {} {} {height:.2}", ends[0].to_mm(), ends[1].to_mm());
            }
            for (ends, height) in &hazards[id].curled {
                println!("    curled here {} {} {height:.2}", ends[0].to_mm(), ends[1].to_mm());
            }
        }
        let [a, b] = curled;
        add("(curled)", a, b, 0.0);
    }
    // Outer walls are upper case, those that turn right are followed by a dash.
    let (mut same, mut turns) = (0, 0);
    for (i, layer) in case.layers.iter().enumerate() {
        let name = |outer: bool, overhang: bool, points: &[Point]| {
            let closed = points[0].distance(points[points.len() - 1]) < 1000.0;
            let kind = match (outer, overhang) {
                (true, _) => "O",
                (_, true) => "v",
                _ => "i",
            };
            let ccw = rslicer_geometry::Ring::new(points).is_ccw();
            (kind.to_owned(), if closed && !ccw { "-" } else { "" }.to_owned())
        };
        let walls = |role: Role| role != Role::GapFill;
        let theirs: Vec<_> = layer
            .chains
            .iter()
            .filter(|c| c.lines.first().is_some_and(|l| walls(l.role)))
            .map(|c| {
                let points: Vec<Point> = c.lines.iter().flat_map(|l| l.points.iter().copied()).collect();
                let has = |role| c.lines.iter().any(|l| l.role == role);
                name(has(Role::OuterWall), !has(Role::InnerWall), &points)
            })
            .collect();
        let ours: Vec<_> = toolpaths[LayerId::from_index(i)]
            .chains()
            .filter(|c| !c.roles().contains(Role::GapFill))
            .map(|c| {
                name(c.roles().contains(Role::OuterWall), !c.roles().contains(Role::InnerWall), c.points())
            })
            .collect();
        let kinds = |walls: &[(String, String)]| walls.iter().map(|w| w.0.clone()).collect::<String>();
        let all = |walls: &[(String, String)]| walls.iter().map(|w| w.0.clone() + &w.1).collect::<String>();
        same += usize::from(kinds(&theirs) == kinds(&ours));
        let sorted = |walls: &[(String, String)]| {
            let mut walls = walls.to_vec();
            walls.sort();
            walls
        };
        turns += usize::from(sorted(&theirs) == sorted(&ours));
        if shown == Some(i) {
            println!("  order {}\n        {}", all(&theirs), all(&ours));
        }
    }
    println!("  same order on {same} of {} layers, the same directions on {turns}", case.layers.len());
    for (name, row) in rows {
        let [a, b] = &row.sums;
        if a.area + b.area + a.length + b.length == 0.0 {
            continue;
        }
        let off: f64 = row.off.iter().sum();
        let mut worst: Vec<(f64, usize)> = row.off.iter().copied().zip(0..).collect();
        worst.sort_by(|a, b| b.0.total_cmp(&a.0));
        let places: Vec<String> = worst
            .iter()
            .take(3)
            .filter(|w| w.0 > 0.01)
            .map(|(area, layer)| format!("{layer}:{area:.2}"))
            .collect();
        let change = |a: f64, b: f64| if a == 0.0 { 0.0 } else { 100.0 * (b / a - 1.0) };
        println!(
            "  {name:14} chains {:6}/{:6}  length {:10.1} {:+7.2}%  volume {:9.2} {:+7.2}%  overlap {:6.2}%  {}",
            a.chains,
            b.chains,
            a.length,
            change(a.length, b.length),
            a.volume,
            change(a.volume, b.volume),
            // Of the union: twice the common area is the sum without the difference.
            100.0 * (a.area + b.area - off) / (a.area + b.area + off).max(1e-9),
            places.join(" ")
        );
    }
    Ok(())
}
