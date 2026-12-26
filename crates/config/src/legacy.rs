//! Migration of keys and values written by older versions of Orca and its ancestors.
//!
//! Orca: PrintConfig.cpp::PrintConfigDef::handle_legacy

use std::borrow::Cow;

use crate::keys;
use crate::option::OptionId;

/// Options that kept their meaning under a new key.
const RENAMED: &[(&str, OptionId)] = &[
    ("bridge_fan_speed", keys::FAN_OVERHANG_SPEED.id),
    ("chamber_temperatures", keys::TEMPERATURE_CHAMBER.id),
    ("compatible_printers_condition_cummulative", keys::BOOKKEEPING_COMPATIBLE_PRINTERS_EXPRESSIONS.id),
    ("compatible_prints_condition_cummulative", keys::BOOKKEEPING_COMPATIBLE_PROCESSES_EXPRESSIONS.id),
    ("cooling", keys::COOLING_SLOW_DOWN.id),
    ("counterbole_hole_bridging", keys::BRIDGE_COUNTERBORE_HOLES.id),
    ("enable_wipe_tower", keys::PRIME_TOWER_ENABLED.id),
    ("extruder_clearance_max_radius", keys::CLEARANCE_RADIUS.id),
    ("inherits_cummulative", keys::BOOKKEEPING_INHERITS_ALL.id),
    ("initial_layer_flow_ratio", keys::FLOW_RATIO_BOTTOM_SURFACE.id),
    ("ironing_direction", keys::IRONING_DIRECTION.id),
    ("is_ixex", keys::INDEPENDENT_EXTRUDERS_ENABLED.id),
    ("ixex_carriage_width_x", keys::INDEPENDENT_EXTRUDERS_NOZZLE_CLEARANCE_X.id),
    ("ixex_carriage_width_y", keys::INDEPENDENT_EXTRUDERS_NOZZLE_CLEARANCE_Y.id),
    ("machine_switch_extruder_time", keys::TIME_ESTIMATE_TOOL_CHANGE.id),
    ("prime_tower_extra_rib_length", keys::PRIME_TOWER_EXTRA_RIB_LENGTH.id),
    ("prime_tower_fillet_wall", keys::PRIME_TOWER_FILLET_WALL.id),
    ("prime_tower_rib_width", keys::PRIME_TOWER_RIB_WIDTH.id),
    ("sparse_infill_anchor", keys::SPARSE_INFILL_ANCHOR_LENGTH.id),
    ("sparse_infill_anchor_max", keys::SPARSE_INFILL_MAX_ANCHOR_LENGTH.id),
    ("support_material_angle", keys::SUPPORT_DIRECTION.id),
    ("support_material_enforce_layers", keys::SUPPORT_ENFORCED_LAYERS.id),
    ("support_material_extruder", keys::FILAMENT_FOR_SUPPORT.id),
    ("support_material_interface_extruder", keys::FILAMENT_FOR_SUPPORT_INTERFACE.id),
    ("thumbnail_size", keys::OUTPUT_THUMBNAILS.id),
    ("timelapse_no_toolhead", keys::TIMELAPSE_TYPE.id),
    ("tool_change_gcode", keys::GCODE_FILAMENT_CHANGE.id),
    ("tpms_adaptive", keys::SPARSE_INFILL_ADAPTIVE_MODE.id),
    ("tpms_adaptive_gradient", keys::SPARSE_INFILL_ADAPTIVE_GRADIENT.id),
    ("tpms_interior_density", keys::SPARSE_INFILL_ADAPTIVE_INTERIOR_DENSITY.id),
    ("wall_infill_order", keys::WALL_ORDER.id),
    ("wipe_tower_brim_width", keys::PRIME_TOWER_BRIM_WIDTH.id),
    ("wipe_tower_extruder", keys::FILAMENT_FOR_PRIME_TOWER.id),
    ("wipe_tower_width", keys::PRIME_TOWER_WIDTH.id),
    ("wiping_volume", keys::PRIME_VOLUME_DEFAULT.id),
];

/// Selectors of the filament for a feature. Under the old keys, filament 1 was the default and meant the filament of
/// the object; now that is 0, and 1 means the first filament.
const FILAMENT_SELECTORS: &[(&str, OptionId)] = &[
    ("bottom_solid_infill_filament", keys::FILAMENT_FOR_BOTTOM_SURFACE.id),
    ("infill_extruder", keys::FILAMENT_FOR_SPARSE_INFILL.id),
    ("inner_wall_filament", keys::FILAMENT_FOR_INNER_WALL.id),
    ("outer_wall_filament", keys::FILAMENT_FOR_OUTER_WALL.id),
    ("perimeter_extruder", keys::FILAMENT_FOR_OUTER_WALL.id),
    ("solid_infill_extruder", keys::FILAMENT_FOR_INTERNAL_SOLID_INFILL.id),
    ("solid_infill_filament", keys::FILAMENT_FOR_INTERNAL_SOLID_INFILL.id),
    ("sparse_infill_filament", keys::FILAMENT_FOR_SPARSE_INFILL.id),
    ("top_solid_infill_filament", keys::FILAMENT_FOR_TOP_SURFACE.id),
    ("wall_filament", keys::FILAMENT_FOR_OUTER_WALL.id),
    ("wall_filament_id", keys::FILAMENT_FOR_OUTER_WALL.id),
];

