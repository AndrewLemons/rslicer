//! The options that slicing does not look at, and why that is right.
//!
//! An option that silently does nothing is a bug, so there is no entry for what is only missing. A test of
//! `rslicer-engine` searches all crates for each option and fails if one is neither read nor listed here.

use crate::option::OptionId;

/// Why no code that slices reads an option.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unread {
    /// Replaces another option for a filament, before anything reads that one.
    Override,
    /// Says how to reach a printer, or how it wants its files.
    Connection,
    /// Only the G-code templates of a printer ask for it, by its name.
    Template,
    /// About choosing, placing and showing things rather than slicing them.
    Workspace,
    /// Facts for the firmware or for dryers, which are written into the file like all settings.
    Facts,
    /// OrcaSlicer knows the name, but nothing depends on it there either.
    Inert,
    /// Belongs to a kind of printer that is refused as a whole.
    Refused,
}

/// Other options than those of the groups in [`OptionId::unread`].
const LIST: &[(Unread, &[&str])] = &[
    (
        Unread::Template,
        &[
            "additional_fan_full_speed_layer",
            "close_additional_fan_first_x_layers",
            "cooling_filter_enabled",
            "first_x_layer_fan_speed",
            "parallel_printheads_count",
            "support_cooling_filter",
        ],
    ),
    (
        Unread::Workspace,
        &[
            "bed_custom_model",
            "bed_custom_texture",
            "compatible_printers",
            "compatible_printers_condition",
            "compatible_prints",
            "compatible_prints_condition",
            "default_bed_type",
            "default_filament_colour",
            "default_filament_profile",
            "default_nozzle_volume_type",
            "default_print_profile",
            "enable_filament_dynamic_map",
            // Air that all parts should face when they are turned automatically.
            "fan_direction",
            "filament_notes",
            "first_layer_sequence_choice",
            "flush_volumes_vector",
            "inherits",
            "nozzle_flush_dataset",
            "other_layers_sequence_choice",
            "preferred_orientation",
            "preset_name",
            "preset_names",
            "print_compatible_printers",
            "printer_technology",
            "printer_variant",
            "support_fast_purge_mode",
            "upward_compatible_machine",
            "use_3mf",
        ],
    ),
    (
        Unread::Facts,
        &[
            "deretract_speed_extruder_change",
            "filament_dev_ams_drying_ams_limitations",
            "filament_dev_ams_drying_heat_distortion_temperature",
            "filament_dev_ams_drying_temperature",
            "filament_dev_ams_drying_time",
            "filament_dev_chamber_drying_bed_temperature",
            "filament_dev_chamber_drying_time",
            "filament_dev_drying_cooling_temperature",
            "filament_dev_drying_softening_temperature",
            "filament_dev_value_count",
            "filament_extruder_compatibility",
        ],
    ),
    (
        Unread::Inert,
        &[
            "bbl_calib_mark_logo",
            "extruder_nozzle_count",
            "extruder_nozzle_volume_type",
            "filament_max_temperature_drop_when_ec",
            // The times that it would weigh are never filled in.
            "group_algo_with_time",
            // Read, but neither set by a printer profile nor shown to users.
            "handle_hotend_as_extruder",
            "ironing_expansion",
            "machine_hotend_change_time",
            "machine_prepare_compensation_time",
            "parallel_printheads_bed_exclude_areas",
            // The window works out a filament diameter from it, which is what counts.
            "pellet_flow_coefficient",
            "pellet_modded_printer",
            "support_parallel_printheads",
            "tree_support_with_infill",
            "wiping_volumes_extruders",
        ],
    ),
    (
        Unread::Refused,
        &[
            "belt_frame_tilt_angle",
            "belt_frame_tilt_decouple",
            "belt_printer_infinite_y",
            "belt_purge_tower_object",
            "belt_purge_tower_width",
            "belt_slice_rotation",
            "belt_slice_rotation_angle",
            "belt_support_floor_offset",
            "enable_belt_purge_tower",
            "extra_brim_width",
            "gcode_remap_x",
            "gcode_remap_y",
            "gcode_remap_z",
            "imex_carriage_margin",
            "imex_firmware_managed_zones",
            "imex_gantry_count",
            "imex_head_filament_map",
            "imex_mode_active_tools",
            "imex_mode_gcodes",
            "imex_mode_names",
            "imex_nozzle_clearance_x",
            "imex_nozzle_clearance_y",
            "imex_tool_layout",
            "imex_tools_per_gantry",
            "imex_viz_theme",
            "leading_brim_length",
        ],
    ),
];

impl OptionId {
    /// Why slicing does not look at this option, or `None` if it does.
    pub fn unread(self) -> Option<Unread> {
        match self.def().group {
            "filament_overrides" => return Some(Unread::Override),
            "host" => return Some(Unread::Connection),
            _ => {}
        }
        LIST.iter().find(|(_, keys)| keys.contains(&self.key())).map(|(why, _)| *why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_options_exist_once() {
        let mut all: Vec<&str> = LIST.iter().flat_map(|(_, keys)| keys.iter().copied()).collect();
        assert!(all.iter().all(|key| OptionId::from_key(key).is_some_and(|id| id.key() == *key)));
        all.sort_unstable();
        assert!(all.windows(2).all(|w| w[0] != w[1]));
    }
}
