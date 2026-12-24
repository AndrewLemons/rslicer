//! Orca: tests/libslic3r/test_config_variant_expansion.cpp, test_nozzle_volume_type.cpp, test_parameter_utils.cpp

use rslicer_config::enums::{ExtruderType, NozzleVolumeType};
use rslicer_config::variants::{self, Columns, Machine, Slot, Table};
use rslicer_config::{ConfigEnum, ConfigFile, DynamicConfig, Lookup, OptionId, files, keys};

use ExtruderType::{Bowden, DirectDrive};
use NozzleVolumeType::{E3dHighFlow, ExtraHighFlow, HighFlow, Hybrid, Standard, TpuHighFlow};

const STD: &str = "Direct Drive Standard";
const HF: &str = "Direct Drive High Flow";

/// Builds a config from `key = value` pairs without the clean-up that loading a file does.
fn config(entries: &[(&str, &str)]) -> DynamicConfig {
    let mut config = DynamicConfig::new();
    for (key, value) in entries {
        config.set_text(OptionId::from_key(key).unwrap(), value).unwrap();
    }
    config
}

fn quoted(names: &[&str]) -> String {
    names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(";")
}

fn text(config: &DynamicConfig, key: &str) -> String {
    config.text(OptionId::from_key(key).unwrap()).unwrap()
}

/// Two extruders, of which the second holds standard and high flow nozzles.
fn hybrid_printer() -> DynamicConfig {
    config(&[
        ("extruder_nozzle_stats", "Standard#1;Standard#3|High Flow#2"),
        ("extruder_type", "Direct Drive,Direct Drive"),
        ("nozzle_volume_type", "Standard,Hybrid"),
        ("extruder_variant_list", &quoted(&[&format!("{STD},{HF}"), &format!("{STD},{HF}")])),
    ])
}

fn with_process_columns(mut config: DynamicConfig) -> DynamicConfig {
    config.apply(&self::config(&[
        ("print_extruder_id", "1,1,2,2"),
        ("print_extruder_variant", &quoted(&[STD, HF, STD, HF])),
        ("outer_wall_speed", "30,200,50,500"),
    ]));
    config
}

#[test]
fn variant_names() {
    assert_eq!(variants::variant_name(DirectDrive, E3dHighFlow).unwrap(), "Direct Drive E3D High Flow");
    assert_eq!(variants::variant_name(Bowden, ExtraHighFlow).unwrap(), "Bowden Extra High Flow");
    for (name, expected) in [
        ("Direct Drive Standard", Some(Standard)),
        ("Direct Drive TPU High Flow", Some(TpuHighFlow)),
        ("Bowden E3D High Flow", Some(E3dHighFlow)),
        ("Direct Drive  High Flow ", Some(HighFlow)),
        (" Bowden Standard", Some(Standard)),
        ("Unknown Extruder", None),
        ("", None),
        ("High Flow", None),
        ("Direct Drive", None),
    ] {
        assert_eq!(variants::nozzle_type_of(name), expected, "{name}");
    }
    assert_eq!(E3dHighFlow.wire_id(), 5);
    assert_eq!(NozzleVolumeType::from_wire_id(6), Some(ExtraHighFlow));
    assert_eq!(NozzleVolumeType::from_wire_id(4), None);
    assert_eq!(
        text(&config(&[("nozzle_volume_type", "Standard,E3D High Flow")]), "nozzle_volume_type"),
        "Standard,E3D High Flow"
    );
}

#[test]
fn supported_nozzles() {
    let list = |second: &str| {
        Machine::new(&config(&[
            ("extruder_type", "Direct Drive,Direct Drive"),
            ("extruder_variant_list", &quoted(&[&format!("{STD},{HF},Direct Drive E3D High Flow"), second])),
        ]))
    };
    let machine = list(&format!("{STD},{HF}"));
    assert_eq!(machine.supported_nozzles(0), Some(vec![Standard, HighFlow, E3dHighFlow]));
    assert_eq!(machine.supported_nozzles(1), Some(vec![Standard, HighFlow]));
    assert_eq!(machine.supported_nozzles(2), None);
    let machine = list(&format!("{STD},Direct Drive Extra High Flow"));
    assert_eq!(machine.supported_nozzles(1), Some(vec![Standard, ExtraHighFlow]));
}

