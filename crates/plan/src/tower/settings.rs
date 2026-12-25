//! What the tower takes from the settings, resolved for each filament.

use std::f64::consts::PI;

use rslicer_config::PrintConfig;
use rslicer_config::enums::{
    ArcFitting, GcodeFlavor, PrimeVolumeMode, TimelapseMode, WipeTowerType, WipeTowerWallType,
};
use rslicer_geometry::glam::DVec2;
use rslicer_print::{FilamentId, ToolId};

/// Width of tower lines for a nozzle of 1 mm.
// Orca: WipeTower.hpp Width_To_Nozzle_Ratio
const LINE_PER_NOZZLE: f64 = 1.25;
/// mm² that a line loses at its round sides, for each mm² of the square of its height.
const ROUND_SIDES: f64 = 1.0 - PI / 4.0;
/// mm³ to prime a nozzle with if the user wants to save filament.
// Orca: WipeTower.cpp::WipeTower::WipeTower
const SAVING_PRIME_VOLUME: f64 = 15.0;
/// Seconds between the speeds in `filament_ramming_parameters`.
const RAMMING_STEP: f64 = 0.25;
/// Width and depth of a tower in mm: more than any bed has.
pub(super) const MOST_SIZE: f64 = 1000.0;

/// Cross-section of a line in mm².
// Orca: Flow::mm3_per_mm
pub(super) fn section(width: f64, height: f64) -> f64 {
    height * (width - height * ROUND_SIDES).max(0.0)
}

/// Pushing out the filament in a nozzle before it is changed, as lines on the tower.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ramming {
    /// (mm³/s, s), one after the other.
    pub steps: Vec<(f64, f64)>,
    /// Width of the lines, and the distance between them, in mm.
    pub width: f64,
    pub pitch: f64,
}

impl Ramming {
    pub fn volume(&self) -> f64 {
        self.steps.iter().map(|(flow, time)| flow * time).sum()
    }
}

/// Pulling a filament out of a hotend that several share, and pushing the next one in.
// Orca: WipeTower2.hpp::FilamentParameters
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Swap {
    pub loading_speed: f64,
    pub loading_speed_start: f64,
    pub unloading_speed: f64,
    pub unloading_speed_start: f64,
    pub delay: f64,
    pub cooling_moves: usize,
    pub cooling_speeds: [f64; 2],
    pub stamping_speed: f64,
    pub stamping_distance: f64,
}

/// Leaving a nozzle for another that has a rest in between, on printers that map filaments.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Parting {
    /// mm of filament.
    pub length: f64,
    /// mm³/s
    pub flow: f64,
    /// Seconds to move on without pushing, for filaments that ooze.
    pub travel_time: f64,
    /// °C, or 0.
    pub precooled: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Filament {
    /// mm² of the raw filament.
    pub area: f64,
    pub temperature: [i32; 2],
    /// Filaments of different categories do not stick to each other.
    pub category: i32,
    /// Soluble or meant for support: no good for the walls of the tower.
    pub is_weak: bool,
    pub is_soluble: bool,
    /// mm³/s, or infinite.
    pub max_flow: f64,
    pub retraction: f64,
    pub retract_speed: f64,
    pub unretract_speed: f64,
    /// mm³ to prime a nozzle with that has had a rest, after a change of the extruder and of the hotend.
    pub prime: [f64; 2],
    /// After a change of the extruder and of the hotend.
    pub parting: [Parting; 2],
    pub ramming: Option<Ramming>,
    pub swap: Swap,
    pub min_purge: f64,
    /// mm² to smooth at the start of a wipe.
    pub ironing_area: f64,
    /// Degrees that the nozzle is colder until it wipes.
    pub cooled_by: f64,
    pub interface: Interface,
}

/// What changes for the lines between filaments that do not stick to each other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Interface {
    /// mm to push out before the first line, and how far outside it starts.
    pub extra_length: f64,
    pub distance: f64,
    pub volume: f64,
    pub temperature: i32,
}

