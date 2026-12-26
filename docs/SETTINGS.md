# Settings

<!-- Made from crates/config/options by `cargo xtask settings`. Do not edit. -->

All settings by group, as preset files, the command line, G-code templates and the interface name them. How to write
their values is described in [PRESETS.md](PRESETS.md).

- **Type**: *per tool* takes one value for all tools or a list with one for each. *list* always takes a list.
- **Range**: numbers beyond it are refused. For what can be a percentage, it is about both.
- **Presets**: the kinds of presets that can have the setting. If a filament has a setting of the printer or the process,
  its value goes before theirs, and `"printer"` or `"process"` leaves it to them again. Settings of a *project* are
  in no preset.
- **Orca**: the name in OrcaSlicer, which templates and the command line take as well.

730 settings in 78 groups.

## acceleration

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `acceleration.bridge` | number or percentage | mm/s² | `"50%"` | 0 to 1000000 | process | Acceleration of bridges. | `bridge_acceleration` |
| `acceleration.default` | number | mm/s² | `500` | 0 to 1000000 | process | This is the default acceleration for both normal printing and travel after the first layer. | `default_acceleration` |
| `acceleration.first_layer` | number | mm/s² | `300` | 0 to 1000000 | process | This is the printing acceleration for the first layer. | `initial_layer_acceleration` |
| `acceleration.first_layer_travel` | number or percentage | mm/s² | `"100%"` | 0 to 1000000 | process | Travel acceleration of first layer. | `initial_layer_travel_acceleration` |
| `acceleration.inner_wall` | number | mm/s² | `10000` | 0 to 1000000 | process | Acceleration of inner walls. | `inner_wall_acceleration` |
| `acceleration.internal_solid_infill` | number or percentage | mm/s² | `"100%"` | 0 to 1000000 | process | Acceleration of internal solid infill. | `internal_solid_infill_acceleration` |
| `acceleration.outer_wall` | number | mm/s² | `500` | 0 to 1000000 | process | Acceleration of outer wall: using a lower value can improve quality. | `outer_wall_acceleration` |
| `acceleration.sparse_infill` | number or percentage | mm/s² | `"100%"` | 0 to 1000000 | process | Acceleration of sparse infill. | `sparse_infill_acceleration` |
| `acceleration.to_deceleration.enabled` | switch |  | `true` |  | process | Klipper's max_accel_to_decel will be adjusted automatically. | `accel_to_decel_enable` |
| `acceleration.to_deceleration.factor` | percentage | % | `"50%"` | 1 to 100 | process | Klipper's max_accel_to_decel will be adjusted to this % of acceleration. | `accel_to_decel_factor` |
| `acceleration.top_surface` | number | mm/s² | `500` | 0 to 1000000 | process | This is the acceleration of top surface infill. | `top_surface_acceleration` |
| `acceleration.travel` | number | mm/s² | `10000` | 0 to 1000000 | process | Acceleration of travel moves. | `travel_acceleration` |

## auxiliary_fan

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `auxiliary_fan.first_layers_speed` | number | % | `0` | 0 to 100 | filament | Special auxiliary cooling fan speed, effective only for the first x layers. | `first_x_layer_fan_speed` |
| `auxiliary_fan.full_speed_layer` | whole number |  | `0` | 0 to 1000 | filament | Auxiliary fan speed will be ramped up linearly from layer "For the first" to maximum at layer "Full fan speed at layer". | `additional_fan_full_speed_layer` |
| `auxiliary_fan.off_first_layers` | whole number | layers | `1` | 0 to 1000 | filament | Set special auxiliary cooling fan for the first certain layers. | `close_additional_fan_first_x_layers` |
| `auxiliary_fan.side` | choice |  | `"undefined"` |  | printer | Cooling fan direction of the printer. One of `undefined`, `left`, `right`, `both`. | `fan_direction` |
| `auxiliary_fan.speed` | whole number | % | `0` | 0 to 100 | filament | Speed of auxiliary part cooling fan. | `additional_cooling_fan_speed` |

## bed

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `bed.best_object_position` | point |  | `[0.5, 0.5]` |  | printer | Best auto arranging position in range [0,1] w.r.t. bed shape. | `best_object_pos` |
| `bed.default_type` | choice |  |  |  | printer | Default bed type for the printer (supports both numeric and string format). One of `default`, `cool`, `engineering`, `high_temperature`, `textured_pei`, `textured_cool`, `supertack`. | `default_bed_type` |
| `bed.excluded_area` | outline |  | `[[0, 0]]` |  | printer | Unprintable area in XY plane. | `bed_exclude_area` |
| `bed.excluded_volume_mode` | choice |  | `"shared"` |  | printer | Choose whether all nozzles use the same collision volumes, derive toolhead-relative volumes from each nozzle's XY offset, or configure independent volumes for every extruder. One of `shared`, `toolhead_offset`, `per_extruder`. | `bed_exclude_volume_mode` |
| `bed.excluded_volumes` | list of volumes |  |  |  | printer | Collision volumes used for model and generated-material exclusion, G-code checking, and travel avoidance. | `bed_exclude_volumes` |
| `bed.preferred_orientation` | number | ° | `0` | -360 to 360 | printer | Automatically orient STL files on the Z axis upon initial import. | `preferred_orientation` |
| `bed.printable_area` | outline |  | `[[0, 0], [200, 0], [200, 200], [0, 200]]` |  | printer | Printable area. | `printable_area` |
| `bed.printable_height` | number | mm | `100` | 0 to 214700 | printer | This is the maximum printable height which is limited by the height of the build area. | `printable_height` |
| `bed.type` | choice |  | `"cool"` |  | project | Plate types supported by the printer. One of `default`, `cool`, `engineering`, `high_temperature`, `textured_pei`, `textured_cool`, `supertack`. | `curr_bed_type` |
| `bed.z_offset` | number | mm | `0` | -100 to 100 | printer | This value will be added (or subtracted) from all the Z coordinates in the output G-code. | `z_offset` |

## bed_mesh

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `bed_mesh.adaptive_margin` | number | mm | `0` | -1000 to 1000 | printer | This option determines the additional distance by which the adaptive bed mesh area should be expanded in the XY directions. | `adaptive_bed_mesh_margin` |
| `bed_mesh.max` | point | mm | `[99999, 99999]` |  | printer | This option sets the max point for the allowed bed mesh area. | `bed_mesh_max` |
| `bed_mesh.min` | point | mm | `[-99999, -99999]` |  | printer | This option sets the min point for the allowed bed mesh area. | `bed_mesh_min` |
| `bed_mesh.probe_distance` | point | mm | `[50, 50]` |  | printer | This option sets the preferred distance between probe points (grid size) for the X and Y directions, with the default being 50mm for both X and Y. | `bed_mesh_probe_distance` |

## belt

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `belt.build_plate_tilt_x` | number | ° | `0` | -89 to 89 | printer | Tilt angle of the build plate along the X axis. | `build_plate_tilt_x` |
| `belt.build_plate_tilt_y` | number | ° | `0` | -89 to 89 | printer | Tilt angle of the build plate along the Y axis. | `build_plate_tilt_y` |
| `belt.decouple_frame_tilt` | switch |  | `false` |  | printer | Expert override: set the machine-frame (G-code shear/scale) tilt angle independently of the pre-slice rotation angle. | `belt_frame_tilt_decouple` |
| `belt.enabled` | switch |  | `false` |  | printer | Enable belt printer mode. | `belt_printer` |
| `belt.frame_tilt_angle` | number | ° | `45` | -89.9 to 89.9 | printer | Tilt angle (degrees) used to derive the machine-frame shear (cot) and scale (1/\|sin\|) applied to G-code. | `belt_frame_tilt_angle` |
| `belt.infinite_y` | switch |  | `true` |  | printer | Enable infinite Y axis for belt printers. | `belt_printer_infinite_y` |
| `belt.purge_tower.enabled` | switch |  | `false` |  | printer | Belt-printer replacement for the wipe/prime tower. | `enable_belt_purge_tower` |
| `belt.purge_tower.is_object` | switch |  | `false` |  | process | Marks the auto-generated belt purge prism. | `belt_purge_tower_object` |
| `belt.purge_tower.width` | number | mm | `35` | 1 to 1000 | process | Width (machine X, across the belt) of the purge prism that is automatically generated on belt printers when the belt purge tower is enabled and multiple filaments are used. | `belt_purge_tower_width` |
| `belt.remap_x` | choice |  | `"positive_x"` |  | printer | Which slicing axis maps to machine X in G-code output. One of `positive_x`, `positive_y`, `positive_z`, `negative_x`, `negative_y`, `negative_z`, `reversed_x`, `reversed_y`, `reversed_z`. | `gcode_remap_x` |
| `belt.remap_y` | choice |  | `"positive_y"` |  | printer | Which slicing axis maps to machine Y in G-code output. One of `positive_x`, `positive_y`, `positive_z`, `negative_x`, `negative_y`, `negative_z`, `reversed_x`, `reversed_y`, `reversed_z`. | `gcode_remap_y` |
| `belt.remap_z` | choice |  | `"positive_z"` |  | printer | Which slicing axis maps to machine Z in G-code output. One of `positive_x`, `positive_y`, `positive_z`, `negative_x`, `negative_y`, `negative_z`, `reversed_x`, `reversed_y`, `reversed_z`. | `gcode_remap_z` |
| `belt.support_floor_offset` | number | mm | `0` | -500 to 500 | printer | Shifts the computed belt floor up or down (mm). | `belt_support_floor_offset` |
| `belt.tilt_angle` | number | ° | `45` | -180 to 180 | printer | Tilt angle of the belt surface, in degrees. | `belt_slice_rotation_angle` |
| `belt.tilt_axis` | choice |  | `"x"` |  | printer | Axis the mesh is rotated about before slicing. One of `none`, `x`, `y`, `z`. | `belt_slice_rotation` |

## bottom_shell

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `bottom_shell.layers` | whole number | layers | `3` | 0 to 100000 | process | This is the number of solid layers of bottom shell, including the bottom surface layer. | `bottom_shell_layers` |
| `bottom_shell.paint_penetration_layers` | whole number | layers | `0` | 0 to 100000 | process | The number of layers, including the bottom surface layer, that take the color painted on a bottom surface. | `bottom_color_penetration_layers` |
| `bottom_shell.thickness` | number | mm | `0` | 0 to 1000 | process | The number of bottom solid layers is increased when slicing if the thickness calculated by bottom shell layers is thinner than this value. | `bottom_shell_thickness` |

## bottom_surface

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `bottom_surface.density` | percentage | % | `"100%"` | 10 to 100 | process | Density of the bottom surface layer. | `bottom_surface_density` |
| `bottom_surface.direction` | number | ° | `-1` | -1 to 360 | process | Fixed angle for the bottom solid infill lines. | `bottom_layer_direction` |
| `bottom_surface.fill_order` | choice |  | `"default"` |  | process | Direction in which bottom surfaces are filled when using a center-based pattern (Concentric, Spiral Inset, Archimedean Chords, Octagram Spiral). One of `default`, `outward`, `inward`. | `bottom_surface_fill_order` |
| `bottom_surface.pattern` | choice |  | `"monotonic"` |  | process | This is the line pattern of bottom surface infill, not including bridge infill. One of `monotonic`, `monotonic_line`, `rectilinear`, `aligned_rectilinear`, `zig_zag`, `cross_zag`, `locked_zag`, `line`, `grid`, `triangles`, `tri_hexagon`, `cubic`, `adaptive_cubic`, `quarter_cubic`, `support_cubic`, `lightning`, `honeycomb`, `honeycomb_3d`, `lateral_honeycomb`, `lateral_lattice`, `cross_hatch`, `tpms_d`, `tpms_fk`, `gyroid`, `concentric`, `spiral_inset`, `hilbert_curve`, `archimedean_chords`, `octagram_spiral`. | `bottom_surface_pattern` |

## bridge

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `bridge.counterbore_holes` | choice |  | `"none"` |  | process | This option creates bridges for counterbore holes, allowing them to be printed without support. One of `none`, `partial`, `sacrificial_layer`. | `counterbore_hole_bridging` |
| `bridge.density` | percentage | % | `"100%"` | 10 to 125 | process | Controls the density (spacing) of external bridge lines. | `bridge_density` |
| `bridge.direction` | number | ° | `0` | 0 to 180 | process | External Bridging angle override. | `bridge_angle` |
| `bridge.extra_layer` | choice |  | `"disabled"` |  | process | This option enables the generation of an extra bridge layer over internal and/or external bridges. One of `disabled`, `external`, `internal`, `all`. | `enable_extra_bridge_layer` |
| `bridge.relative_direction` | switch |  | `false` |  | process | When enabled, the bridge angle values are added to the automatically calculated bridge direction instead of overriding it. | `relative_bridge_angle` |
| `bridge.thick` | switch |  | `false` |  | process | If enabled, bridge extrusion uses a line height equal to the nozzle diameter. | `thick_bridges` |

## brim

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `brim.combine` | switch |  | `false` |  | process | Combine multiple brims into one when they are close to each other. | `combine_brims` |
| `brim.ears.detection_radius` | number | mm | `1` | 0 to 1000 | process | The geometry will be decimated before detecting sharp angles. | `brim_ears_detection_length` |
| `brim.ears.max_angle` | number | ° | `125` | 0 to 180 | process | Maximum angle to let a brim ear appear. | `brim_ears_max_angle` |
| `brim.ears.outer_only` | switch |  | `false` |  | process | Generate mouse ears only on the outer contour of the model, excluding holes and enclosed sections. | `brim_ears_outer_only` |
| `brim.extra_width` | number | mm | `0` | 0 to 100 | process | Belt printers only. | `extra_brim_width` |
| `brim.follow_compensated_outline` | switch |  | `false` |  | process | When enabled, the brim is aligned with the first-layer perimeter geometry after Elephant Foot Compensation is applied. | `brim_use_efc_outline` |
| `brim.gap` | number | mm | `0` | 0 to 2 | process | This creates a gap between the innermost brim line and the object and can make the brim easier to remove. | `brim_object_gap` |
| `brim.leading_length` | number | mm | `0` | 0 to 100 | process | Belt printers only. | `leading_brim_length` |
| `brim.type` | choice |  | `"auto"` |  | process | This controls the generation of the brim at outer and/or inner side of models. One of `auto`, `ears`, `painted`, `outer`, `inner`, `outer_and_inner`, `none`, `leading_edge`. | `brim_type` |
| `brim.width` | number | mm | `0` | 0 to 100 | process | This is the distance from the model to the outermost brim line. | `brim_width` |

## capabilities

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `capabilities.air_filtration` | switch |  | `true` |  | printer | Enable this if the printer supports air filtration. | `support_air_filtration` |
| `capabilities.auxiliary_fan` | switch |  | `false` |  | printer | Enable this option if machine has auxiliary part cooling fan. | `auxiliary_fan` |
| `capabilities.chamber_temperature_control` | switch |  | `true` |  | printer | This option is enabled if the machine supports controlling the chamber temperature. | `support_chamber_temp_control` |
| `capabilities.cooling_filter` | switch |  | `false` |  | printer | Whether the printer can filter the air while it cools the chamber. | `support_cooling_filter` |
| `capabilities.fast_purge_mode` | switch |  | `false` |  | printer | Whether this printer supports fast purge mode with optimized temperature and multiplier. | `support_fast_purge_mode` |
| `capabilities.long_retraction_when_cut` | whole number |  | `0` | -1000 to 1000 | printer | Whether filament can be retracted further before it is cut: 0 for no, 1 if the printer decides how far, 2 if the filament can as well. | `enable_long_retraction_when_cut` |
| `capabilities.multiple_bed_types` | switch |  | `false` |  | printer | Enable this option if you want to use multiple bed types. | `support_multi_bed_types` |
| `capabilities.object_skips_flush` | switch |  | `false` |  | printer | Whether purging stays correct if the printer skips an object during the print. | `support_object_skip_flush` |
| `capabilities.parallel_printheads` | switch |  | `false` |  | printer | Enable printer settings for machines that can use multiple printheads in parallel. | `support_parallel_printheads` |
| `capabilities.pellet_extruder` | switch |  | `false` |  | printer | Enable this option if your printer uses pellets instead of filaments. | `pellet_modded_printer` |

## clearance

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `clearance.distance_to_rod` | number | mm | `40` | 0 to 1000 | printer | Horizontal distance of the nozzle tip to the rod's farther edge. | `extruder_clearance_dist_to_rod` |
| `clearance.height_to_lid` | number | mm | `120` | 0 to 1000 | printer | Distance from the nozzle tip to the lid. | `extruder_clearance_height_to_lid` |
| `clearance.height_to_rod` | number | mm | `40` | 0 to 1000 | printer | Distance from the nozzle tip to the lower rod. | `extruder_clearance_height_to_rod` |
| `clearance.radius` | number | mm | `40` | 0 to 1000 | printer | Clearance radius around extruder: used for collision avoidance in by-object printing. | `extruder_clearance_radius` |

