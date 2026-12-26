use std::sync::Arc;

use rslicer_config::PrintConfig;
use rslicer_config::enums::{GcodeFlavor, LiftSurfaces, LiftType};
use rslicer_geometry::{Point, Polygon, Segment, UNITS_PER_MM};
use rslicer_print::{FilamentId, Tools};

/// How the machine moves with a filament: the settings of the filament and of the nozzle that prints it.
#[derive(Clone, Debug)]
pub struct FilamentMotion {
    /// Filaments with the same number are fed by the same motor, so what one leaves pulled back holds for the next.
    pub feed: usize,
    /// mm² of the raw filament.
    pub cross_section: f64,
    pub flow_ratio: f64,
    /// mm³/s, or 0 if there is no limit.
    pub max_flow: f64,

    /// Retraction in mm, for a travel and for a change of filament.
    pub retraction: [f64; 2],
    /// mm added when a retraction is undone.
    pub restart_extra: [f64; 2],
    /// mm/s
    pub retract_speed: f64,
    pub unretract_speed: f64,
    /// Shares of the retraction done before and after a wipe.
    pub before_wipe: f64,
    pub after_wipe: f64,
    /// Units, or 0 not to wipe.
    pub wipe_distance: f64,
    /// Travels shorter than this many units keep the filament where it is.
    pub min_travel: f64,
    pub retract_at_layer_change: bool,

    /// mm
    pub lift: f64,
    pub lift_kind: LiftType,
    pub lift_surfaces: LiftSurfaces,
    /// Steepness of rising travels in radians.
    pub lift_slope: f64,
    /// Heights in mm between which the nozzle lifts. There is no upper limit if it is 0.
    pub lift_above: f64,
    pub lift_below: f64,

    /// mm/s
    pub travel_speed: f64,
    pub first_travel_speed: f64,
    /// mm/s, or 0 to use the speed of other travels.
    pub vertical_speed: f64,

    /// mm/s², or 0 if there is no limit.
    pub max_print_acceleration: f64,
    pub max_travel_acceleration: f64,
    /// mm/s in X and Y, or 0 if there is no limit.
    pub max_jerk: [f64; 2],
    /// Where the nozzle can go.
    pub area: Arc<Polygon>,
}

impl FilamentMotion {
    // Orca: Extruder.cpp, GCodeWriter.cpp::GCodeWriter::apply_print_config
    pub fn new(config: &PrintConfig, tools: &Tools, filament: FilamentId) -> Self {
        let f = filament.index();
        let n = tools.tool(filament).index();
        let (wipe, z_hop, flow, limits) = (&config.wipe, &config.z_hop, &config.flow, &config.limits);
        let whole = |v: f64| (v + 0.5).floor();
        let retract_speed = whole(config.retraction.speed.at(f));
        let unretract_speed = match whole(config.retraction.deretraction_speed.at(f)) {
            v if v > 0.0 => v,
            _ => retract_speed,
        };
        let before_wipe = config.retraction.before_wipe.at(f).fraction().clamp(0.0, 1.0);
        let after_wipe = config.retraction.after_wipe.at(f).fraction().clamp(0.0, 1.0 - before_wipe);
        let travel_speed = config.speed.travel.at(n);
        let first_travel_speed = config.speed.first_layer_travel.at(n).over(travel_speed);

        use GcodeFlavor as F;
        let flavor = config.gcode.flavor;
        let limited = matches!(flavor, F::MarlinLegacy | F::Marlin2 | F::Klipper | F::RepRapFirmware);
        // Values come in pairs, for the normal and the silent mode.
        let limit = |list: &rslicer_config::List<f64>| match limited {
            true => list.get(2 * n).or_else(|| list.first()).map_or(0.0, |v| v.round()),
            false => 0.0,
        };
        let mut max_print_acceleration = limit(&limits.max_acceleration.extruding);
        if flavor == F::Klipper {
            // One command sets the acceleration for all moves, so the limits of the axes count too.
            for axis in [&limits.max_acceleration.x, &limits.max_acceleration.y] {
                let axis = limit(axis);
                if axis > 0.0 {
                    max_print_acceleration = max_print_acceleration.min(axis);
                }
            }
        }
        let own_area = config.extruder.printable_area.get(n).filter(|a| a.len() >= 3);
        let area = own_area.map_or(&*config.bed.printable_area, |a| &**a);
        let mut area: Polygon = area.iter().map(|&p| Point::from_mm(p)).collect();
        area.make_ccw();
        let diameter = config.material.diameter.at(f);
        Self {
            feed: if config.multi_material.single_extruder { n } else { f },
            cross_section: std::f64::consts::PI / 4.0 * diameter * diameter,
            flow_ratio: flow.ratio.at(f),
            max_flow: flow.max_volumetric_speed.at(f),
            retraction: [config.retraction.length.at(f), config.retraction.tool_change.length.at(f)],
            restart_extra: [
                config.retraction.extra_restart_length.at(f),
                config.retraction.tool_change.extra_restart_length.at(f),
            ],
            retract_speed,
            unretract_speed,
            before_wipe,
            after_wipe,
            wipe_distance: if wipe.enabled.at(f) { wipe.distance.at(f) * UNITS_PER_MM } else { 0.0 },
            min_travel: config.retraction.min_travel.at(f) * UNITS_PER_MM,
            retract_at_layer_change: config.retraction.on_layer_change.at(f),
            lift: z_hop.height.at(f),
            lift_kind: z_hop.r#type.at(f),
            lift_surfaces: z_hop.surfaces.at(f),
            lift_slope: z_hop.slope_angle.at(f).to_radians(),
            lift_above: z_hop.above.at(f),
            lift_below: z_hop.below.at(f),
            travel_speed,
            first_travel_speed,
            vertical_speed: config.speed.travel_z.at(n),
            max_print_acceleration,
            max_travel_acceleration: match flavor {
                F::Marlin2 | F::RepRapFirmware => limit(&limits.max_acceleration.travel),
                _ => 0.0,
            },
            max_jerk: [limit(&limits.max_jerk.x), limit(&limits.max_jerk.y)],
            area: Arc::new(area),
        }
    }

    /// Whether a circle lies where the nozzle can go. Without a known area, everything does.
    // Orca: GCodeWriter.cpp::GCodeWriter::spiral_lift_fits_printable_area
    pub(super) fn reaches_around(&self, center: Point, radius: f64) -> bool {
        let area = &self.area;
        let clear = |s: Segment| s.distance_sq(center) >= radius * radius;
        area.len() < 3 || area.contains(center) && area.segments().all(clear)
    }
}