/// The single hotend of printers that swap filaments with moves in this stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hotend {
    pub cooling_tube_retraction: f64,
    pub cooling_tube_length: f64,
    pub parking_retraction: f64,
    pub extra_loading: f64,
    /// Sets the current of the extruder's motor, if quick moves of filament need more of it.
    pub current_command: Option<&'static str>,
    /// The third generation of Prusa's changer for the MK4, which wants to be cooler while ramming.
    pub is_mmu3: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Settings {
    /// The design for printers of Bambu Lab, which flush elsewhere and only prime on the tower. They also have several
    /// nozzles for many filaments.
    pub primes_only: bool,
    /// mm³ to wipe after each change, unless that depends on the filaments.
    pub prime_volume: Option<f64>,
    pub position: DVec2,
    /// Radians.
    pub rotation: f64,
    pub width: f64,
    /// mm, negative to choose one by the height of the tower.
    pub brim: f64,
    /// Width of a line.
    pub line: f64,
    pub nozzle: f64,
    pub wall: WipeTowerWallType,
    pub rib_width: f64,
    pub extra_rib_length: f64,
    pub fillet: bool,
    /// Radians, half of the angle at the apex.
    pub cone: f64,
    /// Distance between wiped lines, as a multiple of their width.
    pub spacing: f64,
    /// Flow and thus width of wiped lines, as a multiple of what other lines have.
    pub flow: f64,
    pub bridge: f64,
    pub keeps_depth: bool,
    pub leaves_gaps: bool,
    pub irons: bool,
    pub handles_interfaces: bool,
    pub cools_after_interfaces: bool,
    pub ramming: bool,
    /// Present if filaments are swapped with moves of this stream.
    pub hotend: Option<Hotend>,
    pub primes_first: bool,
    pub waits_beside: bool,
    /// Layers without a change are left out, so the tower is lower than the print.
    pub skips_sparse: bool,
    pub combines_sparse: bool,
    pub walls_first: bool,
    pub wall_filament: Option<FilamentId>,
    pub first_speed: f64,
    /// mm/s for walls, wiping and what else fills the tower.
    pub wall_speed: f64,
    pub wipe_speed: f64,
    pub travel_speed: f64,
    pub first_flow: f64,
    pub precools: bool,
    pub arcs: bool,
    pub filaments: Vec<Filament>,
    /// °C/s of each extruder.
    pub cooling_rates: Vec<f64>,
    pub max_layer_heights: Vec<f64>,
    pub printable_heights: Vec<f64>,
}

/// `width% step% flow flow ... | points of the curve in the dialog`
// Orca: WipeTower2.cpp::WipeTower2::set_extruder
fn parse_ramming(text: &str, line: f64) -> Option<Ramming> {
    let mut numbers = text.split('|').next()?.split_whitespace().map(|n| n.trim_matches('"').parse::<f64>());
    let mut next = || numbers.next()?.ok().filter(|n| n.is_finite() && *n >= 0.0);
    let width = line * next()? / 100.0;
    let pitch = width * next()? / 100.0;
    let steps: Vec<_> = std::iter::from_fn(next).filter(|f| *f > 0.0).map(|f| (f, RAMMING_STEP)).collect();
    (width > 0.0 && pitch > 0.0 && !steps.is_empty()).then_some(Ramming { steps, width, pitch })
}

