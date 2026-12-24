//! Compares the steps of this crate with the stage dumps of the reference. See `tools/oracle/README.md`.
//!
//! `cargo run --profile fast -p rslicer-support --example parity -- areas support-grid raft`

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context as _, Result};
use rslicer_geometry::{AreaOps, MultiPolygon};
use rslicer_print::{CancelToken, Job};
use rslicer_support::SupportInput;

mod dump;

use dump::Case;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let what = args.next().context("say what to compare")?;
    let filters: Vec<String> = args.collect();
    // Cases that are not in the corpus can be elsewhere, in the same layout.
    let root = std::env::var_os("CASES").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.reference/cases"),
        std::path::PathBuf::from,
    );
    let mut dirs: Vec<_> = std::fs::read_dir(root)?.filter_map(|e| Some(e.ok()?.path())).collect();
    dirs.sort();
    for dir in dirs {
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !dir.join("stages/object0-8-support.txt").exists()
            || !filters.iter().any(|f| name.contains(f.as_str()))
        {
            continue;
        }
        let case = match Case::load(&dir) {
            Ok(case) => case,
            Err(error) => {
                println!("{name}: {error:#}");
                continue;
            }
        };
        match what.as_str() {
            "areas" => areas(&name, &case)?,
            other => anyhow::bail!("cannot compare {other}"),
        }
    }
    Ok(())
}

fn job() -> Job {
    Job::new(CancelToken::default(), Arc::new(()))
}

fn input(case: &Case) -> SupportInput<'_> {
    SupportInput {
        islands: &case.islands,
        outlines: &case.outlines,
        enforcers: &[],
        blockers: &[],
        enforced_points: &[],
        bed: None,
    }
}

const MM2: f64 = 1e10;

/// Layer heights, area and the area that differs.
fn areas(name: &str, case: &Case) -> Result<()> {
    let start = Instant::now();
    let stack = rslicer_support::plan(&job(), &case.object, &input(case))?;
    let time = start.elapsed();
    let ours: Vec<(f64, f64, MultiPolygon)> = stack
        .layers()
        .into_iter()
        .map(|l| (l.print_z, l.height, l.slabs.iter().map(|s| &s.area).collect::<Vec<_>>().merged()))
        .collect();
    let theirs = &case.support;
    println!("{name}: {} layers, {} in the reference, {time:.1?}", ours.len(), theirs.len());
    let (mut total, mut own, mut wrong, mut worst) = (0.0, 0.0, 0.0, Vec::new());
    for (i, layer) in theirs.iter().enumerate() {
        total += layer.islands.area() / MM2;
        let Some((z, height, area)) = ours.iter().find(|l| (l.0 - layer.z).abs() < 2e-4) else {
            println!("  no layer at {:.4}", layer.z);
            continue;
        };
        if (height - layer.height).abs() > 2e-4 {
            println!("  height {height:.4} at {z:.4}, {:.4} in the reference", layer.height);
        }
        if std::env::var("LAYER").is_ok_and(|l| l == i.to_string()) {
            for (what, pieces) in
                [("only here", area.difference(&layer.islands)), ("missing", layer.islands.difference(area))]
            {
                for piece in pieces.iter().filter(|p| p.area() > 0.02 * MM2) {
                    let bounds = piece.bounds();
                    println!(
                        "  {what}: {:.3} in {} {}",
                        piece.area() / MM2,
                        bounds.min.to_mm(),
                        bounds.max.to_mm()
                    );
                }
            }
        }
        let off = area.xor(&layer.islands).area() / MM2;
        own += area.area() / MM2;
        wrong += off;
        worst.push((off, i, area.area() / MM2, layer.islands.area() / MM2));
    }
    for (z, height, _) in ours.iter().filter(|l| theirs.iter().all(|t| (t.z - l.0).abs() >= 2e-4)) {
        println!("  extra layer at {z:.4}, height {height:.4}");
    }
    worst.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!(
        "  area {own:.1} mm², {total:.1} in the reference, {:.2}% differs",
        100.0 * wrong / total.max(1e-9)
    );
    for (off, i, own, their) in worst.iter().take(5).filter(|w| w.0 > 0.05) {
        println!("  layer {i} at {:.3}: {own:.2} {their:.2}, {off:.3} differs", theirs[*i].z);
    }
    Ok(())
}
