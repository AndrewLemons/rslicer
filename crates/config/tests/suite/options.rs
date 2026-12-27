//! The option table and the typed configs.

use std::collections::BTreeSet;

use rslicer_config::enums::*;
use rslicer_config::*;

/// Compares keys, types, defaults, limits and enum names with those of OrcaSlicer 2.5.4.
#[test]
fn table_matches_reference() {
    let reference = include_str!("../data/reference_options.tsv");
    let mut names = BTreeSet::new();
    for line in reference.lines().skip(1) {
        let [key, ty, default, min, max, choices] = line.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{line}")
        };
        names.insert(key);
        let id = OptionId::from_orca_name(key).unwrap_or_else(|| panic!("{key} is missing"));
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
                assert_eq!(serde_json::from_str::<Vec<String>>(choices).unwrap(), info.orca_names, "{key}");
                "enum"
            }
        };
        let nullable = if def.nullable { "?" } else { "" };
        assert_eq!(if def.is_list { format!("[{base}{nullable}]") } else { base.to_owned() }, ty, "{key}");

        let default: serde_json::Value = serde_json::from_str(default).unwrap();
        let expected = match &default {
            serde_json::Value::Array(items) => {
                let items: Vec<_> = items.iter().map(|v| v.as_str().unwrap().to_owned()).collect();
                assert_eq!(text::orca_items(id.def(), id.default_value()).unwrap(), items, "{key}");
                continue;
            }
            v => v.as_str().unwrap(),
        };
        match id.default_value() {
            Value::Str(s) => assert_eq!(template::to_orca_names(s), expected, "{key}"),
            v => assert_eq!(text::format_orca(id.def(), v), expected, "{key}"),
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
    assert_eq!(names, OptionId::all().filter_map(OptionId::orca_name).collect());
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
    config.set(keys::SPEED_OUTER_WALL, List::from([120.0, 80.0]));
    config.set(keys::WALL_GENERATOR, WallGenerator::Classic);
    config.set(keys::SPARSE_INFILL_DENSITY, Percent(25.0));

    let (old, new) = (RegionConfig::default(), RegionConfig::from_lookup(&config));
    assert_eq!(new.speed.outer_wall.at(1), 80.0);
    assert_eq!(new.speed.outer_wall.at(7), 120.0);
    let mut diff: Vec<_> = new.diff(&old).iter().map(|id| id.path()).collect();
    diff.sort();
    assert_eq!(diff, ["sparse_infill.density", "speed.outer_wall", "wall.loops"]);

    let object = ObjectConfig::from_lookup(&config);
    assert_eq!(object.wall.generator, WallGenerator::Classic);
    assert_eq!(object.changed_steps(&ObjectConfig::default()), Steps::of(&[Step::Slice]));
}

#[test]
fn unset_slots_take_the_default_unless_unset_means_something() {
    let mut config = DynamicConfig::new();
    config.set_text(keys::SPEED_INNER_WALL.id, "150,nil").unwrap();
    config.set_text(keys::FILAMENT_IRONING_SPEED.id, "nil,30").unwrap();
    assert!(config.value(keys::SPEED_INNER_WALL.id).unwrap().is_nil_at(1));
    let region = RegionConfig::from_lookup(&config);
    assert_eq!(region.speed.inner_wall, List::from([150.0, 60.0]));
    assert_eq!(region.filament.ironing.speed, List::from([None, Some(30.0)]));
    assert!(config.set_text(keys::NOZZLE_DIAMETER.id, "nil").is_err());
}

#[test]
fn fingerprints_follow_the_steps() {
    let base = RegionConfig::default();
    let mut density = base.clone();
    density.sparse_infill.density = Percent(30.0);
    assert_eq!(base.fingerprint(Step::Walls), density.fingerprint(Step::Walls));
    assert_ne!(base.fingerprint(Step::Shells), density.fingerprint(Step::Shells));
    assert_eq!(density.changed_steps(&base), Steps::of(&[Step::Shells]));
    let steps = density.steps_to_run(&base);
    assert!(steps.contains(Step::Infill) && !steps.contains(Step::Support), "{steps:?}");

    density.sparse_infill.density = Percent(100.0);
    assert_ne!(base.fingerprint(Step::Walls), density.fingerprint(Step::Walls));
    assert_eq!(density.changed_steps(&base), Steps::of(&[Step::Walls, Step::Shells]));
    assert!(!density.steps_to_run(&base).contains(Step::Support));

    let run = |change: fn(&mut RegionConfig)| {
        let mut changed = base.clone();
        change(&mut changed);
        changed.steps_to_run(&base)
    };
    assert!(run(|c| c.wall.loops = 5).contains(Step::Support));
    assert!(!run(|c| c.bridge.direction = 30.0).contains(Step::Support));
    assert!(run(|c| c.sparse_infill.density = Percent(0.0)).contains(Step::Support));
    assert_eq!(run(|_| ()), Steps::NONE);

    let mut object = ObjectConfig::default();
    let steps = |o: &ObjectConfig| o.changed_steps(&ObjectConfig::default());
    object.support.enabled = true;
    assert_eq!(steps(&object), Steps::of(&[Step::Support]));
}