#[test]
fn different_variants() {
    let machine = |diameters: &str, variants: &[&str]| {
        let mut config = config(&[("nozzle_diameter", diameters)]);
        if !variants.is_empty() {
            config.set_text(keys::EXTRUDER_VARIANT_LIST.id, &quoted(variants)).unwrap();
        }
        let machine = Machine::new(&config);
        (machine.extruder_count(), machine.has_different_variants())
    };
    assert_eq!(machine("0.4,0.4", &[STD, STD]), (2, false));
    assert_eq!(machine("0.4,0.4", &[&format!("{STD},{HF}"), STD]), (2, true));
    assert_eq!(machine("0.4,0.4,0.4,0.4", &[]), (4, false));
}

#[test]
fn slots_of_mixed_extruders() {
    let nozzles = |stats: &str| {
        let mut config =
            config(&[("nozzle_diameter", "0.4,0.4"), ("nozzle_volume_type", "Standard,High Flow")]);
        config.set_text(keys::EXTRUDER_NOZZLE_STATS.id, stats).unwrap();
        Machine::new(&config).slots().iter().map(|s| (s.extruder, s.nozzle)).collect::<Vec<_>>()
    };
    assert_eq!(nozzles("Standard#1"), [(0, Standard), (1, HighFlow)]);
    assert_eq!(nozzles("Standard#1;High Flow#1"), [(0, Standard), (1, HighFlow)]);
    // Sorted by type, whatever the order in the text.
    assert_eq!(nozzles("Standard#3;High Flow#3|Standard#3"), [(0, Standard), (1, Standard), (1, HighFlow)]);
    assert_eq!(nozzles("Standard#3;High Flow#3|junk|Other#1|Standard#x").len(), 3);
}

#[test]
fn finding_slots() {
    let columns = |ids: &[i32], names: &[&str]| Columns {
        ids: ids.iter().copied().collect(),
        names: names.iter().map(|n| (*n).into()).collect(),
    };
    let table = columns(&[1, 1, 2, 2], &[STD, HF, STD, HF]);
    assert_eq!(table.find(Some(2), HF), Some(3));
    assert_eq!(table.find(Some(2), "Bowden Standard"), Some(2));
    assert_eq!(table.exact(Some(2), "Bowden Standard"), None);
    assert_eq!(table.find(Some(3), STD), None);
    // A filament without this variant keeps its own values, not those of the first filament.
    assert_eq!(columns(&[1, 1, 2], &[STD, HF, STD]).find(Some(2), HF), Some(2));
    assert_eq!(table.map_from(&columns(&[1, 2], &[STD, HF])), [Some(0), Some(0), Some(1), Some(1)]);
}

#[test]
fn expansion_to_extruders() {
    let mut config = with_process_columns(hybrid_printer());
    config.apply(&self::config(&[
        ("printer_extruder_id", "1,1,2,2"),
        ("printer_extruder_variant", &quoted(&[STD, HF, STD, HF])),
        ("machine_max_speed_x", "100,50,110,55,120,60,130,65"),
        ("retraction_length", "0.8"),
    ]));
    assert_eq!(variants::expand_to_extruders(&mut config), [0, 2, 3]);
    assert_eq!(text(&config, "outer_wall_speed"), "30,50,500");
    assert_eq!(text(&config, "print_extruder_id"), "1,2,2");
    assert_eq!(config.get(keys::PRINT_EXTRUDER_VARIANT).unwrap()[2].as_ref(), HF);
    assert_eq!(text(&config, "machine_max_speed_x"), "100,50,120,60,130,65");
    assert_eq!(text(&config, "retraction_length"), "0.8,0.8,0.8");

    // An extruder whose nozzles are not listed keeps its slot.
    let mut config = with_process_columns(hybrid_printer());
    config.set_text(keys::EXTRUDER_NOZZLE_STATS.id, "\"\";Standard#3|High Flow#3").unwrap();
    assert_eq!(variants::expand_to_extruders(&mut config), [0, 2, 3]);

    let mut config = with_process_columns(hybrid_printer());
    config.remove(keys::EXTRUDER_NOZZLE_STATS);
    config.set_text(keys::NOZZLE_VOLUME_TYPE.id, "Standard,High Flow").unwrap();
    assert_eq!(variants::expand_to_extruders(&mut config), [0, 3]);
    assert_eq!(text(&config, "outer_wall_speed"), "30,500");
}

