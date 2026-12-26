//! Orca: tests/libslic3r/test_config.cpp (read_cli ...)

use rslicer_config::{CliError, CliOption, CommandLine, OptionId, Value};

#[track_caller]
fn parse(args: &[&str]) -> CommandLine {
    CommandLine::parse(args.iter().copied()).unwrap()
}

#[track_caller]
fn setting(args: &[&str], key: &str, expected: &str) {
    let line = parse(args);
    assert_eq!(
        line.settings.orca_text(OptionId::from_orca_name(key).unwrap()).as_deref(),
        Some(expected),
        "{args:?}"
    );
}

#[test]
fn settings_and_files() {
    let args = ["--nozzle-temperature", "210,190", "--reduce-crossing-wall=1", "model.3mf"];
    let line = parse(&args);
    setting(&args, "nozzle_temperature", "210,190");
    setting(&args, "reduce_crossing_wall", "1");
    assert_eq!(line.files, ["model.3mf"]);
    assert_eq!(line.order, ["temperature.nozzle", "travel.avoid_crossing_walls"]);

    setting(&["-layer-height", "0.3"], "layer_height", "0.3");
    setting(&["--printable-area", "0x0,200x0,200x200,0x200"], "printable_area", "0x0,200x0,200x200,0x200");
    setting(&["--filament-retraction-length", "nil,2.5"], "filament_retraction_length", "nil,2.5");
    setting(
        &["--filament-colour", "#FF0000;\"a\\nb\";#00FF00"],
        "filament_colour",
        "#FF0000;\"a\\nb\";#00FF00",
    );
    // A negative number is a value, not an option.
    setting(&["--elefant-foot-compensation", "-1"], "elefant_foot_compensation", "-1");
    let volumes = "0..10;0x0,10x0,10x10,0x10";
    setting(&["--bed-exclude-volumes", volumes], "bed_exclude_volumes", volumes);
    assert_eq!(parse(&["--", "--layer-height", "-x"]).files, ["--layer-height", "-x"]);
}

#[test]
fn lists_are_chained() {
    let args = ["--nozzle-temperature", "210", "--nozzle-temperature", "190,200"];
    setting(&args, "nozzle_temperature", "210,190,200");
    assert_eq!(parse(&args).order, ["temperature.nozzle"]);
    setting(&["--filament-soluble=true", "--filament-soluble=off"], "filament_soluble", "1,0");
    setting(&["--filament-soluble", "--filament-soluble"], "filament_soluble", "1,1");
    setting(&["--layer-height", "0.3", "--layer-height", "0.2"], "layer_height", "0.2");
}

#[test]
fn flags_have_many_spellings() {
    for on in ["1", "true", "Yes", "on", "enabled", "TRUE", "oN", " true "] {
        setting(&[&format!("--reduce-crossing-wall={on}")], "reduce_crossing_wall", "1");
    }
    for off in ["0", "false", "No", "off", "disabled", "FALSE", "DiSaBlEd"] {
        setting(&[&format!("--reduce-crossing-wall={off}")], "reduce_crossing_wall", "0");
    }
    setting(&["--filament-soluble= true , no ,1"], "filament_soluble", "1,0,1");
    setting(&["--enable-overhang-speed=nil,yes,off"], "enable_overhang_speed", "nil,1,0");
    // Only flags: a colour can be called `on`.
    setting(&["--filament-colour=on;off"], "filament_colour", "on;off");

    let args = ["--reduce-crossing-wall", "model.3mf"];
    setting(&args, "reduce_crossing_wall", "1");
    assert_eq!(parse(&args).files, ["model.3mf"]);
}

#[test]
fn options_that_are_not_settings() {
    let line = parse(&[
        "--slice",
        "0",
        "--rotate",
        "45",
        "--logfile=true",
        "-h",
        "--load-settings",
        "a.json;b.json",
    ]);
    assert_eq!(line.option("slice"), Some(&Value::Int(0)));
    assert_eq!(line.option("rotate"), Some(&Value::Float(45.0)));
    assert_eq!(line.option("logfile"), Some(&"true".into()));
    assert_eq!(line.option("load_settings"), Some(&vec!["a.json".to_owned(), "b.json".to_owned()].into()));
    assert!(line.flag("help") && !line.flag("info"));
    assert!(line.settings.is_empty());
    for option in CliOption::all() {
        assert!(option.default_value().is_none_or(|v| v.is_list() == option.is_list), "{}", option.key);
    }
    assert_eq!(CliOption::from_key("export_3mf").unwrap().default_value(), Some("output.3mf".into()));
}

#[test]
fn mistakes() {
    let invalid = |arg: &str, value: &str| {
        let name = arg.trim_start_matches('-').to_owned();
        assert_eq!(
            CommandLine::parse([format!("{arg}={value}")]),
            Err(CliError::InvalidValue { name, value: value.to_owned() })
        );
    };
    invalid("--nozzle-temperature", "nil");
    invalid("--reduce-crossing-wall", "maybe");
    invalid("--filament-soluble", "true,,1");
    invalid("--filament-soluble", "true,affirmative");
    invalid("--top-shell-layers", "several");
    invalid("--filament-colour", "\"oops");
    invalid("--bed-exclude-area", "0..10;0x0,10x0,10x10,0x10");
    for name in ["no-such-option", "layer_height", "no-spiral-mode", ""] {
        assert_eq!(
            CommandLine::parse([format!("--{name}="), "1".into()]),
            Err(CliError::UnknownOption(name.into()))
        );
    }
    assert_eq!(CommandLine::parse(["--layer-height"]), Err(CliError::MissingValue("layer-height".into())));
}

#[test]
fn settings_go_by_our_names_too() {
    let args = [
        "--layer.height",
        "0.3",
        "--support.type=tree_auto",
        "--z_hop.type",
        "auto,spiral",
        "--support.enabled",
    ];
    let line = CommandLine::parse(args).unwrap();
    let orca =
        ["--layer-height", "0.3", "--support-type=tree(auto)", "--z-hop-types", "Auto Lift,Spiral Lift"];
    let orca = CommandLine::parse(orca.into_iter().chain(["--enable-support"])).unwrap();
    assert_eq!(line, orca);
    assert!(CommandLine::parse(["--support.type=tree(auto)"]).is_err());
    assert!(CommandLine::parse(["--support.typo=tree_auto"]).is_err());
}