## clumping_detection

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `clumping_detection.enabled` | switch |  | `false` |  | process | Enable clumping detection. | `enable_wrapping_detection` |
| `clumping_detection.excluded_area` | outline |  |  |  | printer | Probing exclude area of clumping. | `wrapping_exclude_area` |
| `clumping_detection.head_zone` | outline |  |  |  | printer | Head wrap detect zone. | `head_wrap_detect_zone` |
| `clumping_detection.layers` | whole number |  | `20` | 0 to 100000 | printer | Clumping detection layers. | `wrapping_detection_layers` |

## cooling

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `cooling.keep_outer_wall_speed` | switch |  | `false` |  | filament | If enabled, this setting will ensure external perimeters are not slowed down to meet the minimum layer time. | `dont_slow_down_outer_wall` |
| `cooling.min_layer_time` | number | s | `5` | 0 to 1000 | filament | The printing speed in exported G-code will be slowed down when the estimated layer time is shorter than this value in order to get better cooling for these layers. | `slow_down_layer_time` |
| `cooling.min_speed` | number | mm/s | `10` | 0 to 5000 | filament | The minimum print speed to which the printer slows down to maintain the minimum layer time defined above when the slowdown for better layer cooling is enabled. | `slow_down_min_speed` |
| `cooling.slow_down` | switch |  | `true` |  | filament | Enable this option to slow printing speed down to ensure that the final layer time is not shorter than the layer time threshold in "Max fan speed threshold", so that the layer can be cooled for a longer time. | `slow_down_for_layer_cooling` |

## cooling_filter

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `cooling_filter.enabled` | switch |  | `false` |  | printer | Enable this if the printer supports a cooling filter. | `cooling_filter_enabled` |

## drying

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `drying.ams.heat_distortion_temperature` | number, list |  | `[0]` | -1000 to 1000 | filament | The temperature at which an object of this filament deforms, a limit for drying in an AMS during a print. | `filament_dev_ams_drying_heat_distortion_temperature` |
| `drying.ams.suitable_models` | text, list |  | `[""]` |  | filament | The AMS models that dry this filament completely: "0" for the AMS 2 Pro, "1" for the AMS HT. | `filament_dev_ams_drying_ams_limitations` |
| `drying.ams.temperature` | number, list |  | `[0]` | -1000 to 1000 | filament | Drying temperatures in an AMS 2 Pro and an AMS HT: two for an idle printer, then two for during a print. | `filament_dev_ams_drying_temperature` |
| `drying.ams.time` | number, list |  | `[0]` | -1000 to 1000 | filament | Drying times in an AMS 2 Pro and an AMS HT, in hours: two for an idle printer, then two for during a print. | `filament_dev_ams_drying_time` |
| `drying.chamber.bed_temperature` | number, list |  | `[0]` | -1000 to 1000 | filament | Bed temperature for drying the filament in the chamber of the printer. | `filament_dev_chamber_drying_bed_temperature` |
| `drying.chamber.time` | number, list |  | `[0]` | -1000 to 1000 | filament | Time for drying the filament in the chamber of the printer, in hours. | `filament_dev_chamber_drying_time` |
| `drying.cooling_temperature` | number, list |  | `[0]` | -1000 to 1000 | filament | The temperature that the filament has to cool down to after drying. | `filament_dev_drying_cooling_temperature` |
| `drying.softening_temperature` | number, list |  | `[0]` | -1000 to 1000 | filament | The temperature at which the filament gets soft while drying. | `filament_dev_drying_softening_temperature` |

## elephant_foot

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `elephant_foot.compensation` | number | mm | `0` | 0 to 100 | process | This shrinks the first layer on the build plate to compensate for elephant foot effect. | `elefant_foot_compensation` |
| `elephant_foot.density` | percentage | % | `"100%"` | 50 to 100 | process | Density of internal solid infill for Elephant foot layers compensation. | `elefant_foot_layers_density` |
| `elephant_foot.layers` | whole number | layers | `1` | 1 to 1000 | process | The number of layers on which the elephant foot compensation will be active. | `elefant_foot_compensation_layers` |

## exhaust_fan

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `exhaust_fan.during_print` | switch |  | `true` |  | filament | Enable this to override the fan speed set in custom G-code during print. | `activate_air_filtration_during_print` |
| `exhaust_fan.during_print_speed` | whole number | % | `60` | 0 to 100 | filament | Speed of exhaust fan during printing. | `during_print_exhaust_fan_speed` |
| `exhaust_fan.enabled` | switch |  | `false` |  | filament | Activate for better air filtration. | `activate_air_filtration` |
| `exhaust_fan.on_completion` | switch |  | `true` |  | filament | Enable this to override the fan speed set in custom G-code after print completion. | `activate_air_filtration_on_completion` |
| `exhaust_fan.on_completion_speed` | whole number | % | `80` | 0 to 100 | filament | Speed of exhaust fan after printing completes. | `complete_print_exhaust_fan_speed` |

## extruder

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `extruder.ams_count` | text, per tool |  |  |  | project | AMS counts per extruder. | `extruder_ams_count` |
| `extruder.color` | text, per tool |  |  |  | printer | Only used as a visual help on UI. | `extruder_colour` |
| `extruder.excluded_volumes` | list of volumes, per tool |  |  |  | printer | Collision volumes used only by this extruder in individual mode. | `extruder_bed_exclude_volumes` |
| `extruder.main` | whole number |  | `1` | -1000 to 1000 | printer | Default extruder id to place filament. | `master_extruder_id` |
| `extruder.max_nozzle_count` | whole number, per tool |  | `1` | -1000 to 1000 | printer | How many nozzles the extruder can choose from. | `extruder_max_nozzle_count` |
| `extruder.offset` | point, per tool | mm | `[0, 0]` |  | printer | Extruder offset. | `extruder_offset` |
| `extruder.physical_map` | whole number, per tool |  | `0` | -1000 to 1000 | printer | Map the logical extruder to physical extruder. | `physical_extruder_map` |
| `extruder.printable_area` | outline, per tool |  |  |  | printer | Extruder printable area. | `extruder_printable_area` |
| `extruder.printable_height` | number, per tool | mm | `0` | 0 to 214700 | printer | Maximum printable height of this extruder which is limited by mechanism of printer. | `extruder_printable_height` |
| `extruder.type` | choice, per tool |  | `"direct_drive"` |  | printer | This setting is only used for initial value of manual calibration of pressure advance. One of `direct_drive`, `bowden`. | `extruder_type` |

## extrusion_rate_smoothing

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `extrusion_rate_smoothing.max_slope` | number | mm³/s² | `0` | 0 to 1000000 | process | This parameter smooths out sudden extrusion rate changes that happen when the printer transitions from printing a high flow (high speed/larger width) extrusion to a lower flow (lower speed/smaller width) extrusion and vice versa. | `max_volumetric_extrusion_rate_slope` |
| `extrusion_rate_smoothing.outer_only` | switch |  | `false` |  | process | Applies extrusion rate smoothing only on external perimeters and overhangs. | `extrusion_rate_smoothing_external_perimeter_only` |
| `extrusion_rate_smoothing.segment_length` | number | mm | `3` | 0.5 to 5 | process | A lower value results in smoother extrusion rate transitions. | `max_volumetric_extrusion_rate_slope_segment_length` |

## fan

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `fan.always_on` | switch |  | `false` |  | filament | Enabling this setting means that part cooling fan will never stop entirely and will instead run at least at minimum speed to reduce the frequency of starting and stopping. | `reduce_fan_stop_start_freq` |
| `fan.first_layer_speed` | whole number | % | `-1` | -1 to 100 | filament | Sets an exact fan speed for the first layer, overriding all other cooling settings. | `initial_layer_fan_speed` |
| `fan.full_speed_layer` | whole number | layer | `0` | 0 to 1000 | filament | Fan speed will be ramped up linearly from zero at layer "close_fan_the_first_x_layers" to maximum at layer "full_fan_speed_layer". | `full_fan_speed_layer` |
| `fan.internal_bridge_speed` | whole number | % | `-1` | -1 to 100 | filament | The part cooling fan speed used for all internal bridges. | `internal_bridge_fan_speed` |
| `fan.ironing_speed` | whole number | % | `-1` | -1 to 100 | filament | This part cooling fan speed is applied when ironing. | `ironing_fan_speed` |
| `fan.kick_start_time` | number | s | `0` | 0 to 100000 | printer | Emit a max fan speed command for this amount of seconds before reducing to target speed to kick-start the cooling fan. | `fan_kickstart` |
| `fan.max_layer_time` | number | s | `60` | 0 to 1000 | filament | The part cooling fan will be enabled for layers where the estimated time is shorter than this value. | `fan_cooling_layer_time` |
| `fan.max_speed` | number | % | `100` | 0 to 100 | filament | The part cooling fan speed may be increased when auto cooling is enabled. | `fan_max_speed` |
| `fan.min_power` | whole number | % | `0` | 0 to 100 | printer | Some part-cooling fans cannot start spinning when commanded below a certain PWM duty cycle. | `part_cooling_fan_min_pwm` |
| `fan.min_speed` | number | % | `20` | 0 to 100 | filament | Minimum speed for part cooling fan. | `fan_min_speed` |
| `fan.off_first_layers` | whole number | layers | `1` | 0 to 1000 | filament | Turn off all cooling fans for the first few layers. | `close_fan_the_first_x_layers` |
| `fan.overhang.enabled` | switch |  | `true` |  | filament | Enable this option to allow adjustment of the part cooling fan speed for specifically for overhangs, internal and external bridges. | `enable_overhang_bridge_fan` |
| `fan.overhang.speed` | whole number | % | `100` | 0 to 100 | filament | Use this part cooling fan speed when printing bridges or overhang walls with an overhang threshold that exceeds the value set in the 'Overhangs cooling threshold' parameter above. | `overhang_fan_speed` |
| `fan.overhang.threshold` | choice |  | `"95%"` |  | filament | When the overhang exceeds this specified threshold, force the cooling fan to run at the 'Overhang Fan Speed' set below. One of `0%`, `10%`, `25%`, `50%`, `75%`, `95%`. | `overhang_fan_threshold` |
| `fan.speed_up_overhangs_only` | switch |  | `true` |  | printer | Will only take into account the delay for the cooling of overhangs. | `fan_speedup_overhangs` |
| `fan.speed_up_time` | number | s | `0` | -100000 to 100000 | printer | Start the fan this number of seconds earlier than its target start time (you can use fractional seconds). | `fan_speedup_time` |
| `fan.support_interface_speed` | whole number | % | `-1` | -1 to 100 | filament | This part cooling fan speed is applied when printing support interfaces. | `support_material_interface_fan_speed` |

## filament_change

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `filament_change.cooling_end_speed` | number | mm/s | `3.4` | 0 to 5000 | filament | Cooling moves are gradually accelerating towards this speed. | `filament_cooling_final_speed` |
| `filament_change.cooling_moves` | whole number |  | `4` | 0 to 20 | filament | Filament is cooled by being moved back and forth in the cooling tubes. | `filament_cooling_moves` |
| `filament_change.cooling_start_speed` | number | mm/s | `2.2` | 0 to 5000 | filament | Cooling moves are gradually accelerating beginning at this speed. | `filament_cooling_initial_speed` |
| `filament_change.cooling_tube_length` | number | mm | `5` | 0 to 1000 | printer | Length of the cooling tube to limit space for cooling moves inside it. | `cooling_tube_length` |
| `filament_change.cooling_tube_position` | number | mm | `91.5` | 0 to 1000 | printer | Distance of the center-point of the cooling tube from the extruder tip. | `cooling_tube_retraction` |
| `filament_change.delay_after_unloading` | number | s | `0` | 0 to 100000 | filament | Time to wait after the filament is unloaded. | `filament_toolchange_delay` |
| `filament_change.extra_loading_distance` | number | mm | `-2` | -1000 to 1000 | printer | When set to zero, the distance the filament is moved from parking position during load is exactly the same as it was moved back during unload. | `extra_loading_move` |
| `filament_change.grab_length` | number, per tool | mm | `0` | 0 to 1000 | printer | Grab length. | `grab_length` |
| `filament_change.high_extruder_current` | switch |  | `false` |  | printer | It may be beneficial to increase the extruder motor current during the filament exchange sequence to allow for rapid ramming feed rates and to overcome resistance when loading a filament with an ugly shaped tip. | `high_current_on_filament_swap` |
| `filament_change.loading_speed` | number | mm/s | `28` | 0 to 5000 | filament | Speed used for loading the filament on the wipe tower. | `filament_loading_speed` |
| `filament_change.loading_start_speed` | number | mm/s | `3` | 0 to 5000 | filament | Speed used at the very beginning of loading phase. | `filament_loading_speed_start` |
| `filament_change.manual` | switch |  | `false` |  | printer | Enable this option to omit the custom Change filament G-code only at the beginning of the print. | `manual_filament_change` |
| `filament_change.parking_position` | number | mm | `92` | 0 to 1000 | printer | Distance of the extruder tip from the position where the filament is parked when unloaded. | `parking_pos_retraction` |
| `filament_change.stamping_distance` | number |  | `0` | 0 to 1000 | filament | If set to non-zero value, filament is moved toward the nozzle between the individual cooling moves ("stamping"). | `filament_stamping_distance` |
| `filament_change.stamping_speed` | number |  | `0` | 0 to 1000 | filament | Speed used for stamping. | `filament_stamping_loading_speed` |
| `filament_change.unloading_speed` | number | mm/s | `90` | 0 to 5000 | filament | Speed used for unloading the filament on the wipe tower (does not affect initial part of unloading just after ramming). | `filament_unloading_speed` |
| `filament_change.unloading_start_speed` | number | mm/s | `100` | 0 to 5000 | filament | Speed used for unloading the tip of the filament immediately after ramming. | `filament_unloading_speed_start` |

## filament_for

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `filament_for.bottom_surface` | whole number |  | `0` | 0 to 1000 | process | Filament to print bottom surface. | `bottom_surface_filament_id` |
| `filament_for.inner_wall` | whole number |  | `0` | 0 to 1000 | process | Filament to print inner walls. | `inner_wall_filament_id` |
| `filament_for.internal_solid_infill` | whole number |  | `0` | 0 to 1000 | process | Filament to print internal solid infill. | `internal_solid_filament_id` |
| `filament_for.object` | whole number |  | `0` | 0 to 1000 | project | Extruder. | `extruder` |
| `filament_for.outer_wall` | whole number |  | `0` | 0 to 1000 | process | Filament to print outer walls. | `outer_wall_filament_id` |
| `filament_for.prime_tower` | whole number |  | `0` | 0 to 1000 | process | The extruder to use when printing perimeter of the wipe tower. | `wipe_tower_filament` |
| `filament_for.sparse_infill` | whole number |  | `0` | 0 to 1000 | process | Filament to print internal sparse infill. | `sparse_infill_filament_id` |
| `filament_for.support` | whole number |  | `0` | 0 to 1000 | process | Filament to print support base and raft. | `support_filament` |
| `filament_for.support_interface` | whole number |  | `0` | 0 to 1000 | process | Filament to print support interface. | `support_interface_filament` |
| `filament_for.top_surface` | whole number |  | `0` | 0 to 1000 | process | Filament to print top surface. | `top_surface_filament_id` |

## flow

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `flow.adaptive_volumetric_speed` | switch |  | `false` |  | filament | When enabled, the extrusion flow is limited by the smaller of the fitted value (calculated from line width and layer height) and the user-defined maximum flow. | `filament_adaptive_volumetric_speed` |
| `flow.max_volumetric_speed` | number | mm³/s | `2` | 0 to 10000 | filament | This setting is the volume of filament that can be melted and extruded per second. | `filament_max_volumetric_speed` |
| `flow.pellet_coefficient` | number |  | `0.4157` | 0 to 1000000 | filament | Pellet flow coefficient is empirically derived and allows for volume calculation for pellet printers. | `pellet_flow_coefficient` |
| `flow.ratio` | number |  | `1` | 0 to 2 | filament | The material may have volumetric change after switching between molten and crystalline states. | `filament_flow_ratio` |
| `flow.volumetric_speed_coefficients` | numbers |  |  |  | filament | Max volumetric speed multinomial coefficients. | `volumetric_speed_coefficients` |

## flow_ratio

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `flow_ratio.bottom_surface` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for bottom solid infill. | `bottom_solid_infill_flow_ratio` |
| `flow_ratio.bridge` | number |  | `1` | 0 to 2 | process | This value governs the thickness of the external (visible) bridge layer. | `bridge_flow` |
| `flow_ratio.brim` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for brims. | `brim_flow_ratio` |
| `flow_ratio.first_layer` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material on the first layer for the extrusion path roles listed in this section. | `first_layer_flow_ratio` |
| `flow_ratio.gap_fill` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for filling the gaps. | `gap_fill_flow_ratio` |
| `flow_ratio.inner_wall` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for inner walls. | `inner_wall_flow_ratio` |
| `flow_ratio.internal_bridge` | number |  | `1` | 0 to 2 | process | This value governs the thickness of the internal bridge layer. | `internal_bridge_flow` |
| `flow_ratio.internal_solid_infill` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for internal solid infill. | `internal_solid_infill_flow_ratio` |
| `flow_ratio.outer_wall` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for outer walls. | `outer_wall_flow_ratio` |
| `flow_ratio.overall` | number |  | `1` | 0.01 to 2 | process | The material may have volumetric change after switching between molten and crystalline states. | `print_flow_ratio` |
| `flow_ratio.overhang` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for overhangs. | `overhang_flow_ratio` |
| `flow_ratio.per_feature` | switch |  | `false` |  | process | Change flow ratios for other extrusion path types. | `set_other_flow_ratios` |
| `flow_ratio.sparse_infill` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for sparse infill. | `sparse_infill_flow_ratio` |
| `flow_ratio.support` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for support. | `support_flow_ratio` |
| `flow_ratio.support_interface` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for the support interface. | `support_interface_flow_ratio` |
| `flow_ratio.top_surface` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for top solid infill. | `top_solid_infill_flow_ratio` |