#[test]
fn processes_for_one_extruder_are_widened() {
    let mut config = config(&[
        ("extruder_type", "Direct Drive,Direct Drive"),
        ("nozzle_volume_type", "Standard,Standard"),
        ("extruder_variant_list", &quoted(&[STD, STD])),
        ("print_extruder_id", "1"),
        ("print_extruder_variant", &quoted(&[STD])),
        ("outer_wall_speed", "30"),
    ]);
    assert_eq!(variants::expand_to_extruders(&mut config), [0, 1]);
    assert_eq!(text(&config, "print_extruder_id"), "1,2");
    assert_eq!(text(&config, "outer_wall_speed"), "30,30");
    let once = config.clone();
    variants::expand_to_extruders(&mut config);
    assert_eq!(config, once);

    // A single extruder has nothing to expand.
    let mut single = self::config(&[("extruder_variant_list", &quoted(&[STD])), ("outer_wall_speed", "30")]);
    let before = single.clone();
    assert_eq!(variants::expand_to_extruders(&mut single), [0]);
    assert_eq!(single, before);
}

fn with_filaments(mut config: DynamicConfig, map: &str, nozzles: &str) -> DynamicConfig {
    config.apply(&self::config(&[
        ("filament_self_index", "1,1,2,2"),
        ("filament_extruder_variant", &quoted(&[STD, HF, STD, HF])),
        ("filament_max_volumetric_speed", "12,20,13,21"),
        ("filament_multitool_ramming", "0,1,0,1"),
        ("filament_map", map),
        ("filament_volume_map", nozzles),
    ]));
    config
}

#[test]
fn filaments_take_the_variant_of_their_nozzle() {
    let speeds = |config: &DynamicConfig| text(config, "filament_max_volumetric_speed");

    let mut config = with_filaments(hybrid_printer(), "2,2", "0,1");
    assert_eq!(variants::select_filament_variants(&mut config, &[]), [1, 2]);
    assert_eq!(speeds(&config), "12,21");
    assert_eq!(text(&config, "filament_multitool_ramming"), "0,1");
    assert_eq!(text(&config, "filament_self_index"), "1,2");

    // A map of nozzles for another number of filaments is ignored.
    let mut config = with_filaments(hybrid_printer(), "2,2", "0");
    variants::select_filament_variants(&mut config, &[]);
    assert_eq!(speeds(&config), "12,13");

    // Without mixed nozzles the extruder decides alone. Short lists repeat their first value.
    let mut plain = hybrid_printer();
    plain.remove(keys::EXTRUDER_NOZZLE_STATS);
    plain.set_text(keys::NOZZLE_VOLUME_TYPE.id, "Standard,High Flow").unwrap();
    let mut config = with_filaments(plain, "1,2", "1,0");
    config.set_text(keys::FILAMENT_COOLING_BEFORE_TOWER.id, "10").unwrap();
    config.set_text(keys::FILAMENT_RAMMING_VOLUMETRIC_SPEED.id, "-1,-2").unwrap();
    variants::select_filament_variants(&mut config, &[]);
    assert_eq!(speeds(&config), "12,21");
    assert_eq!(text(&config, "filament_cooling_before_tower"), "10,10");
    assert_eq!(text(&config, "filament_ramming_volumetric_speed"), "-1,-1");
}

#[test]
fn filaments_moved_between_nozzles_get_several_slots() {
    let mut config = with_filaments(hybrid_printer(), "1,2", "0,0");
    let slot = |extruder, nozzle| Slot { extruder, extruder_type: DirectDrive, nozzle };
    let uses = [vec![slot(0, Standard), slot(1, HighFlow)], vec![]];
    assert_eq!(variants::select_filament_variants(&mut config, &uses), [0, 2, 1]);
    assert_eq!(text(&config, "filament_max_volumetric_speed"), "12,20,13");
    assert_eq!(text(&config, "filament_self_index"), "1,1,2");
}