/// Values that are spelled differently now, by current key.
const VALUES: &[(OptionId, &str, &str)] = &[
    (keys::BOTTOM_SURFACE_PATTERN.id, "zig-zag", "rectilinear"),
    (keys::BED_TYPE.id, "SuperTack Plate", "Supertack Plate"),
    (keys::SKIRT_DRAFT_SHIELD.id, "limited", "disabled"),
    (keys::OUTPUT_ARC_FITTING.id, "0", "disabled"),
    (keys::OUTPUT_ARC_FITTING.id, "1", "enabled"),
    (keys::OUTPUT_ARC_FITTING.id, "false", "disabled"),
    (keys::OUTPUT_ARC_FITTING.id, "true", "enabled"),
    (keys::OUTPUT_POWER_LOSS_RECOVERY.id, "0", "disable"),
    (keys::OUTPUT_POWER_LOSS_RECOVERY.id, "1", "enable"),
    (keys::OUTPUT_POWER_LOSS_RECOVERY.id, "false", "disable"),
    (keys::OUTPUT_POWER_LOSS_RECOVERY.id, "true", "enable"),
    (keys::SHELL_VERTICAL_THICKNESS.id, "0", "ensure_moderate"),
    (keys::SHELL_VERTICAL_THICKNESS.id, "1", "ensure_all"),
    (keys::PROJECT_FILAMENT_ASSIGNMENT.id, "Auto", "Auto For Flush"),
    (keys::SOLID_INFILL_PATTERN.id, "zig-zag", "rectilinear"),
    (keys::IRONING_PATTERN.id, "zig-zag", "rectilinear"),
    (keys::FAN_OVERHANG_THRESHOLD.id, "5%", "10%"),
    (keys::SPARSE_INFILL_PATTERN.id, "zig-zag", "rectilinear"),
    (keys::SUPPORT_PATTERN.id, "none", "hollow"),
    (keys::SUPPORT_IRONING_PATTERN.id, "zig-zag", "rectilinear"),
    (keys::SUPPORT_TYPE.id, "hybrid(auto)", "tree(auto)"),
    (keys::SUPPORT_TYPE.id, "normal", "normal(manual)"),
    (keys::SUPPORT_TYPE.id, "tree", "tree(manual)"),
    // 0 used to mean "none" and 2 "traditional".
    (keys::TIMELAPSE_TYPE.id, "2", "0"),
    (keys::TOP_SURFACE_PATTERN.id, "zig-zag", "rectilinear"),
    (keys::SUPPORT_WALL_COUNT.id, "-1", "0"),
    (keys::WALL_DIRECTION.id, "auto", "ccw"),
    (keys::WALL_ORDER.id, "infill/inner wall/outer wall", "inner wall/outer wall"),
    (keys::WALL_ORDER.id, "infill/outer wall/inner wall", "outer wall/inner wall"),
    (keys::WALL_ORDER.id, "inner wall/outer wall/infill", "inner wall/outer wall"),
    (keys::WALL_ORDER.id, "inner-outer-inner wall/infill", "inner-outer-inner wall"),
    (keys::WALL_ORDER.id, "outer wall/inner wall/infill", "outer wall/inner wall"),
];

/// Parts of values that are spelled differently now.
const PARTS: &[(OptionId, &str, &str)] = &[
    (keys::BOOKKEEPING_DEFAULT_NOZZLE_FLOWS.id, "Big Traffic", "High Flow"),
    (keys::BOOKKEEPING_DEFAULT_NOZZLE_FLOWS.id, "Normal", "Standard"),
    (keys::EXTRUDER_TYPE.id, "DirectDrive", "Direct Drive"),
    (keys::BOOKKEEPING_EXTRUDER_VARIANTS.id, "Big Traffic", "High Flow"),
    (keys::BOOKKEEPING_EXTRUDER_VARIANTS.id, "Normal", "Standard"),
    (keys::BOOKKEEPING_FILAMENT_VARIANTS.id, "Big Traffic", "High Flow"),
    (keys::BOOKKEEPING_FILAMENT_VARIANTS.id, "Normal", "Standard"),
    (keys::MATERIAL_TYPE.id, "ASA-Aero", "ASA-AERO"),
    (keys::NOZZLE_FLOW.id, "Big Traffic", "High Flow"),
    (keys::NOZZLE_FLOW.id, "Normal", "Standard"),
    (keys::BOOKKEEPING_PROCESS_VARIANTS.id, "Big Traffic", "High Flow"),
    (keys::BOOKKEEPING_PROCESS_VARIANTS.id, "Normal", "Standard"),
    (keys::BOOKKEEPING_PRINTER_VARIANTS.id, "Big Traffic", "High Flow"),
    (keys::BOOKKEEPING_PRINTER_VARIANTS.id, "Normal", "Standard"),
];

