//! The commands that each firmware gets.
// Orca: tests/fff_print/test_gcodewriter.cpp

use crate::common;

use std::f64::consts::TAU;

use common::{read, settings};
use rslicer_config::{PrintConfig, Settings};
use rslicer_gcode::emit::{Document, Emitter, LineWidths, machine_limits, object_definitions, preamble};
use rslicer_gcode::{
    Cmd, Counter, EstimateConfig, Estimator, Fan, Feature, Heater, Layer, Line, LineFlags, Mark, MoveKind,
    ObjectLabel, Section, State,
};
use rslicer_geometry::{Point, glam::DVec2};

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(DVec2::new(x, y))
}

/// The file for one layer of ops, as lines.
fn file(options: &[(&str, &str)], layers: &[Layer], objects: &[ObjectLabel]) -> String {
    let settings = settings(options);
    let config = PrintConfig::from_lookup(&settings);
    let silent = options.contains(&("silent_mode", "1"));
    let (times, estimate) = Estimator::run(EstimateConfig::new(&config, silent), layers);
    let mut counter = Counter::new(&config);
    layers.iter().zip(&times).for_each(|(layer, times)| counter.add(layer, times));
    let statistics = counter.finish();
    let document = Document {
        config: &config,
        settings: Some(&settings),
        layers,
        times: &times,
        estimate: &estimate,
        statistics: &statistics,
        objects,
        thumbnails: "",
        widths: &[LineWidths { outer_wall: 0.42, support: Some(0.4), ..Default::default() }],
        file_start: "",
        generator: "rslicer",
        created: "today",
        first_layer_temperatures: [60, 220],
    };
    let mut out = vec![];
    Emitter::new(document).write(&mut out).expect("memory is writable");
    String::from_utf8(out).expect("text")
}

fn layer(cmds: &[Cmd]) -> Layer {
    let mut layer = Layer::new(Section::Layer, 0, 0.2, 0.2, State::default());
    cmds.iter().for_each(|&cmd| layer.push(cmd));
    layer
}

/// What a sequence of ops becomes, without the tags of the layer.
fn body(options: &[(&str, &str)], cmds: &[Cmd]) -> String {
    let objects = [ObjectLabel {
        comment: "cube id:0 copy 0".into(),
        name: "cube_0".into(),
        number: 7,
        ..Default::default()
    }];
    let mut options = options.to_vec();
    options.push(("disable_m73", "1"));
    let text = file(&options, &[layer(cmds)], &objects);
    let (_, rest) = text
        .split_once("Z_HEIGHT: ")
        .map_or(&*text, |(_, r)| r)
        .split_once("HEIGHT:")
        .and_then(|(_, r)| r.split_once('\n'))
        .expect("has a layer");
    rest.split_once("; EXECUTABLE_BLOCK_END").expect("has an end").0.to_owned()
}

const fn heat(heater: Heater, tool: u16, celsius: f32, wait: bool) -> Cmd {
    Cmd::Temperature { heater, tool, celsius, wait }
}

#[test]
fn temperatures() {
    let two = [("filament_diameter", "1.75,1.75"), ("single_extruder_multi_material", "0")];
    let nozzle = |flavor, wait| {
        body(&[&two[..], &[("gcode_flavor", flavor)]].concat(), &[heat(Heater::Nozzle, 1, 215.0, wait)])
    };
    let waited = "set nozzle temperature and wait for it to be reached\n";
    assert_eq!(nozzle("marlin", false), "M104 S215 T1 ; set nozzle temperature\n");
    assert_eq!(nozzle("klipper", true), format!("M109 S215 T1 ; {waited}"));
    assert_eq!(nozzle("reprapfirmware", false), "G10 S215 P1 ; set nozzle temperature\n");
    let waits = "M116 ; wait for temperature to be reached\n";
    assert_eq!(nozzle("reprapfirmware", true), format!("G10 S215 P1 ; set nozzle temperature\n{waits}"));
    assert_eq!(nozzle("teacup", true), format!("M104 S215 T1 ; set nozzle temperature\n{waits}"));
    assert_eq!(nozzle("mach3", false), "M104 P215 T1 ; set nozzle temperature\n");
    assert_eq!(nozzle("makerware", true), "");

    // With one nozzle there is nothing to choose.
    let shared = [("filament_diameter", "1.75,1.75"), ("single_extruder_multi_material", "1")];
    assert_eq!(
        body(&shared, &[heat(Heater::Nozzle, 1, 215.0, false)]),
        "M104 S215 ; set nozzle temperature\n"
    );
    let others = body(
        &[("auxiliary_fan", "1")],
        &[
            heat(Heater::Bed, 0, 60.0, true),
            heat(Heater::Chamber, 0, 45.0, false),
            heat(Heater::Chamber, 0, 45.0, true),
        ],
    );
    assert_eq!(
        others,
        "M190 S60 ; set bed temperature and wait for it to be reached\nM141 S45;set chamber_temperature\n\
         M106 P2 S255\nM191 S45 ;set chamber_temperature and wait for it to be reached\nM106 P2 S0\n"
    );
}

