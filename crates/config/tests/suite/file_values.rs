//! Values in files of our own: types, structure, and what people are told when they get it wrong.

use rslicer_config::file_value::{EncodeError, Holds, decode, decode_value, encode};
use rslicer_config::*;

fn read(id: OptionId, toml: &str) -> Result<Value, file_value::ValueError> {
    decode_value(id, &toml.parse().unwrap_or_else(|e| panic!("{toml}: {e}")))
}

fn complaint(id: impl Into<OptionId>, toml: &str) -> String {
    read(id.into(), toml).unwrap_err().to_string()
}

/// Writes a value, reads the file, and compares. Returns what was written.
fn round_trip(id: OptionId, value: &Value) -> String {
    let toml = encode(id, value).unwrap_or_else(|e| panic!("{id}: {e}"));
    let document = format!("value = {toml}\n");
    let document: toml_edit::DocumentMut = document.parse().unwrap_or_else(|e| panic!("{id}: {e}"));
    let back = decode(id, &document["value"]).unwrap_or_else(|e| panic!("{id}: {e}"));
    if id.def().form == Form::Plain {
        // As texts, because neither form keeps what arithmetic leaves behind the twelfth digit.
        assert_eq!(text::format_value(&back), text::format_value(value), "{id}: {toml}");
    }
    // Structure in place of text settles after once.
    assert_eq!(encode(id, &back).unwrap().to_string(), toml.to_string(), "{id}");
    toml.to_string()
}

fn with_one_slot(id: OptionId, value: &Value) -> Vec<Value> {
    match (id.def().holds(), value.list_len()) {
        (Holds::One, Some(count)) => (0..count).map(|i| value.select([i])).collect(),
        _ => vec![value.clone()],
    }
}

#[test]
fn defaults_round_trip() {
    let mut checked = 0;
    for id in OptionId::all().filter(|id| id.is_setting()) {
        for value in with_one_slot(id, id.default_value()).iter().filter(|value| !value.has_nil()) {
            let toml = round_trip(id, value);
            if id.def().form != Form::Plain {
                assert!(!toml.starts_with(['"', '\'']) || toml == "\"\"", "{id} has no structure: {toml}");
            }
            checked += 1;
        }
    }
    assert!(checked > 700, "{checked}");
}

/// Every setting with numbers and texts that nobody thought of.
#[test]
fn any_value_round_trips() {
    let mut random = 1_u64;
    let mut next = |below: u64| {
        random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (random >> 33) % below
    };
    let texts = [
        "",
        " ",
        "a\nb",
        "'''",
        "it's '",
        "G28 ; \"home\"\n\tM104 S{a[0]}\r\n",
        "ä\u{7f}\u{0}",
        "\n\n",
        "\\n",
    ];
    for id in OptionId::all().filter(|id| id.is_setting()) {
        let def = id.def();
        let (low, high) = def.limits();
        for _ in 0..40 {
            let mut number = || {
                let v = low + (high - low) * next(1001) as f64 / 1000.0;
                [v, v.trunc(), (v * 100.0).round() / 100.0][next(3) as usize].clamp(low, high)
            };
            let mut item = || -> Value {
                match def.kind {
                    Kind::Bool => Value::Bools(List::One(Some(number() > 0.0))),
                    Kind::Int => Value::Ints(List::One(Some((number() as i32).max(low.ceil() as i32)))),
                    Kind::Float => vec![number()].into(),
                    Kind::Percent => {
                        Value::Percents(List::One(Some(Percent(number().clamp(-1000.0, 1000.0)))))
                    }
                    Kind::FloatOrPercent => {
                        let v = number();
                        let amount = if v.abs() <= 1000.0 {
                            FloatOrPercent::Percent(v)
                        } else {
                            FloatOrPercent::Value(v)
                        };
                        Value::FloatsOrPercents(List::One(Some(amount)))
                    }
                    Kind::Point => vec![DVec2::new(number(), number())].into(),
                    Kind::Points => {
                        let points: Vec<_> = (0..number().abs() as usize % 4)
                            .map(|_| DVec2::new(number(), number()))
                            .collect();
                        Value::PointGroups(List::One(points.into()))
                    }
                    Kind::Enum(info) => {
                        let index = number().abs() as usize % info.orca_names.len();
                        Value::Enums(List::One(EnumValue::from_orca_name(info, info.orca_names[index])))
                    }
                    Kind::String => vec![texts[number().abs() as usize % texts.len()]].into(),
                }
            };
            let several = [item(), item(), item()];
            let list = Value::concat(&several[..]).unwrap();
            let count = next(4) as usize;
            let mut value = list.select(0..count);
            if !def.is_list {
                value = scalar(&several[0]);
            } else if def.holds() == Holds::One {
                value = several[0].clone();
            }
            if def.form == Form::BedType || matches!(def.kind, Kind::String) && is_name(id) {
                continue;
            }
            round_trip(id, &value);
        }
    }
}

