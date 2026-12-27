//! Settings in combination: validation, normalization, exclusions, mixed filaments.
//!
//! Orca: tests/libslic3r/test_config.cpp, test_exclusion_volumes.cpp, test_filament_mixer.cpp, test_parameter_utils.cpp

use glam::DVec2;
use rslicer_config::enums::{BedExcludeVolumeMode, FilamentAssignment, PrintSequence};
use rslicer_config::exclusions::{self, ExcludedVolume, Exclusion, Exclusions};
use rslicer_config::mixed::{self, Gradient, GradientCurve, MixProblem, MixedFilaments};
use rslicer_config::normalize::{normalize, settle_prime_tower};
use rslicer_config::queries::{self, LayerSequence};
use rslicer_config::validate::{Reason, correct_misprints, validate};
use rslicer_config::{DynamicConfig, Lookup, OptionId, PrintConfig, Settings, keys};

fn set(config: &mut DynamicConfig, entries: &[(&str, &str)]) {
    for (key, value) in entries {
        config.set_orca_text(OptionId::from_orca_name(key).unwrap(), value).unwrap();
    }
}

fn config(entries: &[(&str, &str)]) -> DynamicConfig {
    let mut config = DynamicConfig::new();
    set(&mut config, entries);
    config
}

#[track_caller]
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}

mod validation {
    use super::*;

    fn errors(entries: &[(&str, &str)]) -> Vec<(&'static str, Reason)> {
        let mut config = DynamicConfig::defaults();
        set(&mut config, entries);
        validate(&config, true).into_iter().map(|e| (e.id.orca_name().unwrap(), e.reason)).collect()
    }

    #[test]
    fn defaults_are_valid() {
        assert_eq!(errors(&[]), []);
        assert_eq!(validate(&DynamicConfig::new(), true), []);
        assert_eq!(errors(&[("outer_wall_line_width", "250%")]), []);
    }

    #[test]
    fn single_options() {
        for (key, value) in [
            ("outer_wall_line_width", "-10"),
            ("outer_wall_line_width", "3"),
            ("bridge_line_width", "0.5"),
            ("wall_loops", "-10"),
            ("layer_height", "0"),
            ("nozzle_diameter", "0.001"),
            ("filament_diameter", "0.5"),
            ("filament_flow_ratio", "0"),
            ("top_surface_pattern", "gyroid"),
            ("skirt_height", "-1"),
        ] {
            let found = errors(&[(key, value)]);
            assert_eq!(found.iter().map(|e| e.0).collect::<Vec<_>>(), [key], "{value}: {found:?}");
        }
        let found = errors(&[("wall_loops", "5000")]);
        assert_eq!(found[0].1.to_string(), "5000 not in range [0, 1000]");
    }

    #[test]
    fn percentages_of_bridges_are_of_their_nozzle() {
        let wide = |width: &str| {
            let found = errors(&[("nozzle_diameter", "0.4,0.6"), ("bridge_line_width", width)]);
            found.iter().map(|e| e.0).collect::<Vec<_>>()
        };
        assert_eq!(wide("100%"), [""; 0]);
        assert_eq!(wide("0.4"), [""; 0]);
        assert_eq!(wide("101%"), ["bridge_line_width"]);
        assert_eq!(wide("0.5"), ["bridge_line_width"]);
    }

    /// Only the very numbers that presets of manufacturers have by mistake get another meaning.
    #[test]
    fn known_misprints_are_corrected() {
        for (key, written, meant) in [
            ("complete_print_exhaust_fan_speed", "255,80", "100,80"),
            ("during_print_exhaust_fan_speed", "255", "100"),
            ("fan_max_speed", "90,1000", "90,100"),
            ("filament_shrinkage_compensation_z", "0.22%", "99.78%"),
        ] {
            assert_eq!(errors(&[(key, written)]), [], "{key}");
            let mut settings = config(&[(key, written), ("wall_loops", "3")]);
            let id = OptionId::from_orca_name(key).unwrap();
            assert_eq!(correct_misprints(&mut settings), [(id, written.to_owned(), meant.to_owned())]);
            assert_eq!(settings.text(id).as_deref(), Some(meant));
            assert_eq!(correct_misprints(&mut settings), []);
        }
        for (key, value) in [
            ("complete_print_exhaust_fan_speed", "254"),
            ("fan_max_speed", "255"),
            ("fan_max_speed", "1001"),
            ("fan_min_speed", "1000"),
            ("filament_shrinkage_compensation_z", "0.21%"),
            ("filament_shrink", "0.22%"),
        ] {
            assert_eq!(errors(&[(key, value)]).iter().map(|e| e.0).collect::<Vec<_>>(), [key], "{value}");
            assert_eq!(correct_misprints(&mut config(&[(key, value)])), []);
        }
    }

