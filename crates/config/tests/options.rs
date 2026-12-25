//! The option table and the typed configs.

use rslicer_config::enums::*;
use rslicer_config::*;

/// Compares keys, types, defaults, limits and enum names with those of OrcaSlicer 2.5.4.
#[test]
fn table_matches_reference() {
    let reference = include_str!("data/reference_options.tsv");
    let mut keys = Vec::new();
    for line in reference.lines().skip(1) {
        let [key, ty, default, min, max, names] = line.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{line}")
        };
        keys.push(key);
        let id = OptionId::from_key(key).unwrap_or_else(|| panic!("{key} is missing"));
        let def = id.def();

        let base = match def.kind {
            Kind::Bool => "bool",
            Kind::Int => "int",
            Kind::Float => "float",
            Kind::Percent => "percent",
            Kind::FloatOrPercent => "float_or_percent",
            Kind::Point => "point",
            Kind::Points => "points",
            Kind::String => "string",
            Kind::Enum(info) => {
                assert_eq!(serde_json::from_str::<Vec<String>>(names).unwrap(), info.names, "{key}");
                "enum"
            }
        };
        let nullable = if def.nullable { "?" } else { "" };
        assert_eq!(if def.is_list { format!("[{base}{nullable}]") } else { base.to_owned() }, ty, "{key}");

        let default: serde_json::Value = serde_json::from_str(default).unwrap();
        let expected = match &default {
            serde_json::Value::Array(items) => {
                let items: Vec<_> = items.iter().map(|v| v.as_str().unwrap().to_owned()).collect();
                assert_eq!(text::list_items(id.default_value()).unwrap(), items, "{key}");
                continue;
            }
            v => v.as_str().unwrap(),
        };
        match id.default_value() {
            Value::Str(s) => assert_eq!(&**s, expected, "{key}"),
            v => assert_eq!(text::format_value(v), expected, "{key}"),
        }
        // Limits that presets of printers break, and that only the command line of the reference checks.
        let (min, max) = match key {
            "retraction_distances_when_cut" | "filament_retraction_distances_when_cut" => ("0", "50"),
            "extruder_printable_height" => (min, "214700"),
            _ => (min, max),
        };
        assert_eq!(def.min, min.parse().ok(), "{key}");
        assert_eq!(def.max, max.parse().ok(), "{key}");
    }
    assert_eq!(keys, OptionId::all().map(OptionId::key).collect::<Vec<_>>());
}

#[test]
fn typed_defaults_match_the_table() {
    fn check(config: DynamicConfig, scope: Scope) -> usize {
        for (id, value) in config.iter() {
            assert_eq!(id.def().scope, scope, "{id}");
            assert_eq!(value, id.default_value(), "{id}");
        }
        config.len()
    }
    let typed = check(RegionConfig::default().to_dynamic(), Scope::Region)
        + check(ObjectConfig::default().to_dynamic(), Scope::Object)
        + check(PrintConfig::default().to_dynamic(), Scope::Print);
    assert_eq!(typed, OptionId::all().filter(|id| id.def().scope != Scope::None).count());
}

#[test]
fn applying_and_diffing() {
    let mut config = DynamicConfig::new();
    config.set(keys::WALL_LOOPS, 5);
    config.set(keys::OUTER_WALL_SPEED, List::from([120.0, 80.0]));
    config.set(keys::WALL_GENERATOR, WallGenerator::Classic);
    config.set(keys::SPARSE_INFILL_DENSITY, Percent(25.0));

    let (old, new) = (RegionConfig::default(), RegionConfig::from_lookup(&config));
    assert_eq!(new.speed.outer_wall_speed.at(1), 80.0);
    assert_eq!(new.speed.outer_wall_speed.at(7), 120.0);
    let mut diff: Vec<_> = new.diff(&old).iter().map(|id| id.key()).collect();
    diff.sort();
    assert_eq!(diff, ["outer_wall_speed", "sparse_infill_density", "wall_loops"]);

    let object = ObjectConfig::from_lookup(&config);
    assert_eq!(object.beads.wall_generator, WallGenerator::Classic);
    assert_eq!(object.changed_steps(&ObjectConfig::default()), Steps::of(&[Step::Slice]));
}

#[test]
fn unset_slots_take_the_default_unless_unset_means_something() {
    let mut config = DynamicConfig::new();
    config.set_text(keys::INNER_WALL_SPEED.id, "150,nil").unwrap();
    config.set_text(keys::FILAMENT_IRONING_SPEED.id, "nil,30").unwrap();
    assert!(config.value(keys::INNER_WALL_SPEED.id).unwrap().is_nil_at(1));
    let region = RegionConfig::from_lookup(&config);
    assert_eq!(region.speed.inner_wall_speed, List::from([150.0, 60.0]));
    assert_eq!(region.ironing.filament_ironing_speed, List::from([None, Some(30.0)]));
    assert!(config.set_text(keys::NOZZLE_DIAMETER.id, "nil").is_err());
}

