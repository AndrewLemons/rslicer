//! Which settings of a stranger can harm a printer.

use std::sync::OnceLock;

use crate::option::OptionId;

/// What a wrong value of an option can do, the worst first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Harm {
    /// Start a fire, or melt what holds the nozzle.
    Heat,
    /// Drive the nozzle into the bed, the print or the frame.
    Collision,
    /// Send commands.
    Gcode,
    /// Move faster or pull further than the printer can.
    Limit,
    /// Leave the print soft.
    Cooling,
    Other,
}

const HEAT: &str = "
    nozzle_temperature nozzle_temperature_initial_layer nozzle_temperature_range_low nozzle_temperature_range_high
    idle_temperature filament_flush_temp filament_flush_temp_fast filament_tower_interface_print_temp
    standby_temperature_delta filament_preheat_temperature_delta filament_pre_cooling_temperature
    filament_pre_cooling_temperature_nc filament_max_temperature_drop_when_ec
    filament_cooling_before_tower
    supertack_plate_temp cool_plate_temp textured_cool_plate_temp eng_plate_temp hot_plate_temp textured_plate_temp
    supertack_plate_temp_initial_layer cool_plate_temp_initial_layer textured_cool_plate_temp_initial_layer
    eng_plate_temp_initial_layer hot_plate_temp_initial_layer textured_plate_temp_initial_layer
    activate_chamber_temp_control chamber_temperature chamber_minimal_temperature
    filament_dev_ams_drying_temperature filament_dev_ams_drying_heat_distortion_temperature
    filament_dev_drying_softening_temperature filament_dev_drying_cooling_temperature
    filament_dev_chamber_drying_bed_temperature
";

const COLLISION: &str = "
    z_offset initial_layer_print_height printable_area printable_height extruder_printable_area
    extruder_printable_height bed_exclude_area bed_exclude_volumes bed_exclude_volume_mode extruder_bed_exclude_volumes
    support_parallel_printheads parallel_printheads_count parallel_printheads_bed_exclude_areas
    extruder_clearance_dist_to_rod extruder_clearance_height_to_rod extruder_clearance_height_to_lid
    extruder_clearance_radius nozzle_height extruder_offset bed_mesh_min bed_mesh_max
    enable_wrapping_detection wrapping_detection_layers wrapping_exclude_area start_end_points head_wrap_detect_zone
    build_plate_tilt_x build_plate_tilt_y belt_printer belt_printer_infinite_y belt_slice_rotation
    belt_slice_rotation_angle belt_frame_tilt_decouple belt_frame_tilt_angle belt_support_floor_offset
    gcode_remap_x gcode_remap_y gcode_remap_z
    is_imex imex_firmware_managed_zones imex_gantry_count imex_tools_per_gantry imex_tool_layout
    imex_nozzle_clearance_x imex_nozzle_clearance_y imex_carriage_margin imex_parallel_mode imex_head_filament_map
    imex_mode_active_tools
    z_hop filament_z_hop
";

const GCODE: &str = "
    before_layer_change_gcode machine_end_gcode printing_by_object_gcode filament_end_gcode layer_change_gcode
    time_lapse_gcode wrapping_detection_gcode machine_pause_gcode template_custom_gcode post_process
    process_change_extrusion_role_gcode file_start_gcode machine_start_gcode filament_start_gcode
    change_filament_gcode change_extrusion_role_gcode filament_change_extrusion_role_gcode imex_mode_gcodes
    gcode_flavor use_relative_e_distances use_firmware_retraction
";