    #[test]
    fn combinations() {
        let key = |entries: &[_]| errors(entries).iter().map(|e| e.0).collect::<Vec<_>>();
        assert_eq!(
            key(&[
                ("spiral_mode", "1"),
                ("wall_loops", "2"),
                ("sparse_infill_density", "0%"),
                ("top_shell_layers", "0")
            ]),
            ["wall_loops"]
        );
        let firmware = ("use_firmware_retraction", "1");
        assert_eq!(key(&[firmware, ("gcode_flavor", "klipper"), ("wipe", "0")]), [""; 0]);
        assert_eq!(key(&[firmware, ("gcode_flavor", "klipper"), ("wipe", "0,1")]), [""; 0]);
        assert_eq!(key(&[firmware, ("gcode_flavor", "mach3"), ("wipe", "0")]), ["gcode_flavor", firmware.0]);

        assert_eq!(key(&[("bed_exclude_volumes", "not a polygon")]), ["bed_exclude_volumes"]);
        let volume = "0..25;0x0,8x0,8x8,0x8";
        let relative = [
            ("nozzle_diameter", "0.4,0.4"),
            ("bed_exclude_volume_mode", "toolhead_offset"),
            ("bed_exclude_volumes", volume),
        ];
        assert_eq!(key(&relative), ["extruder_offset"]);
        let mut own = config(&[("nozzle_diameter", "0.4,0.4"), ("bed_exclude_volume_mode", "per_extruder")]);
        own.set(keys::EXTRUDER_EXCLUDED_VOLUMES, [volume.into()].into());
        assert_eq!(validate(&own, false), []);
        own.set(keys::EXTRUDER_EXCLUDED_VOLUMES, [volume.into(), "nonsense".into()].into());
        assert_eq!(validate(&own, false)[0].reason, Reason::ExcludedVolumes);
    }
}

mod normalization {
    use super::*;

    #[test]
    fn filament_of_an_object() {
        let mut c =
            config(&[("extruder", "3"), ("outer_wall_filament_id", "2"), ("inner_wall_filament_id", "0")]);
        normalize(&mut c);
        assert_eq!(c.get(keys::FILAMENT_FOR_OUTER_WALL), Some(2));
        assert_eq!(c.get(keys::FILAMENT_FOR_INNER_WALL), Some(3));
        assert_eq!(c.get(keys::FILAMENT_FOR_TOP_SURFACE), Some(3));
        assert!(!c.contains(keys::FILAMENT_FOR_OBJECT) && !c.contains(keys::FILAMENT_FOR_SUPPORT));

        let mut c = config(&[("extruder", "0")]);
        normalize(&mut c);
        assert!(c.is_empty());
    }

    #[test]
    fn spiral_vase() {
        let mut c =
            config(&[("spiral_mode", "1"), ("retract_when_changing_layer", "1,1"), ("resolution", "0")]);
        normalize(&mut c);
        assert_eq!(c.text(keys::RETRACTION_ON_LAYER_CHANGE).unwrap(), "0,0");
        assert_eq!(c.text(keys::FILAMENT_RETRACTION_ON_LAYER_CHANGE).unwrap(), "0");
        assert_eq!(c.get(keys::WALL_LOOPS), Some(1));
        assert_eq!(c.text(keys::SPARSE_INFILL_DENSITY).unwrap(), "0%");
        assert_eq!(c.get(keys::SLICING_RESOLUTION), Some(0.001));
    }