#[test]
fn fingerprints_follow_the_steps() {
    let base = RegionConfig::default();
    let mut density = base.clone();
    density.infill.sparse_infill_density = Percent(30.0);
    assert_eq!(base.fingerprint(Step::Walls), density.fingerprint(Step::Walls));
    assert_ne!(base.fingerprint(Step::Shells), density.fingerprint(Step::Shells));
    assert_eq!(density.changed_steps(&base), Steps::of(&[Step::Shells]));
    let steps = density.steps_to_run(&base);
    assert!(steps.contains(Step::Infill) && !steps.contains(Step::Support), "{steps:?}");

    density.infill.sparse_infill_density = Percent(100.0);
    assert_ne!(base.fingerprint(Step::Walls), density.fingerprint(Step::Walls));
    assert_eq!(density.changed_steps(&base), Steps::of(&[Step::Walls, Step::Shells]));
    assert!(!density.steps_to_run(&base).contains(Step::Support));

    let run = |change: fn(&mut RegionConfig)| {
        let mut changed = base.clone();
        change(&mut changed);
        changed.steps_to_run(&base)
    };
    assert!(run(|c| c.walls.wall_loops = 5).contains(Step::Support));
    assert!(!run(|c| c.shells.bridge_angle = 30.0).contains(Step::Support));
    assert!(run(|c| c.infill.sparse_infill_density = Percent(0.0)).contains(Step::Support));
    assert_eq!(run(|_| ()), Steps::NONE);

    let mut object = ObjectConfig::default();
    let steps = |o: &ObjectConfig| o.changed_steps(&ObjectConfig::default());
    object.support.enable_support = true;
    assert_eq!(steps(&object), Steps::of(&[Step::Support]));
}

// Ported from Orca's tests/libslic3r/test_config.cpp.
#[test]
fn values_convert_only_from_valid_text() {
    let mut config = DynamicConfig::defaults();
    let ids = (keys::SPARSE_INFILL_DENSITY.id, keys::SPIRAL_MODE.id, keys::MACHINE_START_GCODE.id);
    config.set_text(ids.1, "1").unwrap();
    assert_eq!(config.get(keys::SPIRAL_MODE), Some(true));
    assert!(config.set_text(ids.1, "Z").is_err());
    config.set_text(ids.0, "10%").unwrap();
    assert_eq!(config.get(keys::SPARSE_INFILL_DENSITY), Some(Percent(10.0)));
    config.set_text(ids.2, "G28\\nG1 X\\\\").unwrap();
    assert_eq!(&*config.get(keys::MACHINE_START_GCODE).unwrap(), "G28\nG1 X\\");
    assert_eq!(config.text(ids.2).unwrap(), "G28\\nG1 X\\\\");
    config.set_text(keys::INITIAL_LAYER_LINE_WIDTH.id, "50%").unwrap();
    assert_eq!(config.get(keys::INITIAL_LAYER_LINE_WIDTH), Some(FloatOrPercent::Percent(50.0)));
    config.set_text(keys::INITIAL_LAYER_LINE_WIDTH.id, "0.5").unwrap();
    assert_eq!(config.get(keys::INITIAL_LAYER_LINE_WIDTH), Some(FloatOrPercent::Value(0.5)));
    assert!(config.set_text(keys::SPARSE_INFILL_PATTERN.id, "spaghetti").is_err());
    let wrong = Value::Enum(EnumValue::new(WallGenerator::Classic));
    assert!(config.set_value(keys::SPARSE_INFILL_PATTERN.id, wrong).is_err());
}

#[test]
fn absolute_values_follow_references() {
    let mut config = DynamicConfig::new();
    config.set(keys::OUTER_WALL_SPEED, List::from([200.0, 100.0]));
    config.set_text(keys::SMALL_PERIMETER_SPEED.id, "50%").unwrap();
    assert_eq!(config.abs_value(keys::SMALL_PERIMETER_SPEED.id, 1), Some(50.0));
    config.set_text(keys::LINE_WIDTH.id, "0.42").unwrap();
    config.set_text(keys::OUTER_WALL_LINE_WIDTH.id, "0").unwrap();
    assert_eq!(config.abs_value(keys::OUTER_WALL_LINE_WIDTH.id, 0), Some(0.42));
    assert_eq!(config.abs_value(keys::BRIDGE_SPEED.id, 0), None);
}

#[test]
fn layers_and_merging() {
    let mut parent = DynamicConfig::new();
    parent.set(keys::WALL_LOOPS, 2);
    parent.set(keys::LAYER_HEIGHT, 0.2);
    parent.set(keys::SPIRAL_MODE, true);
    let mut child = DynamicConfig::new();
    child.set(keys::WALL_LOOPS, 3);
    child.set(keys::BRIM_WIDTH, 4.0);

    let layers = Layers(&[&child, &parent, &Defaults]);
    assert_eq!(layers.get(keys::WALL_LOOPS), Some(3));
    assert_eq!(layers.get(keys::LAYER_HEIGHT), Some(0.2));
    assert_eq!(layers.get(keys::TOP_SHELL_LAYERS), Some(keys::TOP_SHELL_LAYERS.default_value()));

    let mut merged = parent.clone();
    merged.apply(&child);
    assert_eq!(merged.len(), 4);
    assert!(merged.iter().all(|(id, v)| layers.value(id) == Some(v)));
    assert_eq!(merged.diff(&parent), [keys::WALL_LOOPS.id]);
    assert_eq!(
        parent.iter().chain(child.iter()).map(|(id, v)| (id, v.clone())).collect::<DynamicConfig>(),
        merged
    );
}