#[test]
fn waits() {
    let text = |flavor| body(&[("gcode_flavor", flavor)], &[Cmd::Dwell(1.5), Cmd::Dwell(0.0)]);
    // The second only waits until all moves are done, for which Klipper has a command of its own.
    assert_eq!(text("marlin"), "G4 P1500\nG4 S0\n");
    assert_eq!(text("klipper"), "G4 P1500\nM400\n");
}

#[test]
fn accelerations_and_jerk() {
    let cmds =
        [Cmd::Acceleration { print: 2000.0, travel: 3000.0, retract: 0.0 }, Cmd::Jerk { x: 8.0, y: 8.0 }];
    let text = |flavor| body(&[("gcode_flavor", flavor)], &cmds);
    assert_eq!(text("marlin"), "M204 S3000\nM205 X8 Y8\n");
    assert_eq!(text("marlin2"), "M204 P2000\nM204 T3000\nM205 X8 Y8\n");
    assert_eq!(text("repetier"), "M201 X2000 Y2000\nM202 X3000 Y3000\nM207 X8\n");
    let commented = body(&[("gcode_flavor", "marlin"), ("gcode_comments", "1")], &cmds);
    assert_eq!(commented, "M204 S3000 ; adjust acceleration\nM205 X8 Y8 ; adjust jerk\n");
    let bambu = body(&[("printer_model", "Bambu Lab A1"), ("machine_max_jerk_z", "3,3")], &cmds[1..]);
    assert_eq!(bambu, "M205 X8 Y8 Z3 E2.5\n");
}

#[test]
fn klipper_gets_one_command_with_a_cruise_ratio() {
    let [acceleration, jerk] =
        [Cmd::Acceleration { print: 2000.0, travel: 2000.0, retract: 0.0 }, Cmd::Jerk { x: 9.0, y: 9.0 }];
    let text =
        |factor, cmds: &[Cmd]| body(&[("gcode_flavor", "klipper"), ("accel_to_decel_factor", factor)], cmds);
    let limit = "SET_VELOCITY_LIMIT ACCEL=2000 ACCEL_TO_DECEL=500 MINIMUM_CRUISE_RATIO=0.75";
    assert_eq!(text("25%", &[acceleration]), format!("{limit}\n"));
    assert_eq!(text("25%", &[acceleration, jerk]), format!("{limit} SQUARE_CORNER_VELOCITY=9\n"));
    assert_eq!(
        text("100%", &[jerk, acceleration]),
        "SET_VELOCITY_LIMIT SQUARE_CORNER_VELOCITY=9\n\
         SET_VELOCITY_LIMIT ACCEL=2000 ACCEL_TO_DECEL=2000 MINIMUM_CRUISE_RATIO=0\n"
    );
    let off = body(&[("gcode_flavor", "klipper"), ("accel_to_decel_enable", "0")], &[acceleration]);
    assert_eq!(off, "SET_VELOCITY_LIMIT ACCEL=2000\n");
}

#[test]
fn pressure_advance() {
    let text = |options: &[(&str, &str)]| body(options, &[Cmd::PressureAdvance(0.04)]);
    let note = "; Override pressure advance value\n";
    assert_eq!(text(&[("gcode_flavor", "klipper")]), format!("SET_PRESSURE_ADVANCE ADVANCE=0.04{note}"));
    assert_eq!(text(&[("gcode_flavor", "reprapfirmware")]), format!("M572 D0 S0.04{note}"));
    assert_eq!(text(&[("gcode_flavor", "marlin2")]), format!("M900 K0.04{note}"));
    assert_eq!(text(&[("gcode_flavor", "repetier")]), format!("M233 X0.04 Y0.04 {note}"));
    assert_eq!(text(&[("printer_model", "Bambu Lab P1S")]), format!("M900 K0.04 L1000 M10 {note}"));
}

