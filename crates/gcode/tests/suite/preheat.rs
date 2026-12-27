//! Heating of nozzles before their turn.

use crate::common;

use common::{config, estimate};
use rslicer_config::PrintConfig;
use rslicer_gcode::emit::{Document, Emitter};
use rslicer_gcode::{Counter, Estimate, Layer, LayerTimes, preheat, rest_idle};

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
    rest_idle(config, &mut layers, &mut times);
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

const DUAL: [(&str, &str); 14] = [
    ("printer_model", "Bambu Lab H2D"),
    ("nozzle_diameter", "0.4,0.4"),
    ("filament_diameter", "1.75,1.75"),
    ("filament_map", "2,1"),
    ("physical_extruder_map", "1,0"),
    ("enable_pre_heating", "1"),
    ("hotend_cooling_rate", "2,2"),
    ("hotend_heating_rate", "4,3"),
    ("filament_preheat_temperature_delta", "10,20"),
    ("nozzle_temperature", "210,250"),
    ("nozzle_temperature_initial_layer", "220,260"),
    ("machine_max_acceleration_x", "1000000"),
    ("disable_m73", "1"),
    ("use_relative_e_distances", "1"),
];

/// Lines of 1 mm that take a second each, with a short way after every tenth.
fn seconds(from: u32, count: u32) -> String {
    let way =
        |x: u32| if x.is_multiple_of(10) { format!("G1 Y{} F60000\n", x / 10 % 2) } else { String::new() };
    let line = |x: u32| format!("G1 X{x} E.1 F60\n{}", way(x));
    (from + 1..=from + count).map(line).collect()
}

/// Follows the temperatures of both nozzles through such a file. Returns them by second and extruder.
fn temperatures(text: &str, mut nozzles: [f64; 2]) -> Vec<[f64; 2]> {
    let mut targets = nozzles;
    let mut all = vec![];
    for line in text.lines().skip_while(|l| *l != "; CHANGE_LAYER") {
        if let Some(rest) = line.strip_prefix("M104 T") {
            let words: Vec<&str> = rest.split_whitespace().collect();
            // The printer counts its nozzles from the other side.
            let nozzle = 1 - words[0].parse::<usize>().unwrap();
            targets[nozzle] = words[1][1..].parse().unwrap();
            assert_eq!(words[2], "N0");
        } else if line.starts_with("G1 X") && line.contains('E') {
            for (i, (now, target)) in nozzles.iter_mut().zip(targets).enumerate() {
                *now =
                    if *now > target { (*now - 2.0).max(target) } else { (*now + [4.0, 3.0][i]).min(target) };
            }
            all.push(nozzles);
        }
    }
    all
}

#[test]
fn idle_nozzles_cool_and_are_hot_in_time() {
    let next = ";LAYER_CHANGE\n;Z:0.4\n;HEIGHT:0.2\nG1 Z0.4\n;TYPE:Outer wall\n";
    let body = [
        seconds(0, 100),
        "T1\n".into(),
        seconds(100, 20),
        next.into(),
        seconds(120, 180),
        "T0\n".into(),
        seconds(300, 30),
        "T1\n".into(),
        seconds(330, 60),
    ];
    let text = printed(&config(&DUAL), &body.concat());
    // The nozzle of filament 0 is the second one.
    let all = temperatures(&text, [140.0, 220.0]);
    assert_eq!(all.len(), 390);
    let at = |second: usize, nozzle: usize| all[second - 1][nozzle];
    // On the first layer, a nozzle starts with its full temperature.
    assert!(at(40, 0) < 100.0 && at(100, 0) >= 256.0, "{} {}\n{text}", at(40, 0), at(100, 0));
    // Later the printer does the rest, by the filament's delta.
    let coldest = (101..=300).map(|s| at(s, 1)).fold(f64::MAX, f64::min);
    assert!(coldest < 60.0, "{coldest}");
    assert!((197.0..=200.0).contains(&at(300, 1)), "{}\n{text}", at(300, 1));
    // In half a minute it cannot get cold.
    let coldest = (301..=330).map(|s| at(s, 0)).fold(f64::MAX, f64::min);
    assert!(coldest > 200.0 && at(330, 0) >= 227.0, "{coldest} {}\n{text}", at(330, 0));
    // What is done for good gets cold.
    assert!(at(390, 1) < 100.0, "{text}");
    assert!(text.contains("M104 T0 S25 N0"), "{text}");
    // Heat is only needed if the next filament is not skipped.
    assert_eq!(text.matches("M632 S").count(), 3, "{text}");
    assert_eq!(text.matches("M632 S").count(), text.matches("M633\n").count());
}

#[test]
fn nozzles_are_left_alone_within_a_template() {
    let body = format!(
        "{}T1\n{}M632 S0 M N\nG1 X185 E1 F1\nM633\n{}T0\n{}",
        seconds(0, 10),
        seconds(10, 100),
        seconds(185, 1),
        seconds(186, 10)
    );
    let text = printed(&config(&DUAL), &body);
    let heat = line(&text, "M632 S0 W").expect(&text);
    assert!(heat < line(&text, "M632 S0 M N").expect(&text), "{text}");
}

#[test]
fn single_nozzles_have_no_rest() {
    let mut options = DUAL.to_vec();
    let body = format!("{}T1\n{}T0\n{}", seconds(0, 60), seconds(60, 60), seconds(120, 60));
    let both_right = [("filament_map", "2,2")];
    options.extend(both_right);
    assert!(!printed(&config(&options), &body).contains("M104"));
    let off = [("enable_pre_heating", "0")];
    let options: Vec<_> = DUAL.into_iter().chain(off).collect();
    assert!(!printed(&config(&options), &body).contains("M104"));
}