    #[test]
    fn prime_tower() {
        let run = |extra: &[(&str, &str)], objects, filaments| {
            let mut c = config(&[("enable_prime_tower", "1")]);
            set(&mut c, extra);
            let changed: Vec<_> = settle_prime_tower(&mut c, objects, filaments)
                .iter()
                .map(|id| id.orca_name().unwrap())
                .collect();
            (c.get(keys::PRIME_TOWER_ENABLED).unwrap(), changed)
        };
        let tower = (true, vec!["independent_support_layer_height"]);
        let none = (false, vec!["enable_prime_tower"]);
        assert_eq!(run(&[], 1, 2), tower);
        assert_eq!(run(&[], 1, 1), none);
        assert_eq!(run(&[("timelapse_type", "1")], 1, 1), tower);
        assert_eq!(run(&[("filament_is_mixed", "0,0,1")], 1, 1), tower);
        assert_eq!(run(&[("print_sequence", "by object")], 1, 2), tower);
        assert_eq!(run(&[("print_sequence", "by object")], 2, 2), none);
        assert_eq!(run(&[], 1, 0), (true, vec![]));
    }
}

mod queries_ {
    use super::*;

    #[test]
    fn object_distance() {
        let distance = |sequence, radius| {
            let mut c = config(&[("extruder_clearance_radius", radius)]);
            c.set(keys::SEQUENCE_MODE, sequence);
            queries::min_object_distance(&c)
        };
        close(distance(PrintSequence::ByObject, "12"), 12.0);
        close(distance(PrintSequence::ByObject, "4"), 6.0);
        close(distance(PrintSequence::ByLayer, "12"), 6.0);
        close(queries::min_object_distance(&config(&[("extruder_clearance_radius", "12")])), 0.0);
        close(queries::min_object_distance(&config(&[("print_sequence", "by object")])), 0.0);
    }

    #[test]
    fn skirt() {
        let reach = |entries: &[_]| queries::skirt_reach(&config(entries));
        let skirt = [("skirt_height", "1"), ("skirt_loops", "2"), ("skirt_distance", "3")];
        close(reach(&[]), 0.0);
        close(reach(&skirt), 3.8);
        close(reach(&[&skirt[..], &[("nozzle_diameter", "0.4,0.6"), ("line_width", "150%")]].concat()), 4.8);
        close(reach(&[("skirt_loops", "0"), ("draft_shield", "enabled"), ("skirt_distance", "3")]), 3.4);
    }

    #[test]
    fn filament_types() {
        let name = |entries: &[_], id| queries::filament_type(&config(entries), 0, id);
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(name(&[], None), pair("", ""));
        assert_eq!(
            name(&[("filament_type", "PETG"), ("filament_is_support", "")], None),
            pair("PETG", "PETG")
        );
        let support = |ty| [("filament_type", ty), ("filament_is_support", "1")];
        assert_eq!(name(&support("PLA"), None), pair("PLA-S", "Sup.PLA"));
        assert_eq!(name(&support("PETG"), None), pair("PETG", "PETG"));
        assert_eq!(name(&support("PETG"), Some("GFS00")), pair("PLA-S", "Sup.PLA"));
        assert_eq!(name(&support("PETG"), Some("GFS01")), pair("PA-S", "Sup.PA"));
    }

    #[test]
    fn flushing() {
        let zeros = [0.0, 0.0, 100.0, 0.0];
        assert!(!queries::has_change_without_flush(&zeros, &[1.0], &[0]));
        assert!(queries::has_change_without_flush(&zeros, &[1.0], &[0, 1]));
        assert!(!queries::has_change_without_flush(&zeros, &[1.0], &[0, 5]));
        let full = [0.0, 80.0, 100.0, 0.0];
        assert!(!queries::has_change_without_flush(&full, &[1.0], &[0, 1]));
        assert!(queries::has_change_without_flush(&full, &[0.0], &[0, 1]));

        let mut matrix = vec![0.0, 1.0, 2.0, 0.0, 0.0, 3.0, 4.0, 0.0];
        assert_eq!(queries::flush_volumes(&matrix, 1, 2), [0.0, 3.0, 4.0, 0.0]);
        queries::set_flush_volumes(&mut matrix, &full, 0, 2);
        assert_eq!(matrix, [0.0, 80.0, 100.0, 0.0, 0.0, 3.0, 4.0, 0.0]);
        assert_eq!(queries::flush_volumes(&matrix, 2, 2), [0.0; 0]);
    }

