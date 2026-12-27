//! How long firmware takes, against the formulas of its motion planner.
// Orca: tests/fff_print/test_gcode_timing.cpp, test_gcodeprocessor.cpp

use crate::common;

use std::f64::consts::{PI, SQRT_2};
use std::fmt::Write;

use common::{config, estimate, time};
use rslicer_config::PrintConfig;
use rslicer_gcode::{Cmd, Counter, State, Warning};

const ACCELERATION: f64 = 1000.0;
const CRUISE_RATIO: f64 = 0.5;
/// Klipper only speeds up as far as this would allow.
const PSEUDO: f64 = ACCELERATION * (1.0 - CRUISE_RATIO);

/// The same acceleration everywhere, and limits of the axes far above it, so that only corners cost time.
fn plain(flavor: &str, corner: f64, deviation: f64, more: &[(&str, &str)]) -> PrintConfig {
    let (corner, deviation) = (format!("{corner},{corner}"), format!("{deviation},{deviation}"));
    let mut options = vec![
        ("gcode_flavor", flavor),
        ("machine_max_acceleration_extruding", "1000,1000"),
        ("machine_max_acceleration_travel", "1000,1000"),
        ("machine_max_acceleration_retracting", "1000,1000"),
        ("machine_max_acceleration_x", "20000,20000"),
        ("machine_max_acceleration_y", "20000,20000"),
        ("machine_max_acceleration_z", "20000,20000"),
        ("machine_max_acceleration_e", "20000,20000"),
        ("machine_max_speed_x", "500,500"),
        ("machine_max_speed_y", "500,500"),
        ("machine_max_speed_z", "500,500"),
        ("machine_max_speed_e", "500,500"),
        ("machine_max_jerk_x", &corner),
        ("machine_max_jerk_y", &corner),
        ("machine_max_jerk_z", &corner),
        ("machine_max_jerk_e", "100,100"),
        ("machine_max_junction_deviation", &deviation),
        ("machine_min_extruding_rate", "0,0"),
        ("machine_min_travel_rate", "0,0"),
    ];
    options.extend_from_slice(more);
    config(&options)
}

fn klipper(more: &[(&str, &str)], text: &str) -> f64 {
    time(&plain("klipper", 5.0, 0.0, more), &format!("SET_VELOCITY_LIMIT MINIMUM_CRUISE_RATIO=0.5\n{text}"))
}

/// Time of a move from rest to rest under Klipper.
fn from_rest(distance: f64, speed: f64, acceleration: f64, pseudo: f64) -> f64 {
    let cruise2 = (speed * speed).min(distance * pseudo);
    let cruise = cruise2.sqrt();
    2.0 * cruise / acceleration + (distance - cruise2 / acceleration) / cruise
}

#[track_caller]
fn assert_near(value: f64, expected: f64, share: f64) {
    assert!((value - expected).abs() <= share * expected.abs(), "{value} is not near {expected}");
}

/// The speed at the corner between two moves of 40 mm at 150 mm/s, worked out from their time.
fn corner_speed(config: &PrintConfig, turn: f64, orientation: f64, e_per_mm: f64) -> f64 {
    let e = if e_per_mm > 0.0 { format!(" E{:.4}", 40.0 * e_per_mm) } else { String::new() };
    let taken = |turn: f64| {
        let (start, end) = (orientation.to_radians(), (orientation + turn).to_radians());
        let text = format!(
            "M83\nM204 S1000\nSET_VELOCITY_LIMIT MINIMUM_CRUISE_RATIO=0\nG1 X{:.4} Y{:.4} F6000\nG4 S0\n\
             G1 X60 Y60{e} F9000\nG1 X{:.4} Y{:.4}{e}\n",
            60.0 - 40.0 * start.cos(),
            60.0 - 40.0 * start.sin(),
            60.0 + 40.0 * end.cos(),
            60.0 + 40.0 * end.sin()
        );
        time(config, &text)
    };
    // Slowing down from 150 mm/s to v and speeding up again costs (150 - v)² / 150 / a more than going on.
    let lost = taken(turn) - taken(0.0);
    150.0 - (lost.max(0.0) * 150.0 * ACCELERATION).sqrt()
}

