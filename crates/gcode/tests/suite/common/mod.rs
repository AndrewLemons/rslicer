#![allow(dead_code, reason = "not every test uses all")]

use rslicer_config::{DynamicConfig, OptionId, PrintConfig, Settings};
use rslicer_gcode::{Dialect, Estimate, EstimateConfig, Estimator, Layer, LayerTimes, Producer};

/// Defaults with some options set.
pub fn settings(options: &[(&str, &str)]) -> DynamicConfig {
    let mut settings = DynamicConfig::defaults();
    for (key, value) in options {
        let id = OptionId::from_orca_name(key).unwrap_or_else(|| panic!("no option {key}"));
        settings.set_orca_text(id, value).unwrap_or_else(|e| panic!("{key}: {e:?}"));
    }
    settings
}

pub fn config(options: &[(&str, &str)]) -> PrintConfig {
    PrintConfig::from_lookup(&settings(options))
}

/// Reads G-code of a printer with these settings.
pub fn read(config: &PrintConfig, text: &str) -> Vec<Layer> {
    rslicer_gcode::GcodeReader::new(text.as_bytes(), Dialect::new(config), Producer::Orca)
        .collect::<Result<_, _>>()
        .expect("memory is readable")
}

pub fn estimate(config: &PrintConfig, text: &str) -> (Vec<Layer>, Vec<LayerTimes>, Estimate) {
    let layers = read(config, text);
    let (times, estimate) = Estimator::run(EstimateConfig::new(config, false), &layers);
    (layers, times, estimate)
}

/// Seconds that some G-code takes.
pub fn time(config: &PrintConfig, text: &str) -> f64 {
    estimate(config, text).2.normal.time
}
