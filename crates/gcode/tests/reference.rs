//! Compares with G-code that OrcaSlicer wrote. Needs the reference cache, see docs/PARITY.md:
//! `cargo nextest run -p rslicer-gcode --run-ignored all --no-capture`.

use std::path::PathBuf;
use std::time::Instant;

use rslicer_gcode::{EstimateConfig, Estimator, GcodeFile};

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