#[test]
fn klipper_takes_corners_by_their_angle() {
    let config = plain("klipper", 5.0, 0.0, &[]);
    // A right angle is what the square corner velocity is defined by.
    assert_near(corner_speed(&config, 90.0, 0.0, 0.0), 5.0, 0.02);
    // v² = scv² (√2 - 1) sin(t/2) / (1 - sin(t/2))
    let shallow = corner_speed(&config, 6.0, 0.0, 0.0);
    assert_near(shallow, 86.87, 0.02);
    assert_near(corner_speed(&config, 6.0, 45.0, 0.0), shallow, 0.02);
    for e_per_mm in [0.029, 0.1] {
        assert_near(corner_speed(&config, 6.0, 0.0, e_per_mm), shallow, 0.02);
    }
}

#[test]
fn jerk_depends_on_the_orientation() {
    let config = plain("marlin", 5.0, 0.0, &[]);
    let on_axis = corner_speed(&config, 6.0, 0.0, 0.0);
    assert_near(on_axis, 47.75, 0.02);
    assert!(corner_speed(&config, 6.0, 45.0, 0.0) > 1.2 * on_axis);
    // Only Marlin 2 knows junction deviation.
    let deviating = plain("marlin", 5.0, 0.05, &[]);
    assert_near(corner_speed(&deviating, 90.0, 0.0, 0.0), corner_speed(&config, 90.0, 0.0, 0.0), 1e-4);
}

#[test]
fn marlin_2_has_junction_deviation_if_set() {
    let classic = corner_speed(&plain("marlin", 5.0, 0.0, &[]), 90.0, 0.0, 0.0);
    assert_near(corner_speed(&plain("marlin2", 5.0, 0.0, &[]), 90.0, 0.0, 0.0), classic, 1e-4);
    // √(1000 · 0.05 · 2.4142136)
    let deviating = plain("marlin2", 5.0, 0.05, &[]);
    assert_near(corner_speed(&deviating, 90.0, 0.0, 0.0), 10.99, 0.02);
    let geometric = corner_speed(&deviating, 6.0, 0.0, 0.0);
    assert_near(corner_speed(&deviating, 6.0, 0.0, 0.029), geometric, 0.02);
}

#[test]
fn split_lines_take_as_long_as_whole_ones() {
    for segments in [1, 100, 1000] {
        let mut text = String::from("SET_VELOCITY_LIMIT ACCEL=10\n");
        for i in 1..=segments {
            let _ = writeln!(text, "G1 X{:.3} F3000", 100.0 * f64::from(i) / f64::from(segments));
        }
        assert_near(klipper(&[], &text), from_rest(100.0, 50.0, 10.0, 5.0), 1e-5);
    }
}

#[test]
fn retractions_stop_the_head() {
    let start = from_rest(SQRT_2 * 60.0, 150.0, ACCELERATION, PSEUDO);
    let end = from_rest(40.0, 150.0, ACCELERATION, PSEUDO);
    // Without a limit for the extruder, the acceleration of retractions holds.
    for (e, used) in [("20000,20000", 20000.0), ("0,0", 3000.0)] {
        let more = [("machine_max_acceleration_e", e), ("machine_max_acceleration_retracting", "3000,3000")];
        let taken = klipper(&more, "G90\nM83\nG1 X60 Y60 F9000\nG1 E-1 F2400\nG1 X100 Y60 F9000\n");
        assert_near(taken, start + from_rest(1.0, 40.0, used, used.min(PSEUDO)) + end, 1e-5);
    }
}

#[test]
fn extruder_limits_hold_only_at_rest() {
    let slow = [("machine_max_speed_e", "10,10"), ("machine_max_acceleration_e", "10,10")];
    let line = klipper(&slow, "M83\nG1 X40 E20 F30000\n");
    assert_near(line, from_rest(40.0, 500.0, ACCELERATION, PSEUDO), 1e-5);
    assert_near(klipper(&slow, "M83\nG1 E-1 F2400\n"), from_rest(1.0, 10.0, 10.0, 10.0), 1e-5);
}