/// Names are cleaned when they are read.
fn is_name(id: OptionId) -> bool {
    let toml = if id.def().holds() == Holds::List { "[\"a\\nb\"]" } else { "\"a\\nb\"" };
    read(id, toml).is_ok_and(|v| text::format_value(&v).contains("a b"))
}

fn scalar(list: &Value) -> Value {
    match list {
        Value::Bools(v) => Value::Bool(v[0].unwrap()),
        Value::Ints(v) => Value::Int(v[0].unwrap()),
        Value::Floats(v) => Value::Float(v[0].unwrap()),
        Value::Percents(v) => Value::Percent(v[0].unwrap()),
        Value::FloatsOrPercents(v) => Value::FloatOrPercent(v[0].unwrap()),
        Value::Points(v) => Value::Point(v[0]),
        Value::Strs(v) => Value::Str(v[0].clone()),
        Value::Enums(v) => Value::Enum(v[0].unwrap()),
        _ => unreachable!("groups of points are only in lists"),
    }
}

#[test]
fn values_look_the_way_people_write_them() {
    for (key, text, toml) in [
        ("nozzle_temperature", "220", "220"),
        ("filament_density", "1.26", "1.26"),
        ("filament_max_volumetric_speed", "21", "21"),
        ("sparse_infill_density", "15%", "\"15%\""),
        ("outer_wall_line_width", "0.42", "0.42"),
        ("outer_wall_line_width", "105%", "\"105%\""),
        ("enable_support", "1", "true"),
        ("support_type", "tree(auto)", "\"tree_auto\""),
        ("curr_bed_type", "Textured PEI Plate", "\"textured_pei\""),
        ("printable_area", "0x0,256x0,256x256", "[[0, 0], [256, 0], [256, 256]]"),
        ("best_object_pos", "0.5,0.7", "[0.5, 0.7]"),
        ("extruder_offset", "0x0,25x-0.5", "[[0, 0], [25, -0.5]]"),
        ("extruder_offset", "0x2", "[0, 2]"),
        (
            "extruder_printable_area",
            "0x0,1x0,1x1#0x0,2x0,2x2",
            "[[[0, 0], [1, 0], [1, 1]], [[0, 0], [2, 0], [2, 2]]]",
        ),
        ("extruder_printable_area", "0x0,1x0,1x1", "[[0, 0], [1, 0], [1, 1]]"),
        ("nozzle_diameter", "0.4", "0.4"),
        ("nozzle_diameter", "0.4,0.6", "[0.4, 0.6]"),
        ("filament_type", "PLA", "\"PLA\""),
        ("machine_start_gcode", "G28", "'''\nG28'''"),
        ("machine_start_gcode", "G28 ; \\\"home\\\"\\nM104", "'''\nG28 ; \"home\"\nM104'''"),
        ("machine_start_gcode", "", "\"\""),
        ("default_bed_type", "4", "\"textured_pei\""),
        (
            "thumbnails",
            "48x48/PNG,300x200/QOI",
            "[{ size = [48, 48], format = \"png\" }, { size = [300, 200], format = \"qoi\" }]",
        ),
        (
            "bed_exclude_volumes",
            "0x0,18x0,18x28|5..;0x0,1x0,1x1",
            "[{ outline = [[0, 0], [18, 0], [18, 28]] }, { outline = [[0, 0], [1, 0], [1, 1]], min_z = 5 }]",
        ),
        ("extruder_bed_exclude_volumes", ";0x0,1x0,1x1", "[[], [{ outline = [[0, 0], [1, 0], [1, 1]] }]]"),
        (
            "filament_ramming_parameters",
            "\"120 100 6.6 7|0.05 6.6 0.45 6.8\"",
            "{ line_width = \"120%\", line_spacing = \"100%\", flow = [6.6, 7], curve = [[0.05, 6.6], [0.45, 6.8]] }",
        ),
        (
            "adaptive_pressure_advance_model",
            "\"0.04,3.96,3000\\n0.033,3.96,10000\"",
            "[[0.04, 3.96, 3000], [0.033, 3.96, 10000]]",
        ),
        ("small_area_infill_flow_compensation_model", "\"0,0\";\"\\n0.2,0.4444\"", "[[0, 0], [0.2, 0.4444]]"),
        // Not in the usual format, so it stays what it is.
        ("bed_exclude_volumes", "polygon=0x0,18x0,18x28", "\"polygon=0x0,18x0,18x28\""),
    ] {
        let id = OptionId::from_orca_name(key).unwrap();
        let value = text::parse_orca(id.def(), text).unwrap_or_else(|| panic!("{key}: {text}"));
        assert_eq!(round_trip(id, &value), toml, "{key}");
    }
}