// Ported from Orca's tests/libslic3r/test_config.cpp.
#[test]
fn values_convert_only_from_valid_text() {
    let mut config = DynamicConfig::defaults();
    let ids = (keys::SPARSE_INFILL_DENSITY.id, keys::SPIRAL_VASE_ENABLED.id, keys::GCODE_START.id);
    config.set_text(ids.1, "1").unwrap();
    assert_eq!(config.get(keys::SPIRAL_VASE_ENABLED), Some(true));
    assert!(config.set_text(ids.1, "Z").is_err());
    config.set_text(ids.0, "10%").unwrap();
    assert_eq!(config.get(keys::SPARSE_INFILL_DENSITY), Some(Percent(10.0)));
    config.set_text(ids.2, "G28\\nG1 X\\\\").unwrap();
    assert_eq!(&*config.get(keys::GCODE_START).unwrap(), "G28\nG1 X\\");
    assert_eq!(config.text(ids.2).unwrap(), "G28\\nG1 X\\\\");
    config.set_text(keys::LINE_WIDTH_FIRST_LAYER.id, "50%").unwrap();
    assert_eq!(config.get(keys::LINE_WIDTH_FIRST_LAYER), Some(FloatOrPercent::Percent(50.0)));
    config.set_text(keys::LINE_WIDTH_FIRST_LAYER.id, "0.5").unwrap();
    assert_eq!(config.get(keys::LINE_WIDTH_FIRST_LAYER), Some(FloatOrPercent::Value(0.5)));
    assert!(config.set_text(keys::SPARSE_INFILL_PATTERN.id, "spaghetti").is_err());
    let wrong = Value::Enum(EnumValue::new(WallGenerator::Classic));
    assert!(config.set_value(keys::SPARSE_INFILL_PATTERN.id, wrong).is_err());
}

#[test]
fn absolute_values_follow_references() {
    let mut config = DynamicConfig::new();
    config.set(keys::SPEED_OUTER_WALL, List::from([200.0, 100.0]));
    config.set_text(keys::SPEED_SMALL_WALL.id, "50%").unwrap();
    assert_eq!(config.abs_value(keys::SPEED_SMALL_WALL.id, 1), Some(50.0));
    config.set_text(keys::LINE_WIDTH_DEFAULT.id, "0.42").unwrap();
    config.set_text(keys::LINE_WIDTH_OUTER_WALL.id, "0").unwrap();
    assert_eq!(config.abs_value(keys::LINE_WIDTH_OUTER_WALL.id, 0), Some(0.42));
    assert_eq!(config.abs_value(keys::SPEED_BRIDGE.id, 0), None);
}

#[test]
fn layers_and_merging() {
    let mut parent = DynamicConfig::new();
    parent.set(keys::WALL_LOOPS, 2);
    parent.set(keys::LAYER_HEIGHT, 0.2);
    parent.set(keys::SPIRAL_VASE_ENABLED, true);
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

/// Words that keep their capitals wherever they stand: names and abbreviations.
const CAPITALIZED: &[&str] = &[
    "3D",
    "3DPrinterOS",
    "3MF",
    "AMS",
    "Archimedean",
    "BTT",
    "CA",
    "E",
    "EI",
    "E3D",
    "G-code",
    "G-codes",
    "HRC",
    "HTTPS",
    "Hilbert",
    "ID",
    "IDEX",
    "IDs",
    "IP",
    "IQEX",
    "JSON",
    "Klipper",
    "Link",
    "MM",
    "PEI",
    "STL",
    "STLs",
    "SuperTack",
    "TPU",
    "TT",
    "UI",
    "URL",
    "X",
    "X0",
    "XY",
    "Y",
    "Z",
    "Z-hop",
];

#[test]
fn labels_are_in_sentence_case() {
    let mut odd = Vec::new();
    for id in OptionId::all() {
        let def = id.def();
        // Some choices are shown as they are written in files.
        let choices =
            def.choices.iter().filter(|choice| choice.label != choice.value).map(|choice| choice.label);
        for label in [def.label, def.full_label].into_iter().chain(choices) {
            let is_small = label.starts_with(char::is_lowercase) && !label.contains('_');
            // What follows a dash starts anew.
            let words = label.split(" - ").flat_map(|part| {
                let split = part.split(|c: char| !c.is_alphanumeric() && !"-_'".contains(c));
                split.filter(|word| !word.is_empty()).skip(1)
            });
            let is_loud = words.into_iter().any(|word| {
                word.contains(char::is_uppercase) && !word.contains('_') && !CAPITALIZED.contains(&word)
            });
            if is_small || is_loud || label.ends_with('.') {
                odd.push(format!("{}: {label}", id.name()));
            }
        }
    }
    assert!(odd.is_empty(), "{odd:#?}");
}