impl Settings {
    /// `speeds` are those of inner walls and sparse infill in mm/s: the tower prints no faster.
    // Orca: WipeTower.cpp::WipeTower::WipeTower, set_extruder; WipeTower2.cpp::WipeTower2::WipeTower2, set_extruder
    pub fn new(config: &PrintConfig, kind: WipeTowerType, tool: ToolId, speeds: [f64; 2]) -> Self {
        let primes_only = kind == WipeTowerType::Type1;
        let (tower, changes, extruders) = (&config.tower, &config.filament_change, &config.extruders);
        let nozzle = extruders.nozzle_diameter.at(tool.index()).max(0.05);
        let line = nozzle * LINE_PER_NOZZLE;
        let swaps = !primes_only && changes.single_extruder_multi_material;
        let notes = config.output.printer_notes.to_uppercase();
        let ramming = tower.enable_filament_ramming;
        let smooth = config.output.timelapse_type == TimelapseMode::Smooth;
        // These need the whole tower.
        let is_whole = smooth || config.bed.enable_wrapping_detection;
        let skips_sparse = tower.wipe_tower_no_sparse_layers && !is_whole;
        let max_speed = tower.wipe_tower_max_purge_speed.max(1.0);
        let limited = |speed: f64| if speed > 0.0 { speed.min(max_speed) } else { max_speed };
        let count = config.filament.filament_diameter.len().max(1);
        Self {
            primes_only,
            prime_volume: (!(tower.purge_in_prime_tower && changes.single_extruder_multi_material))
                .then_some(tower.prime_volume.max(0.0)),
            position: DVec2::new(tower.wipe_tower_x.at(0), tower.wipe_tower_y.at(0)),
            rotation: tower.wipe_tower_rotation_angle.to_radians(),
            width: tower.prime_tower_width,
            brim: tower.prime_tower_brim_width,
            line,
            nozzle,
            wall: match tower.wipe_tower_wall_type {
                WipeTowerWallType::Cone if primes_only => WipeTowerWallType::Rectangle,
                wall => wall,
            },
            rib_width: tower.wipe_tower_rib_width.max(0.0),
            extra_rib_length: tower.wipe_tower_extra_rib_length,
            fillet: tower.wipe_tower_fillet_wall,
            cone: (tower.wipe_tower_cone_angle.clamp(0.0, 170.0) / 2.0).to_radians(),
            spacing: if primes_only {
                tower.prime_tower_infill_gap.fraction().max(1.0)
            } else {
                tower.wipe_tower_extra_spacing.fraction().max(1.0)
            },
            flow: if primes_only { 1.0 } else { tower.wipe_tower_extra_flow.fraction().max(1.0) },
            bridge: tower.wipe_tower_bridging.max(1.0),
            keeps_depth: primes_only && tower.prime_tower_enable_framework,
            leaves_gaps: tower.prime_tower_skip_points
                && tower.wipe_tower_wall_type != WipeTowerWallType::Cone,
            irons: !primes_only || tower.prime_tower_flat_ironing,
            handles_interfaces: tower.enable_tower_interface_features,
            cools_after_interfaces: tower.enable_tower_interface_cooldown_during_tower,
            ramming,
            hotend: swaps.then(|| Hotend {
                cooling_tube_retraction: changes.cooling_tube_retraction,
                cooling_tube_length: changes.cooling_tube_length,
                parking_retraction: changes.parking_pos_retraction,
                extra_loading: changes.extra_loading_move,
                current_command: match config.output.gcode_flavor {
                    _ if !changes.high_current_on_filament_swap => None,
                    GcodeFlavor::Klipper => None,
                    GcodeFlavor::RepRapSprinter | GcodeFlavor::RepRapFirmware => Some("M906"),
                    _ => Some("M907"),
                },
                is_mmu3: notes.contains("PRINTER_MODEL_MK4") && notes.contains("MMU"),
            }),
            primes_first: swaps && tower.single_extruder_multi_material_priming,
            waits_beside: !swaps && tower.wait_for_temp_on_wipe_tower,
            skips_sparse,
            combines_sparse: tower.wipe_tower_sparse_layers_combination && !skips_sparse && !is_whole,
            walls_first: smooth,
            wall_filament: FilamentId::from_config(tower.wipe_tower_filament).filter(|f| f.index() < count),
            first_speed: config.first_layer.initial_layer_speed.at(tool.index()).clamp(1.0, max_speed),
            wall_speed: limited(if primes_only { 0.0 } else { speeds[0] }),
            wipe_speed: limited(if primes_only { 0.0 } else { speeds[1] }),
            travel_speed: config.travel.travel_speed.at(tool.index()).max(1.0),
            first_flow: 1.0,
            precools: config.temperature.enable_pre_heating,
            arcs: config.output.enable_arc_fitting != ArcFitting::Disabled,
            filaments: (0..count).map(|f| Filament::new(config, f, line, swaps)).collect(),
            cooling_rates: config.temperature.hotend_cooling_rate.to_vec(),
            max_layer_heights: (0..extruders.nozzle_diameter.len().max(1))
                .map(|t| match extruders.max_layer_height.at(t) {
                    max if max > 0.0 => max,
                    _ => 0.75 * extruders.nozzle_diameter.at(t),
                })
                .collect(),
            printable_heights: config.bed.extruder_printable_height.to_vec(),
        }
    }

    /// The line that leaves a nozzle before a change to another.
    // Orca: WipeTower.cpp::WipeTower::nozzle_change_perimeter_width
    pub fn parting_line(&self) -> f64 {
        const LINES: [(f64, f64); 4] = [(0.2, 0.5), (0.4, 1.0), (0.6, 1.2), (0.8, 1.4)];
        let known = LINES.iter().find(|(nozzle, _)| (nozzle - self.nozzle).abs() < 0.01);
        known.map_or(2.0 * self.line, |(_, line)| *line)
    }

    /// Width of the lines that wipe.
    pub fn wipe_line(&self) -> f64 {
        self.line * self.flow
    }
}

