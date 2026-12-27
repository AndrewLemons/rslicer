//! Compares with G-code that OrcaSlicer wrote. Needs the reference cache, see docs/PARITY.md:
//! `cargo nextest run -p rslicer-gcode --run-ignored all --no-capture`.

use std::path::PathBuf;
use std::time::Instant;

use rslicer_gcode::emit::{Document, Emitter};
use rslicer_gcode::stages::{Cooling, FanLead, Pipeline, Stage};
use rslicer_gcode::{
    Cmd, Counter, Detail, EstimateConfig, Estimator, Feature, GcodeFile, Layer, MoveKind, Section,
    find_conflict, preview,
};
use rslicer_geometry::Point;

/// The reference G-code of each case.
fn cases() -> Vec<(String, PathBuf)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.reference/cases");
    let mut cases: Vec<_> = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("{}: {e}", root.display()))
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let file = entry.path().join("reference/plate_1.gcode");
            file.exists().then(|| (entry.file_name().to_string_lossy().into_owned(), file))
        })
        .collect();
    cases.sort();
    cases
}

/// Seconds in `1h 2m 3s`.
fn seconds(text: &str) -> f64 {
    text.split_whitespace()
        .filter_map(|part| {
            let (number, unit) = part.split_at(part.len() - 1);
            let scale = match unit {
                "d" => 86400.0,
                "h" => 3600.0,
                "m" => 60.0,
                "s" => 1.0,
                _ => return None,
            };
            Some(number.parse::<f64>().ok()? * scale)
        })
        .sum()
}

