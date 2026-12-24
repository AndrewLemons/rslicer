//! Migration of keys and values written by older versions of Orca and its ancestors.
//!
//! Orca: PrintConfig.cpp::PrintConfigDef::handle_legacy

use std::borrow::Cow;

/// Options that kept their meaning under a new key.
const RENAMED: &[(&str, &str)] = &[
    ("bridge_fan_speed", "overhang_fan_speed"),
    ("chamber_temperatures", "chamber_temperature"),
    ("compatible_printers_condition_cummulative", "compatible_machine_expression_group"),
    ("compatible_prints_condition_cummulative", "compatible_process_expression_group"),
    ("cooling", "slow_down_for_layer_cooling"),
    ("counterbole_hole_bridging", "counterbore_hole_bridging"),
    ("enable_wipe_tower", "enable_prime_tower"),
    ("extruder_clearance_max_radius", "extruder_clearance_radius"),
    ("inherits_cummulative", "inherits_group"),
    ("initial_layer_flow_ratio", "bottom_solid_infill_flow_ratio"),
    ("ironing_direction", "ironing_angle"),
    ("is_ixex", "is_imex"),
    ("ixex_carriage_width_x", "imex_nozzle_clearance_x"),
    ("ixex_carriage_width_y", "imex_nozzle_clearance_y"),
    ("machine_switch_extruder_time", "machine_tool_change_time"),
    ("prime_tower_extra_rib_length", "wipe_tower_extra_rib_length"),
    ("prime_tower_fillet_wall", "wipe_tower_fillet_wall"),
    ("prime_tower_rib_width", "wipe_tower_rib_width"),
    ("sparse_infill_anchor", "infill_anchor"),
    ("sparse_infill_anchor_max", "infill_anchor_max"),
    ("support_material_angle", "support_angle"),
    ("support_material_enforce_layers", "enforce_support_layers"),
    ("support_material_extruder", "support_filament"),
    ("support_material_interface_extruder", "support_interface_filament"),
    ("thumbnail_size", "thumbnails"),
    ("timelapse_no_toolhead", "timelapse_type"),
    ("tool_change_gcode", "change_filament_gcode"),
    ("tpms_adaptive", "adaptive_infill_mode"),
    ("tpms_adaptive_gradient", "adaptive_infill_gradient"),
    ("tpms_interior_density", "adaptive_infill_interior_density"),
    ("wall_infill_order", "wall_sequence"),
    ("wipe_tower_brim_width", "prime_tower_brim_width"),
    ("wipe_tower_extruder", "wipe_tower_filament"),
    ("wipe_tower_width", "prime_tower_width"),
    ("wiping_volume", "prime_volume"),
];

/// Selectors of the filament for a feature. Under the old keys, filament 1 was the default and meant the filament of
/// the object; now that is 0, and 1 means the first filament.
const FILAMENT_SELECTORS: &[(&str, &str)] = &[
    ("bottom_solid_infill_filament", "bottom_surface_filament_id"),
    ("infill_extruder", "sparse_infill_filament_id"),
    ("inner_wall_filament", "inner_wall_filament_id"),
    ("outer_wall_filament", "outer_wall_filament_id"),
    ("perimeter_extruder", "outer_wall_filament_id"),
    ("solid_infill_extruder", "internal_solid_filament_id"),
    ("solid_infill_filament", "internal_solid_filament_id"),
    ("sparse_infill_filament", "sparse_infill_filament_id"),
    ("top_solid_infill_filament", "top_surface_filament_id"),
    ("wall_filament", "outer_wall_filament_id"),
    ("wall_filament_id", "outer_wall_filament_id"),
];