impl Filament {
    fn new(config: &PrintConfig, f: usize, line: f64, swaps: bool) -> Self {
        let (filament, changes, t) = (&config.filament, &config.filament_change, &config.temperature);
        let tower = &config.tower;
        let diameter = filament.filament_diameter.at(f);
        let positive = |v: f64, other: f64| if v > 0.0 { v } else { other };
        let max_flow = positive(filament.filament_max_volumetric_speed.at(f), f64::INFINITY);
        let prime = |v: f64| match tower.prime_volume_mode {
            PrimeVolumeMode::Saving => SAVING_PRIME_VOLUME,
            _ => v,
        };
        let is_soluble = filament.filament_soluble.at(f);
        let retract_speed = positive(config.retraction.retraction_speed.at(f), 30.0);
        let ramming = if !tower.enable_filament_ramming {
            None
        } else if swaps {
            parse_ramming(&changes.filament_ramming_parameters.at(f), line)
        } else if changes.filament_multitool_ramming.at(f) {
            let (volume, flow) = (
                changes.filament_multitool_ramming_volume.at(f),
                changes.filament_multitool_ramming_flow.at(f),
            );
            // The line is twice as wide as others.
            (volume > 0.0 && flow > 0.0).then(|| Ramming {
                steps: vec![(flow, volume / flow)],
                width: 2.0 * line,
                pitch: 2.0 * line,
            })
        } else {
            None
        };
        let normal = t.nozzle_temperature.at(f);
        let parting = |length: f64, flow: f64, travel_time: f64, precooled: i32| Parting {
            length: length.max(0.0),
            flow: positive(flow, if max_flow.is_finite() { max_flow } else { 10.0 }),
            travel_time: travel_time.max(0.0),
            precooled: precooled.max(0),
        };
        Self {
            area: PI / 4.0 * diameter * diameter,
            temperature: [t.nozzle_temperature_initial_layer.at(f), normal],
            category: filament.filament_adhesiveness_category.at(f),
            is_weak: is_soluble || filament.filament_is_support.at(f),
            is_soluble,
            max_flow,
            retraction: config.retraction.retraction_length.at(f).max(0.0),
            retract_speed,
            unretract_speed: positive(config.retraction.deretraction_speed.at(f), retract_speed),
            prime: [
                prime(changes.filament_prime_volume.at(f)),
                prime(changes.filament_prime_volume_nc.at(f)),
            ],
            parting: [
                parting(
                    changes.filament_change_length.at(f),
                    changes.filament_ramming_volumetric_speed.at(f),
                    changes.filament_ramming_travel_time.at(f),
                    changes.filament_pre_cooling_temperature.at(f),
                ),
                parting(
                    changes.filament_change_length_nc.at(f),
                    changes.filament_ramming_volumetric_speed_nc.at(f),
                    changes.filament_ramming_travel_time_nc.at(f),
                    changes.filament_pre_cooling_temperature_nc.at(f),
                ),
            ],
            ramming,
            swap: Swap {
                loading_speed: positive(changes.filament_loading_speed.at(f), 28.0),
                loading_speed_start: positive(changes.filament_loading_speed_start.at(f), 3.0),
                unloading_speed: positive(changes.filament_unloading_speed.at(f), 90.0),
                unloading_speed_start: positive(changes.filament_unloading_speed_start.at(f), 100.0),
                delay: changes.filament_toolchange_delay.at(f).max(0.0),
                cooling_moves: changes.filament_cooling_moves.at(f).max(0) as usize,
                cooling_speeds: [
                    positive(changes.filament_cooling_initial_speed.at(f), 2.2),
                    positive(changes.filament_cooling_final_speed.at(f), 3.4),
                ],
                stamping_speed: positive(changes.filament_stamping_loading_speed.at(f), 1.0),
                stamping_distance: changes.filament_stamping_distance.at(f).max(0.0),
            },
            min_purge: changes.filament_minimal_purge_on_wipe_tower.at(f).max(0.0),
            ironing_area: changes.filament_tower_ironing_area.at(f).max(0.0),
            cooled_by: changes.filament_cooling_before_tower.at(f).max(0.0),
            interface: Interface {
                extra_length: changes.filament_tower_interface_pre_extrusion_length.at(f).max(0.0),
                distance: changes.filament_tower_interface_pre_extrusion_dist.at(f).max(0.0),
                // The setting is a length.
                volume: changes.filament_tower_interface_purge_volume.at(f).max(0.0) * PI / 4.0
                    * diameter
                    * diameter,
                temperature: match changes.filament_tower_interface_print_temp.at(f) {
                    t if t > 0 => t,
                    _ => match t.nozzle_temperature_range_high.at(f) {
                        high if high > 0 => high,
                        _ => normal,
                    },
                },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ramming() {
        let text = "\"120 100 6.6 6.8 7.2| 0.05 6.6 0.45 6.8\"";
        let ramming = parse_ramming(text, 0.5).unwrap();
        assert_eq!((ramming.width, ramming.pitch), (0.6, 0.6));
        assert_eq!(ramming.steps, [(6.6, 0.25), (6.8, 0.25), (7.2, 0.25)]);
        assert!(parse_ramming("", 0.5).is_none());
        assert!(parse_ramming("120 100", 0.5).is_none());
    }
}