#[test]
fn structure_becomes_the_text_that_the_rest_of_the_program_reads() {
    let id = keys::OUTPUT_THUMBNAILS.id;
    let value = read(id, "[{ size = [48, 48], format = 'png' }, { size = [300, 200] }]").unwrap();
    assert_eq!(value, "48x48/PNG, 300x200".into());
    let parsed = parse_thumbnails(&text::format_value(&value), enums::ThumbnailFormat::Jpg).unwrap();
    assert_eq!(parsed.len(), 2);

    let id = keys::BED_EXCLUDED_VOLUMES.id;
    let Value::Str(volumes) = read(id, "[{ outline = [[0, 0], [9, 0], [9, 9]], max_z = 10 }]").unwrap()
    else {
        panic!()
    };
    let volume = exclusions::parse_volumes(&volumes, 200.0).next().unwrap();
    assert_eq!((volume.z_min, volume.z_max, volume.outline.len()), (0.0, 10.0, 3));
    // Orca's text works, too.
    assert_eq!(read(id, "'0x0,9x0,9x9'").unwrap(), "0x0,9x0,9x9".into());

    let document: toml_edit::DocumentMut = "[[thumbnails]]\nsize = [16, 16]\n".parse().unwrap();
    assert_eq!(decode(keys::OUTPUT_THUMBNAILS.id, &document["thumbnails"]).unwrap(), "16x16".into());
}

#[test]
fn numbers_with_a_fraction_and_without() {
    assert_eq!(read(keys::TEMPERATURE_NOZZLE.id, "220.0").unwrap(), vec![220].into());
    assert_eq!(read(keys::LAYER_HEIGHT.id, "1").unwrap(), Value::Float(1.0));
    // Fan speeds are whole numbers, but people see a percentage.
    assert_eq!(read(keys::FAN_OVERHANG_SPEED.id, "'80%'").unwrap(), vec![80].into());
    assert_eq!(read(keys::FAN_OVERHANG_SPEED.id, "80").unwrap(), vec![80].into());
}