## flush

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `flush.fast_temperature` | whole number | ℃ | `0` | 0 to 1500 | filament | Flush temperature used in fast purge mode. | `filament_flush_temp_fast` |
| `flush.into_infill` | switch |  | `false` |  | process | Purging after filament change will be done inside objects' infills. | `flush_into_infill` |
| `flush.into_object` | switch |  | `false` |  | process | This object will be used to purge the nozzle after a filament change to save filament and decrease the print time. | `flush_into_objects` |
| `flush.into_support` | switch |  | `true` |  | process | Purging after filament change will be done inside objects' support. | `flush_into_support` |
| `flush.nozzle_dataset` | whole number |  | `0` | -1000 to 1000 | printer | Number of the table of measured purge volumes that suits the nozzle. | `nozzle_flush_dataset` |
| `flush.temperature` | whole number | ℃ | `0` | 0 to 1500 | filament | Temperature when flushing filament. | `filament_flush_temp` |
| `flush.volumetric_speed` | number | mm³/s | `0` | 0 to 200 | filament | Volumetric speed when flushing filament. | `filament_flush_volumetric_speed` |

## fuzzy_skin

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `fuzzy_skin.feature_size` | number | mm | `1` | 0.1 to 500 | process | The base size of the coherent noise features, in mm. | `fuzzy_skin_scale` |
| `fuzzy_skin.layers_between_ripple_offsets` | whole number |  | `1` | 1 to 100000 | process | Specifies how many consecutive layers share the same ripple phase before the offset is applied. | `fuzzy_skin_layers_between_ripple_offset` |
| `fuzzy_skin.mode` | choice |  | `"displacement"` |  | process | Fuzzy skin generation mode. One of `displacement`, `extrusion`, `combined`. | `fuzzy_skin_mode` |
| `fuzzy_skin.noise` | choice |  | `"classic"` |  | process | Noise type to use for fuzzy skin generation. One of `classic`, `perlin`, `billow`, `ridged_multi`, `voronoi`, `ripple`. | `fuzzy_skin_noise_type` |
| `fuzzy_skin.octaves` | whole number |  | `4` | 1 to 10 | process | The number of octaves of coherent noise to use. | `fuzzy_skin_octaves` |
| `fuzzy_skin.on_first_layer` | switch |  | `false` |  | process | Whether to apply fuzzy skin on the first layer. | `fuzzy_skin_first_layer` |
| `fuzzy_skin.persistence` | number |  | `0.5` | 0.01 to 1 | process | The decay rate for higher octaves of the coherent noise. | `fuzzy_skin_persistence` |
| `fuzzy_skin.point_distance` | number | mm | `0.3` | 0.01 to 5 | process | The average distance between the random points introduced on each line segment. | `fuzzy_skin_point_distance` |
| `fuzzy_skin.ripple_offset` | percentage | % | `"50%"` | 0 to 100 | process | Shifts the ripple phase forward along the print path by the specified percentage of a wavelength each layer period. | `fuzzy_skin_ripple_offset` |
| `fuzzy_skin.ripples_per_layer` | whole number |  | `15` | 1 to 100000 | process | Controls how many full cycles of ripples will be added per layer. | `fuzzy_skin_ripples_per_layer` |
| `fuzzy_skin.thickness` | number | mm | `0.2` | 0 to 2 | process | The width of jittering: it’s recommended to keep this lower than the outer wall line width. | `fuzzy_skin_thickness` |
| `fuzzy_skin.walls` | choice |  | `"disabled"` |  | process | This setting makes the toolhead randomly jitter while printing walls so that the surface has a rough textured look. One of `painted_only`, `contour`, `hole`, `contour_and_hole`, `all_walls`, `disabled`. | `fuzzy_skin` |

## gap_fill

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `gap_fill.min_length` | number | mm | `0` | -1000 to 1000 | process | Don't print gap fill with a length is smaller than the threshold specified (in mm). | `filter_out_gap_fill` |
| `gap_fill.surfaces` | choice |  | `"nowhere"` |  | process | Enables gap fill for the selected solid surfaces. One of `everywhere`, `top_and_bottom`, `nowhere`. | `gap_fill_target` |

## gcode

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `gcode.before_layer_change` | G-code |  |  |  | printer | This G-code is inserted at every layer change before the Z lift. | `before_layer_change_gcode` |
| `gcode.between_objects` | G-code |  |  |  | printer | Insert G-code between objects. | `printing_by_object_gcode` |
| `gcode.clumping_detection` | G-code |  |  |  | printer | Clumping detection G-code. | `wrapping_detection_gcode` |
| `gcode.custom` | G-code |  |  |  | printer | This G-code will be used as a custom code. | `template_custom_gcode` |
| `gcode.end` | G-code |  | *long* |  | printer | Add end G-code when finishing the entire print. | `machine_end_gcode` |
| `gcode.filament_change` | G-code |  |  |  | printer | This G-code is inserted when filament is changed, including T commands to trigger tool change. | `change_filament_gcode` |
| `gcode.filament_end` | G-code |  | `" "` |  | filament | Add end G-code when finishing the printing of this filament. | `filament_end_gcode` |
| `gcode.filament_role_change` | G-code |  |  |  | filament | This G-code is inserted when the extrusion role is changed for the active filament. | `filament_change_extrusion_role_gcode` |
| `gcode.filament_start` | G-code |  | `" "` |  | filament | G-code added when the printer starts using this filament. | `filament_start_gcode` |
| `gcode.file_header` | G-code |  |  |  | printer | G-code written at the very top of the output file, before any other content. | `file_start_gcode` |
| `gcode.flavor` | choice |  | `"marlin_legacy"` |  | printer | What kind of G-code the printer is compatible with. One of `marlin_legacy`, `klipper`, `reprap_firmware`, `repetier`, `marlin_2`, `reprap_sprinter`, `teacup`, `makerware`, `sailfish`, `mach3`, `machinekit`, `smoothie`, `no_extrusion`. | `gcode_flavor` |
| `gcode.layer_change` | G-code |  |  |  | printer | This G-code is inserted at every layer change after the Z lift. | `layer_change_gcode` |
| `gcode.pause` | G-code |  |  |  | printer | This G-code will be used as a code for the pause print. | `machine_pause_gcode` |
| `gcode.process_role_change` | G-code |  |  |  | process | This G-code is inserted when the extrusion role is changed. | `process_change_extrusion_role_gcode` |
| `gcode.role_change` | G-code |  |  |  | printer | This G-code is inserted when the extrusion role is changed. | `change_extrusion_role_gcode` |
| `gcode.start` | G-code |  | *long* |  | printer | G-code added when starting a print. | `machine_start_gcode` |
| `gcode.timelapse` | G-code |  |  |  | printer | Timelapse G-code. | `time_lapse_gcode` |

## independent_extruders

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `independent_extruders.carriage_margin` | number | mm | `0` | 0 to 200 | printer | Non-blocking advisory clearance strip (mm) drawn inside the primary zone at each carriage boundary. | `imex_carriage_margin` |
| `independent_extruders.enabled` | switch |  | `false` |  | printer | Enable parallel printing for printers with multiple independent carriages (IDEX, IQEX, and similar). | `is_imex` |
| `independent_extruders.firmware_managed_zones` | switch |  | `false` |  | printer | When enabled, the slicer emits G-code with the primary zone's contents centered on bed origin (0,0). | `imex_firmware_managed_zones` |
| `independent_extruders.first_tool_position` | choice |  | `"front_left"` |  | printer | Physical position on the bed where tool T1 is located. One of `front_left`, `front_right`, `rear_left`, `rear_right`. | `imex_tool_layout` |
| `independent_extruders.gantry_count` | whole number |  | `1` | 1 to 2 | printer | Number of independent Y-axis gantries. | `imex_gantry_count` |
| `independent_extruders.head_filament_map` | text |  |  |  | process | Per-plate override mapping physical heads to filament slots (1-based). | `imex_head_filament_map` |
| `independent_extruders.mode` | text |  | `"primary"` |  | process | Name of the active IDEX/IQEX parallel print mode, or "primary" for single-carriage printing. | `imex_parallel_mode` |
| `independent_extruders.mode_active_tools` | text, list |  |  |  | printer | Tool role assignments for each mode. | `imex_mode_active_tools` |
| `independent_extruders.mode_gcode` | G-code, list |  |  |  | printer | G-code or macro call to inject at print start for each mode. | `imex_mode_gcodes` |
| `independent_extruders.mode_names` | text, list |  |  |  | printer | Display names for each user-defined IDEX/IQEX parallel print mode. | `imex_mode_names` |
| `independent_extruders.nozzle_clearance_x` | number | mm | `30` | 0 to 1000 | printer | Distance (mm) from the nozzle to the collision-side carriage edge in X. | `imex_nozzle_clearance_x` |
| `independent_extruders.nozzle_clearance_y` | number | mm | `30` | 0 to 1000 | printer | Distance (mm) from the nozzle to the collision-side carriage edge in Y. | `imex_nozzle_clearance_y` |
| `independent_extruders.tools_per_gantry` | whole number |  | `2` | 1 to 4 | printer | Number of independent toolheads per gantry along X. | `imex_tools_per_gantry` |
| `independent_extruders.zone_colors` | choice |  | `"standard"` |  | printer | Color theme for IDEX/IQEX bed zone visualization. One of `standard`, `deuteranopia`, `tritanopia`, `high_contrast`. | `imex_viz_theme` |

## input_shaping

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `input_shaping.damping_x` | number |  | `0.1` | 0 to 1 | printer | Damping ratio for the X axis input shaper. | `input_shaping_damp_x` |
| `input_shaping.damping_y` | number |  | `0.1` | 0 to 1 | printer | Damping ratio for the Y axis input shaper. | `input_shaping_damp_y` |
| `input_shaping.frequency_x` | number | Hz | `0` | 0 to 1000 | printer | Resonant frequency for the X axis input shaper. | `input_shaping_freq_x` |
| `input_shaping.frequency_y` | number | Hz | `0` | 0 to 1000 | printer | Resonant frequency for the Y axis input shaper. | `input_shaping_freq_y` |
| `input_shaping.type` | choice |  | `"default"` |  | printer | Choose the input shaper algorithm. One of `default`, `mzv`, `zv`, `zvd`, `zvdd`, `zvddd`, `ei`, `ei2`, `two_hump_ei`, `ei3`, `three_hump_ei`, `daa`, `disabled`. | `input_shaping_type` |
| `input_shaping.write_to_gcode` | switch |  | `false` |  | printer | Override firmware input shaping settings. | `input_shaping_emit` |

## interlocking

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `interlocking.beam_layers` | whole number |  | `2` | 1 to 1000 | process | The height of the beams of the interlocking structure, measured in number of layers. | `interlocking_beam_layer_count` |
| `interlocking.beam_width` | number | mm | `0.8` | 0.1 to 50 | process | The width of the interlocking structure beams. | `interlocking_beam_width` |
| `interlocking.boundary_avoidance` | whole number |  | `2` | 0 to 100 | process | The distance from the outside of a model where interlocking structures will not be generated, measured in cells. | `interlocking_boundary_avoidance` |
| `interlocking.depth` | whole number |  | `2` | 1 to 100 | process | The distance from the boundary between filaments to generate interlocking structure, measured in cells. | `interlocking_depth` |
| `interlocking.direction` | number | ° | `22.5` | 0 to 360 | process | Orientation of interlock beams. | `interlocking_orientation` |
| `interlocking.enabled` | switch |  | `false` |  | process | Generate interlocking beam structure at the locations where different filaments touch. | `interlocking_beam` |

## internal_bridge

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `internal_bridge.density` | percentage | % | `"100%"` | 10 to 125 | process | Controls the density (spacing) of internal bridge lines. | `internal_bridge_density` |
| `internal_bridge.direction` | number | ° | `0` | 0 to 180 | process | Internal Bridging angle override. | `internal_bridge_angle` |
| `internal_bridge.filter` | choice |  | `"full"` |  | process | This option can help reduce pillowing on top surfaces in heavily slanted or curved models. One of `full`, `limited`, `none`. | `dont_filter_internal_bridges` |
| `internal_bridge.thick` | switch |  | `true` |  | process | If enabled, internal bridge extrusion uses a line height equal to the nozzle diameter. | `thick_internal_bridges` |

## ironing

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `ironing.direction` | number | ° | `0` | 0 to 359 | process | The angle of ironing lines offset from the top surface. | `ironing_angle` |
| `ironing.expansion` | number | mm | `0` | -100 to 100 | process | Expand or contract the ironing area. | `ironing_expansion` |
| `ironing.fixed_direction` | switch |  | `false` |  | process | Use a fixed absolute angle for ironing. | `ironing_angle_fixed` |
| `ironing.flow` | percentage | % | `"10%"` | 0 to 100 | filament, process | This is the amount of material to be extruded during ironing. | `ironing_flow`, `filament_ironing_flow` |
| `ironing.inset` | number | mm | `0` | 0 to 100 | filament, process | The distance to keep from the edges. | `ironing_inset`, `filament_ironing_inset` |
| `ironing.line_spacing` | number | mm | `0.1` | 0 to 1 | filament, process | This is the distance between the lines used for ironing. | `ironing_spacing`, `filament_ironing_spacing` |
| `ironing.pattern` | choice |  | `"rectilinear"` |  | process | The pattern that will be used when ironing. One of `monotonic`, `monotonic_line`, `rectilinear`, `aligned_rectilinear`, `zig_zag`, `cross_zag`, `locked_zag`, `line`, `grid`, `triangles`, `tri_hexagon`, `cubic`, `adaptive_cubic`, `quarter_cubic`, `support_cubic`, `lightning`, `honeycomb`, `honeycomb_3d`, `lateral_honeycomb`, `lateral_lattice`, `cross_hatch`, `tpms_d`, `tpms_fk`, `gyroid`, `concentric`, `spiral_inset`, `hilbert_curve`, `archimedean_chords`, `octagram_spiral`. | `ironing_pattern` |
| `ironing.speed` | number | mm/s | `20` | 1 to 5000 | filament, process | This is the print speed for ironing lines. | `ironing_speed`, `filament_ironing_speed` |
| `ironing.type` | choice |  | `"none"` |  | process | Ironing uses a small flow to print at the same height of a surface to make flat surfaces smoother. One of `none`, `top`, `topmost`, `solid`. | `ironing_type` |

## jerk

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `jerk.default` | number | mm/s | `0` | 0 to 5000 | process | Default jerk. | `default_jerk` |
| `jerk.first_layer` | number | mm/s | `9` | 0 to 5000 | process | Jerk for the first layer. | `initial_layer_jerk` |
| `jerk.first_layer_travel` | number or percentage | mm/s | `"100%"` | 0 to 5000 | process | Travel jerk of first layer. | `initial_layer_travel_jerk` |
| `jerk.infill` | number | mm/s | `9` | 0 to 5000 | process | Jerk for infill. | `infill_jerk` |
| `jerk.inner_wall` | number | mm/s | `9` | 0 to 5000 | process | Jerk of inner walls. | `inner_wall_jerk` |
| `jerk.junction_deviation` | number | mm | `0` | 0 to 0.3 | process | Marlin Firmware Junction Deviation (replaces the traditional XY Jerk setting). | `default_junction_deviation` |
| `jerk.outer_wall` | number | mm/s | `9` | 0 to 5000 | process | Jerk of outer walls. | `outer_wall_jerk` |
| `jerk.top_surface` | number | mm/s | `9` | 0 to 5000 | process | Jerk for top surface. | `top_surface_jerk` |
| `jerk.travel` | number | mm/s | `12` | 0 to 5000 | process | Jerk for travel. | `travel_jerk` |

## layer

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `layer.first_layer_height` | number | mm | `0.2` | 0 to 100 | process | Height of the first layer. | `initial_layer_print_height` |
| `layer.height` | number | mm | `0.2` | 0 to 100 | process | This is the height for each layer. | `layer_height` |
| `layer.max_height` | number, per tool | mm | `0` | 0 to 100 | printer | The highest printable layer height for the extruder. | `max_layer_height` |
| `layer.min_height` | number, per tool | mm | `0.07` | 0 to 100 | printer | The lowest printable layer height for the extruder. | `min_layer_height` |
| `layer.mixed_color_sublayers` | switch |  | `false` |  | process | Enable mixed color sublayer splitting. | `enable_mixed_color_sublayer` |
| `layer.precise_z` | switch |  | `false` |  | process | Enable this to get precise Z height of object after slicing. | `precise_z_height` |