#[test]
fn klipper_limits() {
    let slow_z = [("machine_max_speed_z", "20,20"), ("machine_max_acceleration_z", "100,100")];
    assert_near(klipper(&slow_z, "G1 Z10 F1200\n"), from_rest(10.0, 20.0, 100.0, 100.0), 1e-5);
    for m204 in ["M204 S500", "M204 P500 T2000", "M204 P2000 T500"] {
        let taken = klipper(&[], &format!("{m204}\nG1 X100 F30000\n"));
        assert_near(taken, from_rest(100.0, 500.0, 500.0, 250.0), 1e-5);
    }
    let all =
        "SET_VELOCITY_LIMIT VELOCITY=80 ACCEL=500 MINIMUM_CRUISE_RATIO=0.2 ; ACCEL=9999\nG1 X20 F30000\n";
    assert_near(klipper(&[], all), from_rest(20.0, 80.0, 500.0, 400.0), 1e-5);
    // The cruise ratio wins over the older parameter, whatever the order.
    let both = "SET_VELOCITY_LIMIT MINIMUM_CRUISE_RATIO=0.5 ACCEL_TO_DECEL=100\nG1 X40 F30000\n";
    assert_near(klipper(&[], both), from_rest(40.0, 500.0, ACCELERATION, PSEUDO), 1e-5);
    let waits = klipper(&[], "G90\nG1 X40 F30000\nM400\nG1 X80\n");
    assert_near(waits, 2.0 * from_rest(40.0, 500.0, ACCELERATION, PSEUDO), 1e-5);
}

#[test]
fn acceleration_to_deceleration_is_absolute() {
    let config = plain("klipper", 5.0, 0.0, &[]);
    for (limit, expected) in
        [("MINIMUM_CRUISE_RATIO=0.75", 0.5 + 0.25 * SQRT_2), ("ACCEL_TO_DECEL=250", 0.95)]
    {
        let text = format!(
            "G90\nSET_VELOCITY_LIMIT ACCEL=1000 {limit}\nG1 X40 F30000\nM400\nM204 S2000\nG1 X0\nM400\n"
        );
        assert_near(time(&config, &text), expected, 1e-5);
    }
}

/// Time of a move that follows on 40 mm at 150 mm/s in some direction.
fn after_lead_in(model: &str, jerk: f64, at: [f64; 2], heading: f64, then: &str) -> f64 {
    let [x, y] = at;
    let (sin, cos) = heading.to_radians().sin_cos();
    let text = format!(
        "M83\nG1 Z0.2 F1200\nG1 X{:.4} Y{:.4} F9000\nG1 X{x} Y{y} E1.2\n{then}",
        x - 40.0 * cos,
        y - 40.0 * sin
    );
    time(&plain("marlin", jerk, 0.0, &[("printer_model", model)]), &text)
}

#[test]
fn bambu_printers_run_arcs_smoothly() {
    let half_circle = |x: f64, radius: f64| {
        format!("G2 X{:.4} Y60 I{radius} J0 E{:.4} F9000\n", x + 2.0 * radius, PI * radius * 0.03)
    };
    let straight = |x: f64, length: f64, speed: f64| {
        format!("G1 X{x} Y{:.4} E{:.4} F{speed:.4}\n", 60.0 + length, length * 0.03)
    };
    let bambu = "Bambu Lab X1 Carbon";
    // Entered along its tangent, a wide arc is no slower than a line.
    let line = after_lead_in(bambu, 1.0, [10.0, 60.0], 90.0, &straight(10.0, PI * 50.0, 9000.0));
    assert_near(after_lead_in(bambu, 1.0, [10.0, 60.0], 90.0, &half_circle(10.0, 50.0)), line, 0.01);
    assert!(after_lead_in("Other", 1.0, [10.0, 60.0], 90.0, &half_circle(10.0, 50.0)) > 1.5 * line);
    // A tight one is limited by its radius.
    let limit = (ACCELERATION * 5.0).sqrt() * 60.0;
    let line = after_lead_in(bambu, 100.0, [55.0, 60.0], 65.0, &straight(55.0, PI * 5.0, limit));
    assert_near(after_lead_in(bambu, 100.0, [55.0, 60.0], 65.0, &half_circle(55.0, 5.0)), line, 0.01);
}

#[test]
fn bed_leveling_counts_once() {
    for model in ["Other", "Bambu Lab X1 Carbon"] {
        let bambu = model != "Other";
        let config = config(&[("gcode_flavor", "marlin2"), ("printer_model", model)]);
        let run = |commands: &str| {
            let (tag, begin, end) =
                if bambu { ("; FEATURE: Custom", "M622 J1\n", "M623\n") } else { (";TYPE:Custom", "", "") };
            let text = format!(
                "{tag}\nG1 X10 Y10 Z0.2 F600\nG1 X20 Y10 F600\n{begin}{commands}{end}G1 X20 Y20 F600\nG1 X10 Y20\n"
            );
            let totals = estimate(&config, &text).2.normal;
            (totals.time, totals.preparing)
        };
        let (none, once) = (run("G4 S0\n"), run("G29\n"));
        assert!((once.0 - none.0 - 260.0).abs() < 0.01, "{model}: {none:?} {once:?}");
        assert!((once.1 - none.1 - 260.0).abs() < 0.01, "{model}: {none:?} {once:?}");
        let again =
            run(if bambu { "G29\nG29\n" } else { "G29 P9 X10 Y-4 W32 H4\nG29 P1\nG29 P3.2\nG29 A\n" });
        assert!((again.0 - once.0).abs() < 0.01 && (again.1 - once.1).abs() < 0.01);
    }
}