    #[test]
    fn layer_sequences() {
        let read = |count: i32, list: &[i32]| {
            let mut c = DynamicConfig::new();
            c.set(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER_COUNT, count);
            c.set(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER, list.iter().copied().collect());
            let sequences = queries::layer_sequences(&c);
            if !sequences.is_empty() {
                let mut again = DynamicConfig::new();
                queries::set_layer_sequences(&mut again, &sequences);
                assert_eq!(again, c);
            }
            sequences
        };
        let sequence = |first_layer, last_layer, filaments: [i32; 2]| LayerSequence {
            first_layer,
            last_layer,
            filaments: filaments.into(),
        };
        assert_eq!(read(2, &[1, 5, 2, 1, 6, 9, 1, 2]), [sequence(1, 5, [2, 1]), sequence(6, 9, [1, 2])]);
        for (count, list) in [
            (0, &[0][..]),
            (1, &[0]),
            (1, &[1, 5]),
            (2, &[1, 5, 6, 9]),
            (2, &[1, 5, 2, 1, 6]),
            (-1, &[1, 5, 2]),
            (1, &[]),
        ] {
            assert_eq!(read(count, list), []);
        }
    }
}

mod exclusion {
    use super::*;

    fn square(x: f64, y: f64, size: f64) -> Vec<DVec2> {
        [(0.0, 0.0), (size, 0.0), (size, size), (0.0, size)].map(|(dx, dy)| DVec2::new(x + dx, y + dy)).into()
    }

    fn two_extruders(entries: &[(&str, &str)]) -> DynamicConfig {
        let mut c = DynamicConfig::defaults();
        set(
            &mut c,
            &[
                ("nozzle_diameter", "0.4,0.6"),
                ("extruder_offset", "0x0,20x5"),
                ("printable_height", "200"),
                ("bed_exclude_volumes", "10..30;0x0,10x0,10x10,0x10"),
            ],
        );
        set(&mut c, entries);
        c
    }

    /// The exclusions from both kinds of config, which have to agree.
    fn by_extruder(config: &DynamicConfig) -> Vec<Vec<ExcludedVolume>> {
        let volumes = Exclusions::of(config).by_extruder();
        assert_eq!(Exclusions::from(&PrintConfig::from_lookup(config)).by_extruder(), volumes);
        volumes
    }

    #[test]
    fn syntax() {
        for (text, valid) in [
            ("", true),
            ("0x0,10x0,10x10,0x10", true),
            ("0..10;0x0,10x0,10x10,0x10", true),
            ("0.5..10.5;0x0,10x0,10x10,0x10", true),
            ("..10;0x0,10x0,10x10,0x10", true),
            ("10..;0x0,10x0,10x10,0x10", true),
            ("Points = 0x0,10x0,10x10", false),
            ("Points=0x0,10x0,10x10; 1..2", true),
            ("0x0,10x0,10x10,0x10|20x20,30x20,30x30,20x30", true),
            ("20..10;0x0,10x0,10x10,0x10", false),
            ("10..10;0x0,10x0,10x10,0x10", false),
            ("300..400;0x0,10x0,10x10,0x10", false),
            ("zero..10;0x0,10x0,10x10,0x10", false),
            ("0..10;0x0,10x0", false),
            ("0..10;0.1x0.1,0.2x0.2,0.3x0.3", false),
            ("0..10;", false),
            ("0x0,10x0,10xnan", false),
            ("|", false),
        ] {
            assert_eq!(exclusions::are_valid_volumes(text, 200.0), valid, "{text}");
        }
        let long = "0,0;1,0;1,1|".repeat(5000);
        assert!(!exclusions::are_valid_volumes(&long, 200.0));
        assert_eq!(exclusions::parse_volumes(&long, 200.0).count(), 0);
        assert!(exclusions::is_volume_syntax("0..10;0x0,10x0,10x10"));
        assert!(!exclusions::is_volume_syntax("0x0,10x0,10x10,0x10"));

        let text = "-20..25;0x0,10x0,10x10|75..150;20x0,30x0,30x10|..;40x0,50x10,50x0";
        let volumes: Vec<_> = exclusions::parse_volumes(text, 100.0).collect();
        let heights: Vec<_> = volumes.iter().map(|v| (v.z_min, v.z_max)).collect();
        assert_eq!(heights, [(0.0, 25.0), (75.0, 100.0), (0.0, 100.0)]);
        assert_eq!(volumes.iter().map(ExcludedVolume::touches_bed).collect::<Vec<_>>(), [true, false, true]);
        // Turned counter-clockwise.
        assert_eq!(volumes[2].outline[0], DVec2::new(50.0, 0.0));
    }