const LIMIT: &str = "
    emit_machine_limits_to_gcode
    machine_max_speed_x machine_max_speed_y machine_max_speed_z machine_max_speed_e
    machine_max_acceleration_x machine_max_acceleration_y machine_max_acceleration_z machine_max_acceleration_e
    machine_max_acceleration_extruding machine_max_acceleration_retracting machine_max_acceleration_travel
    machine_max_jerk_x machine_max_jerk_y machine_max_jerk_z machine_max_jerk_e machine_max_junction_deviation
    machine_max_force_Y machine_bed_mass_Y machine_max_printed_mass
    input_shaping_emit input_shaping_type input_shaping_freq_x input_shaping_freq_y input_shaping_damp_x
    input_shaping_damp_y
    retraction_length retraction_speed deretraction_speed retract_restart_extra retract_length_toolchange
    retract_restart_extra_toolchange enable_long_retraction_when_cut long_retractions_when_cut
    retraction_distances_when_cut long_retractions_when_ec retraction_distances_when_ec
    filament_retraction_length filament_retraction_speed filament_deretraction_speed filament_retract_restart_extra
    filament_retract_length_toolchange filament_retract_restart_extra_toolchange filament_long_retractions_when_cut
    filament_retraction_distances_when_cut filament_retract_length_nc deretract_speed_extruder_change
    grab_length filament_loading_speed filament_loading_speed_start filament_unloading_speed
    filament_unloading_speed_start filament_cooling_moves filament_stamping_loading_speed filament_stamping_distance
    filament_cooling_initial_speed filament_cooling_final_speed filament_ramming_parameters filament_multitool_ramming
    filament_multitool_ramming_volume filament_multitool_ramming_flow filament_change_length filament_change_length_nc
    filament_ramming_volumetric_speed filament_ramming_volumetric_speed_nc cooling_tube_retraction cooling_tube_length
    high_current_on_filament_swap parking_pos_retraction extra_loading_move
    filament_tower_interface_pre_extrusion_dist filament_tower_interface_pre_extrusion_length
";

const COOLING: &str = "
    fan_max_speed fan_min_speed enable_overhang_bridge_fan overhang_fan_speed overhang_fan_threshold
    close_fan_the_first_x_layers fan_cooling_layer_time full_fan_speed_layer initial_layer_fan_speed
    internal_bridge_fan_speed fan_direction part_cooling_fan_min_pwm
";

/// Those that change how much comes out of the nozzle, or what the printer is.
const OTHER: &str = "
    filament_flow_ratio print_flow_ratio first_layer_flow_ratio top_solid_infill_flow_ratio
    bottom_solid_infill_flow_ratio outer_wall_flow_ratio inner_wall_flow_ratio overhang_flow_ratio
    sparse_infill_flow_ratio internal_solid_infill_flow_ratio gap_fill_flow_ratio support_flow_ratio
    support_interface_flow_ratio brim_flow_ratio bridge_flow internal_bridge_flow scarf_joint_flow_ratio
    spiral_starting_flow_ratio spiral_finishing_flow_ratio wipe_tower_extra_flow ironing_flow support_ironing_flow
    filament_ironing_flow small_area_infill_flow_compensation_model pellet_flow_coefficient pellet_modded_printer
    pressure_advance adaptive_pressure_advance adaptive_pressure_advance_model
    filament_max_volumetric_speed filament_flush_volumetric_speed volumetric_speed_coefficients filament_diameter
    filament_shrink filament_shrinkage_compensation_z filament_type temperature_vitrification
    hotend_cooling_rate hotend_heating_rate
    nozzle_diameter nozzle_volume extruder_type master_extruder_id physical_extruder_map extruder_max_nozzle_count
    single_extruder_multi_material manual_filament_change printer_model printer_structure bbl_use_printhost
    bed_custom_texture bed_custom_model nozzle_flush_dataset has_filament_switcher
    host_type printhost_authorization_type printhost_ssl_ignore_revoke
";