#[test]
fn filament_changes_take_their_time() {
    let config = config(&[
        ("gcode_flavor", "marlin2"),
        ("filament_diameter", "1.75,1.75"),
        ("filament_map", "1,1"),
        ("machine_load_filament_time", "30"),
        ("machine_unload_filament_time", "20"),
        ("machine_tool_change_time", "0"),
    ]);
    // Even at the very start or end, where hardly any moves are around
    for text in ["T0\nG1 X10 F600\nT1\nG1 X20\n", "G1 X10 F600\nG1 X20\nT0\nT1\n", "T0\nT1\nG1 X20 F600\n"] {
        let (layers, times, estimate) = estimate(&config, text);
        let changes = estimate.changes;
        let delay = changes.load_time + changes.unload_time + changes.tool_change_time;
        assert!(delay >= 50.0);
        let tools: f64 = layers
            .iter()
            .zip(&times)
            .flat_map(|(layer, times)| layer.ops.iter().zip(&times.normal))
            .filter(|(op, _)| matches!(op.cmd(), Cmd::Tool(_)))
            .map(|(_, t)| f64::from(*t))
            .sum();
        assert_near(tools, delay, 1e-6);
        assert_near(estimate.normal.time, delay + time(&config, &text.replace(['T'], ";")), 1e-3);
    }
}

/// The states before the extrusions of some G-code for Klipper.
fn klipper_moves(text: &str) -> Vec<(State, Cmd)> {
    let mut moves = vec![];
    for layer in common::read(&config(&[("gcode_flavor", "klipper")]), text) {
        layer.walk(|state, cmd| {
            if matches!(cmd, Cmd::Move { .. }) {
                moves.push((state.clone(), cmd));
            }
        });
    }
    moves
}

#[test]
fn klipper_restores_its_state() {
    for (save, restore, z) in [
        ("", "", 0.25),
        (" NAME=a", " NAME=a", 0.25),
        (" NAME=a", " NAME=a;back", 0.25),
        // Nothing was saved under this name, so the offset stays.
        (" NAME=a", " NAME=b", 12.25),
    ] {
        let moves = klipper_moves(&format!(
            "G90\nM83\nG1 Z12 F600\nSAVE_GCODE_STATE{save}\nG92 Z0\nRESTORE_GCODE_STATE{restore}\n\
             G1 X10 Y10 Z0.25 F3000\nG1 X30 Y10 E1\n"
        ));
        let (state, _) = moves.last().expect("has moves");
        assert_eq!(state.z, (z * 1e5) as i32, "{save} {restore}");
    }
}

#[test]
fn klipper_travels_back_if_asked() {
    for (speed, expected) in [("", 3000.0), (" MOVE_SPEED=80", 4800.0)] {
        let moves = klipper_moves(&format!(
            "G90\nM83\nG1 X20 Y20 Z1 F3000\nSAVE_GCODE_STATE NAME=park\nG1 X100 Y100 Z5 F6000\n\
             RESTORE_GCODE_STATE NAME=park MOVE=1{speed}\nG91\nG1 X10 E1\n"
        ));
        let [.., (travel, _), (state, Cmd::Move { to, .. })] = &moves[..] else { panic!("{moves:?}") };
        assert_eq!(travel.feedrate, expected);
        assert_eq!((state.pos.x, state.pos.y, state.z), (2_000_000, 2_000_000, 100_000));
        assert_eq!((to.x, state.feedrate), (3_000_000, 3000.0));
    }
}