#[test]
fn fans() {
    // Fans that come first are set ahead of the layer's tags, which `body` leaves out.
    let cmds = [
        Cmd::Tool(0),
        Cmd::Fan(Fan::Part, 50.0),
        Cmd::Fan(Fan::Part, 0.0),
        Cmd::Fan(Fan::Auxiliary, 70.0),
        Cmd::Fan(Fan::Exhaust, 100.0),
    ];
    assert_eq!(body(&[], &cmds), "M106 S127\nM106 S0\nM106 P2 S178\nM106 P3 S255\n");
    assert_eq!(body(&[("part_cooling_fan_min_pwm", "60")], &cmds[..3]), "M106 S153\nM106 S0\n");
    assert_eq!(body(&[("gcode_flavor", "makerware")], &cmds[..3]), "M126\nM127\n");
    // Speeds in files are parts of 255, which have to survive.
    for s in 0..=255u8 {
        let percent = (f32::from(s) * 100.0) / 255.0;
        assert_eq!(body(&[], &[Cmd::Tool(0), Cmd::Fan(Fan::Part, percent)]), format!("M106 S{s}\n"));
        assert_eq!(body(&[], &[Cmd::Tool(0), Cmd::Fan(Fan::Auxiliary, percent)]), format!("M106 P2 S{s}\n"));
    }
    let first = file(&[("disable_m73", "1")], &[layer(&cmds[1..2])], &[]);
    assert!(first.contains("M106 S127\n;LAYER_CHANGE\n") || first.contains("M106 S127\n; CHANGE_LAYER\n"));
}

#[test]
fn tools() {
    let two = ("filament_diameter", "1.75,1.75");
    let text = |options: &[(&str, &str)]| body(options, &[Cmd::Tool(1)]);
    assert_eq!(body(&[], &[Cmd::Tool(0)]), "");
    assert_eq!(text(&[two]), "T1\n");
    assert_eq!(text(&[two, ("use_relative_e_distances", "0")]), "T1\nG92 E0\n");
    assert_eq!(text(&[two, ("manual_filament_change", "1")]), "; MANUAL_TOOL_CHANGE T1\n");
    assert_eq!(text(&[two, ("gcode_flavor", "makerware")]), "M135 T1\n");
    assert_eq!(text(&[two, ("gcode_flavor", "sailfish")]), "M108 T1\n");
}

#[test]
fn moves_and_tags() {
    let line = Line { feature: Feature::OuterWall, width: 0.42, height: 0.2, flags: LineFlags::NONE };
    let cmds = [
        Cmd::Feedrate(12000.0),
        Cmd::Move { kind: MoveKind::Travel, to: at(10.0, 10.0), dz: 60_000, e: 0.0 },
        // Around a full circle while lifting
        Cmd::Arc { center: at(9.0, 10.0), ccw: true },
        Cmd::Move { kind: MoveKind::Travel, to: at(10.0, 10.0), dz: 40_000, e: 0.0 },
        Cmd::Move { kind: MoveKind::Travel, to: at(10.0, 10.0), dz: -80_000, e: 0.0 },
        Cmd::Feedrate(1800.0),
        Cmd::Filament { e: 0.8 },
        Cmd::Line(line),
        Cmd::Feedrate(3000.0),
        Cmd::Move { kind: MoveKind::Extrude, to: at(20.0, 10.0), dz: 0, e: 0.33261 },
        Cmd::Arc { center: at(20.0, 15.0), ccw: true },
        Cmd::Move { kind: MoveKind::Extrude, to: at(25.0, 15.0), dz: 0, e: 0.26123 },
        Cmd::Line(Line { width: 0.5, ..line }),
        Cmd::Move { kind: MoveKind::Extrude, to: at(25.0, 20.0), dz: 0, e: 0.2 },
        Cmd::Move { kind: MoveKind::Wipe, to: at(25.0, 19.0), dz: 0, e: -0.3 },
        Cmd::Feedrate(1800.0),
        Cmd::Filament { e: -0.5 },
    ];
    let expected = "G1 X10 Y10 Z.6 F12000\nG17\nG3 Z1 I-1 J0 P1\nG1 Z.2\nG1 E.8 F1800\n\
        ;TYPE:Outer wall\n;WIDTH:0.42\nG1 F3000\nG1 X20 Y10 E.33261\nG3 X25 Y15 I0 J5 E.26123\n\
        ;WIDTH:0.5\nG1 X25 Y20 E.2\n;WIPE_START\nG1 X25 Y19 E-.3\n;WIPE_END\nG1 E-.5 F1800\n";
    assert_eq!(body(&[], &cmds), expected);
    let absolute = body(&[("use_relative_e_distances", "0")], &cmds);
    assert!(absolute.contains("G1 X20 Y10 E1.13261\nG3 X25 Y15 I0 J5 E1.39384\n"), "{absolute}");
    let bambu = body(&[("printer_model", "Bambu Lab A1")], &cmds);
    assert!(bambu.contains("; FEATURE: Outer wall\n; LINE_WIDTH: 0.42\n"), "{bambu}");
    assert!(bambu.contains("; WIPE_START\n") && bambu.contains("; WIPE_END\n"));
}