/// Values that are spelled differently now, by current key.
const VALUES: &[(&str, &str, &str)] = &[
    ("bottom_surface_pattern", "zig-zag", "rectilinear"),
    ("curr_bed_type", "SuperTack Plate", "Supertack Plate"),
    ("draft_shield", "limited", "disabled"),
    ("enable_arc_fitting", "0", "disabled"),
    ("enable_arc_fitting", "1", "enabled"),
    ("enable_arc_fitting", "false", "disabled"),
    ("enable_arc_fitting", "true", "enabled"),
    ("enable_power_loss_recovery", "0", "disable"),
    ("enable_power_loss_recovery", "1", "enable"),
    ("enable_power_loss_recovery", "false", "disable"),
    ("enable_power_loss_recovery", "true", "enable"),
    ("ensure_vertical_shell_thickness", "0", "ensure_moderate"),
    ("ensure_vertical_shell_thickness", "1", "ensure_all"),
    ("filament_map_mode", "Auto", "Auto For Flush"),
    ("internal_solid_infill_pattern", "zig-zag", "rectilinear"),
    ("ironing_pattern", "zig-zag", "rectilinear"),
    ("overhang_fan_threshold", "5%", "10%"),
    ("sparse_infill_pattern", "zig-zag", "rectilinear"),
    ("support_base_pattern", "none", "hollow"),
    ("support_ironing_pattern", "zig-zag", "rectilinear"),
    ("support_type", "hybrid(auto)", "tree(auto)"),
    ("support_type", "normal", "normal(manual)"),
    ("support_type", "tree", "tree(manual)"),
    // 0 used to mean "none" and 2 "traditional".
    ("timelapse_type", "2", "0"),
    ("top_surface_pattern", "zig-zag", "rectilinear"),
    ("tree_support_wall_count", "-1", "0"),
    ("wall_direction", "auto", "ccw"),
    ("wall_sequence", "infill/inner wall/outer wall", "inner wall/outer wall"),
    ("wall_sequence", "infill/outer wall/inner wall", "outer wall/inner wall"),
    ("wall_sequence", "inner wall/outer wall/infill", "inner wall/outer wall"),
    ("wall_sequence", "inner-outer-inner wall/infill", "inner-outer-inner wall"),
    ("wall_sequence", "outer wall/inner wall/infill", "outer wall/inner wall"),
];

/// Parts of values that are spelled differently now.
const PARTS: &[(&str, &str, &str)] = &[
    ("default_nozzle_volume_type", "Big Traffic", "High Flow"),
    ("default_nozzle_volume_type", "Normal", "Standard"),
    ("extruder_type", "DirectDrive", "Direct Drive"),
    ("extruder_variant_list", "Big Traffic", "High Flow"),
    ("extruder_variant_list", "Normal", "Standard"),
    ("filament_extruder_variant", "Big Traffic", "High Flow"),
    ("filament_extruder_variant", "Normal", "Standard"),
    ("filament_type", "ASA-Aero", "ASA-AERO"),
    ("nozzle_volume_type", "Big Traffic", "High Flow"),
    ("nozzle_volume_type", "Normal", "Standard"),
    ("print_extruder_variant", "Big Traffic", "High Flow"),
    ("print_extruder_variant", "Normal", "Standard"),
    ("printer_extruder_variant", "Big Traffic", "High Flow"),
    ("printer_extruder_variant", "Normal", "Standard"),
];

/// Settings that were once percentages. Such values are dropped in favour of the default.
const NO_LONGER_PERCENT: &[&str] = &[
    "initial_layer_print_height",
    "initial_layer_speed",
    "internal_solid_infill_speed",
    "outer_wall_speed",
    "support_interface_speed",
    "support_object_xy_distance",
    "top_surface_speed",
];