    #[test]
    fn modes() {
        let area = ("bed_exclude_area", "70x70,80x70,80x80,70x80");
        let shared = two_extruders(&[area]);
        let volumes = by_extruder(&shared);
        assert_eq!(volumes[0], volumes[1]);
        assert_eq!((volumes[0][0].kind, volumes[0][1].kind), (Exclusion::Material, Exclusion::Collision));
        assert_eq!(Exclusions::of(&shared).all().len(), 2);

        let relative = two_extruders(&[area, ("bed_exclude_volume_mode", "toolhead_offset")]);
        let volumes = by_extruder(&relative);
        assert_eq!(volumes[0][0], volumes[1][0]);
        assert_eq!(volumes[0][1].outline, square(0.0, 0.0, 10.0));
        assert_eq!(volumes[1][1].outline, square(20.0, 5.0, 10.0));
        assert_eq!(Exclusions::of(&relative).all().len(), 3);

        let other = [("bed_exclude_volume_mode", "toolhead_offset"), ("master_extruder_id", "2")];
        let volumes = by_extruder(&two_extruders(&other));
        assert_eq!(volumes[0][0].outline, square(-20.0, -5.0, 10.0));

        let mut own = two_extruders(&[area, ("bed_exclude_volume_mode", "per_extruder")]);
        assert_eq!(Exclusions::of(&own).mode(), BedExcludeVolumeMode::Shared);
        let texts = ["0..25;0x0,8x0,8x8,0x8|40..60;20x20,30x20,30x30,20x30".into(), "".into()];
        own.set(keys::EXTRUDER_EXCLUDED_VOLUMES, texts.into());
        assert_eq!(by_extruder(&own).iter().map(Vec::len).collect::<Vec<_>>(), [3, 1]);
        assert_eq!(Exclusions::of(&own).all().len(), 3);
    }

    #[test]
    fn the_place_to_probe_for_clumps_stays_free() {
        let area = ("wrapping_exclude_area", "70x70,80x70,80x80,70x80");
        assert_eq!(by_extruder(&two_extruders(&[area]))[0].len(), 1);
        let volumes = by_extruder(&two_extruders(&[area, ("enable_wrapping_detection", "1")]));
        assert_eq!((volumes[0].len(), volumes[0][0].kind), (2, Exclusion::Material));
        assert_eq!(volumes[0][0].outline, square(70.0, 70.0, 10.0));
    }

    #[test]
    fn belt_tilts_the_bed_area_only() {
        for (axis, angle, scale) in [
            ("x", "60", (1.0, 0.5)),
            ("x", "-60", (1.0, 0.5)),
            ("y", "60", (0.5, 1.0)),
            ("z", "60", (1.0, 1.0)),
        ] {
            let volumes = by_extruder(&two_extruders(&[
                ("belt_printer", "1"),
                ("belt_slice_rotation", axis),
                ("belt_slice_rotation_angle", angle),
                ("bed_exclude_area", "100x100,150x100,150x150,100x150"),
            ]));
            let corner = volumes[0][0].outline[2];
            assert!(corner.abs_diff_eq(DVec2::new(150.0 * scale.0, 150.0 * scale.1), 1e-9), "{corner}");
            assert_eq!(volumes[0][1].outline, square(0.0, 0.0, 10.0));
        }
    }