#[test]
fn speeds_have_a_fixed_point() {
    for (speed, text) in [(99999.12, "99999.117"), (1.0, "1"), (203.200_02, "203.2"), (203.2005, "203.201")] {
        let line = body(&[], &[Cmd::Feedrate(speed), Cmd::Filament { e: 1.0 }]);
        assert_eq!(line, format!("G1 E1 F{text}\n"));
    }
}

/// Rounding each short move on its own would add up to a wrong flow.
#[test]
fn short_moves_keep_their_flow() {
    let e = 0.000_233_7f32;
    let count = 1800;
    let mut cmds = vec![Cmd::Feedrate(3600.0)];
    cmds.extend((1..=count).map(|i| {
        let angle = TAU * f64::from(i) / f64::from(count);
        Cmd::Move { kind: MoveKind::Extrude, to: at(50.0 + 5.0 * angle.cos(), 5.0 * angle.sin()), dz: 0, e }
    }));
    for (precise, relative) in [("0", "0"), ("0", "1"), ("1", "0"), ("1", "1")] {
        let options = [("high_precision_gcode", precise), ("use_relative_e_distances", relative)];
        let text = body(&options, &cmds);
        let mut lengths = text.lines().filter_map(|l| l.split_once('E')?.1.parse::<f64>().ok());
        let total: f64 = if relative == "1" { lengths.sum() } else { lengths.next_back().unwrap_or(0.0) };
        assert!((total / (f64::from(e) * f64::from(count)) - 1.0).abs() < 1e-4, "{options:?}: {total}");
        let digits = if precise == "1" { 4 } else { 3 };
        assert!(text.lines().any(|l| l.split(['X', ' ']).nth(2).is_some_and(|x| x.len() == 3 + digits)));
    }
}

#[test]
fn objects() {
    let cmds = [Cmd::Object { id: 0, start: true }, Cmd::Object { id: 0, start: false }];
    let text = |options: &[(&str, &str)]| body(options, &cmds);
    let [start, stop] = ["; printing object cube id:0 copy 0\n", "; stop printing object cube id:0 copy 0\n"];
    assert_eq!(text(&[]), format!("{start}{stop}"));
    assert_eq!(text(&[("gcode_label_objects", "0")]), "");
    let on = ("exclude_object", "1");
    assert_eq!(text(&[on, ("gcode_flavor", "marlin2")]), format!("{start}M486 S7\n{stop}M486 S-1\n"));
    assert_eq!(
        text(&[on, ("gcode_flavor", "klipper"), ("use_relative_e_distances", "0")]),
        format!("{start}EXCLUDE_OBJECT_START NAME=cube_0\n{stop}EXCLUDE_OBJECT_END NAME=cube_0\nG92 E0\n")
    );
    let id = "printing object, unique label id: 7\n";
    assert_eq!(
        text(&[("printer_model", "Bambu Lab A1")]),
        format!("{start}; start {id}M624 AQAAAAAAAAA=\n{stop}; stop {id}M625\n")
    );

    let square = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)].map(|(x, y)| DVec2::new(x, y));
    let label = ObjectLabel {
        name: "a".into(),
        number: 3,
        center: DVec2::new(5.0, 2.5),
        outline: square.into(),
        ..Default::default()
    };
    let define = |flavor| {
        let settings = settings(&[on, ("gcode_flavor", flavor)]);
        object_definitions(&PrintConfig::from_lookup(&settings), std::slice::from_ref(&label))
    };
    assert_eq!(
        define("klipper"),
        "EXCLUDE_OBJECT_DEFINE NAME=a CENTER=5,2.5 POLYGON=[[0,0],[10,0],[10,10],[0,0]]\n"
    );
    assert_eq!(define("marlin2"), "M486 S3\nM486 Aa\nM486 S-1\n");
    assert_eq!(define("reprapfirmware"), "M486 S3 A\"a\"\nM486 S-1\n");
}