## limits

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `limits.bed_mass_y` | number | g | `0` | 0 to 10000000 | printer | The machine bed mass load of Y axis. | `machine_bed_mass_Y` |
| `limits.max_acceleration.e` | number | mm/s² | `5000` | 0 to 1000000 | printer | Maximum acceleration of the E axis. | `machine_max_acceleration_e` |
| `limits.max_acceleration.extruding` | number | mm/s² | `1500` | 0 to 1000000 | printer | Maximum acceleration for extruding (M204 P). | `machine_max_acceleration_extruding` |
| `limits.max_acceleration.retracting` | number | mm/s² | `1500` | 0 to 1000000 | printer | Maximum acceleration for retracting (M204 R). | `machine_max_acceleration_retracting` |
| `limits.max_acceleration.travel` | number | mm/s² | `0` | 0 to 1000000 | printer | Maximum acceleration for travel (M204 T), it only applies to Marlin 2. | `machine_max_acceleration_travel` |
| `limits.max_acceleration.x` | number | mm/s² | `1000` | 0 to 1000000 | printer | Maximum acceleration of the X axis. | `machine_max_acceleration_x` |
| `limits.max_acceleration.y` | number | mm/s² | `1000` | 0 to 1000000 | printer | Maximum acceleration of the Y axis. | `machine_max_acceleration_y` |
| `limits.max_acceleration.z` | number | mm/s² | `500` | 0 to 1000000 | printer | Maximum acceleration of the Z axis. | `machine_max_acceleration_z` |
| `limits.max_force_y` | number | N | `0` | 0 to 10000000 | printer | The allowed maximum output force of Y axis. | `machine_max_force_Y` |
| `limits.max_jerk.e` | number | mm/s | `2.5` | 0 to 100000 | printer | Maximum jerk of the E axis. | `machine_max_jerk_e` |
| `limits.max_jerk.x` | number | mm/s | `10` | 0 to 100000 | printer | Maximum jerk of the X axis. | `machine_max_jerk_x` |
| `limits.max_jerk.y` | number | mm/s | `10` | 0 to 100000 | printer | Maximum jerk of the Y axis. | `machine_max_jerk_y` |
| `limits.max_jerk.z` | number | mm/s | `0.2` | 0 to 100000 | printer | Maximum jerk of the Z axis. | `machine_max_jerk_z` |
| `limits.max_junction_deviation` | number | mm | `0.01` | 0 to 0.3 | printer | Maximum junction deviation (M205 J, only apply if JD > 0 for Marlin Firmware. | `machine_max_junction_deviation` |
| `limits.max_printed_mass` | number | g | `0` | 0 to 10000000 | printer | The allowed max printed mass on a plate. | `machine_max_printed_mass` |
| `limits.max_speed.e` | number | mm/s | `120` | 0 to 100000 | printer | Maximum speed of the E axis. | `machine_max_speed_e` |
| `limits.max_speed.x` | number | mm/s | `500` | 0 to 100000 | printer | Maximum speed of the X axis. | `machine_max_speed_x` |
| `limits.max_speed.y` | number | mm/s | `500` | 0 to 100000 | printer | Maximum speed of the Y axis. | `machine_max_speed_y` |
| `limits.max_speed.z` | number | mm/s | `12` | 0 to 100000 | printer | Maximum speed of the Z axis. | `machine_max_speed_z` |
| `limits.min_extruding_speed` | number, list | mm/s | `[0, 0]` | 0 to 5000 | printer | Minimum speed for extruding (M205 S). | `machine_min_extruding_rate` |
| `limits.min_travel_speed` | number, list | mm/s | `[0, 0]` | 0 to 5000 | printer | Minimum travel speed (M205 T). | `machine_min_travel_rate` |
| `limits.write_to_gcode` | switch |  | `true` |  | printer | If enabled, the machine limits will be emitted to G-code file. | `emit_machine_limits_to_gcode` |

## line_width

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `line_width.bridge` | number or percentage | mm | `"100%"` | 0 to 100 | process | Line width of the Bridge. 0 stands for `line_width.default`. | `bridge_line_width` |
| `line_width.default` | number or percentage | mm | `0` | 0 to 1000 | process | Default line width if other line widths are set to 0. | `line_width` |
| `line_width.first_layer` | number or percentage | mm | `0` | 0 to 1000 | process | Line width of the first layer. 0 stands for `line_width.default`. | `initial_layer_line_width` |
| `line_width.inner_wall` | number or percentage | mm | `0` | 0 to 1000 | process | Line width of inner wall. 0 stands for `line_width.default`. | `inner_wall_line_width` |
| `line_width.internal_solid_infill` | number or percentage | mm | `0` | 0 to 1000 | process | Line width of internal solid infill. 0 stands for `line_width.default`. | `internal_solid_infill_line_width` |
| `line_width.outer_wall` | number or percentage | mm | `0` | 0 to 1000 | process | Line width of outer wall. 0 stands for `line_width.default`. | `outer_wall_line_width` |
| `line_width.sparse_infill` | number or percentage | mm | `0` | 0 to 1000 | process | Line width of internal sparse infill. 0 stands for `line_width.default`. | `sparse_infill_line_width` |
| `line_width.support` | number or percentage | mm | `0` | 0 to 1000 | process | Line width of support. 0 stands for `line_width.default`. | `support_line_width` |
| `line_width.top_surface` | number or percentage | mm | `0` | 0 to 1000 | process | Line width for top surfaces. 0 stands for `line_width.default`. | `top_surface_line_width` |

## material

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `material.adhesiveness` | whole number |  | `0` | 0 to 100000 | filament | Filament category. | `filament_adhesiveness_category` |
| `material.color` | text |  |  |  | filament | Default filament color. | `default_filament_colour` |
| `material.density` | number | g/cm³ | `0` | 0 to 1000000 | filament | Filament density, for statistical purposes only. | `filament_density` |
| `material.diameter` | number | mm | `1.75` | 0 to 100 | filament | Filament diameter is used to calculate extrusion variables in G-code, so it is important that this is accurate and precise. | `filament_diameter` |
| `material.extruder_compatibility` | whole number |  | `0` | 0 to 2147483647 | filament | A single 32-bit int encoding the compatibility level of a filament across all extruders (up to 10). | `filament_extruder_compatibility` |
| `material.for_support` | switch |  | `false` |  | filament | Support material is commonly used to print supports and support interfaces. | `filament_is_support` |
| `material.min_nozzle_hardness` | whole number |  | `0` | 0 to 500 | filament | Minimum HRC of nozzle required to print the filament. | `required_nozzle_HRC` |
| `material.price` | number | money/kg | `0` | 0 to 1000000 | filament | Filament price, for statistical purposes only. | `filament_cost` |
| `material.printable_extruders` | whole number |  | `3` | 0 to 2147483647 | filament | The filament is printable in extruder. | `filament_printable` |
| `material.shrinkage_xy` | percentage | % | `"100%"` | 50 to 150 | filament | Enter the shrinkage percentage that the filament will get after cooling (94% if you measure 94mm instead of 100mm). | `filament_shrink` |
| `material.shrinkage_z` | percentage | % | `"100%"` | 50 to 150 | filament | Enter the shrinkage percentage that the filament will get after cooling (94% if you measure 94mm instead of 100mm). | `filament_shrinkage_compensation_z` |
| `material.soluble` | switch |  | `false` |  | filament | Soluble material is commonly used to print supports and support interfaces. | `filament_soluble` |
| `material.type` | text |  | `"PLA"` |  | filament | Filament material type. | `filament_type` |
| `material.vendor` | text |  | `"(Undefined)"` |  | filament | Vendor of filament. | `filament_vendor` |

## mixed_filament

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `mixed_filament.components` | text, list |  | `[""]` |  | project | Comma-separated 1-based indices of component filaments, e.g. "1,3". | `filament_mixed_components` |
| `mixed_filament.enabled` | switch, list |  | `[false]` |  | project | Whether this filament slot is a mixed filament composed of multiple physical filaments. | `filament_is_mixed` |
| `mixed_filament.gradient.curve` | text, list |  | `[""]` |  | project | Optional Photoshop-style custom curve mapping Z progress to the first component ratio. | `filament_mixed_gradient_curve` |
| `mixed_filament.gradient.enabled` | switch, list |  | `[false]` |  | project | Enable Z-direction gradient mode for mixed filament sub-layers. | `filament_mixed_gradient` |
| `mixed_filament.gradient.per_part` | switch, list |  | `[false]` |  | project | When gradient mode is enabled, apply the gradient to each part of an assembly independently rather than treating the whole assembly as one Z range. | `filament_mixed_gradient_per_part` |
| `mixed_filament.gradient.range` | text, list |  | `[""]` |  | project | Start and end ratios for the first component in gradient mode. | `filament_mixed_gradient_range` |
| `mixed_filament.sublayer_ratios` | text, list |  | `[""]` |  | project | Comma-separated ratio values summing to 1.0, e.g. "0.7,0.3". | `filament_mixed_sublayer_ratios` |

## motion

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `motion.kinematics` | choice |  | `"undefined"` |  | printer | The physical arrangement and components of a printing device. One of `undefined`, `core_xy`, `i3`, `h_bot`, `delta`. | `printer_structure` |

## multi_material

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `multi_material.max_region_width` | number | mm | `0` | 0 to 1000 | process | Maximum width of a segmented region. | `mmu_segmented_region_max_width` |
| `multi_material.prime_all_extruders` | switch |  | `false` |  | process | If enabled, all printing extruders will be primed at the front edge of the print bed at the start of the print. | `single_extruder_multi_material_priming` |
| `multi_material.region_interlocking_depth` | number | mm | `0` | 0 to 1000 | process | Interlocking depth of a segmented region. | `mmu_segmented_region_interlocking_depth` |
| `multi_material.single_extruder` | switch |  | `true` |  | printer | Use single nozzle to print multi filament. | `single_extruder_multi_material` |

## notes

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `notes.filament` | text |  |  |  | filament | You can put your notes regarding the filament here. | `filament_notes` |
| `notes.printer` | text |  |  |  | printer | You can put your notes regarding the printer here. | `printer_notes` |
| `notes.process` | text |  |  |  | process | You can put here your personal notes. | `notes` |

## nozzle

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `nozzle.cooling_rate` | number |  | `2` | -1000 to 1000 | printer | How fast the nozzle cools down, in °C per second. | `hotend_cooling_rate` |
| `nozzle.diameter` | number, per tool | mm | `0.4` | 0 to 100 | printer | The diameter of nozzle. | `nozzle_diameter` |
| `nozzle.flow` | choice, per tool |  | `"standard"` |  | project | Nozzle volume type for extruders. One of `standard`, `high`, `hybrid`, `tpu_high`, `e3d_high`, `extra_high`. | `nozzle_volume_type` |
| `nozzle.hardness` | whole number | HRC | `0` | 0 to 500 | printer | The nozzle's hardness. | `nozzle_hrc` |
| `nozzle.heating_rate` | number |  | `2` | -1000 to 1000 | printer | How fast the nozzle heats up, in °C per second. | `hotend_heating_rate` |
| `nozzle.height` | number | mm | `2.5` | 0 to 1000 | printer | The height of nozzle tip. | `nozzle_height` |
| `nozzle.inventory` | text, per tool |  |  |  | project | Physical nozzle counts per extruder, keyed by nozzle volume type. | `extruder_nozzle_stats` |
| `nozzle.material` | choice |  | `"undefined"` |  | printer | The metallic material of the nozzle: This determines the abrasive resistance of the nozzle and what kind of filament can be printed. One of `undefined`, `hardened_steel`, `stainless_steel`, `tungsten_carbide`, `brass`. | `nozzle_type` |
| `nozzle.preheating` | switch |  | `false` |  | printer | Whether a nozzle is heated before its next use, so that the print does not have to wait for it. | `enable_pre_heating` |
| `nozzle.volume` | number | mm³ | `0` | 0 to 100000 | printer | Volume of nozzle between the filament cutter and the end of the nozzle. | `nozzle_volume` |

## ooze_prevention

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `ooze_prevention.enabled` | switch |  | `false` |  | process | This option will drop the temperature of the inactive extruders to prevent oozing. | `ooze_prevention` |
| `ooze_prevention.preheat_steps` | whole number |  | `1` | 1 to 10 | process | Insert multiple preheat commands (e.g. M104.1). | `preheat_steps` |
| `ooze_prevention.preheat_time` | number | s | `30` | 0 to 120 | process | To reduce the waiting time after tool change, Orca can preheat the next tool while the current tool is still in use. | `preheat_time` |
| `ooze_prevention.temperature_change` | whole number | ∆℃ | `-5` | -1500 to 1500 | process | Temperature difference to be applied when an extruder is not active. | `standby_temperature_delta` |

## output

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `output.arc_fitting` | choice |  | `"disabled"` |  | process | Fit G2 and G3 arc moves to the toolpaths. One of `disabled`, `enabled`, `sparse_infill`. | `enable_arc_fitting` |
| `output.as_3mf` | switch |  | `false` |  | printer | Enable this if the printer accepts a 3MF file as the print job. | `use_3mf` |
| `output.comments` | switch |  | `false` |  | process | Enable this to get a commented G-code file, with each line explained by a descriptive text. | `gcode_comments` |
| `output.exclude_object.enabled` | switch |  | `false` |  | process | Enable this option to add EXCLUDE OBJECT command in G-code. | `exclude_object` |
| `output.exclude_object.tolerance` | number | mm | `0.1` | 0 to 5 | process | Maximum deviation of the object outline written to EXCLUDE_OBJECT_DEFINE from the original outline. | `exclude_object_tolerance` |
| `output.filename_format` | text |  | *long* |  | process | Users can decide project file names when exporting. | `filename_format` |
| `output.high_precision` | switch |  | `false` |  | process | Write X, Y, Z, I and J with 4 decimal places instead of 3, and E with 6 instead of 5, to reduce rounding errors in the G-code. | `high_precision_gcode` |
| `output.label_objects` | switch |  | `true` |  | process | Enable this to add comments into the G-code labeling print moves with what object they belong to, which is useful for the Octoprint CancelObject plug-in. | `gcode_label_objects` |
| `output.line_numbers` | switch |  | `false` |  | process | Enable this to add line number(Nx) at the beginning of each G-code line. | `gcode_add_line_number` |
| `output.omit_remaining_time` | switch |  | `false` |  | printer | Disable generating of the M73: Set remaining print time in the final G-code. | `disable_m73` |
| `output.omit_settings` | switch |  | `false` |  | printer | Do not write the CONFIG_BLOCK (slicer configuration key/value pairs) into the G-code file. | `gcode_skip_config_block` |
| `output.post_processing_scripts` | text, list |  |  |  | process | If you want to process the output G-code through custom scripts, just list their absolute paths here. | `post_process` |
| `output.power_loss_recovery` | choice |  | `"printer_configuration"` |  | printer | Choose how to control power loss recovery. One of `printer_configuration`, `enabled`, `disabled`. | `enable_power_loss_recovery` |
| `output.relative_extrusion` | switch |  | `true` |  | printer | Relative extrusion is recommended when using "label_objects" option. | `use_relative_e_distances` |
| `output.scan_first_layer` | switch |  | `false` |  | printer | Enable this to allow the camera on the printer to check the quality of the first layer. | `scan_first_layer` |
| `output.thumbnail_format` | choice |  | `"png"` |  | printer | Format of G-code thumbnails: PNG for best quality, JPG for smallest size, QOI for low memory firmware. One of `png`, `jpg`, `qoi`, `btt_tft`, `colpic`. | `thumbnails_format` |
| `output.thumbnails` | list of pictures |  | *long* |  | printer | Picture sizes to be stored into a .gcode and .sl1 / .sl1s files, in the following format: "XxY, XxY, ...". | `thumbnails` |

## overhang

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `overhang.extra_walls` | switch |  | `false` |  | process | Create additional perimeter paths over steep overhangs and areas where bridges cannot be anchored. | `extra_perimeters_on_overhangs` |
| `overhang.make_printable.enabled` | switch |  | `false` |  | process | Modify the geometry to print overhangs without support material. | `make_overhang_printable` |
| `overhang.make_printable.max_angle` | number | ° | `55` | 0 to 90 | process | Maximum angle of overhangs to allow after making more steep overhangs printable.90° will not change the model at all and allow any overhang, while 0 will replace all overhangs with conical material. | `make_overhang_printable_angle` |
| `overhang.make_printable.max_hole_area` | number | mm² | `0` | 0 to 10000 | process | Maximum area of a hole in the base of the model before it's filled by conical material. | `make_overhang_printable_hole_size` |
| `overhang.reversal.enabled` | switch |  | `false` |  | process | Extrude perimeters that have a part over an overhang in the reverse direction on even layers. | `overhang_reverse` |
| `overhang.reversal.inner_walls_only` | switch |  | `false` |  | process | Apply the reverse perimeters logic only on internal perimeters. | `overhang_reverse_internal_only` |
| `overhang.reversal.threshold` | number or percentage | mm | `"50%"` | 0 to 1000 | process | Number of mm the overhang need to be for the reversal to be considered useful. | `overhang_reverse_threshold` |

## parallel_printheads

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `parallel_printheads.count` | whole number |  | `1` | 1 to 4 | printer | Set the number of parallel printheads for machines like OrangeStorm Giga printer. | `parallel_printheads_count` |
| `parallel_printheads.excluded_areas` | outline, list |  |  |  | printer | Ordered list of bed exclude areas by parallel printhead count. | `parallel_printheads_bed_exclude_areas` |

## polyhole

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `polyhole.enabled` | switch |  | `false` |  | process | Search for almost-circular holes that span more than one layer and convert the geometry to polyholes. | `hole_to_polyhole` |
| `polyhole.max_edges` | whole number |  | `50` | 3 to 1000 | process | Maximum number of polyhole edges. | `hole_to_polyhole_max_edges` |
| `polyhole.threshold` | number or percentage | mm | `0.01` | -1000 to 1000 | process | Maximum defection of a point to the estimated radius of the circle. | `hole_to_polyhole_threshold` |
| `polyhole.twisted` | switch |  | `true` |  | process | Rotate the polyhole every layer. | `hole_to_polyhole_twisted` |

## pressure_advance

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `pressure_advance.adaptive.bridge_value` | number |  | `0` | -1000 to 2 | filament | Static pressure advance value for bridges. | `adaptive_pressure_advance_bridges` |
| `pressure_advance.adaptive.enabled` | switch |  | `false` |  | filament | With increasing print speeds (and hence increasing volumetric flow through the nozzle) and increasing accelerations, it has been observed that the effective PA value typically decreases. | `adaptive_pressure_advance` |
| `pressure_advance.adaptive.model` | list of three numbers each |  | `[[0, 0, 0], [0, 0, 0]]` |  | filament | Add sets of pressure advance (PA) values, the volumetric flow speeds and accelerations they were measured at, separated by a comma. | `adaptive_pressure_advance_model` |
| `pressure_advance.adaptive.within_features` | switch |  | `false` |  | filament | Enable adaptive PA whenever there are flow changes in a feature, such as line width changes in a corner or overhangs. | `adaptive_pressure_advance_overhangs` |
| `pressure_advance.enabled` | switch |  | `false` |  | filament | Enable pressure advance, auto calibration result will be overwritten once enabled. | `enable_pressure_advance` |
| `pressure_advance.value` | number |  | `0.02` | -1000 to 2 | filament | Pressure advance (Klipper) AKA Linear advance factor (Marlin). | `pressure_advance` |

## prime_tower

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `prime_tower.brim_width` | number | mm | `3` | -1 to 100 | process | Brim width of prime tower, negative number means auto calculated width based on the height of prime tower. | `prime_tower_brim_width` |
| `prime_tower.change_tools_on_tower` | switch |  | `false` |  | printer | Force the toolhead to travel to the wipe tower before issuing the tool change command (Tx). | `tool_change_on_wipe_tower` |
| `prime_tower.combine_sparse_layers` | switch |  | `false` |  | process | If enabled, consecutive layers on which the prime tower has no filament change are printed as a single thicker tower layer instead of one thin layer each, the same way infill combination merges sparse infill. | `wipe_tower_sparse_layers_combination` |
| `prime_tower.cone_angle` | number | ° | `30` | 0 to 90 | process | Angle at the apex of the cone that is used to stabilize the wipe tower. | `wipe_tower_cone_angle` |
| `prime_tower.enabled` | switch |  | `false` |  | process | The wiping tower can be used to clean up residue on the nozzle and stabilize the chamber pressure inside the nozzle in order to avoid appearance defects when printing objects. | `enable_prime_tower` |
| `prime_tower.extra_rib_length` | number | mm | `0` | -1000 to 300 | process | Positive values can increase the size of the rib wall, while negative values can reduce the size. | `wipe_tower_extra_rib_length` |
| `prime_tower.fillet_wall` | switch |  | `true` |  | process | The wall of prime tower will fillet. | `wipe_tower_fillet_wall` |
| `prime_tower.flat_ironing` | switch |  | `false` |  | process | Iron a patch of the prime tower where a new filament begins, so that the nozzle comes out of it clean. | `prime_tower_flat_ironing` |
| `prime_tower.infill_gap` | percentage | % | `"150%"` | 100 to 1000 | process | Infill gap. | `prime_tower_infill_gap` |
| `prime_tower.interface.cool_down` | switch |  | `false` |  | process | When interface-layer temperature boost is active, set the nozzle back to print temperature at the start of the prime tower so it cools down during the tower. | `enable_tower_interface_cooldown_during_tower` |
| `prime_tower.interface.enabled` | switch |  | `false` |  | process | Enable optimized prime tower interface behavior when different materials meet. | `enable_tower_interface_features` |
| `prime_tower.interface.pre_extrusion_distance` | number | mm | `10` | 0 to 1000 | filament | Pre-extrusion distance for prime tower interface layer (where different materials meet). | `filament_tower_interface_pre_extrusion_dist` |
| `prime_tower.interface.pre_extrusion_length` | number | mm | `0` | 0 to 1000 | filament | Pre-extrusion length for prime tower interface layer (where different materials meet). | `filament_tower_interface_pre_extrusion_length` |
| `prime_tower.interface.purge_length` | number | mm | `20` | 0 to 1000 | filament | Purge length for prime tower interface layer (where different materials meet). | `filament_tower_interface_purge_volume` |
| `prime_tower.interface.temperature` | whole number | ℃ | `-1` | -1 to 1000 | filament | Print temperature for prime tower interface layer (where different materials meet). | `filament_tower_interface_print_temp` |
| `prime_tower.internal_ribs` | switch |  | `false` |  | process | Enable internal ribs to increase the stability of the prime tower. | `prime_tower_enable_framework` |
| `prime_tower.ironing_area` | number | mm² | `4` | 0 to 10000 | filament | Ironing area for prime tower interface layer (where different materials meet). | `filament_tower_ironing_area` |
| `prime_tower.load_unload_volumes` | number, list |  | `[70, 70, 70, 70, 70, 70, 70, 70, 70, 70]` | -1000 to 1000 | process | This vector saves required volumes to change from/to each tool used on the wipe tower. | `wiping_volumes_extruders` |
| `prime_tower.max_bridge_length` | number | mm | `10` | -1000 to 1000 | process | Maximal distance between supports on sparse infill sections. | `wipe_tower_bridging` |
| `prime_tower.max_speed` | number | mm/s | `90` | 10 to 5000 | process | The maximum print speed when purging in the wipe tower and printing the wipe tower sparse layers. | `wipe_tower_max_purge_speed` |
| `prime_tower.min_purge` | number | mm³ | `15` | 0 to 10000 | filament | After a tool change, the exact position of the newly loaded filament inside the nozzle may not be known, and the filament pressure is likely not yet stable. | `filament_minimal_purge_on_wipe_tower` |
| `prime_tower.purge` | switch |  | `true` |  | printer | Purge remaining filament into prime tower. | `purge_in_prime_tower` |
| `prime_tower.purge_flow` | percentage | % | `"100%"` | 100 to 300 | process | Extra flow used for the purging lines on the wipe tower. | `wipe_tower_extra_flow` |
| `prime_tower.purge_line_spacing` | percentage | % | `"100%"` | 100 to 300 | process | Spacing of purge lines on the wipe tower. | `wipe_tower_extra_spacing` |
| `prime_tower.rib_width` | number | mm | `8` | 0 to 300 | process | Rib width is always less than half the prime tower side length. | `wipe_tower_rib_width` |
| `prime_tower.rotation_angle` | number | ° | `0` | -360000 to 360000 | process | Wipe tower rotation angle with respect to X axis. | `wipe_tower_rotation_angle` |
| `prime_tower.skip_points` | switch |  | `true` |  | process | The wall of prime tower will skip the start points of wipe path. | `prime_tower_skip_points` |
| `prime_tower.skip_sparse_layers` | switch |  | `false` |  | process | If enabled, the wipe tower will not be printed on layers with no tool changes. | `wipe_tower_no_sparse_layers` |
| `prime_tower.temperature_drop` | number | ℃ | `10` | -1000 to 1000 | filament | Temperature drop before entering the wipe tower. | `filament_cooling_before_tower` |
| `prime_tower.type` | choice |  | `"type2"` |  | printer | Choose the wipe tower implementation for multi-material prints. One of `type1`, `type2`. | `wipe_tower_type` |
| `prime_tower.wait_for_temperature` | switch |  | `false` |  | printer | Pick up the new tool without waiting for it to reach printing temperature, travel to the wipe tower, and wait for the temperature there, right before purging. | `wait_for_temp_on_wipe_tower` |
| `prime_tower.wall_type` | choice |  | `"rib"` |  | process | Wipe tower outer wall type. One of `rectangle`, `cone`, `rib`. | `wipe_tower_wall_type` |
| `prime_tower.width` | number | mm | `60` | 2 to 1000 | process | This is the width of prime towers. | `prime_tower_width` |

## prime_volume

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `prime_volume.default` | number | mm³ | `45` | 1 to 10000 | process | This is the volume of material to prime the extruder with on the tower. | `prime_volume` |
| `prime_volume.filament_change` | number | mm³ | `45` | 1 to 10000 | filament | The volume of material required to prime the extruder on the tower, excluding a hotend change. | `filament_prime_volume` |
| `prime_volume.hotend_change` | number | mm³ | `60` | 1 to 10000 | filament | The volume of material required to prime the extruder for a hotend change on the tower. | `filament_prime_volume_nc` |

## project

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `project.calibration_marks` | switch |  | `true` |  | project | Show auto-calibration marks. | `bbl_calib_mark_logo` |
| `project.cutter_path` | outline |  | `[[30, -3], [54, 245]]` |  | project | The start and end points which are from the cutter area to the excess chute. | `start_end_points` |
| `project.dynamic_filament_assignment` | switch |  | `false` |  | project | Enable dynamic filament mapping during print. | `enable_filament_dynamic_map` |
| `project.filament_assignment` | choice |  | `"auto_for_flush"` |  | project | Filament mapping mode used as plate param. One of `auto_for_flush`, `auto_for_match`, `manual`, `nozzle_manual`. | `filament_map_mode` |
| `project.filament_color_types` | text, list |  | `["1"]` |  | project | How the colors of each filament with several of them go together, in the numbers that Bambu Lab uses. | `filament_colour_type` |
| `project.filament_colors` | text |  | `"#F2754E"` |  | filament | Only used as a visual help on UI. | `filament_colour` |
| `project.filament_multi_colors` | text, list |  | `[""]` |  | project | All colors of each filament, separated by spaces. | `filament_multi_colour` |
| `project.filament_to_extruder` | whole number, list |  | `[1]` | -1 to 64 | project | Filament map to extruder. | `filament_map` |
| `project.filament_to_extruder_2` | whole number, list |  | `[1]` | -1 to 64 | project | Filament map to the index identified by extruder and nozzle_volume_type. | `filament_map_2` |
| `project.filament_to_nozzle` | whole number, list |  | `[1]` | -1000 to 1000 | project | The nozzle that prints each filament. | `filament_nozzle_map` |
| `project.filament_to_nozzle_flow` | whole number, list |  | `[0]` | -1000 to 1000 | project | The flow type of the nozzle that prints each filament. | `filament_volume_map` |
| `project.first_layer_filament_order` | whole number, list |  | `[0]` | 0 to 16 | project | First layer print sequence. | `first_layer_print_sequence` |
| `project.first_layer_filament_order_mode` | choice |  | `"auto"` |  | project | First layer filament sequence. One of `auto`, `custom`. | `first_layer_sequence_choice` |
| `project.flush_fast_multiplier` | number, per tool |  | `1.2` | 0 to 1000 | project | The flush multiplier used in fast purge mode. | `flush_multiplier_fast` |
| `project.flush_load_unload_volumes` | number, list |  | `[140, 140, 140, 140, 140, 140, 140, 140]` | 0 to 100000 | project | Purging volumes - load/unload volumes. | `flush_volumes_vector` |
| `project.flush_multiplier` | number, per tool |  | `0.3` | 0 to 1000 | project | The actual flushing volumes is equal to the flush multiplier value multiplied by the flushing volumes in the table. | `flush_multiplier` |
| `project.flush_volumes` | number, list |  | *long* | 0 to 100000 | project | Purging volumes. | `flush_volumes_matrix` |
| `project.has_filament_switcher` | switch |  | `false` |  | project | Printer has a filament switcher hardware (e.g., AMS). | `has_filament_switcher` |
| `project.has_scarf_seam` | switch |  | `false` |  | project | Whether any object of the project has scarf seams. | `has_scarf_joint_seam` |
| `project.hotend_as_extruder` | switch |  | `false` |  | project | Whether preheating treats each hotend as an extruder of its own. | `handle_hotend_as_extruder` |
| `project.max_temperature_drop_on_extruder_change` | number, list |  | `[0]` | -1000 to 1000 | project | How far each filament can cool down while another extruder prints. | `filament_max_temperature_drop_when_ec` |
| `project.nozzle_count` | whole number, per tool |  | `1` | -1000 to 1000 | project | extruder nozzle count. | `extruder_nozzle_count` |
| `project.nozzle_flows` | choice, per tool |  | `"standard"` |  | project | Nozzle volume type per physical nozzle of an extruder. One of `standard`, `high`, `hybrid`, `tpu_high`, `e3d_high`, `extra_high`. | `extruder_nozzle_volume_type` |
| `project.other_layers_filament_order` | whole number, list |  | `[0]` | 0 to 16 | project | Other layers print sequence. | `other_layers_print_sequence` |
| `project.other_layers_filament_order_count` | whole number |  | `0` | -1000 to 1000 | project | The number of other layers print sequence. | `other_layers_print_sequence_nums` |
| `project.other_layers_filament_order_mode` | choice |  | `"auto"` |  | project | Other layers filament sequence. One of `auto`, `custom`. | `other_layers_sequence_choice` |
| `project.prime_tower_x` | number, list |  | `[15]` | -10000 to 10000 | project | Left edge of the prime tower on each plate. | `wipe_tower_x` |
| `project.prime_tower_y` | number, list |  | `[220]` | -10000 to 10000 | project | Front edge of the prime tower on each plate. | `wipe_tower_y` |
| `project.prime_volume_mode` | choice |  | `"default"` |  | project | Selects how the wipe-tower prime and flush volumes are computed on multi-extruder printers. One of `default`, `saving`, `fast`. | `prime_volume_mode` |

## raft

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `raft.contact_distance` | number | mm | `0.1` | 0 to 100 | process | Z gap between raft and object. | `raft_contact_distance` |
| `raft.expansion` | number | mm | `1.5` | 0 to 100 | process | This expands all raft layers in XY plane. | `raft_expansion` |
| `raft.first_layer_density` | percentage | % | `"90%"` | 10 to 100 | process | This is the density of the first raft or support layer. | `raft_first_layer_density` |
| `raft.first_layer_expansion` | number | mm | `2` | 0 to 100 | process | This expands the first raft or support layer to improve bed adhesion. | `raft_first_layer_expansion` |
| `raft.layers` | whole number | layers | `0` | 0 to 100 | process | Object will be raised by this number of support layers. | `raft_layers` |

## ramming

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `ramming.enabled` | switch |  | `true` |  | printer | Enable filament ramming. | `enable_filament_ramming` |
| `ramming.extruder_change.length` | number | mm | `10` | 0 to 1000 | filament | When changing the extruder, it is recommended to extrude a certain length of filament from the original extruder. | `filament_change_length` |
| `ramming.extruder_change.pre_cooling_temperature` | whole number | ℃ | `0` | 0 to 1000 | filament | To prevent oozing, the nozzle temperature will be cooled during ramming. | `filament_pre_cooling_temperature` |
| `ramming.extruder_change.travel_time` | number | s | `0` | 0 to 100000 | filament | To prevent oozing, the nozzle will perform a reverse travel movement for a certain period after the ramming is complete. | `filament_ramming_travel_time` |
| `ramming.extruder_change.volumetric_speed` | number | mm³/s | `-1` | -1 to 200 | filament | The maximum volumetric speed for ramming before extruder change, where -1 means using the maximum volumetric speed. | `filament_ramming_volumetric_speed` |
| `ramming.hotend_change.length` | number | mm | `10` | 0 to 1000 | filament | When changing the hotend, it is recommended to extrude a certain length of filament from the original nozzle. | `filament_change_length_nc` |
| `ramming.hotend_change.pre_cooling_temperature` | whole number | ℃ | `0` | 0 to 1000 | filament | To prevent oozing, the nozzle temperature will be cooled during ramming. | `filament_pre_cooling_temperature_nc` |
| `ramming.hotend_change.travel_time` | number | s | `0` | 0 to 100000 | filament | To prevent oozing, the nozzle will perform a reverse travel movement for a certain period after the ramming is complete. | `filament_ramming_travel_time_nc` |
| `ramming.hotend_change.volumetric_speed` | number | mm³/s | `-1` | -1 to 200 | filament | The maximum volumetric speed for ramming before a hotend change, where -1 means using the maximum volumetric speed. | `filament_ramming_volumetric_speed_nc` |
| `ramming.multi_tool.enabled` | switch |  | `false` |  | filament | Perform ramming when using multi-tool printer (i.e. when the 'Single Extruder Multimaterial' in Printer Settings is unchecked). | `filament_multitool_ramming` |
| `ramming.multi_tool.flow` | number | mm³/s | `10` | 0 to 10000 | filament | Flow used for ramming the filament before the tool change. | `filament_multitool_ramming_flow` |
| `ramming.multi_tool.volume` | number | mm³ | `10` | 0 to 100000 | filament | The volume to be rammed before the tool change. | `filament_multitool_ramming_volume` |
| `ramming.parameters` | table |  | *long* |  | filament | This string is edited by RammingDialog and contains ramming specific parameters. | `filament_ramming_parameters` |

## resonance_avoidance

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `resonance_avoidance.enabled` | switch |  | `false` |  | printer | By reducing the speed of the outer wall to avoid the resonance zone of the printer, ringing on the surface of the model are avoided. | `resonance_avoidance` |
| `resonance_avoidance.max_speed` | number | mm/s | `120` | 0 to 5000 | printer | Maximum speed of resonance avoidance. | `max_resonance_avoidance_speed` |
| `resonance_avoidance.min_speed` | number | mm/s | `70` | 0 to 5000 | printer | Minimum speed of resonance avoidance. | `min_resonance_avoidance_speed` |

## retraction

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `retraction.after_wipe` | percentage | % | `"0%"` | -1000 to 1000 | printer, filament | This is the length of fast retraction after wipe, relative to retraction length. | `retract_after_wipe`, `filament_retract_after_wipe` |
| `retraction.before_wipe` | percentage | % | `"100%"` | -1000 to 1000 | printer, filament | This is the length of fast retraction before a wipe, relative to retraction length. | `retract_before_wipe`, `filament_retract_before_wipe` |
| `retraction.by_firmware` | switch |  | `false` |  | printer | This experimental setting uses G10 and G11 commands to have the firmware handle the retraction. | `use_firmware_retraction` |
| `retraction.cut.enabled` | switch |  | `false` |  | printer, filament | Experimental feature: Retracting and cutting off the filament at a longer distance during changes to minimize purge. | `long_retractions_when_cut`, `filament_long_retractions_when_cut` |
| `retraction.cut.length` | number |  | `18` | 0 to 50 | printer, filament | Experimental feature: Retraction length before cutting off during filament change. | `retraction_distances_when_cut`, `filament_retraction_distances_when_cut` |
| `retraction.deretraction_speed` | number | mm/s | `0` | 0 to 1000 | printer, filament | Speed for reloading filament into the nozzle. | `deretraction_speed`, `filament_deretraction_speed` |
| `retraction.extra_restart_length` | number | mm | `0` | -1000 to 1000 | printer, filament | When the retraction is compensated after the travel move, the extruder will push this additional amount of filament. | `retract_restart_extra`, `filament_retract_restart_extra` |
| `retraction.extruder_change.deretraction_speed` | number, list | mm/s | `[0]` | 0 to 5000 | printer | Speed for reloading filament into the nozzle when switching extruder. | `deretract_speed_extruder_change` |
| `retraction.extruder_change.enabled` | switch |  | `false` |  | filament | Long retraction when extruder change. | `long_retractions_when_ec` |
| `retraction.extruder_change.length` | number | mm | `10` | 0 to 10 | filament | Retraction distance when extruder change. | `retraction_distances_when_ec` |
| `retraction.hotend_change.length` | number | mm | `10` | 0 to 18 | filament | When this retraction value is modified, it will be used as the amount of filament retracted inside the hotend before changing hotends. | `filament_retract_length_nc` |
| `retraction.length` | number | mm | `0.8` | -1000 to 1000 | printer, filament | Some amount of material in extruder is pulled back to avoid ooze during long travel. | `retraction_length`, `filament_retraction_length` |
| `retraction.min_travel` | number | mm | `2` | -1000 to 1000 | printer, filament | Only trigger retraction when the travel distance is longer than this threshold. | `retraction_minimum_travel`, `filament_retraction_minimum_travel` |
| `retraction.on_layer_change` | switch |  | `false` |  | printer, filament | This forces a retraction on layer changes. | `retract_when_changing_layer`, `filament_retract_when_changing_layer` |
| `retraction.reduce_in_infill` | switch |  | `false` |  | process | Don't retract when the travel is entirely within an infill area. | `reduce_infill_retraction` |
| `retraction.speed` | number | mm/s | `30` | 0 to 1000 | printer, filament | Speed for retracting filament from the nozzle. | `retraction_speed`, `filament_retraction_speed` |
| `retraction.tool_change.extra_restart_length` | number | mm | `0` | -1000 to 1000 | printer, filament | When the retraction is compensated after changing tool, the extruder will push this additional amount of filament. | `retract_restart_extra_toolchange`, `filament_retract_restart_extra_toolchange` |
| `retraction.tool_change.length` | number | mm | `10` | -1000 to 1000 | printer, filament | When retraction is triggered before changing tool, filament is pulled back by the specified amount (the length is measured on raw filament, before it enters the extruder). | `retract_length_toolchange`, `filament_retract_length_toolchange` |

## seam

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `seam.gap` | number or percentage | mm | `"10%"` | 0 to 1000 | process | In order to reduce the visibility of the seam in a closed loop extrusion, the loop is interrupted and shortened by a specified amount. | `seam_gap` |
| `seam.position` | choice |  | `"aligned"` |  | process | This is the starting position for each part of the outer wall. One of `nearest`, `aligned`, `aligned_back`, `back`, `random`. | `seam_position` |
| `seam.scarf.angle_threshold` | whole number | ° | `155` | 0 to 180 | process | This option sets the threshold angle for applying a conditional scarf joint seam. | `scarf_angle_threshold` |
| `seam.scarf.conditional` | switch |  | `false` |  | process | Apply scarf joints only to smooth perimeters where traditional seams do not conceal the seams at sharp corners effectively. | `seam_slope_conditional` |
| `seam.scarf.entire_loop` | switch |  | `false` |  | process | The scarf extends to the entire length of the wall. | `seam_slope_entire_loop` |
| `seam.scarf.flow_ratio` | number |  | `1` | 0 to 2 | process | This factor affects the amount of material for scarf joints. | `scarf_joint_flow_ratio` |
| `seam.scarf.inner_walls` | switch |  | `false` |  | process | Use scarf joint for inner walls as well. | `seam_slope_inner_walls` |
| `seam.scarf.min_length` | number | mm | `20` | 0 to 1000 | process | Length of the scarf. | `seam_slope_min_length` |
| `seam.scarf.overhang_threshold` | percentage | % | `"40%"` | 0 to 1000 | process | This option determines the overhang threshold for the application of scarf joint seams. | `scarf_overhang_threshold` |
| `seam.scarf.speed` | number or percentage | mm/s | `"100%"` | 1 to 5000 | process | This option sets the printing speed for scarf joints. | `scarf_joint_speed` |
| `seam.scarf.start_height` | number or percentage | mm | `0` | 0 to 1000 | process | Start height of the scarf. | `seam_slope_start_height` |
| `seam.scarf.steps` | whole number |  | `10` | 1 to 1000 | process | Minimum number of segments of each scarf. | `seam_slope_steps` |
| `seam.scarf.walls` | choice |  | `"none"` |  | process | Use scarf joint to minimize seam visibility and increase seam strength. One of `none`, `contour`, `contour_and_hole`. | `seam_slope_type` |
| `seam.staggered_inner` | switch |  | `false` |  | process | This option causes the inner seams to be shifted backwards based on their depth, forming a zigzag pattern. | `staggered_inner_seams` |

## sequence

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `sequence.assign_filaments_by_time` | switch |  | `false` |  | printer | Consider the print time as well as the purged filament when filaments are assigned to extruders. | `group_algo_with_time` |
| `sequence.cyclic_first_layer` | switch |  | `false` |  | process | Applies the cyclic toolchange order to the first layer as well. | `toolchange_cyclic_first_layer` |
| `sequence.cyclic_tool_order` | text |  |  |  | process | Custom filament sequence used by the cyclic toolchange ordering, as filament numbers separated by commas (e.g. "3,2,1,4"). | `toolchange_cyclic_order` |
| `sequence.mode` | choice |  | `"by_layer"` |  | process | This determines the print sequence, allowing you to print layer-by-layer or object-by-object. One of `by_layer`, `by_object`. | `print_sequence` |
| `sequence.object_order` | choice |  | `"default"` |  | process | Order in which object instances are visited within a single layer, which controls how much travel is spent moving between them. One of `default`, `object_list`, `best_of`, `snake`. | `print_order` |
| `sequence.tool_order` | choice |  | `"default"` |  | process | Determines the order of tool changes on each layer. One of `default`, `cyclic`. | `toolchange_ordering` |

## shell

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `shell.interface` | switch |  | `false` |  | process | Force the generation of solid shells between adjacent materials/volumes. | `interface_shells` |
| `shell.vertical_thickness` | choice |  | `"all"` |  | process | Add solid infill near sloping surfaces to guarantee the vertical shell thickness (top+bottom solid layers). One of `none`, `critical_only`, `moderate`, `all`. | `ensure_vertical_shell_thickness` |

## skirt

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `skirt.distance` | number | mm | `2` | 0 to 60 | process | This is the distance from the skirt to the brim or the object. | `skirt_distance` |
| `skirt.draft_shield` | choice |  | `"disabled"` |  | process | A draft shield is useful to protect an ABS or ASA print from warping and detaching from print bed due to wind draft. One of `disabled`, `enabled`. | `draft_shield` |
| `skirt.layers` | whole number | layers | `1` | -1000 to 10000 | process | Number of skirt layers: usually only one. | `skirt_height` |
| `skirt.loops` | whole number |  | `1` | 0 to 10 | process | This is the number of loops for the skirt. | `skirt_loops` |
| `skirt.min_length` | number | mm | `0` | 0 to 10000 | process | Minimum filament extrusion length in mm when printing the skirt. | `min_skirt_length` |
| `skirt.single_loop_after_first_layer` | switch |  | `false` |  | process | Limits the skirt/draft shield loops to one wall after the first layer. | `single_loop_draft_shield` |
| `skirt.start_angle` | number | ° | `-135` | -180 to 180 | process | Angle from the object center to skirt start point. | `skirt_start_angle` |
| `skirt.type` | choice |  | `"combined"` |  | process | Combined - single skirt for all objects, Per object - individual object skirt. One of `combined`, `per_object`. | `skirt_type` |

## slicing

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `slicing.gap_closing_radius` | number | mm | `0.049` | 0 to 100 | process | Cracks smaller than 2x gap closing radius are being filled during the triangle mesh slicing. | `slice_closing_radius` |
| `slicing.mode` | choice |  | `"regular"` |  | process | Use "Even-odd" for 3DLabPrint airplane models. One of `regular`, `even_odd`, `close_holes`. | `slicing_mode` |
| `slicing.resolution` | number | mm | `0.01` | 0 to 10 | process | The G-code path is generated after simplifying the contour of models to avoid too many points and G-code lines. | `resolution` |

## small_area_flow

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `small_area_flow.enabled` | switch |  | `false` |  | process | Enable flow compensation for small infill areas. | `small_area_infill_flow_compensation` |
| `small_area_flow.model` | pair of numbers, list |  | *long* |  | process | Flow Compensation Model, used to adjust the flow for small infill areas. | `small_area_infill_flow_compensation_model` |

## solid_infill

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `solid_infill.center_per_part` | switch |  | `false` |  | process | Centers the internal infill of each part on itself, as if it were sliced on its own, instead of on the whole assembly. | `separated_infills` |
| `solid_infill.detect_narrow` | switch |  | `true` |  | process | This option will auto-detect narrow internal solid infill areas. | `detect_narrow_internal_solid_infill` |
| `solid_infill.direction` | number | ° | `45` | 0 to 360 | process | Angle for solid infill pattern, which controls the start or main direction of line. | `solid_infill_direction` |
| `solid_infill.extra_layers` | text |  |  |  | process | Insert solid infill at specific layers. | `extra_solid_infills` |
| `solid_infill.pattern` | choice |  | `"monotonic"` |  | process | Line pattern of internal solid infill. if the detect narrow internal solid infill be enabled, the concentric pattern will be used for the small area. One of `monotonic`, `monotonic_line`, `rectilinear`, `aligned_rectilinear`, `zig_zag`, `cross_zag`, `locked_zag`, `line`, `grid`, `triangles`, `tri_hexagon`, `cubic`, `adaptive_cubic`, `quarter_cubic`, `support_cubic`, `lightning`, `honeycomb`, `honeycomb_3d`, `lateral_honeycomb`, `lateral_lattice`, `cross_hatch`, `tpms_d`, `tpms_fk`, `gyroid`, `concentric`, `spiral_inset`, `hilbert_curve`, `archimedean_chords`, `octagram_spiral`. | `internal_solid_infill_pattern` |
| `solid_infill.pattern_center` | choice |  | `"each_surface"` |  | process | Chooses where the centering point of centered top/bottom surface patterns (Archimedean Chords, Octagram Spiral) is placed. One of `each_surface`, `each_model`, `each_assembly`. | `center_of_surface_pattern` |
| `solid_infill.rotation_template` | text | ° |  |  | process | This parameter adds a rotation of solid infill direction to each layer according to the specified template. | `solid_infill_rotate_template` |
| `solid_infill.wall_overlap` | percentage | % | `"25%"` | -1000 to 1000 | process | Top solid infill area is enlarged slightly to overlap with wall for better bonding and to minimize the appearance of pinholes where the top infill meets the walls. | `top_bottom_infill_wall_overlap` |

## sparse_infill

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `sparse_infill.adaptive.gradient` | choice |  | `"linear"` |  | process | How the density changes from the surface to the center of the object. One of `linear`, `quadratic`, `exponential`. | `adaptive_infill_gradient` |
| `sparse_infill.adaptive.interior_density` | percentage | % | `"5%"` | 1 to 100 | process | Density of the adaptive infill at the center of the object. | `adaptive_infill_interior_density` |
| `sparse_infill.adaptive.mode` | choice |  | `"disabled"` |  | process | Grades the Gyroid and TPMS infill inside the object: its cells grow from the surface of the object towards its center. One of `disabled`, `distance_warp`, `smooth_blend`, `stepped_shells`, `lobes`, `normal_z`, `normal_y`, `normal_x`. | `adaptive_infill_mode` |
| `sparse_infill.align_to_model` | switch |  | `false` |  | process | Aligns infill, bridge, ironing, and top/bottom surface directions to follow the model's orientation on the build plate. | `align_infill_direction_to_model` |
| `sparse_infill.anchor_length` | number or percentage | mm | `"400%"` | -1000 to 1000 | process | Connect an infill line to an internal perimeter with a short segment of an additional perimeter. | `infill_anchor` |
| `sparse_infill.combination.enabled` | switch |  | `false` |  | process | Automatically combine sparse infill of several layers to print together in order to reduce time. | `infill_combination` |
| `sparse_infill.combination.max_layer_height` | number or percentage | mm | `"100%"` | 0 to 1000 | process | Maximum layer height for the combined sparse infill. | `infill_combination_max_layer_height` |
| `sparse_infill.complete_tops` | switch |  | `false` |  | process | Choose this option if you want to completely fill in the tops of the infill pattern. | `infill_complete_top` |
| `sparse_infill.density` | percentage | % | `"20%"` | 0 to 100 | process | Density of internal sparse infill, 100% turns all sparse infill into solid infill and internal solid infill pattern will be used. | `sparse_infill_density` |
| `sparse_infill.direction` | number | ° | `45` | 0 to 360 | process | This is the angle for sparse infill pattern, which controls the start or main direction of lines. | `infill_direction` |
| `sparse_infill.lateral_lattice.angle_1` | number | ° | `-45` | -75 to 75 | process | The angle of the first set of Lateral lattice elements in the Z direction. | `lateral_lattice_angle_1` |
| `sparse_infill.lateral_lattice.angle_2` | number | ° | `45` | -75 to 75 | process | The angle of the second set of Lateral lattice elements in the Z direction. | `lateral_lattice_angle_2` |
| `sparse_infill.lightning.overhang_angle` | number | ° | `45` | 5 to 85 | process | Maximum overhang angle for Lightning infill support propagation. | `lightning_overhang_angle` |
| `sparse_infill.lightning.prune_angle` | number | ° | `45` | 5 to 85 | process | Controls how aggressively short or unsupported Lightning branches are pruned. | `lightning_prune_angle` |
| `sparse_infill.lightning.straightening_angle` | number | ° | `45` | 5 to 85 | process | Maximum straightening angle used to simplify Lightning branches. | `lightning_straightening_angle` |
| `sparse_infill.line_count` | whole number |  | `1` | 1 to 10 | process | Using multiple lines for the infill pattern, if supported by infill pattern. | `fill_multiline` |
| `sparse_infill.max_anchor_length` | number or percentage | mm | `20` | -1000 to 1000 | process | Connect an infill line to an internal perimeter with a short segment of an additional perimeter. | `infill_anchor_max` |
| `sparse_infill.min_area` | number | mm² | `15` | 0 to 10000 | process | Sparse infill areas which are smaller than this threshold value are replaced by internal solid infill. | `minimum_sparse_infill_area` |
| `sparse_infill.optimize_gyroid` | switch |  | `false` |  | process | Tightens the gyroid wave along the Z (vertical) axis at low infill density to shorten the effective vertical column length and improve Z-axis compression buckling resistance. | `gyroid_optimized` |
| `sparse_infill.overhang_angle` | number | ° | `60` | 15 to 75 | process | The angle of the infill angled lines. | `infill_overhang_angle` |
| `sparse_infill.pattern` | choice |  | `"cross_hatch"` |  | process | This is the line pattern for internal sparse infill. One of `monotonic`, `monotonic_line`, `rectilinear`, `aligned_rectilinear`, `zig_zag`, `cross_zag`, `locked_zag`, `line`, `grid`, `triangles`, `tri_hexagon`, `cubic`, `adaptive_cubic`, `quarter_cubic`, `support_cubic`, `lightning`, `honeycomb`, `honeycomb_3d`, `lateral_honeycomb`, `lateral_lattice`, `cross_hatch`, `tpms_d`, `tpms_fk`, `gyroid`, `concentric`, `spiral_inset`, `hilbert_curve`, `archimedean_chords`, `octagram_spiral`. | `sparse_infill_pattern` |
| `sparse_infill.rotation_template` | text | ° |  |  | process | Rotate the sparse infill direction per layer using a template of angles. | `sparse_infill_rotate_template` |
| `sparse_infill.shift_step` | number | mm | `0.4` | 0 to 10 | process | This parameter adds a slight displacement to each layer of infill to create a cross texture. | `infill_shift_step` |
| `sparse_infill.skeleton.density` | percentage | % | `"25%"` | 0 to 100 | process | The remaining part of the model contour after removing a certain depth from the surface is called the skeleton. | `skeleton_infill_density` |
| `sparse_infill.skeleton.line_width` | number or percentage | mm | `"100%"` | 0 to 1000 | process | Adjust the line width of the selected skeleton paths. 0 stands for `line_width.default`. | `skeleton_infill_line_width` |
| `sparse_infill.skin.density` | percentage | % | `"25%"` | 0 to 100 | process | The portion of the model's outer surface within a certain depth range is called the skin. | `skin_infill_density` |
| `sparse_infill.skin.depth` | number | mm | `2` | 0 to 100 | process | The parameter sets the depth of skin. | `skin_infill_depth` |
| `sparse_infill.skin.line_width` | number or percentage | mm | `"100%"` | 0 to 1000 | process | Adjust the line width of the selected skin paths. 0 stands for `line_width.default`. | `skin_infill_line_width` |
| `sparse_infill.skin.lock_depth` | number | mm | `1` | 0 to 100 | process | The parameter sets the overlapping depth between the interior and skin. | `infill_lock_depth` |
| `sparse_infill.smoothing` | percentage | % | `"0%"` | 0 to 100 | process | Controls how strongly sparse infill corners are rounded. | `sparse_infill_smooth_factor` |
| `sparse_infill.symmetric_y` | switch |  | `false` |  | process | If the model has two parts that are symmetric about the Y axis, and you want these parts to have symmetric textures, please click this option on one of the parts. | `symmetric_infill_y_axis` |
| `sparse_infill.wall_overlap` | percentage | % | `"15%"` | -1000 to 1000 | process | This allows the infill area to be enlarged slightly to overlap with walls for better bonding. | `infill_wall_overlap` |

## speed

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `speed.bridge` | number | mm/s | `25` | 1 to 5000 | process | Speed of the externally visible bridge extrusions. | `bridge_speed` |
| `speed.first_layer` | number | mm/s | `30` | 1 to 5000 | process | This is the speed for the walls and brim of the first layer. | `initial_layer_speed` |
| `speed.first_layer_infill` | number | mm/s | `60` | 1 to 5000 | process | This is the speed for the first layer except for walls and brim, such as infill, gap fill and support. | `initial_layer_infill_speed` |
| `speed.first_layer_travel` | number or percentage | mm/s | `"100%"` | 0 to 5000 | process | Travel speed of the first layer. | `initial_layer_travel_speed` |
| `speed.gap_fill` | number | mm/s | `30` | 1 to 5000 | process | This is the speed for gap infill. | `gap_infill_speed` |
| `speed.inner_wall` | number | mm/s | `60` | 1 to 5000 | process | This is the speed for inner walls. | `inner_wall_speed` |
| `speed.internal_bridge` | number or percentage | mm/s | `"150%"` | 0 to 5000 | process | Speed of internal bridges. | `internal_bridge_speed` |
| `speed.internal_solid_infill` | number | mm/s | `100` | 1 to 5000 | process | This is the speed for internal solid infill, not including the top or bottom surface. | `internal_solid_infill_speed` |
| `speed.outer_wall` | number | mm/s | `60` | 1 to 5000 | process | This is the printing speed for the outer walls of parts. | `outer_wall_speed` |
| `speed.overhang.enabled` | switch |  | `true` |  | process | Enable this option to slow down when printing overhangs. | `enable_overhang_speed` |
| `speed.overhang.from_10_percent` | number or percentage | mm/s | `0` | 0 to 5000 | process | 10%. | `overhang_1_4_speed` |
| `speed.overhang.from_25_percent` | number or percentage | mm/s | `0` | 0 to 5000 | process | 25%. | `overhang_2_4_speed` |
| `speed.overhang.from_50_percent` | number or percentage | mm/s | `0` | 0 to 5000 | process | 50%. | `overhang_3_4_speed` |
| `speed.overhang.from_75_percent` | number or percentage | mm/s | `0` | 0 to 5000 | process | 75%. | `overhang_4_4_speed` |
| `speed.overhang.slow_curled_walls` | switch |  | `false` |  | process | Enable this option to slow down printing in areas where perimeters may have curled upwards. | `slowdown_for_curled_perimeters` |
| `speed.skirt` | number | mm/s | `50` | 0 to 5000 | process | Speed of skirt, in mm/s. | `skirt_speed` |
| `speed.slow_layers` | whole number | layers | `0` | 0 to 100000 | process | The first few layers are printed slower than normal. | `slow_down_layers` |
| `speed.small_support_wall` | number or percentage | mm/s | `"50%"` | 0 to 5000 | process | Same as "Small perimeters", but for supports. | `small_support_perimeter_speed` |
| `speed.small_support_wall_threshold` | number | mm | `0` | 0 to 1000 | process | This sets the threshold for small support perimeter length. | `small_support_perimeter_threshold` |
| `speed.small_wall` | number or percentage | mm/s | `"50%"` | 0 to 5000 | process | This separate setting will affect the speed of perimeters having radius &lt;= small_perimeter_threshold (usually holes). | `small_perimeter_speed` |
| `speed.small_wall_threshold` | number | mm | `0` | 0 to 1000 | process | This sets the threshold for small perimeter length. | `small_perimeter_threshold` |
| `speed.sparse_infill` | number | mm/s | `100` | 1 to 5000 | process | This is the speed for internal sparse infill. | `sparse_infill_speed` |
| `speed.support` | number | mm/s | `80` | 1 to 5000 | process | This is the speed for support. | `support_speed` |
| `speed.support_interface` | number | mm/s | `80` | 1 to 5000 | process | This is the speed for support interfaces. | `support_interface_speed` |
| `speed.top_surface` | number | mm/s | `100` | 1 to 5000 | process | This is the speed for solid top surface infill. | `top_surface_speed` |
| `speed.travel` | number | mm/s | `120` | 1 to 5000 | process | This is the speed at which traveling is done. | `travel_speed` |
| `speed.travel_z` | number | mm/s | `0` | 0 to 5000 | process | Speed of travel moves along the Z axis. | `travel_speed_z` |

## spiral_vase

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `spiral_vase.enabled` | switch |  | `false` |  | process | This enables spiraling, which smooths out the Z moves of the outer contour and turns a solid model into a single walled print with solid bottom layers. | `spiral_mode` |
| `spiral_vase.finishing_flow_ratio` | number |  | `0` | 0 to 1 | process | Sets the finishing flow ratio while ending the spiral. | `spiral_finishing_flow_ratio` |
| `spiral_vase.max_xy_smoothing` | number or percentage | mm | `"200%"` | 0 to 1000 | process | Maximum distance to move points in XY to try to achieve a smooth spiral. | `spiral_mode_max_xy_smoothing` |
| `spiral_vase.smooth` | switch |  | `false` |  | process | Smooth Spiral smooths out X and Y moves as well, resulting in no visible seam at all, even in the XY directions on walls that are not vertical. | `spiral_mode_smooth` |
| `spiral_vase.starting_flow_ratio` | number |  | `0` | 0 to 1 | process | Sets the starting flow ratio while transitioning from the last bottom layer to the spiral. | `spiral_starting_flow_ratio` |

## support

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `support.bottom_z_distance` | number | mm | `0.2` | 0 to 100 | process | Z gap between the object and the support bottom. | `support_bottom_z_distance` |
| `support.critical_regions_only` | switch |  | `false` |  | process | Only create support for critical regions including sharp tail, cantilever, etc. | `support_critical_regions_only` |
| `support.direction` | number | ° | `0` | 0 to 359 | process | Use this setting to rotate the support pattern on the horizontal plane. | `support_angle` |
| `support.enabled` | switch |  | `false` |  | process | This enables support generation. | `enable_support` |
| `support.enforced_layers` | whole number | layers | `0` | 0 to 5000 | process | The number of layers from the bed that get support wherever there is an overhang, whatever its angle. | `enforce_support_layers` |
| `support.expansion` | number | mm | `0` | -100 to 100 | process | Expand (+) or shrink (-) the horizontal span of normal support. | `support_expansion` |
| `support.first_layer_gap` | number | mm | `0.2` | 0 to 10 | process | XY separation between an object and its support at the first layer. | `support_object_first_layer_gap` |
| `support.ignore_small_overhangs` | switch |  | `true` |  | process | Ignore small overhangs that possibly don't require support. | `support_remove_small_overhang` |
| `support.independent_layer_height` | switch |  | `true` |  | process | Support layer uses layer height independent with object layer. | `independent_support_layer_height` |
| `support.interface.bottom_layers` | whole number | layers | `0` | -1 to 100000 | process | Number of bottom interface layers. | `support_interface_bottom_layers` |
| `support.interface.bottom_spacing` | number | mm | `0.5` | 0 to 1000 | process | This is the spacing of bottom interface lines. | `support_bottom_interface_spacing` |
| `support.interface.loops` | switch |  | `false` |  | process | This covers the top contact layer of the supports with loops. | `support_interface_loop_pattern` |
| `support.interface.pattern` | choice |  | `"auto"` |  | process | This is the line pattern for support interfaces. One of `auto`, `rectilinear`, `concentric`, `spiral_inset`, `rectilinear_interlaced`, `grid`. | `support_interface_pattern` |
| `support.interface.top_layers` | whole number | layers | `3` | 0 to 100000 | process | This is the number of top interface layers. | `support_interface_top_layers` |
| `support.interface.top_spacing` | number | mm | `0.5` | 0 to 1000 | process | Spacing of interface lines. | `support_interface_spacing` |
| `support.ironing.enabled` | switch |  | `false` |  | process | Ironing is using small flow to print on same height of support interface again to make it more smooth. | `support_ironing` |
| `support.ironing.flow` | percentage | % | `"10%"` | 0 to 100 | process | The amount of material to extrude during ironing. | `support_ironing_flow` |
| `support.ironing.line_spacing` | number | mm | `0.1` | 0 to 1 | process | This is the distance between the lines used for ironing. | `support_ironing_spacing` |
| `support.ironing.pattern` | choice |  | `"rectilinear"` |  | process | The pattern that will be used when ironing. One of `monotonic`, `monotonic_line`, `rectilinear`, `aligned_rectilinear`, `zig_zag`, `cross_zag`, `locked_zag`, `line`, `grid`, `triangles`, `tri_hexagon`, `cubic`, `adaptive_cubic`, `quarter_cubic`, `support_cubic`, `lightning`, `honeycomb`, `honeycomb_3d`, `lateral_honeycomb`, `lateral_lattice`, `cross_hatch`, `tpms_d`, `tpms_fk`, `gyroid`, `concentric`, `spiral_inset`, `hilbert_curve`, `archimedean_chords`, `octagram_spiral`. | `support_ironing_pattern` |
| `support.max_bridge_length` | number | mm | `10` | 0 to 10000 | process | This is the maximum length of bridges that don't need support. | `max_bridge_length` |
| `support.on_build_plate_only` | switch |  | `false` |  | process | This setting only generates supports that begin on the build plate. | `support_on_build_plate_only` |
| `support.organic.branch_angle` | number | ° | `40` | 0 to 60 | process | This setting determines the maximum overhang angle that the branches of tree support are allowed to make. | `tree_support_branch_angle_organic` |
| `support.organic.branch_density` | percentage | % | `"30%"` | 5 to 1000 | process | Adjusts the density of the support structure used to generate the tips of the branches. | `tree_support_top_rate` |
| `support.organic.branch_diameter` | number | mm | `2` | 1 to 10 | process | This setting determines the initial diameter of support nodes. | `tree_support_branch_diameter_organic` |
| `support.organic.branch_diameter_angle` | number | ° | `5` | 0 to 15 | process | The angle of the branches' diameter as they gradually become thicker towards the bottom. | `tree_support_branch_diameter_angle` |
| `support.organic.branch_distance` | number | mm | `1` | 1 to 10 | process | This setting determines the distance between neighboring tree support nodes. | `tree_support_branch_distance_organic` |
| `support.organic.preferred_branch_angle` | number | ° | `25` | 10 to 85 | process | The preferred angle of the branches, when they do not have to avoid the model. | `tree_support_angle_slow` |
| `support.organic.tip_diameter` | number | mm | `0.8` | 0.1 to 100 | process | Branch tip diameter for organic supports. | `tree_support_tip_diameter` |
| `support.pattern` | choice |  | `"default"` |  | process | Line pattern of support. One of `default`, `rectilinear`, `rectilinear_grid`, `honeycomb`, `lightning`, `hollow`. | `support_base_pattern` |
| `support.pattern_spacing` | number | mm | `2.5` | 0 to 1000 | process | This determines the spacing between support lines. | `support_base_pattern_spacing` |
| `support.reserve_interface_filament` | switch |  | `true` |  | process | Avoid using support interface filament to print support base if possible. | `support_interface_not_for_body` |
| `support.skip_bridges` | switch |  | `false` |  | process | This disables supporting bridges, which decreases the amount of support required. | `bridge_no_support` |
| `support.style` | choice |  | `"default"` |  | process | Style and shape of the support. One of `default`, `grid`, `snug`, `organic`, `tree_slim`, `tree_strong`, `tree_hybrid`. | `support_style` |
| `support.threshold_angle` | whole number | ° | `30` | 0 to 90 | process | Support will be generated for overhangs whose slope angle is below the threshold. | `support_threshold_angle` |
| `support.threshold_overlap` | number or percentage | mm | `"50%"` | 0 to 100 | process | If threshold angle is zero, support will be generated for overhangs whose overlap is below the threshold. | `support_threshold_overlap` |
| `support.top_z_distance` | number | mm | `0.2` | 0 to 100 | process | Z gap between the support's top and object. | `support_top_z_distance` |
| `support.tree.auto_brim` | switch |  | `true` |  | process | Enabling this option means the width of the brim for tree support will be automatically calculated. | `tree_support_auto_brim` |
| `support.tree.branch_angle` | number | ° | `40` | 0 to 60 | process | This setting determines the maximum overhang angle that the branches of tree support are allowed to make. | `tree_support_branch_angle` |
| `support.tree.branch_diameter` | number | mm | `5` | 1 to 10 | process | This setting determines the initial diameter of support nodes. | `tree_support_branch_diameter` |
| `support.tree.branch_distance` | number | mm | `5` | 1 to 10 | process | This setting determines the distance between neighboring tree support nodes. | `tree_support_branch_distance` |
| `support.tree.brim_width` | number |  | `3` | 0 to 100 | process | Distance from tree branch to the outermost brim line. | `tree_support_brim_width` |
| `support.type` | choice |  | `"normal_auto"` |  | process | Normal (auto) and Tree (auto) are used to generate support automatically. One of `normal_auto`, `tree_auto`, `normal_manual`, `tree_manual`. | `support_type` |
| `support.wall_count` | whole number |  | `0` | 0 to 2 | process | This setting specifies the count of support walls in the range of [0,2]. | `tree_support_wall_count` |
| `support.xy_distance` | number | mm | `0.35` | 0 to 10 | process | This controls the XY separation between an object and its support. | `support_object_xy_distance` |

## temperature

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `temperature.bed.cool` | whole number | ℃ | `35` | 0 to 300 | filament | This is the bed temperature for layers except for the first one. | `cool_plate_temp` |
| `temperature.bed.engineering` | whole number | ℃ | `45` | 0 to 300 | filament | This is the bed temperature for layers except for the first one. | `eng_plate_temp` |
| `temperature.bed.high_temperature` | whole number | ℃ | `45` | 0 to 300 | filament | This is the bed temperature for layers except for the first one. | `hot_plate_temp` |
| `temperature.bed.supertack` | whole number | ℃ | `35` | 0 to 120 | filament | This is the bed temperature for layers except for the first one. | `supertack_plate_temp` |
| `temperature.bed.textured_cool` | whole number | ℃ | `40` | 0 to 300 | filament | This is the bed temperature for layers except for the first one. | `textured_cool_plate_temp` |
| `temperature.bed.textured_pei` | whole number | ℃ | `45` | 0 to 300 | filament | This is the bed temperature for layers except for the first one. | `textured_plate_temp` |
| `temperature.bed_choice` | choice |  | `"highest"` |  | printer | This option determines how the bed temperature is set during slicing: based on the temperature of the first filament or the highest temperature of the printed filaments. One of `first_filament`, `highest`. | `bed_temperature_formula` |
| `temperature.chamber` | whole number | ℃ | `0` | 0 to 1500 | filament | For high-temperature materials like ABS, ASA, PC, and PA, a higher chamber temperature can help suppress or reduce warping and potentially lead to higher interlayer bonding strength. | `chamber_temperature` |
| `temperature.control_chamber` | switch |  | `false` |  | filament | Enable this option for automated chamber temperature control. | `activate_chamber_temp_control` |
| `temperature.first_layer_bed.cool` | whole number | ℃ | `35` | 0 to 120 | filament | This is the bed temperature of the first layer. | `cool_plate_temp_initial_layer` |
| `temperature.first_layer_bed.engineering` | whole number | ℃ | `45` | 0 to 300 | filament | This is the bed temperature of the first layer. | `eng_plate_temp_initial_layer` |
| `temperature.first_layer_bed.high_temperature` | whole number | ℃ | `45` | -1000 to 300 | filament | This is the bed temperature of the first layer. | `hot_plate_temp_initial_layer` |
| `temperature.first_layer_bed.supertack` | whole number | ℃ | `35` | 0 to 120 | filament | This is the bed temperature of the first layer. | `supertack_plate_temp_initial_layer` |
| `temperature.first_layer_bed.textured_cool` | whole number | ℃ | `40` | 0 to 120 | filament | This is the bed temperature of the first layer. | `textured_cool_plate_temp_initial_layer` |
| `temperature.first_layer_bed.textured_pei` | whole number | ℃ | `45` | 0 to 300 | filament | This is the bed temperature of the first layer. | `textured_plate_temp_initial_layer` |
| `temperature.first_layer_nozzle` | whole number | ℃ | `200` | 0 to 1500 | filament | Nozzle temperature for printing the first layer with this filament. | `nozzle_temperature_initial_layer` |
| `temperature.idle_nozzle` | whole number | ℃ | `0` | 0 to 1500 | filament | Nozzle temperature when the tool is currently not used in multi-tool setups. | `idle_temperature` |
| `temperature.max_nozzle` | whole number | ℃ | `240` | 0 to 1500 | filament | Max. | `nozzle_temperature_range_high` |
| `temperature.min_chamber` | whole number | ℃ | `0` | 0 to 1500 | filament | This is the chamber temperature at which printing should start, while the chamber continues heating toward the "Target" chamber temperature. | `chamber_minimal_temperature` |
| `temperature.min_nozzle` | whole number | ℃ | `190` | 0 to 1500 | filament | Min. | `nozzle_temperature_range_low` |
| `temperature.nozzle` | whole number | ℃ | `200` | 0 to 1500 | filament | Nozzle temperature after the first layer. | `nozzle_temperature` |
| `temperature.preheat_change` | number | ℃ | `0` | -1000 to 1000 | filament | Temperature delta applied during pre-heating before tool change. | `filament_preheat_temperature_delta` |
| `temperature.softening` | whole number | ℃ | `100` | -1000 to 1000 | filament | The material softens at this temperature, so when the bed temperature is equal to or greater than this, it's highly recommended to open the front door and/or remove the upper glass to avoid clogs. | `temperature_vitrification` |

## time_estimate

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `time_estimate.filament_load` | number | s | `0` | 0 to 100000 | printer | Time to load new filament when switch filament. | `machine_load_filament_time` |
| `time_estimate.filament_unload` | number | s | `0` | 0 to 100000 | printer | Time to unload old filament when switch filament. | `machine_unload_filament_time` |
| `time_estimate.hotend_change` | number | s | `0` | 0 to 100000 | printer | Time to change hotend. | `machine_hotend_change_time` |
| `time_estimate.hourly_cost` | number | money/h | `0` | 0 to 1000000 | printer | The printer cost per hour. | `time_cost` |
| `time_estimate.preparation` | number |  | `260` | -1000 to 1000 | printer | Time that the printer needs before the first layer, in seconds. | `machine_prepare_compensation_time` |
| `time_estimate.tool_change` | number | s | `0` | 0 to 100000 | printer | Time taken to switch tools. | `machine_tool_change_time` |

## timelapse

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `timelapse.at_farthest_point` | switch |  | `false` |  | printer | When enabled, the timelapse snapshot is taken at the farthest point from camera instead of traveling to the wipe tower or excess chute. | `farthest_point_timelapse` |
| `timelapse.type` | choice |  | `"traditional"` |  | process | If smooth or traditional mode is selected, a timelapse video will be generated for each print. One of `traditional`, `smooth`. | `timelapse_type` |

## top_shell

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `top_shell.layers` | whole number | layers | `4` | 0 to 100000 | process | This is the number of solid layers of top shell, including the top surface layer. | `top_shell_layers` |
| `top_shell.paint_penetration_layers` | whole number | layers | `0` | 0 to 100000 | process | The number of layers, including the top surface layer, that take the color painted on a top surface. | `top_color_penetration_layers` |
| `top_shell.thickness` | number | mm | `0.6` | 0 to 1000 | process | The number of top solid layers is increased when slicing if the thickness calculated by top shell layers is thinner than this value. | `top_shell_thickness` |

## top_surface

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `top_surface.calibration_order` | switch |  | `false` |  | process | Print the top surface in the order that flow calibration needs. | `calib_flowrate_topinfill_special_order` |
| `top_surface.density` | percentage | % | `"100%"` | 0 to 100 | process | Density of top surface layer. | `top_surface_density` |
| `top_surface.direction` | number | ° | `-1` | -1 to 360 | process | Fixed angle for the top solid infill and ironing lines. | `top_layer_direction` |
| `top_surface.expansion` | number | mm | `0` | 0 to 100 | process | Expands the top surfaces by this distance to connect distinct top surfaces and fill gaps. | `top_surface_expansion` |
| `top_surface.expansion_direction` | choice |  | `"inward_and_outward"` |  | process | Direction in which the top surface expansion grows. One of `inward_and_outward`, `inward`, `outward`. | `top_surface_expansion_direction` |
| `top_surface.expansion_margin` | number | mm | `0` | 0 to 10 | process | Using “Top surface expansion” may cause a surface that did not previously touch the model's outer walls to now do so. | `top_surface_expansion_margin` |
| `top_surface.fill_order` | choice |  | `"default"` |  | process | Direction in which top surfaces are filled when using a center-based pattern (Concentric, Spiral Inset, Archimedean Chords, Octagram Spiral). One of `default`, `outward`, `inward`. | `top_surface_fill_order` |
| `top_surface.pattern` | choice |  | `"monotonic_line"` |  | process | This is the line pattern for top surface infill. One of `monotonic`, `monotonic_line`, `rectilinear`, `aligned_rectilinear`, `zig_zag`, `cross_zag`, `locked_zag`, `line`, `grid`, `triangles`, `tri_hexagon`, `cubic`, `adaptive_cubic`, `quarter_cubic`, `support_cubic`, `lightning`, `honeycomb`, `honeycomb_3d`, `lateral_honeycomb`, `lateral_lattice`, `cross_hatch`, `tpms_d`, `tpms_fk`, `gyroid`, `concentric`, `spiral_inset`, `hilbert_curve`, `archimedean_chords`, `octagram_spiral`. | `top_surface_pattern` |

## travel

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `travel.avoid_crossing_walls` | switch |  | `false` |  | process | This detours to avoid traveling across walls, which may cause blobs on the surface. | `reduce_crossing_wall` |
| `travel.max_detour` | number or percentage | mm | `0` | 0 to 10000 | process | Maximum detour distance for avoiding crossing wall: The printer won't detour if the detour distance is larger than this value. | `max_travel_detour_distance` |

## wall

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `wall.alternate_extra` | switch |  | `false` |  | process | This setting adds an extra wall to every other layer. | `alternate_extra_wall` |
| `wall.detect_overhang` | switch |  | `true` |  | process | This detects the overhang percentage relative to line width and uses a different speed to print. | `detect_overhang_wall` |
| `wall.detect_thin` | switch |  | `false` |  | process | This detects thin walls which can’t contain two lines and uses a single line to print. | `detect_thin_wall` |
| `wall.direction` | choice |  | `"counterclockwise"` |  | process | The direction which the contour wall loops are extruded when looking down from the top. One of `counterclockwise`, `clockwise`. | `wall_direction` |
| `wall.distribution_count` | whole number |  | `1` | 1 to 1000 | process | The number of walls, counted from the center, over which the variation needs to be spread. | `wall_distribution_count` |
| `wall.generator` | choice |  | `"arachne"` |  | process | The classic wall generator produces walls with constant extrusion width and for very thin areas, gap-fill is used. One of `classic`, `arachne`. | `wall_generator` |
| `wall.infill_first` | switch |  | `false` |  | process | Order of wall/infill. | `is_infill_first` |
| `wall.loops` | whole number |  | `2` | 0 to 1000 | process | This is the number of walls per layer. | `wall_loops` |
| `wall.max_deviation` | number | mm | `0.025` | 0.005 to 0.05 | process | The maximum deviation allowed when reducing the resolution for the 'Maximum wall resolution' setting. | `wall_maximum_deviation` |
| `wall.max_resolution` | number | mm | `0.5` | 0.005 to 0.5 | process | This value determines the smallest wall line segment length in mm. | `wall_maximum_resolution` |
| `wall.min_feature_size` | percentage | % | `"25%"` | 0 to 1000 | process | Minimum thickness of thin features. | `min_feature_size` |
| `wall.min_first_layer_width` | percentage | % | `"85%"` | 0 to 1000 | process | The minimum wall width that should be used for the first layer is recommended to be set to the same size as the nozzle. | `initial_layer_min_bead_width` |
| `wall.min_length` | number |  | `0.5` | 0 to 25 | process | Adjust this value to prevent short, unclosed walls from being printed, which could increase print time. | `min_length_factor` |
| `wall.min_width` | percentage | % | `"85%"` | 0 to 1000 | process | Width of the wall that will replace thin features (according to the Minimum feature size) of the model. | `min_bead_width` |
| `wall.order` | choice |  | `"inner_outer"` |  | process | Print sequence of the internal (inner) and external (outer) walls. One of `inner_outer`, `outer_inner`, `inner_outer_inner`. | `wall_sequence` |
| `wall.precise_outer` | switch |  | `true` |  | process | Improve shell precision by adjusting outer wall spacing. | `precise_outer_wall` |
| `wall.single_on_first_layer` | switch |  | `false` |  | process | Use only one wall on first layer, to give more space to the bottom infill pattern. | `only_one_wall_first_layer` |
| `wall.single_on_top` | switch |  | `false` |  | process | Use only one wall on flat top surfaces, to give more space to the top infill pattern. | `only_one_wall_top` |
| `wall.single_on_top_threshold` | number or percentage | mm | `"300%"` | 0 to 1000 | process | If a top surface has to be printed and it's partially covered by another layer, it won't be considered at a top layer where its width is below this value. | `min_width_top_surface` |
| `wall.transition_angle` | number | ° | `10` | 1 to 59 | process | When to create transitions between even and odd numbers of walls. | `wall_transition_angle` |
| `wall.transition_filter` | percentage | % | `"25%"` | 0 to 1000 | process | Prevent transitioning back and forth between one extra wall and one less. | `wall_transition_filter_deviation` |
| `wall.transition_length` | percentage | % | `"100%"` | 0 to 1000 | process | When transitioning between different numbers of walls as the part becomes thinner, a certain amount of space is allotted to split or join the wall segments. | `wall_transition_length` |
| `wall.unsupported_last` | switch |  | `false` |  | process | Wall loops that lie entirely in mid air are printed once something can hold them. | `unsupported_wall_last` |

## wipe

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `wipe.before_outer_wall` | switch |  | `false` |  | process | To minimize visibility of potential overextrusion at the start of an external perimeter when printing with Outer/Inner or Inner/Outer/Inner wall print order, the de-retraction is performed slightly on the inside from the start of the external perimeter. | `wipe_before_external_loop` |
| `wipe.distance` | number | mm | `1` | 0 to 1000 | printer, filament | Describe how long the nozzle will move along the last path when retracting. | `wipe_distance`, `filament_wipe_distance` |
| `wipe.enabled` | switch |  | `false` |  | printer, filament | This moves the nozzle along the last extrusion path when retracting to clean any leaked material on the nozzle. | `wipe`, `filament_wipe` |
| `wipe.inward.distance` | number or percentage | mm | `"50%"` | 0 to 100 | process | The distance the wipe path is shifted away from the external perimeter, specified in millimeters or as a percentage of the actual outer-wall extrusion width. | `wipe_inward_distance` |
| `wipe.inward.enabled` | switch |  | `false` |  | process | Applies only to external walls, including hole boundaries. | `wipe_inward` |
| `wipe.on_loops` | switch |  | `false` |  | process | To minimize the visibility of the seam in a closed loop extrusion, a small inward movement is executed before the extruder leaves the loop. | `wipe_on_loops` |
| `wipe.role_based_speed` | switch |  | `true` |  | process | The wipe speed is determined by the speed of the current extrusion role. e.g. if a wipe action is executed immediately following an outer wall extrusion, the speed of the outer wall extrusion will be utilized for the wipe action. | `role_based_wipe_speed` |
| `wipe.speed` | number or percentage | mm/s | `"80%"` | 0 to 5000 | process | The wipe speed is determined by the speed setting specified in this configuration. | `wipe_speed` |

## xy_compensation

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `xy_compensation.contour` | number | mm | `0` | -100 to 100 | process | Contours of objects will expand or contract in the XY plane by the set value. | `xy_contour_compensation` |
| `xy_compensation.hole` | number | mm | `0` | -100 to 100 | process | Holes in objects will expand or contract in the XY plane by the set value. | `xy_hole_compensation` |

## z_contouring

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `z_contouring.constant_fill_direction` | switch |  | `false` |  | process | Disable alternating fill direction when using Z contouring. | `zaa_dont_alternate_fill_direction` |
| `z_contouring.enabled` | switch |  | `false` |  | process | Enable Z-layer contouring (aka Z-layer anti-aliasing). | `zaa_enabled` |
| `z_contouring.min_height` | number | mm | `0.05` | 0 to 100 | process | Minimum Z-layer height. | `zaa_min_z` |
| `z_contouring.wall_height_angle` | number | ° | `35` | 0 to 90 | process | Reduce the height of top-surface perimeters to match the model edge height. | `zaa_minimize_perimeter_height` |

## z_hop

| Setting | Type | Unit | Default | Range | Presets | Description | Orca |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `z_hop.above` | number | mm | `0` | 0 to 214700 | printer, filament | If you set this to a positive value, Z lift will only take place above the specified absolute Z. | `retract_lift_above`, `filament_retract_lift_above` |
| `z_hop.below` | number | mm | `0` | 0 to 214700 | printer, filament | If you set this to a positive value, Z lift will only take place below the specified absolute Z. | `retract_lift_below`, `filament_retract_lift_below` |
| `z_hop.height` | number | mm | `0.4` | 0 to 5 | printer, filament | Whenever there is a retraction, the nozzle is lifted a little to create clearance between the nozzle and the print. | `z_hop`, `filament_z_hop` |
| `z_hop.slope_angle` | number | ° | `3` | 1 to 90 | printer | Traveling angle for Slope and Spiral Z-hop type. | `travel_slope` |
| `z_hop.surfaces` | choice |  | `"all"` |  | printer, filament | Enforce Z-Hop behavior. One of `all`, `top`, `bottom`, `top_and_bottom`. | `retract_lift_enforce`, `filament_retract_lift_enforce` |
| `z_hop.type` | choice |  | `"slope"` |  | printer, filament | Type of Z-hop. One of `auto`, `normal`, `slope`, `spiral`. | `z_hop_types`, `filament_z_hop_types` |

## Options of Orca that are not settings

They serve Orca's way to keep presets, say what our files say elsewhere, or have no effect any more: `bed_custom_model`, `bed_custom_texture`, `brim_ears`, `compatible_machine_expression_group`, `compatible_printers`, `compatible_printers_condition`, `compatible_prints`, `compatible_prints_condition`, `compatible_process_expression_group`, `default_filament_profile`, `default_nozzle_volume_type`, `default_print_profile`, `different_settings_to_system`, `extruder_variant_list`, `filament_dev_value_count`, `filament_extruder_variant`, `filament_ids`, `filament_self_index`, `filament_settings_id`, `inherits`, `inherits_group`, `preset_name`, `preset_names`, `print_compatible_printers`, `print_extruder_id`, `print_extruder_variant`, `print_settings_id`, `printer_extruder_id`, `printer_extruder_variant`, `printer_model`, `printer_settings_id`, `printer_technology`, `printer_variant`, `tree_support_with_infill`, `upward_compatible_machine`.

How to reach a printer is no part of a preset: `bbl_use_printhost`, `flashforge_serial_number`, `host_type`, `print_host`, `print_host_webui`, `printer_agent`, `printhost_apikey`, `printhost_authorization_type`, `printhost_cafile`, `printhost_password`, `printhost_port`, `printhost_ssl_ignore_revoke`, `printhost_user`.