#[test]
fn hidden_commands_count_with_any_indent() {
    let config = config(&[("printer_model", "Bambu Lab H2D")]);
    let run = |indent: &str| {
        let text = format!(
            "; FEATURE: Custom\nM83\nG1 X10 F600\n{indent}; VFLUSH_START\n{indent};VG1 E4 F200\n\
             {indent}; VFLUSH_END\nG1 X20\n"
        );
        let (layers, times, estimate) = estimate(&config, &text);
        let mut counter = Counter::new(&config);
        layers.iter().zip(&times).for_each(|(layer, times)| counter.add(layer, times));
        (counter.finish().filaments[0].flush, estimate.normal.time)
    };
    let flat = run("");
    assert_near(flat.0, PI * 0.875 * 0.875 * 4.0, 1e-4);
    assert_eq!(run("  "), flat);
    assert_eq!(run("\t"), flat);
}

#[test]
fn warns_of_moves_through_excluded_volumes() {
    let warnings = |volumes: &str| {
        let config = config(&[
            ("nozzle_diameter", "0.4,0.4"),
            ("bed_exclude_volumes", volumes),
            ("printable_height", "100"),
        ]);
        let text = ";LAYER_CHANGE\n;Z:5\n;HEIGHT:0.2\nG90\nM83\nG1 X10 Y10 Z5 F3000\nG1 X90\n";
        let (layers, times, _) = estimate(&config, text);
        let mut counter = Counter::new(&config);
        layers.iter().zip(&times).for_each(|(layer, times)| counter.add(layer, times));
        counter.finish().warnings
    };
    assert_eq!(warnings("40x0,60x0,60x20,40x20"), [Warning::Collision { extruder: 0, z: 5.0 }]);
    assert_eq!(warnings("40x12,60x12,60x20,40x20"), []);
    assert_eq!(warnings("6..20;40x0,60x0,60x20,40x20"), []);
    assert_eq!(warnings(""), []);
}

/// Beds that move fast carry little. What is flushed drops off.
#[test]
fn warns_of_prints_that_are_too_heavy() {
    let print = "G90\nM83\nG1 X10 Y10 Z0.2 F3000\nG1 X20 E100\n";
    let grams = PI * 0.875 * 0.875 * 100.0 * 1.25e-3;
    let warnings = |limit: f64, text: &str| {
        let limit = limit.to_string();
        let config = config(&[
            ("printer_model", "Bambu Lab A2L"),
            ("filament_density", "1.25"),
            ("machine_max_printed_mass", &limit),
        ]);
        let (layers, times, _) = estimate(&config, text);
        let mut counter = Counter::new(&config);
        layers.iter().zip(&times).for_each(|(layer, times)| counter.add(layer, times));
        counter.finish().warnings
    };
    let [Warning::TooHeavy { weight, limit }] = warnings(grams * 0.9, print)[..] else {
        panic!("no warning");
    };
    assert_near(weight, grams, 1e-3);
    assert_near(limit, grams * 0.9, 1e-9);
    assert_eq!(warnings(grams * 1.1, print), []);
    assert_eq!(warnings(0.0, print), []);
    let flushed = format!("{print}; FEATURE: Custom\n; VFLUSH_START\n;VG1 E100 F200\n; VFLUSH_END\n");
    assert_eq!(warnings(grams * 1.1, &flushed), []);
}

// test_gcodeprocessor.cpp: "Loaded manual tool change comments switch subsequent moves when enabled"
#[test]
fn manual_tool_changes_are_read() {
    let text = "G90\nM83\nT0\nG1 X10 Y10 Z0.2 F3000\nG1 X20 E1\n; MANUAL_TOOL_CHANGE T1\nG1 X30\nG1 X40 E1\n";
    for (manual, tools) in [("0", [0, 0, 0, 0]), ("1", [0, 0, 1, 1])] {
        let config =
            common::config(&[("filament_diameter", "1.75,1.75"), ("manual_filament_change", manual)]);
        let mut used = vec![];
        for layer in common::read(&config, text) {
            layer.walk(|state, cmd| {
                if matches!(cmd, rslicer_gcode::Cmd::Move { .. }) {
                    used.push(state.tool);
                }
            });
        }
        assert_eq!(used, tools);
    }
}

#[test]
fn repetier_goes_back_to_a_stored_position() {
    let config = common::config(&[("gcode_flavor", "repetier")]);
    let text = "G90\nM83\nG1 X10 Y10 Z1 F600\nM401\nG1 X50 Y20 Z3 F1200\nM402 X\n";
    let layers = common::read(&config, text);
    let end = layers.last().expect("one").end();
    assert_eq!(end.pos.to_mm().to_array(), [10.0, 20.0]);
    assert_eq!((end.z, end.feedrate), (300_000, 600.0));
}