#[test]
fn limits_are_the_highest_of_the_extruders_in_use() {
    let options = |flavor| {
        common::config(&[
            ("gcode_flavor", flavor),
            ("nozzle_diameter", "0.4,0.4"),
            ("filament_diameter", "1.75,1.75"),
            ("filament_map", "1,2"),
            ("machine_max_speed_x", "100,50,300,50"),
            ("machine_max_junction_deviation", "0,0,0.02,0"),
        ])
    };
    let limits = machine_limits(&options("marlin2"), &[0]);
    assert!(limits.contains("M203 X100 Y500 Z12 E120\n"), "{limits}");
    assert!(!limits.contains("M205 J"));
    let limits = machine_limits(&options("marlin2"), &[0, 1]);
    assert!(limits.contains("M203 X300 Y500 Z12 E120\n") && limits.contains("M205 J0.020\n"), "{limits}");
    let limits = machine_limits(&options("reprapfirmware"), &[1]);
    assert!(limits.contains("M203 X18000 Y30000 Z720 E7200\n"), "{limits}");
    assert!(
        limits.contains("M566 X600.00 Y600.00 Z12.00 E150.00 ; sets the jerk limits, mm/min\n"),
        "{limits}"
    );
    assert_eq!(machine_limits(&options("klipper"), &[0]), "");
}

#[test]
fn preambles() {
    let text = |flavor, relative| {
        preamble(&common::config(&[("gcode_flavor", flavor), ("use_relative_e_distances", relative)]))
    };
    assert_eq!(text("klipper", "1"), "G90\nG21\nM83 ; use relative distances for extrusion\n");
    assert_eq!(text("marlin", "0"), "G90\nG21\nM82 ; use absolute distances for extrusion\nG92 E0\n");
    assert_eq!(text("makerware", "0"), "");
}

#[test]
fn progress_counts_to_the_next_stop() {
    // 60 s, a pause, and 120 s
    let travel = |x| Cmd::Move { kind: MoveKind::Travel, to: at(x, 0.0), dz: 0, e: 0.0 };
    let mut first = layer(&[Cmd::Feedrate(600.0), travel(300.0), travel(600.0), Cmd::Mark(Mark::Pause)]);
    first.push_text("M600 ; @PRINT_TIME_MINUTE@ minutes");
    let mut second = layer(&[travel(1200.0), travel(1800.0)]);
    second.start = first.end();
    let text = file(&[("gcode_flavor", "marlin")], &[first, second], &[]);
    let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("M73") || l.starts_with("M600")).collect();
    assert_eq!(
        lines,
        [
            "M73 P0 R3",
            "M73 C1",
            "M73 P16 R2",
            "M73 C0",
            "M73 P33 R2",
            "M600 ; 3 minutes",
            "M73 P66 R1",
            "M73 P99 R0",
            "M73 P100 R0",
        ]
    );
}

