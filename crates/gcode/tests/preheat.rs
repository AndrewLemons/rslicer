//! Heating of nozzles before their turn.

mod common;

use common::{config, estimate};
use rslicer_config::PrintConfig;
use rslicer_gcode::emit::{Document, Emitter};
use rslicer_gcode::{Counter, Estimate, Layer, LayerTimes, preheat};

const TWO_NOZZLES: [(&str, &str); 9] = [
    ("nozzle_diameter", "0.4,0.4"),
    ("filament_diameter", "1.75,1.75"),
    ("single_extruder_multi_material", "0"),
    ("ooze_prevention", "1"),
    ("preheat_time", "30"),
    ("nozzle_temperature", "210,250"),
    ("nozzle_temperature_initial_layer", "220,260"),
    ("disable_m73", "1"),
    ("use_relative_e_distances", "1"),
];

/// A print in which a minute goes by for each 60 mm of X.
fn printed(config: &PrintConfig, body: &str) -> String {
    let text = format!(
        "G90\nM83\n;TYPE:Custom\nG28\nT0\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\nG1 Z0.2 F60\n;TYPE:Outer wall\n{body}"
    );
    let (mut layers, mut times, estimate): (Vec<Layer>, Vec<LayerTimes>, Estimate) = estimate(config, &text);
    let before = estimate.normal.time;
    preheat(config, &mut layers, &mut times);
    for (layer, times) in layers.iter().zip(&times) {
        assert_eq!(layer.ops.len(), times.normal.len());
    }
    for pair in layers.windows(2) {
        assert_eq!(pair[0].end(), pair[1].start);
    }
    assert!((times.iter().map(LayerTimes::total).sum::<f64>() - before).abs() < 1e-3);
    let statistics = Counter::new(config).finish();
    let emitter = Emitter::new(Document {
        config,
        settings: None,
        layers: &layers,
        times: &times,
        estimate: &estimate,
        statistics: &statistics,
        objects: &[],
        thumbnails: "",
        widths: &[],
        file_start: "",
        generator: "test",
        created: "",
        first_layer_temperatures: [0, 0],
    });
    let mut out = vec![];
    emitter.write(&mut out).expect("memory is writable");
    String::from_utf8(out).expect("text")
}

/// Position in the text of a line that starts so.
fn line(text: &str, start: &str) -> Option<usize> {
    text.lines().position(|l| l.starts_with(start))
}

#[test]
fn nozzles_heat_before_their_turn() {
    let config = config(&TWO_NOZZLES);
    let text = printed(&config, "G1 X60 E1 F60\nG1 X90 E1\nG1 X110 E1\nG1 X125 E1\nT1\nG1 X130 E1\n");
    let heat = line(&text, "M104 S260 T1").expect(&text);
    assert!(
        line(&text, "G1 X60").expect(&text) < heat && heat < line(&text, "G1 X110").expect(&text),
        "{text}"
    );
    assert_eq!(text.matches("M104").count(), 1, "{text}");
}

#[test]
fn nozzles_heat_for_the_layer_they_print() {
    let config = config(&TWO_NOZZLES);
    let next = ";LAYER_CHANGE\n;Z:0.4\n;HEIGHT:0.2\nG1 Z0.4\n;TYPE:Outer wall\n";
    let text = printed(&config, &format!("G1 X60 E1 F60\nG1 X100 E1\n{next}G1 X110 E1\nT1\nG1 X130 E1\n"));
    // Half a minute before the change, the first layer still prints.
    let heat = line(&text, "M104 S250 T1").expect(&text);
    assert!(heat < line(&text, "G1 X100").expect(&text), "{text}");
}

#[test]
fn nozzles_stay_warm_for_a_short_break() {
    let config = config(&TWO_NOZZLES);
    let text = printed(&config, "G1 X10 E1 F60\nT1\nM104 S180 T0\nG1 X20 E1\nT0\nG1 X60 E1\n");
    assert!(line(&text, "M104 S180").is_none(), "{text}");
    assert!(line(&text, "M104 S220 T0").is_none(), "{text}");
}

#[test]
fn prusa_xl_is_told_how_long_it_has() {
    let mut options = TWO_NOZZLES.to_vec();
    options.push(("printer_notes", "PRINTER_VENDOR_PRUSA3D PRINTER_MODEL_XL"));
    options.push(("preheat_steps", "3"));
    let config = config(&options);
    let body: String = (1..=60).map(|x| format!("G1 X{x} E.1 F60\n")).collect();
    let text = printed(&config, &format!("{body}T1\nG1 X70 E1\n"));
    let told: Vec<&str> = text.lines().filter(|l| l.starts_with("M104.1")).collect();
    assert_eq!(told, ["M104.1 T1 P30 S260", "M104.1 T1 P20 S260", "M104.1 T1 P10 S260"], "{text}");
}

#[test]
fn nothing_changes_without_the_option() {
    let config = config(&[TWO_NOZZLES[0], TWO_NOZZLES[1], TWO_NOZZLES[2]]);
    let text = printed(&config, "G1 X60 E1 F60\nT1\nG1 X70 E1\n");
    assert!(!text.contains("M104"), "{text}");
}