/// What only changes how the print looks, how long it takes and what is known about it. The speeds of a process belong
/// here, because the limits of the printer hold them back.
const HARMLESS: &str = "
    filament_z_hop_types filament_retract_lift_above filament_retract_lift_below filament_retract_lift_enforce
    filament_retraction_minimum_travel filament_wipe_distance filament_retract_when_changing_layer filament_wipe
    filament_retract_before_wipe filament_retract_after_wipe slow_down_for_layer_cooling activate_air_filtration
    activate_air_filtration_during_print activate_air_filtration_on_completion during_print_exhaust_fan_speed
    complete_print_exhaust_fan_speed reduce_fan_stop_start_freq dont_slow_down_outer_wall
    support_material_interface_fan_speed ironing_fan_speed auxiliary_fan fan_speedup_time fan_speedup_overhangs
    fan_kickstart support_air_filtration support_cooling_filter cooling_filter_enabled additional_cooling_fan_speed
    close_additional_fan_first_x_layers additional_fan_full_speed_layer first_x_layer_fan_speed slow_down_min_speed
    slow_down_layer_time enable_pressure_advance adaptive_pressure_advance_overhangs adaptive_pressure_advance_bridges
    default_filament_colour filament_colour filament_notes required_nozzle_HRC filament_adaptive_volumetric_speed
    filament_adhesiveness_category filament_density filament_soluble filament_is_support filament_cost filament_ids
    filament_vendor filament_dev_ams_drying_ams_limitations filament_dev_ams_drying_time
    filament_dev_chamber_drying_time machine_load_filament_time machine_unload_filament_time machine_tool_change_time
    filament_toolchange_delay filament_minimal_purge_on_wipe_tower
    filament_tower_ironing_area filament_tower_interface_purge_volume machine_hotend_change_time
    machine_prepare_compensation_time filament_ramming_travel_time filament_ramming_travel_time_nc
    filament_prime_volume filament_prime_volume_nc bed_temperature_formula support_chamber_temp_control
    ooze_prevention preheat_time preheat_steps enable_pre_heating

    printer_agent preferred_orientation curr_bed_type bed_mesh_probe_distance adaptive_bed_mesh_margin best_object_pos
    support_multi_bed_types extruder_colour nozzle_type nozzle_hrc max_layer_height min_layer_height
    nozzle_volume_type extruder_ams_count extruder_nozzle_stats imex_viz_theme imex_mode_names
    machine_min_extruding_rate machine_min_travel_rate resonance_avoidance min_resonance_avoidance_speed
    max_resonance_avoidance_speed use_3mf enable_arc_fitting gcode_add_line_number scan_first_layer
    enable_power_loss_recovery time_cost gcode_skip_config_block gcode_label_objects exclude_object
    exclude_object_tolerance gcode_comments high_precision_gcode has_scarf_joint_seam notes printer_notes resolution
    bbl_calib_mark_logo disable_m73 timelapse_type farthest_point_timelapse thumbnails thumbnails_format
    reduce_infill_retraction retraction_minimum_travel retract_before_wipe retract_after_wipe
    retract_when_changing_layer z_hop_types travel_slope retract_lift_above retract_lift_below retract_lift_enforce
    wipe wipe_distance filename_format

    seam_position staggered_inner_seams wall_generator wall_transition_length wall_transition_filter_deviation
    wall_transition_angle wall_distribution_count min_feature_size min_length_factor wall_maximum_resolution
    wall_maximum_deviation initial_layer_min_bead_width min_bead_width brim_width leading_brim_length extra_brim_width
    brim_type brim_object_gap brim_use_efc_outline brim_ears_max_angle brim_ears_detection_length brim_ears_outer_only
    default_acceleration travel_acceleration bridge_acceleration top_surface_acceleration outer_wall_acceleration
    inner_wall_acceleration sparse_infill_acceleration internal_solid_infill_acceleration initial_layer_acceleration
    default_jerk default_junction_deviation outer_wall_jerk inner_wall_jerk top_surface_jerk infill_jerk
    initial_layer_jerk travel_jerk flush_into_infill flush_into_support flush_into_objects belt_purge_tower_object
    elefant_foot_compensation elefant_foot_compensation_layers elefant_foot_layers_density layer_height line_width
    precise_z_height interface_shells mmu_segmented_region_max_width mmu_segmented_region_interlocking_depth
    interlocking_beam interlocking_beam_width interlocking_orientation interlocking_beam_layer_count interlocking_depth
    interlocking_boundary_avoidance make_overhang_printable make_overhang_printable_angle
    make_overhang_printable_hole_size slice_closing_radius slicing_mode xy_hole_compensation xy_contour_compensation
    bridge_no_support max_bridge_length raft_contact_distance raft_expansion raft_first_layer_density
    raft_first_layer_expansion raft_layers enable_support support_type support_object_xy_distance
    support_object_first_layer_gap support_angle support_on_build_plate_only support_critical_regions_only
    support_remove_small_overhang support_top_z_distance support_bottom_z_distance enforce_support_layers
    support_filament support_interface_not_for_body support_line_width support_interface_loop_pattern
    support_interface_filament support_interface_top_layers support_interface_bottom_layers support_interface_spacing
    support_bottom_interface_spacing support_interface_speed support_base_pattern support_interface_pattern
    support_base_pattern_spacing support_expansion support_speed support_style support_threshold_angle
    support_threshold_overlap tree_support_branch_angle tree_support_branch_angle_organic tree_support_angle_slow
    tree_support_branch_distance tree_support_branch_distance_organic tree_support_top_rate tree_support_auto_brim
    tree_support_brim_width tree_support_tip_diameter tree_support_branch_diameter tree_support_branch_diameter_angle
    tree_support_branch_diameter_organic tree_support_wall_count tree_support_with_infill support_ironing
    support_ironing_pattern support_ironing_spacing gap_fill_target internal_bridge_density set_other_flow_ratios
    thick_bridges thick_internal_bridges enable_extra_bridge_layer dont_filter_internal_bridges
    calib_flowrate_topinfill_special_order detect_narrow_internal_solid_infill initial_layer_travel_acceleration
    initial_layer_travel_jerk initial_layer_line_width initial_layer_speed initial_layer_infill_speed
    initial_layer_travel_speed slow_down_layers combine_brims skirt_distance skirt_start_angle skirt_height
    single_loop_draft_shield draft_shield skirt_type skirt_loops skirt_speed min_skirt_length spiral_mode
    spiral_mode_smooth spiral_mode_max_xy_smoothing wipe_tower_type purge_in_prime_tower enable_filament_ramming
    tool_change_on_wipe_tower wait_for_temp_on_wipe_tower wipe_tower_no_sparse_layers
    wipe_tower_sparse_layers_combination single_extruder_multi_material_priming independent_support_layer_height
    enable_belt_purge_tower belt_purge_tower_width enable_prime_tower prime_tower_enable_framework prime_volume
    prime_volume_mode wipe_tower_x wipe_tower_y prime_tower_width wipe_tower_rotation_angle prime_tower_brim_width
    wipe_tower_cone_angle wipe_tower_max_purge_speed wipe_tower_wall_type wipe_tower_extra_rib_length
    wipe_tower_rib_width wipe_tower_fillet_wall wipe_tower_filament wiping_volumes_extruders prime_tower_skip_points
    prime_tower_flat_ironing enable_tower_interface_features enable_tower_interface_cooldown_during_tower
    prime_tower_infill_gap wipe_tower_bridging wipe_tower_extra_spacing reduce_crossing_wall max_travel_detour_distance
    accel_to_decel_enable accel_to_decel_factor max_volumetric_extrusion_rate_slope
    max_volumetric_extrusion_rate_slope_segment_length extrusion_rate_smoothing_external_perimeter_only travel_speed
    travel_speed_z zaa_enabled zaa_minimize_perimeter_height zaa_dont_alternate_fill_direction zaa_min_z
    small_area_infill_flow_compensation fuzzy_skin fuzzy_skin_thickness fuzzy_skin_point_distance
    fuzzy_skin_first_layer fuzzy_skin_mode fuzzy_skin_noise_type fuzzy_skin_scale fuzzy_skin_octaves
    fuzzy_skin_persistence fuzzy_skin_ripples_per_layer fuzzy_skin_ripple_offset
    fuzzy_skin_layers_between_ripple_offset is_infill_first infill_direction sparse_infill_density
    align_infill_direction_to_model fill_multiline adaptive_infill_mode adaptive_infill_interior_density
    adaptive_infill_gradient gyroid_optimized sparse_infill_pattern sparse_infill_smooth_factor infill_combination
    infill_shift_step sparse_infill_rotate_template skeleton_infill_density skin_infill_density skin_infill_depth
    infill_lock_depth skin_infill_line_width skeleton_infill_line_width symmetric_infill_y_axis infill_complete_top
    infill_combination_max_layer_height lateral_lattice_angle_1 lateral_lattice_angle_2 infill_overhang_angle
    lightning_overhang_angle lightning_prune_angle lightning_straightening_angle infill_anchor infill_anchor_max
    sparse_infill_filament_id sparse_infill_line_width infill_wall_overlap filament_ironing_spacing
    filament_ironing_inset filament_ironing_speed ironing_type ironing_pattern ironing_spacing ironing_inset
    ironing_speed ironing_angle ironing_angle_fixed ironing_expansion seam_gap seam_slope_type seam_slope_conditional
    scarf_angle_threshold scarf_overhang_threshold scarf_joint_speed seam_slope_start_height seam_slope_entire_loop
    seam_slope_min_length seam_slope_steps seam_slope_inner_walls role_based_wipe_speed wipe_on_loops wipe_inward
    wipe_inward_distance wipe_before_external_loop wipe_speed bottom_shell_layers bottom_shell_thickness
    bottom_color_penetration_layers bridge_angle internal_bridge_angle relative_bridge_angle bridge_density
    bridge_line_width ensure_vertical_shell_thickness top_surface_pattern top_surface_density top_surface_expansion
    top_surface_expansion_margin top_surface_expansion_direction bottom_surface_pattern bottom_surface_density
    top_surface_fill_order bottom_surface_fill_order internal_solid_infill_pattern solid_infill_direction
    top_layer_direction bottom_layer_direction extra_solid_infills solid_infill_rotate_template
    top_bottom_infill_wall_overlap minimum_sparse_infill_area internal_solid_filament_id top_surface_filament_id
    bottom_surface_filament_id internal_solid_infill_line_width top_surface_line_width top_shell_layers
    top_shell_thickness top_color_penetration_layers separated_infills center_of_surface_pattern enable_overhang_speed
    slowdown_for_curled_perimeters overhang_1_4_speed overhang_2_4_speed overhang_3_4_speed overhang_4_4_speed
    bridge_speed internal_bridge_speed outer_wall_speed small_perimeter_speed small_perimeter_threshold
    small_support_perimeter_speed small_support_perimeter_threshold gap_infill_speed sparse_infill_speed
    inner_wall_speed internal_solid_infill_speed top_surface_speed precise_outer_wall only_one_wall_top
    min_width_top_surface only_one_wall_first_layer extra_perimeters_on_overhangs overhang_reverse
    overhang_reverse_internal_only counterbore_hole_bridging overhang_reverse_threshold outer_wall_line_width
    wall_sequence wall_direction filter_out_gap_fill detect_overhang_wall unsupported_wall_last outer_wall_filament_id
    inner_wall_filament_id inner_wall_line_width wall_loops alternate_extra_wall detect_thin_wall hole_to_polyhole
    hole_to_polyhole_threshold hole_to_polyhole_twisted hole_to_polyhole_max_edges

    support_object_skip_flush flush_volumes_vector flush_volumes_matrix flush_multiplier flush_multiplier_fast
    support_fast_purge_mode filament_is_mixed filament_mixed_components filament_mixed_sublayer_ratios
    filament_mixed_gradient filament_mixed_gradient_range filament_mixed_gradient_curve filament_mixed_gradient_per_part
    enable_mixed_color_sublayer first_layer_print_sequence other_layers_print_sequence other_layers_print_sequence_nums
    print_sequence print_order filament_map filament_map_2 filament_volume_map filament_map_mode filament_nozzle_map
    filament_printable filament_extruder_compatibility printer_extruder_id printer_extruder_variant print_extruder_id
    print_extruder_variant filament_extruder_variant filament_self_index toolchange_ordering toolchange_cyclic_order
    toolchange_cyclic_first_layer printer_technology preset_names preset_name default_bed_type
    first_layer_sequence_choice other_layers_sequence_choice brim_ears compatible_printers upward_compatible_machine
    compatible_printers_condition compatible_prints compatible_prints_condition compatible_machine_expression_group
    compatible_process_expression_group different_settings_to_system print_compatible_printers
    default_filament_profile default_print_profile extruder filament_multi_colour filament_colour_type
    filament_settings_id filament_dev_value_count inherits inherits_group printer_variant print_settings_id
    printer_settings_id default_nozzle_volume_type extruder_variant_list extruder_nozzle_count
    extruder_nozzle_volume_type enable_filament_dynamic_map group_algo_with_time handle_hotend_as_extruder