#[test]
fn files_tell_what_is_in_them() {
    let line = Line { feature: Feature::InnerWall, width: 0.45, height: 0.2, flags: LineFlags::NONE };
    let cmds = [
        Cmd::Feedrate(600.0),
        Cmd::Line(line),
        Cmd::Move { kind: MoveKind::Extrude, to: at(100.0, 0.0), dz: 0, e: 1000.0 },
    ];
    let options = [
        ("filament_density", "1.25"),
        ("filament_cost", "20"),
        ("printable_area", "0x0,200x0,200x200,0x200"),
    ];
    let text = file(&options, &[layer(&cmds)], &[]);
    let mut from = 0;
    // In this order
    for part in [
        "; HEADER_BLOCK_START\n; generated by rslicer on today\n; total layer number: 1\n",
        "; filament_density: 1.25\n; filament_diameter: 1.75\n; max_z_height: 0.20\n; filament: 1\n",
        "; external perimeters extrusion width = 0.42mm\n",
        "; support material extrusion width = 0.40mm\n",
        "; EXECUTABLE_BLOCK_START\n",
        "; EXECUTABLE_BLOCK_END\n",
        "; CONFIG_BLOCK_START\n",
        "; first_layer_bed_temperature = 60\n; bed_shape = 0x0,200x0,200x200,0x200\n",
        "; first_layer_temperature = 220\n; first_layer_height = 0.200\n; CONFIG_BLOCK_END\n",
        "; filament used [mm] = 1000.00\n; filament used [cm3] = 2.41\n; filament used [g] = 3.01\n",
        "; filament cost = 0.06\n",
        "; total layers count = 1\n; estimated printing time (normal mode) = ",
    ] {
        let at = text[from..].find(part).unwrap_or_else(|| panic!("no {part:?} from {from} in {text}"));
        from += at + part.len();
    }
    assert!(!file(&[("gcode_skip_config_block", "1")], &[layer(&cmds)], &[]).contains("CONFIG_BLOCK"));
}

/// Custom G-code is written as it is, and what it does is known afterward.
#[test]
fn raw_text_changes_the_state() {
    let config = common::config(&[("use_relative_e_distances", "0")]);
    let text = "M82\nG92 E0\n;TYPE:Custom\nG1 X5 Y5 F1200\nG1 X50 E10\nM73 P5 R9\nM117 hello\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;TYPE:Inner wall\nG1 X60 Y5 E11 F1200\n";
    let layers = read(&config, text);
    let written = file(&[("use_relative_e_distances", "0"), ("disable_m73", "1")], &layers, &[]);
    assert!(written.contains("G1 X50 E10\nM117 hello\n"), "{written}");
    assert!(written.contains("G1 F1200\nG1 X60 Y5 E11\n"), "{written}");
}

/// Comments stay as they are, so that the file can still be read.
#[test]
fn commands_can_be_numbered() {
    let layers = [layer(&[
        Cmd::Fan(Fan::Part, 100.0),
        Cmd::Move { kind: MoveKind::Travel, to: at(1.0, 2.0), dz: 0, e: 0.0 },
    ])];
    let plain = file(&[], &layers, &[]);
    let numbered = file(&[("gcode_add_line_number", "1")], &layers, &[]);
    let commands = |text: &str| -> Vec<String> {
        text.lines().filter(|l| !l.is_empty() && !l.starts_with(';')).map(String::from).collect()
    };
    let expected: Vec<String> =
        commands(&plain).iter().enumerate().map(|(i, line)| format!("N{} {line}", i + 1)).collect();
    assert!(expected.len() >= 2);
    assert_eq!(commands(&numbered), expected);
    assert!(numbered.contains("\n; gcode_add_line_number = 1\n"));
}

#[test]
fn reserved_tags_depend_on_the_printer() {
    let tags = |model, text| {
        let config = common::config(&[("printer_model", model)]);
        rslicer_gcode::emit::reserved_tags(&config, text).map(str::to_owned).collect::<Vec<_>>()
    };
    for (text, bambu, others) in [
        (";TYPE:Prime tower", false, true),
        (";LAYER_CHANGE", false, true),
        ("; FEATURE: Outer wall", true, false),
        (";_GP_FIRST_LINE_M73_PLACEHOLDER", true, true),
        (";COLOR_CHANGE", false, true),
        ("; heat the bed", false, false),
        ("G1 X10 Y10 F3000", false, false),
        ("; the TYPE:Prime tower marker", false, false),
        ("G1 X10 ;TYPE:Prime tower", false, false),
        ("  ;TYPE:Prime tower", false, true),
    ] {
        assert_eq!(tags("Bambu Lab X1 Carbon", text).len(), usize::from(bambu), "{text}");
        assert_eq!(tags("Voron", text).len(), usize::from(others), "{text}");
    }
    let text = ";TYPE:Prime tower\nG1 X10\n;LAYER_CHANGE\n";
    assert_eq!(tags("Voron", text), ["TYPE:Prime tower", "LAYER_CHANGE"]);
}
