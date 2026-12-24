//! `rslicer gcode`: what is in G-code files.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use rslicer_gcode::{Counter, EstimateConfig, Estimator, Feature, GcodeFile};

use crate::print_json;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Show time, filament and features of G-code from any slicer.
    Info { file: PathBuf },
}

pub fn run(command: Command, as_json: bool) -> Result<()> {
    let Command::Info { file } = command;
    let gcode = GcodeFile::open(&file).with_context(|| file.display().to_string())?;
    if gcode.layers.is_empty() {
        bail!("{}: there is no G-code in the file", file.display());
    }
    let config = gcode.probe.print_config();
    let (times, estimate) = Estimator::run(EstimateConfig::new(&config, false), &gcode.layers);
    let mut counter = Counter::new(&config);
    for (layer, times) in gcode.layers.iter().zip(&times) {
        counter.add(layer, times);
    }
    let statistics = counter.finish();
    if as_json {
        let generator = format!("rslicer {}", env!("CARGO_PKG_VERSION"));
        return print_json(&statistics.json(&estimate, &gcode.objects, &generator));
    }
    println!("{}", file.display());
    println!("  layers      {}", statistics.layers.len());
    println!("  time        {}", duration(estimate.normal.time));
    println!("  first layer {}", duration(estimate.normal.first_layer));
    let (weight, cost) = statistics.weight_and_cost();
    for (i, filament) in statistics.filaments.iter().enumerate().filter(|(_, f)| f.total() > 0.0) {
        let length = filament.length(filament.total()) / 1000.0;
        println!("  filament {:<2} {length:.2} m, {:.2} g", i + 1, filament.weight(filament.total()));
    }
    println!("  weight      {weight:.2} g");
    if cost > 0.0 {
        println!("  cost        {cost:.2}");
    }
    println!("  {:<22} {:>10} {:>9}", "feature", "time", "cm³");
    for feature in Feature::ALL {
        let usage = statistics.feature(feature);
        if usage.volume > 0.0 {
            println!("  {:<22} {:>10} {:>9.3}", feature.name(), duration(usage.time), usage.volume / 1000.0);
        }
    }
    println!("  {:<22} {:>10}", "travel", duration(statistics.travel_time));
    Ok(())
}

pub fn duration(seconds: f64) -> String {
    let total = seconds.round() as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    match (hours, minutes) {
        (0, 0) => format!("{seconds}s"),
        (0, _) => format!("{minutes}m {seconds}s"),
        _ => format!("{hours}h {minutes}m {seconds}s"),
    }
}