/// Keys that are known to carry nothing for us: options that were removed, options of resin printers, and those of
/// Orca's Python plugins.
#[rustfmt::skip]
const OBSOLETE: &[&str] = &[
    "acceleration", "adaptive_layer_height", "anisotropic_surfaces", "bed_size", "bed_temperature",
    "bed_temperature_difference", "bed_temperature_initial_layer", "belt_preslice_global",
    "belt_slice_rotation_global", "belt_support_floor_mode", "belt_support_z_offset_mode",
    "can_add_auxiliary_fan", "can_switch_nozzle_type", "duplicate", "duplicate_grid", "extra_flush_volume",
    "filament_load_time", "filament_unload_time", "first_layer_plane", "first_layer_plane_offset",
    "first_layer_plane_thickness", "g0", "gcode_back_transform", "internal_bridge_support_thickness",
    "long_retraction_when_cut", "max_print_speed", "max_volumetric_speed", "overhang_speed_classic",
    "overhang_totally_speed", "preslice_remap_global", "preslice_remap_x", "preslice_remap_y", "preslice_remap_z",
    "print_center", "reduce_wall_solid_infill", "remove_bed_leveling", "remove_extrusion_calibration",
    "remove_freq_sweep", "retraction_distance_when_cut", "rotate", "scale", "silent_mode", "smooth_coefficient",
    "spaghetti_detector", "support_closing_radius", "support_remove_small_overhangs", "support_sharp_tails",
    "support_transition_line_width", "support_transition_speed", "support_with_sheath", "top_area_threshold",
    "tree_support_collision_resolution", "tree_support_with_infill", "wipe_tower_per_color_wipe", "z_hop_type",
    "z_lift_type",
    // Resin printers.
    "absolute_correction", "area_fill", "bottle_cost", "bottle_volume", "bottle_weight",
    "default_sla_material_profile", "default_sla_print_profile", "display_height", "display_mirror_x",
    "display_mirror_y", "display_orientation", "display_pixels_x", "display_pixels_y", "display_width",
    "elefant_foot_min_width", "exposure_time", "faded_layers", "fast_tilt_time", "gamma_correction",
    "hollowing_closing_distance", "hollowing_enable", "hollowing_min_thickness", "hollowing_quality",
    "initial_exposure_time", "initial_layer_height", "material_colour", "material_correction",
    "material_correction_x", "material_correction_y", "material_correction_z", "material_density",
    "material_print_speed", "material_type", "material_vendor", "max_exposure_time", "max_initial_exposure_time",
    "min_exposure_time", "min_initial_exposure_time", "pad_around_object", "pad_around_object_everywhere",
    "pad_brim_size", "pad_enable", "pad_max_merge_distance", "pad_object_connector_penetration",
    "pad_object_connector_stride", "pad_object_connector_width", "pad_object_gap", "pad_wall_height",
    "pad_wall_slope", "pad_wall_thickness", "relative_correction", "relative_correction_x", "relative_correction_y",
    "relative_correction_z", "sla_material_settings_id", "sla_print_settings_id", "slow_tilt_time",
    "support_base_diameter", "support_base_height", "support_base_safety_distance", "support_buildplate_only",
    "support_critical_angle", "support_head_front_diameter", "support_head_penetration", "support_head_width",
    "support_max_bridge_length", "support_max_bridges_on_pillar", "support_max_pillar_link_distance",
    "support_object_elevation", "support_pillar_connection_mode", "support_pillar_diameter",
    "support_pillar_widening_factor", "support_points_density_relative", "support_points_minimal_distance",
    "support_small_pillar_diameter_percent", "supports_enable",
    // Python plugins.
    "filament_plugin_config_overrides", "plugins", "print_plugin_config_overrides",
    "printer_plugin_config_overrides", "slicing_pipeline_plugin",
];

/// What became of a key and value from a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Migrated<'a> {
    /// The current key and value. The key is not necessarily known.
    Current(Cow<'a, str>, Cow<'a, str>),
    /// The setting has no counterpart today.
    Dropped,
}