/// Settings that were once percentages. Such values are dropped in favour of the default.
const NO_LONGER_PERCENT: &[OptionId] = &[
    keys::LAYER_FIRST_LAYER_HEIGHT.id,
    keys::SPEED_FIRST_LAYER.id,
    keys::SPEED_INTERNAL_SOLID_INFILL.id,
    keys::SPEED_OUTER_WALL.id,
    keys::SPEED_SUPPORT_INTERFACE.id,
    keys::SUPPORT_XY_DISTANCE.id,
    keys::SPEED_TOP_SURFACE.id,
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
    /// The option of today, and its value in Orca's current spelling.
    Current(OptionId, Cow<'a, str>),
    /// The setting has no counterpart today.
    Dropped,
    /// Nothing that this version has ever heard of.
    Unknown,
}

/// Translates a setting to the current version.
pub fn migrate<'a>(key: &str, value: &'a str) -> Migrated<'a> {
    use Migrated::*;

    if OBSOLETE.contains(&key) {
        return Dropped;
    }
    if let Some((_, id)) = FILAMENT_SELECTORS.iter().find(|(old, _)| *old == key) {
        return Current(*id, if value == "1" { "0" } else { value }.into());
    }
    match (key, value) {
        ("prime_tower_rib_wall", "1") => return Current(keys::PRIME_TOWER_WALL_TYPE.id, "rib".into()),
        ("prime_tower_rib_wall", _) => return Dropped,
        ("rotate_solid_infill_direction", _) => {
            let value = if value == "1" { "0,90" } else { value };
            return Current(keys::SOLID_INFILL_ROTATION_TEMPLATE.id, value.into());
        }
        ("top_one_wall_type", "none") => return Dropped,
        ("top_one_wall_type", _) => return Current(keys::WALL_SINGLE_ON_TOP.id, "1".into()),
        _ => {}
    }

    let id = match RENAMED.iter().find(|(old, _)| *old == key) {
        Some((_, id)) => Some(*id),
        None => match key.strip_prefix("ixex_") {
            // Name of the IMEX options before their release.
            Some(rest) => OptionId::from_orca_name(&format!("imex_{rest}")),
            None => OptionId::from_orca_name(key),
        },
    };
    let Some(id) = id else { return Unknown };
    // Negative angles used to mean "automatic".
    if key == "ironing_angle" && value.starts_with('-') {
        return Current(id, "0".into());
    }
    if value.contains('%') && NO_LONGER_PERCENT.contains(&id) {
        return Dropped;
    }
    if let Some((.., new)) = VALUES.iter().find(|(i, old, _)| *i == id && old.eq_ignore_ascii_case(value)) {
        return Current(id, (*new).into());
    }
    let mut value = Cow::Borrowed(value);
    for (_, old, new) in PARTS.iter().filter(|(i, ..)| *i == id) {
        if value.contains(old) {
            value = value.replace(old, new).into();
        }
    }
    Current(id, value)
}

/// The option that a key stands for today, if there is one.
pub fn migrate_key(key: &str) -> Option<OptionId> {
    match migrate(key, "") {
        Migrated::Current(id, _) => Some(id),
        Migrated::Dropped | Migrated::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_exist_and_sources_do_not() {
        for (old, id) in RENAMED.iter().chain(FILAMENT_SELECTORS) {
            assert!(id.orca_name().is_some(), "{id}");
            assert!(OptionId::from_orca_name(old).is_none(), "{old}");
        }
        for (id, _, new) in VALUES {
            assert!(crate::text::parse_orca(id.def(), new).is_some(), "{id} = {new}");
        }
        for key in OBSOLETE.iter().filter(|k| **k != "tree_support_with_infill") {
            assert!(OptionId::from_orca_name(key).is_none(), "{key}");
        }
    }

    #[test]
    fn migrations() {
        let check = |key: &str, value: &str, expected: Option<(&str, &str)>| {
            let expected = expected.map_or(Migrated::Dropped, |(key, value)| {
                Migrated::Current(OptionId::from_orca_name(key).unwrap(), value.into())
            });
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
        assert_eq!(migrate("from_the_future", "1"), Migrated::Unknown);
        check("rotate_solid_infill_direction", "1", Some(("solid_infill_rotate_template", "0,90")));
    }
}