#[test]
fn filaments_with_several_variants_on_a_plain_printer() {
    for (nozzle, variant, map, expected) in [
        ("Standard", STD, "1,1", "12,13"),
        // The second filament has no high flow variant and keeps its first.
        ("High Flow", HF, "1,1", "20,13"),
        // A map that is too short must not lose filaments.
        ("Standard", STD, "1", "12,13"),
    ] {
        let mut config = config(&[
            ("extruder_type", "Direct Drive"),
            ("nozzle_volume_type", nozzle),
            ("extruder_variant_list", &quoted(&[variant])),
            ("filament_diameter", "1.75,1.75"),
            ("filament_self_index", "1,1,2"),
            ("filament_extruder_variant", &quoted(&[STD, HF, STD])),
            ("filament_max_volumetric_speed", "12,20,13"),
            ("filament_map", map),
        ]);
        assert!(!Machine::new(&config).has_different_variants());
        assert!(variants::has_multi_variant_filament(&config));
        variants::select_filament_variants(&mut config, &[]);
        assert_eq!(text(&config, "filament_max_volumetric_speed"), expected);
        assert_eq!(text(&config, "filament_self_index"), "1,2");
    }
}

#[test]
fn a_filament_preset_is_reduced_to_one_variant() {
    let mut printer = hybrid_printer();
    printer.set_text(keys::EXTRUDER_TYPE.id, "Direct Drive,Bowden").unwrap();
    let preset = config(&[
        ("filament_extruder_variant", &quoted(&[STD, HF, "Bowden Standard", "Bowden High Flow"])),
        ("fan_max_speed", "15,60,20,80"),
    ]);
    let speed = |extruder, nozzle| {
        let mut preset = preset.clone();
        variants::select_variant(&mut preset, &Machine::new(&printer), extruder, nozzle);
        text(&preset, "fan_max_speed")
    };
    assert_eq!(speed(1, Standard), "20");
    assert_eq!(speed(1, HighFlow), "80");
    // The first extruder has standard nozzles only.
    assert_eq!(speed(0, HighFlow), "15");
}

#[test]
fn unset_filament_overrides_come_from_the_extruder() {
    let config = config(&[
        ("retraction_length", "10,20,30"),
        ("filament_retraction_length", "nil,42"),
        ("retraction_speed", "1,2,3"),
        ("filament_retraction_speed", "nil"),
        ("long_retractions_when_cut", "0,0,0"),
        ("filament_long_retractions_when_cut", "1,1"),
    ]);
    let resolved = variants::resolve_filament_overrides(&config, &[2, 0]);
    assert_eq!(text(&resolved, "retraction_length"), "30,42");
    assert_eq!(text(&resolved, "long_retractions_when_cut"), "0,0");
    let resolved = variants::resolve_filament_overrides(&config, &[5, 0]);
    assert_eq!(text(&resolved, "retraction_length"), "10,42");
}

#[test]
fn object_overrides_follow_the_preset_table() {
    let id = keys::OUTER_WALL_SPEED.id;
    let value = |text: &str| config(&[("outer_wall_speed", text)]).value(id).unwrap().clone();
    let apply = |over: &str| variants::apply_override(id, &value("30,50,500"), &value(over), &[0, 2, 3]);
    assert_eq!(apply("42"), value("42,42,42"));
    assert_eq!(apply("1,2,3,4"), value("1,3,4"));
}