#[test]
fn mistakes_are_explained() {
    for (id, toml, message) in [
        (
            keys::SPARSE_INFILL_DENSITY.id,
            "15",
            "`sparse_infill.density` must be a percentage such as \"50%\", not 15",
        ),
        (keys::SUPPORT_ENABLED.id, "1", "`support.enabled` must be true or false, not 1"),
        (
            keys::TEMPERATURE_NOZZLE.id,
            "[220, 230]",
            "`temperature.nozzle` must be a whole number, not [220, 230]",
        ),
        (keys::TEMPERATURE_NOZZLE.id, "220.5", "`temperature.nozzle` must be a whole number, not 220.5"),
        (keys::LAYER_HEIGHT.id, "nan", "`layer.height` must be a number, not nan"),
        (
            keys::NOZZLE_DIAMETER.id,
            "'0.4'",
            "`nozzle.diameter` must be a number, or a list with one for each tool, not '0.4'",
        ),
        (
            keys::WALL_GENERATOR.id,
            "\"Arachne\"",
            "`wall.generator` must be one of \"classic\", \"arachne\", not \"Arachne\"",
        ),
        (
            keys::BED_PRINTABLE_AREA.id,
            "[[0, 0], [1]]",
            "`bed.printable_area` must be an outline such as [[0, 0], [20, 0], [20, 20]], not [[0, 0], [1]]",
        ),
        (keys::SPEED_TRAVEL.id, "1e9", "`speed.travel` must be from 1 to 5000 mm/s, not 1e9"),
        (keys::MATERIAL_TYPE.id, "{ a = 1 }", "`material.type` must be a text in quotes, not { a = 1 }"),
    ] {
        assert_eq!(complaint(id, toml), message);
    }
    assert!(
        complaint(keys::OUTPUT_THUMBNAILS, "[{ size = [48, 48], fromat = 'png' }]")
            .contains("such as [{ size")
    );
    assert!(complaint(keys::GCODE_START, &format!("[{}]", "1, ".repeat(5000))).len() < 200);
    assert!(complaint(keys::NOZZLE_DIAMETER, &format!("[{}]", "0.4, ".repeat(65))).contains("65 values"));
}

#[test]
fn what_has_no_place_in_a_file() {
    let id = keys::RETRACTION_LENGTH.id;
    assert_eq!(encode(id, &vec![0.8, 1.0].into()).unwrap_err(), EncodeError::Several(id, 2));
    assert_eq!(encode(id, &Value::Float(0.8)).unwrap_err(), EncodeError::WrongType(id));
    let unset = keys::FILAMENT_IRONING_SPEED.id;
    let halves = Value::Floats([None, Some(20.0)].into());
    assert_eq!(encode(unset, &halves).unwrap_err(), EncodeError::Unset(unset));
}

#[test]
fn filaments_leave_a_setting_to_its_owner() {
    let mut count = 0;
    for id in OptionId::all().filter(|id| id.is_setting()) {
        let Some(owner) = id.def().left_to() else {
            if !matches!(id.def().kind, Kind::String) {
                assert!(read(id, "'printer'").is_err(), "{id}");
            }
            continue;
        };
        count += 1;
        // It is no value that the setting could have.
        assert!(!matches!(id.def().kind, Kind::String), "{id}");
        if let Kind::Enum(info) = id.def().kind {
            assert!(!info.names.contains(&owner), "{id}");
        }
        let nil = id.default_value().select([0]).with_nil(|_| true);
        assert_eq!(read(id, &format!("'{owner}'")).unwrap(), nil);
        assert_eq!(round_trip(id, &nil), format!("\"{owner}\""));
    }
    assert!(count > 15, "{count}");
    assert_eq!(keys::FILAMENT_RETRACTION_LENGTH.id.def().left_to(), Some("printer"));
    assert_eq!(keys::FILAMENT_IRONING_SPEED.id.def().left_to(), Some("process"));
    assert_eq!(keys::RETRACTION_LENGTH.id.def().left_to(), None);
    assert_eq!(
        complaint(keys::FILAMENT_RETRACTION_LENGTH, "'process'"),
        "`retraction.length` must be a number, or \"printer\" for the value of the printer, not 'process'"
    );
}

#[test]
fn slots_are_put_together() {
    let parts = [vec![0.8].into(), vec![1.0, 1.2].into()];
    assert_eq!(Value::concat(&parts), Some(vec![0.8, 1.0, 1.2].into()));
    assert_eq!(Value::concat(&[vec![1].into(), vec![1.0].into()]), None);
    assert_eq!(Value::concat(&[Value::Int(1)]), None);
    assert_eq!(Value::concat(&[]), None);
}