#[test]
#[ignore = "needs the reference cache"]
fn times_match() {
    let mut failures = vec![];
    for (name, path) in cases() {
        let started = Instant::now();
        let file = GcodeFile::open(&path).expect("readable");
        let read = started.elapsed();
        let config = file.probe.print_config();
        let started = Instant::now();
        let (_, estimate) = Estimator::run(EstimateConfig::new(&config, false), &file.layers);
        let took = started.elapsed();
        let moves: usize = file.layers.iter().map(|l| l.moves()).sum();
        let ops: usize = file.layers.iter().map(|l| l.ops.len()).sum();
        let t = estimate.normal;
        let note = |key: &str| file.note(key).map(seconds);
        let total = note("total estimated time")
            .or_else(|| note("estimated printing time (normal mode)"))
            .unwrap_or(f64::NAN);
        let model = note("model printing time").unwrap_or(total);
        let ours = if file.note("model printing time").is_some() { t.time - t.preparing } else { t.time };
        let first = note("estimated first layer printing time (normal mode)").unwrap_or(f64::NAN);
        let off = (t.time / total - 1.0) * 100.0;
        println!(
            "{name:28} {total:7.0} {:9.1} {off:+6.2}%  model {model:6.0} {ours:8.1}  first {first:4.0} {:6.1}  moves {moves:8} ops/move {:.2} read {:5.1} ms est {:5.1} ms",
            t.time,
            t.first_layer,
            ops as f64 / moves as f64,
            read.as_secs_f64() * 1e3,
            took.as_secs_f64() * 1e3,
        );
        if off.is_nan() || off.abs() > 2.0 {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "off by more than 2 %: {failures:?}");
}

/// Cools prints that the reference has cooled: fans must come out the same, and speeds must nearly stay. Layers get up
/// to 5 % slower, as the reference mistakes the last E value for a length whenever it sets a speed, and so believes that
/// layers take longer than they do.
#[test]
#[ignore = "needs the reference cache"]
fn cooling_matches() {
    let mut failures = vec![];
    for (name, path) in cases() {
        let file = GcodeFile::open(&path).expect("readable");
        let config = file.probe.print_config();
        let printed = |layers: &[Layer]| {
            let mut lines = vec![];
            for layer in layers.iter().filter(|l| l.section == Section::Layer) {
                layer.walk(|state, cmd| {
                    if let Cmd::Move { kind: MoveKind::Extrude, to, dz, .. } = cmd
                        && state.line.feature != Feature::Custom
                    {
                        let v = f64::from(state.feedrate) / 60.0;
                        lines.push((
                            layer.index,
                            state.line.feature,
                            state.span(to, dz).length(),
                            v,
                            state.fans,
                        ));
                    }
                });
            }
            lines
        };
        let before = printed(&file.layers);
        let mut layers = file.layers;
        let (mut top, mut below, mut above_raft) = (0.0, 0, false);
        for layer in &mut layers {
            // What the front end knows, and the file does not say.
            let mut supports = 0;
            let mut others = 0;
            layer.walk(|state, cmd| match (cmd, state.line.feature) {
                (
                    Cmd::Move { kind: MoveKind::Extrude, .. },
                    Feature::Support | Feature::SupportInterface | Feature::SupportTransition,
                ) => supports += 1,
                (Cmd::Move { kind: MoveKind::Extrude, .. }, _) => others += 1,
                _ => {}
            });
            above_raft |= others > 0 && layer.index > 0;
            layer.joins_next = supports > 0 && others == 0 && above_raft;
            below = if layer.z < top { 0 } else { below + 1 };
            top = layer.z;
            if layer.index > 0 {
                layer.below = below;
            } else {
                below = 0;
            }
            let kept = layer.steps().filter(|s| s.is_effect || !matches!(s.op.cmd(), Cmd::Fan(..)));
            layer.ops = kept.map(|s| s.op).collect();
        }
        let mut stages: Vec<Box<dyn Stage>> = vec![Box::new(Cooling::new(&config))];
        if let Some(stage) = FanLead::new(&config) {
            stages.push(Box::new(stage));
        }
        let mut pipeline = Pipeline::with_stages(stages);
        let started = Instant::now();
        let mut layers = pipeline.push(layers);
        layers.extend(pipeline.finish());
        let took = started.elapsed();
        let after = printed(&layers);
        let time =
            |lines: &[(u32, Feature, f64, f64, [f32; 3])]| lines.iter().map(|l| l.2 / l.3).sum::<f64>();
        let total: f64 = before.iter().map(|l| l.2).sum();
        let mut wrong = [0.0; 2];
        let mut first = None;
        if before.len() == after.len() {
            for (a, b) in before.iter().zip(&after) {
                for fan in 0..2 {
                    if (a.4[fan] - b.4[fan]).abs() > 1.0 {
                        wrong[fan] += a.2 / total * 100.0;
                        first.get_or_insert((a.0, a.1, a.4, b.4));
                    }
                }
            }
        }
        let slower = (time(&after) / time(&before) - 1.0) * 100.0;
        println!(
            "{name:28} moves {:8} {:8} time {slower:+6.2}%  wrong fans {:5.1}% {:5.1}%  {:5.1} ms {first:?}",
            before.len(),
            after.len(),
            wrong[0],
            wrong[1],
            took.as_secs_f64() * 1e3,
        );
        if !(-0.1..5.0).contains(&slower) || wrong[0] > 2.5 || wrong[1] > 0.0 {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

/// Compares the filament used with the statistics at the end of each file.
#[test]
#[ignore = "needs the reference cache"]
fn filament_matches() {
    let mut failures = vec![];
    for (name, path) in cases() {
        let file = GcodeFile::open(&path).expect("readable");
        let config = file.probe.print_config();
        let (times, _) = Estimator::run(EstimateConfig::new(&config, false), &file.layers);
        let started = Instant::now();
        let mut counter = Counter::new(&config);
        for (layer, times) in file.layers.iter().zip(&times) {
            counter.add(layer, times);
        }
        let stats = counter.finish();
        let took = started.elapsed();
        let numbers = |key: &str| -> Vec<f64> {
            let text = file.note(key).unwrap_or_default();
            text.split(',').filter_map(|n| n.trim().parse().ok()).collect()
        };
        let theirs = numbers("filament used [mm]");
        let ours: Vec<f64> = stats.filaments.iter().map(|f| f.length(f.total())).collect();
        let off = theirs
            .iter()
            .zip(&ours)
            .map(|(a, b)| if *a > 0.0 { (b / a - 1.0) * 100.0 } else { *b })
            .fold(0.0, |worst: f64, d| if d.abs() > worst.abs() { d } else { worst });
        let started = Instant::now();
        let conflict = find_conflict(&file.layers);
        println!(
            "{name:28} {off:+6.2}%  {theirs:?} {ours:.2?} cost {:?} {:.2} g {:?} {:.2}  {:.2} ms, conflict {conflict:?} {:.2} ms {:?}",
            numbers("filament cost"),
            stats.weight_and_cost().1,
            numbers("filament used [g]"),
            stats.weight_and_cost().0,
            took.as_secs_f64() * 1e3,
            started.elapsed().as_secs_f64() * 1e3,
            stats.warnings,
        );
        if off.abs() > 0.5 || theirs.is_empty() {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

/// Moves that differ in where they lead, how much they extrude, how fast, with what or as part of what.
fn changed_moves(a: &[Layer], b: &[Layer]) -> usize {
    let moves = |layers: &[Layer]| {
        let mut moves = vec![];
        for layer in layers {
            layer.walk(|state, cmd| {
                let (to, dz, e) = match cmd {
                    Cmd::Move { to, dz, e, .. } => (to, dz, e),
                    Cmd::Filament { e } => (state.pos, 0, e),
                    _ => return,
                };
                let feature = if e > 0.0 { state.line.feature } else { Feature::Unknown };
                let center = state.arc_to(to).map(|arc| arc.center);
                moves.push(((to, state.z + dz, e), center, state.feedrate, state.tool, feature));
            });
        }
        moves
    };
    let (a, b) = (moves(a), moves(b));
    let near = |a: Point, b: Point| (a.x - b.x).abs() <= 1 && (a.y - b.y).abs() <= 1;
    let changed = a.iter().zip(&b).filter(|(a, b)| {
        let ((to, z, e), center, ..) = a;
        !(near(*to, b.0.0)
            && (z - b.0.1).abs() <= 1
            && (e - b.0.2).abs() < 1.1e-5
            && center.is_some() == b.1.is_some()
            && center.zip(b.1).is_none_or(|(a, b)| near(a, b))
            && (a.2, a.3, a.4) == (b.2, b.3, b.4))
    });
    changed.count() + a.len().abs_diff(b.len())
}

#[test]
#[ignore = "needs the reference cache"]
fn files_survive() {
    let dump = std::env::var_os("GCODE_DUMP").map(PathBuf::from);
    let mut failures = vec![];
    for (name, path) in cases() {
        let original = std::fs::read_to_string(&path).expect("readable");
        let file = GcodeFile::open(&path).expect("readable");
        let config = file.probe.print_config();
        let (times, estimate) = Estimator::run(EstimateConfig::new(&config, false), &file.layers);
        let mut counter = Counter::new(&config);
        file.layers.iter().zip(&times).for_each(|(layer, times)| counter.add(layer, times));
        let statistics = counter.finish();
        let started = Instant::now();
        let emitter = Emitter::new(Document {
            config: &config,
            settings: file.probe.config.as_ref(),
            layers: &file.layers,
            times: &times,
            estimate: &estimate,
            statistics: &statistics,
            objects: &file.objects,
            thumbnails: "",
            widths: &[],
            file_start: "",
            generator: "OrcaSlicer 2.5.4",
            created: "2026-12-23 at 23:05:01",
            first_layer_temperatures: [0, 0],
        });
        let mut out = Vec::with_capacity(original.len());
        emitter.write(&mut out).expect("memory is writable");
        let took = started.elapsed().as_secs_f64();
        let text = String::from_utf8(out).expect("text");
        if let Some(dir) = &dump {
            std::fs::write(dir.join(format!("{name}.gcode")), &text).expect("writable");
        }

        let again = GcodeFile::from_text(&text).unwrap();
        let (_, time) = Estimator::run(EstimateConfig::new(&config, false), &again.layers);
        let drift = (time.normal.time / estimate.normal.time - 1.0) * 100.0;
        let different = changed_moves(&file.layers, &again.layers);
        let moves: usize = file.layers.iter().map(Layer::moves).sum();
        println!(
            "{name:28} moves {moves:8} different {different:6}  time {drift:+.3}%  size {:+.2}%  {:5.1} ms  {:5.1} M moves/s",
            (text.len() as f64 / original.len() as f64 - 1.0) * 100.0,
            took * 1e3,
            moves as f64 / took * 1e-6,
        );
        if drift.abs() > 0.1 || different * 10_000 > moves {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "changed: {failures:?}");
}

/// Speed of all steps in million moves per second, and memory of the stream, on the largest files.
#[test]
#[ignore = "needs the reference cache"]
fn throughput() {
    let mut cases = cases();
    cases.sort_by_key(|(_, path)| std::cmp::Reverse(std::fs::metadata(path).map_or(0, |m| m.len())));
    println!(
        "case                            moves  B/move  +times   read stages   time  count preview   emit"
    );
    for (name, path) in cases.into_iter().take(8) {
        let mut took = vec![];
        let mut started = Instant::now();
        let mut lap = || {
            took.push(started.elapsed().as_secs_f64());
            started = Instant::now();
        };
        let file = GcodeFile::open(&path).expect("readable");
        lap();
        let config = file.probe.print_config();
        let moves: usize = file.layers.iter().map(Layer::moves).sum();
        let used: usize = file.layers.iter().map(|l| l.ops.len() * 16 + l.text.len()).sum();
        let ops: usize = file.layers.iter().map(|l| l.ops.len()).sum();
        let layers = file.layers.clone();
        started = Instant::now();
        let mut lap = || {
            took.push(started.elapsed().as_secs_f64());
            started = Instant::now();
        };
        let mut pipeline = Pipeline::new(&config).expect("valid settings");
        let mut layers = pipeline.push(layers);
        layers.extend(pipeline.finish());
        lap();
        let (times, estimate) = Estimator::run(EstimateConfig::new(&config, false), &layers);
        lap();
        let mut counter = Counter::new(&config);
        layers.iter().zip(&times).for_each(|(layer, times)| counter.add(layer, times));
        let statistics = counter.finish();
        lap();
        let mut shown = 0.0;
        let detail = Detail::of(&layers);
        for (layer, times) in layers.iter().zip(&times) {
            preview(layer, times, detail, |_, m| shown += f64::from(m.seconds));
        }
        assert!(shown > 0.0);
        lap();
        let emitter = Emitter::new(Document {
            config: &config,
            settings: None,
            layers: &layers,
            times: &times,
            estimate: &estimate,
            statistics: &statistics,
            objects: &file.objects,
            thumbnails: "",
            widths: &[],
            file_start: "",
            generator: "",
            created: "",
            first_layer_temperatures: [0, 0],
        });
        emitter.write(&mut std::io::sink()).expect("a sink takes all");
        lap();
        let count = moves as f64;
        print!("{name:28} {moves:8} {:7.1} {:7.1}", used as f64 / count, ops as f64 * 4.0 / count);
        took.iter().for_each(|t| print!(" {:6.1}", count / t * 1e-6));
        println!();
    }
}