    #[test]
    fn adding_volumes() {
        let new = "40x40,50x40,50x50,40x50";
        let mut shared = two_extruders(&[]);
        exclusions::add_volumes(&mut shared, new);
        let expected = format!("10..30;0x0,10x0,10x10,0x10|{new}");
        assert_eq!(shared.get(keys::BED_EXCLUDED_VOLUMES).as_deref(), Some(&*expected));

        let mut own = two_extruders(&[("bed_exclude_volume_mode", "per_extruder")]);
        own.set(keys::EXTRUDER_EXCLUDED_VOLUMES, ["".into(), "60x60,70x60,70x70".into()].into());
        exclusions::add_volumes(&mut own, new);
        let texts = own.get(keys::EXTRUDER_EXCLUDED_VOLUMES).unwrap();
        assert_eq!((&*texts[0], &*texts[1]), (new, &*format!("60x60,70x60,70x70|{new}")));
    }

    #[test]
    fn extruders_of_filaments() {
        use FilamentAssignment::{AutoForMatch, Manual};
        let extruder = exclusions::extruder_for_filament;
        assert_eq!(extruder(0, &[2, 1], Manual, false, true, 2), Some(1));
        assert_eq!(extruder(1, &[2, 1], Manual, false, true, 2), Some(0));
        assert_eq!(extruder(1, &[1, 1], AutoForMatch, false, false, 2), Some(1));
        assert_eq!(extruder(0, &[1], AutoForMatch, true, false, 2), None);
        assert_eq!(extruder(0, &[2], AutoForMatch, true, true, 2), Some(1));
        assert_eq!(extruder(3, &[], Manual, false, true, 2), None);
    }
}

mod mixing {
    use super::*;

    fn slots(is_mixed: &str, components: &[&str]) -> DynamicConfig {
        let mut c = config(&[("filament_is_mixed", is_mixed)]);
        c.set(keys::MIXED_FILAMENT_COMPONENTS, components.iter().map(|s| (*s).into()).collect());
        c
    }

    fn mixed(is_mixed: &str, components: &[&str]) -> MixedFilaments {
        MixedFilaments::of(&slots(is_mixed, components))
    }

    #[test]
    fn expansion() {
        let m = mixed("0,0,0,0,1", &["", "", "", "", " 2, 4 ,x"]);
        assert!(m.any() && m.is_mixed(4) && !m.is_mixed(0) && !m.is_mixed(9));
        assert_eq!(m.expand([4]), [1, 3]);
        assert_eq!(m.expand([4, 0, 1, 2]), [0, 1, 2, 3]);
        assert_eq!(m.shares(4), [0.5, 0.5]);
        assert_eq!(MixedFilaments::default().expand([3, 0]), [0, 3]);
    }

    #[test]
    fn broken_slots() {
        assert_eq!(mixed("0,0,1", &["", "", "1,2"]).broken(2), [0; 0]);
        assert_eq!(mixed("0,0,1", &["", "", "1,9"]).broken(2), [2]);
        assert_eq!(mixed("0,0,1", &["", "", "1,2"]).with_different_types(&["PLA", "PLA"]), [0; 0]);
        assert_eq!(mixed("0,0,1", &["", "", "1,2"]).with_different_types(&["PLA", "PLA-S"]), [2]);

        for (deleted, expected) in [(1, "1,2"), (0, "0,2")] {
            let mut c = slots("0,0,0,1", &["", "", "", "1,3"]);
            mixed::forget_filament(&mut c, deleted);
            assert_eq!(&*c.get(keys::MIXED_FILAMENT_COMPONENTS).unwrap()[3], expected);
        }
    }