#[test]
fn stretching_a_printer() {
    let mut printer = DynamicConfig::defaults();
    let speeds = |printer: &DynamicConfig| text(printer, "machine_max_speed_x");
    printer.set_text(keys::MACHINE_MAX_SPEED_X.id, "500,200").unwrap();
    variants::set_extruder_count(&mut printer, 3);
    assert_eq!(printer.get(keys::PRINTER_EXTRUDER_VARIANT).unwrap().len(), 3);
    assert_eq!(printer.get(keys::NOZZLE_DIAMETER).unwrap().len(), 3);
    assert_eq!(speeds(&printer), "500,200,500,500,500,500");

    printer.set_text(keys::MACHINE_MAX_SPEED_X.id, "500,200,400,150,300,100").unwrap();
    variants::set_extruder_count(&mut printer, 2);
    assert_eq!(speeds(&printer), "500,200,400,150");

    let both = format!("{STD},{HF}");
    printer.set_text(keys::EXTRUDER_VARIANT_LIST.id, &quoted(&[&both, &both])).unwrap();
    variants::set_extruder_count(&mut printer, 2);
    assert_eq!(speeds(&printer), "500,200,400,150,500,500,500,500");
    assert_eq!(text(&printer, "printer_extruder_id"), "1,1,2,2");
}

#[test]
fn new_tools_copy_the_first() {
    let both = format!("{STD},{HF}");
    let printer = config(&[("extruder_variant_list", &quoted(&[&both, &both, &both]))]);
    let mut process = with_process_columns(config(&[("inner_wall_speed", "50")]));
    assert!(variants::add_process_slots(&mut process, &printer));
    assert_eq!(text(&process, "print_extruder_id"), "1,1,2,2,3,3");
    assert_eq!(text(&process, "outer_wall_speed"), "30,200,50,500,30,200");
    assert_eq!(text(&process, "inner_wall_speed"), "50");
    assert!(!variants::add_process_slots(&mut process, &printer));

    let mut single = config(&[("print_extruder_id", "1"), ("print_extruder_variant", &quoted(&[STD]))]);
    assert!(!variants::add_process_slots(&mut single, &printer));
}

#[test]
fn children_override_slot_by_slot() {
    let mut parent = with_process_columns(config(&[("wall_loops", "2")]));
    let child = config(&[
        ("print_extruder_id", "1,2"),
        ("print_extruder_variant", &quoted(&[STD, HF])),
        ("outer_wall_speed", "31,501"),
        ("wall_loops", "3"),
        ("retraction_length", "1"),
    ]);
    variants::apply_child(&mut parent, &child, Table::Process);
    // Variants the child does not know take its value for the same extruder.
    assert_eq!(text(&parent, "outer_wall_speed"), "31,31,501,501");
    assert_eq!(text(&parent, "print_extruder_id"), "1,1,2,2");
    assert_eq!(text(&parent, "wall_loops"), "3");
    assert!(!parent.contains(keys::RETRACTION_LENGTH));
}

#[test]
fn saved_configs_follow_their_base() {
    let mut saved = config(&[
        ("print_extruder_id", "1,2"),
        ("print_extruder_variant", &quoted(&[STD, STD])),
        ("outer_wall_speed", "31,51"),
        ("inner_wall_speed", "7,8"),
    ]);
    let mut base = with_process_columns(DynamicConfig::new());
    base.set_text(keys::INNER_WALL_SPEED.id, "1,2,3,4").unwrap();
    let ids: Vec<_> = saved.ids().collect();
    let changed = |id| id == keys::OUTER_WALL_SPEED.id;
    variants::refresh_from_base(&mut saved, &base, ids, changed, Table::Process);
    assert_eq!(text(&saved, "outer_wall_speed"), "31,31,51,51");
    assert_eq!(text(&saved, "inner_wall_speed"), "1,2,3,4");
    assert_eq!(text(&saved, "print_extruder_id"), "1,1,2,2");
}

#[test]
fn inherited_slots_are_stored_unset() {
    let id = keys::MACHINE_MAX_SPEED_X.id;
    let value = |text: &str| config(&[("machine_max_speed_x", text)]).value(id).unwrap().clone();
    let stored = variants::unset_inherited(id, &value("500,200,400,150"), &value("500,200,400,100"));
    assert_eq!(rslicer_config::text::format_value(&stored), "nil,nil,400,150");
}