";

const LISTS: [(&str, Option<Harm>); 7] = [
    (HEAT, Some(Harm::Heat)),
    (COLLISION, Some(Harm::Collision)),
    (GCODE, Some(Harm::Gcode)),
    (LIMIT, Some(Harm::Limit)),
    (COOLING, Some(Harm::Cooling)),
    (OTHER, Some(Harm::Other)),
    (HARMLESS, None),
];

impl OptionId {
    /// What a stranger's value of this option can do to a printer; `None` if nothing. An option that nobody has put into
    /// one of the lists yet counts as harmful.
    pub fn harm(self) -> Option<Harm> {
        static KNOWN: OnceLock<Vec<Option<Harm>>> = OnceLock::new();
        let known = KNOWN.get_or_init(|| {
            let mut known = vec![Some(Harm::Other); OptionId::all().count()];
            for (list, harm) in LISTS {
                for id in list.split_ascii_whitespace().filter_map(OptionId::from_key) {
                    known[id.index()] = harm;
                }
            }
            known
        });
        known[self.index()]
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::option::Presets;

    /// Whoever adds an option has to say here whether a stranger's value can do harm.
    #[test]
    fn every_option_is_in_one_list() {
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        for key in LISTS.iter().flat_map(|(list, _)| list.split_ascii_whitespace()) {
            assert!(OptionId::from_key(key).is_some(), "{key} is no option");
            *count.entry(key).or_default() += 1;
        }
        let twice: Vec<_> = count.iter().filter(|(_, count)| **count > 1).collect();
        assert!(twice.is_empty(), "{twice:?}");
        let groups = [Presets::PRINTER, Presets::FILAMENT, Presets::PROCESS, Presets::PROJECT];
        let stored =
            OptionId::all().filter(|id| groups.iter().any(|group| id.def().presets.contains(*group)));
        // Files cannot bring connections at all.
        let missing: Vec<_> =
            stored.filter(|id| !id.is_connection() && !count.contains_key(id.key())).collect();
        assert!(missing.is_empty(), "{missing:?} are in no list");
    }

    #[test]
    fn harm_is_the_default() {
        assert_eq!(crate::keys::PRINTHOST_PASSWORD.id.harm(), Some(Harm::Other));
        assert_eq!(crate::keys::NOZZLE_TEMPERATURE_RANGE_HIGH.id.harm(), Some(Harm::Heat));
        assert_eq!(crate::keys::FILAMENT_COLOUR.id.harm(), None);
        let is_text_of_commands =
            |id: &OptionId| id.key().ends_with("_gcode") && matches!(id.def().kind, crate::Kind::String);
        assert!(OptionId::all().filter(is_text_of_commands).all(|id| id.harm() == Some(Harm::Gcode)));
        let is_heat =
            |id: &OptionId| id.key().contains("plate_temp") || id.key().contains("nozzle_temperature");
        assert!(OptionId::all().filter(is_heat).all(|id| id.harm() == Some(Harm::Heat)));
    }
}