    #[test]
    fn finding_a_blend() {
        assert_eq!(mixed::format_shares(&[1, 2]), "0.3333,0.6667");
        let mut c = slots("0,0,1,1", &["", "", "1,2", "1,2"]);
        let half: std::sync::Arc<str> = "0.5000,0.5000".into();
        c.set(keys::MIXED_FILAMENT_SUBLAYER_RATIOS, ["".into(), "".into(), half.clone(), half].into());
        assert_eq!(MixedFilaments::of(&c).find(&[1, 2], &[1, 1]), Some(2));
        set(&mut c, &[("filament_mixed_gradient", "0,0,1,0")]);
        let m = MixedFilaments::of(&c);
        assert_eq!(m.find(&[1, 2], &[50, 50]), Some(3));
        assert_eq!(m.find(&[1, 2], &[1, 2]), None);
        assert_eq!(m.find(&[2, 1], &[1, 1]), None);
        assert_eq!(m.gradient(3), None);
        assert_eq!(m.gradient(2), Some(Gradient::Linear { from: 0.1, to: 0.9 }));
    }

    #[test]
    fn curves() {
        let curve = GradientCurve::parse("1,0.85|0,0.15|0.5,0.5|oops").unwrap();
        assert_eq!(curve.to_string(), "0.0000,0.1500|0.5000,0.5000|1.0000,0.8500");
        for (t, y) in [(-1.0, 0.15), (0.0, 0.15), (0.5, 0.5), (1.0, 0.85), (2.0, 0.85)] {
            close(curve.at(t), y);
        }
        let samples: Vec<_> = (0..=20).map(|i| curve.at(i as f64 / 20.0)).collect();
        assert!(samples.is_sorted());
        assert_eq!(GradientCurve::parse("0.5,0.7"), None);
        let text = "0.0000,0.1000,,2.0000|1.0000,0.9000,0.0000,";
        assert_eq!(GradientCurve::parse(text).unwrap().to_string(), text);
        assert_eq!(GradientCurve::parse("0,0.2,nan,|1,0.8,,NaN").unwrap().anchors()[0].slope_out, None);
    }

    #[test]
    fn validation() {
        let problems = |config: &DynamicConfig| -> Vec<_> {
            let errors = MixedFilaments::of(config).validate();
            errors.into_iter().map(|e| (e.id.orca_name().unwrap(), e.reason)).collect()
        };
        assert_eq!(problems(&slots("0,0", &["", "1,2"])), [("filament_is_mixed", Reason::NoMixedFilament)]);

        let check = |components: &str, shares: &str| {
            let mut c = slots("0,0,1,1", &["", "", components, "1,2"]);
            c.set(
                keys::MIXED_FILAMENT_SUBLAYER_RATIOS,
                ["".into(), "".into(), shares.into(), "".into()].into(),
            );
            let mut found = problems(&c);
            assert!(found.len() <= 1, "{found:?}");
            found.pop().map(|(_, reason)| match reason {
                Reason::MixedSlot { slot: 3, problem } => problem,
                other => panic!("{other:?}"),
            })
        };
        assert_eq!(check("1,2", ""), None);
        assert_eq!(check("1,2", "0.7,0.3"), None);
        assert_eq!(check("", ""), Some(MixProblem::NoComponents));
        assert_eq!(check("1", ""), Some(MixProblem::TooFewComponents(1)));
        assert_eq!(check("1,1", ""), Some(MixProblem::DuplicateComponent(1)));
        assert_eq!(check("1,0", ""), Some(MixProblem::BadComponent("0".into())));
        assert_eq!(check("1,4", ""), Some(MixProblem::ComponentOutOfRange { component: 4, max: 2 }));
        assert_eq!(check("1,2", "1"), Some(MixProblem::ShareCount { expected: 2, found: 1 }));
        assert_eq!(check("1,2", "1,-1"), Some(MixProblem::BadShare("-1".into())));

        let short = problems(&slots("0,0,1", &["", "", "1,2"]));
        let missing = Reason::SlotCount { found: 0, expected: 3 };
        assert_eq!(short, [("filament_mixed_sublayer_ratios", missing)]);
    }
}