#[test]
fn overrides_move_to_another_printer() {
    let moved = |from: &[&str], to: &[&str], process: &str| {
        let list = |names: &[&str]| names.iter().map(|n| (*n).into()).collect::<Vec<_>>();
        let mut over = config(&[("outer_wall_speed", "42")]);
        let process = config(&[("outer_wall_speed", process)]);
        variants::move_overrides(&mut over, &list(from), &list(to), &process);
        text(&over, "outer_wall_speed")
    };
    assert_eq!(moved(&[STD], &[STD, HF, STD, HF], "200"), "42,nil,42,nil");
    assert_eq!(moved(&[STD], &[STD, HF, STD, HF], "200,500,210,510"), "42,500,42,510");
    assert_eq!(moved(&[STD, STD], &[STD, HF], "200,500"), "42,500");
    assert_eq!(moved(&[STD], &[], "200"), "42");
}

#[test]
fn drying_options_are_joined() {
    let limits = "filament_dev_ams_drying_ams_limitations";
    let heat = "filament_dev_ams_drying_temperature";
    let two = config(&[(limits, "1;0"), (heat, "45,45,55,55")]);
    let one = config(&[(limits, "1"), (heat, "65,65,75,75")]);
    let mut full = config(&[(limits, "0;0;0"), ("filament_dev_chamber_drying_time", "12,8,12")]);

    variants::collect_drying_options(&mut full, &[&two, &one, &two], |_| false);
    assert_eq!(text(&full, limits), "1;0;1;1;0");
    assert_eq!(text(&full, heat), "45,45,55,55,65,65,75,75,45,45,55,55");
    assert_eq!(text(&full, "filament_dev_chamber_drying_time"), "12,8,12");

    let none = DynamicConfig::new();
    variants::collect_drying_options(&mut full, &[&two, &none], |_| false);
    assert_eq!(text(&full, limits), "1;0;");

    variants::collect_drying_options(&mut full, &[&one, &two], |id| id.key() == heat);
    let mut counts = full.get(keys::FILAMENT_DEV_VALUE_COUNT).unwrap().to_vec();
    counts.sort();
    assert_eq!(
        counts.iter().map(|c| &**c).collect::<Vec<_>>(),
        [format!("{limits}:1,2"), format!("{heat}:4,1")]
    );
}

#[test]
fn mixed_filament_settings_are_resized() {
    let mut config = config(&[
        ("filament_is_mixed", "0,0,1"),
        ("filament_mixed_components", "\"\";\"\";\"1,2\""),
        ("filament_mixed_gradient", "0"),
    ]);
    variants::resize_mixed_filaments(&mut config, 3, 3);
    assert_eq!(text(&config, "filament_is_mixed"), "0,0,1");
    assert_eq!(text(&config, "filament_mixed_gradient"), "0,0,0");
    variants::resize_mixed_filaments(&mut config, 2, 4);
    assert_eq!(text(&config, "filament_is_mixed"), "0,0,0,0");
    assert_eq!(config.get(keys::FILAMENT_MIXED_COMPONENTS).unwrap()[2].as_ref(), "");
}

#[test]
fn filament_tables_are_completed() {
    let complete = |ids: &str, names: &[&str], count| {
        let mut config =
            config(&[("filament_self_index", ids), ("filament_extruder_variant", &quoted(names))]);
        variants::complete_filament_table(&mut config, count);
        config.get(keys::FILAMENT_EXTRUDER_VARIANT).unwrap().to_vec()
    };
    assert_eq!(complete("1,2", &[STD], 2).len(), 2);
    assert_eq!(complete("1", &[HF], 3).len(), 1);
    assert_eq!(complete("1,1", &[HF], 2).len(), 1);
    assert_eq!(complete("1,1,2,2", &[STD, HF, STD, HF], 2).len(), 4);
}

#[test]
fn single_values_in_files_reach_every_filament_variant() {
    let (config, _) = files::from_ini("filament_self_index = 1,1,2\npressure_advance = 0.021");
    assert_eq!(text(&config, "pressure_advance"), "0.021,0.021,0.021");
    let (file, _) = ConfigFile::from_json(
        r#"{"filament_self_index": ["1", "1", "2"], "pressure_advance": ["0.021", "0.03"]}"#,
    )
    .unwrap();
    assert_eq!(text(&file.config, "pressure_advance"), "0.021,0.021,0.03");
}

#[test]
fn hybrid_is_not_a_variant() {
    assert_eq!(variants::variant_name(DirectDrive, Hybrid), None);
    assert_eq!(Hybrid.name(), "Hybrid");
}