/// Translates a setting to the current version.
pub fn migrate<'a>(key: &'a str, value: &'a str) -> Migrated<'a> {
    use Migrated::*;

    if OBSOLETE.contains(&key) {
        return Dropped;
    }
    if let Some((_, new)) = FILAMENT_SELECTORS.iter().find(|(old, _)| *old == key) {
        return Current((*new).into(), if value == "1" { "0" } else { value }.into());
    }
    match (key, value) {
        ("prime_tower_rib_wall", "1") => return Current("wipe_tower_wall_type".into(), "rib".into()),
        ("prime_tower_rib_wall", _) => return Dropped,
        ("rotate_solid_infill_direction", _) => {
            return Current(
                "solid_infill_rotate_template".into(),
                if value == "1" { "0,90" } else { value }.into(),
            );
        }
        ("top_one_wall_type", "none") => return Dropped,
        ("top_one_wall_type", _) => return Current("only_one_wall_top".into(), "1".into()),
        // Negative angles used to mean "automatic".
        ("ironing_angle", _) if value.starts_with('-') => return Current(key.into(), "0".into()),
        _ if value.contains('%') && NO_LONGER_PERCENT.contains(&key) => return Dropped,
        _ => {}
    }

    let key: Cow<str> = match RENAMED.iter().find(|(old, _)| *old == key) {
        Some((_, new)) => (*new).into(),
        None => match key.strip_prefix("ixex_") {
            // Name of the IMEX options before their release.
            Some(rest) => format!("imex_{rest}").into(),
            None => key.into(),
        },
    };
    if let Some((.., new)) = VALUES.iter().find(|(k, old, _)| *k == key && old.eq_ignore_ascii_case(value)) {
        return Current(key, (*new).into());
    }
    let mut value = Cow::Borrowed(value);
    for (_, old, new) in PARTS.iter().filter(|(k, ..)| *k == key) {
        if value.contains(old) {
            value = value.replace(old, new).into();
        }
    }
    Current(key, value)
}

/// The current name of an option, or `None` if it is gone.
pub fn migrate_key(key: &str) -> Option<Cow<'_, str>> {
    match migrate(key, "") {
        Migrated::Current(key, _) => Some(key),
        Migrated::Dropped => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OptionId;

    #[test]
    fn targets_exist_and_sources_do_not() {
        for (old, new) in RENAMED.iter().chain(FILAMENT_SELECTORS) {
            assert!(OptionId::from_key(new).is_some(), "{new}");
            assert!(OptionId::from_key(old).is_none(), "{old}");
        }
        for (key, _, new) in VALUES {
            let id = OptionId::from_key(key).unwrap_or_else(|| panic!("{key}"));
            assert!(crate::text::parse_value(id.def(), new).is_some(), "{key} = {new}");
        }
        for key in OBSOLETE.iter().filter(|k| **k != "tree_support_with_infill") {
            assert!(OptionId::from_key(key).is_none(), "{key}");
        }
    }

    #[test]
    fn migrations() {
        let check = |key: &str, value: &str, expected: Option<(&str, &str)>| {
            let expected = expected.map_or(Migrated::Dropped, |(k, v)| Migrated::Current(k.into(), v.into()));
            assert_eq!(migrate(key, value), expected);
        };
        check("wall_filament", "1", Some(("outer_wall_filament_id", "0")));
        check("wall_filament", "2", Some(("outer_wall_filament_id", "2")));
        check(
            "wall_infill_order",
            "infill/outer wall/inner wall",
            Some(("wall_sequence", "outer wall/inner wall")),
        );
        check("outer_wall_speed", "80%", None);
        check("outer_wall_speed", "80", Some(("outer_wall_speed", "80")));
        check("enable_arc_fitting", "True", Some(("enable_arc_fitting", "enabled")));
        check(
            "extruder_variant_list",
            "\"Direct Drive Normal,Direct Drive Big Traffic\"",
            Some(("extruder_variant_list", "\"Direct Drive Standard,Direct Drive High Flow\"")),
        );
        check("ixex_gantry_count", "2", Some(("imex_gantry_count", "2")));
        check("ironing_direction", "-45", Some(("ironing_angle", "-45")));
        check("ironing_angle", "-45", Some(("ironing_angle", "0")));
        check("silent_mode", "1", None);
        check("rotate_solid_infill_direction", "1", Some(("solid_infill_rotate_template", "0,90")));
    }
}
