//! Whether the toolhead can go down to a tower that is lower than the print.

use std::f64::consts::TAU;

use rslicer_config::PrintConfig;
use rslicer_config::enums::DraftShield;
use rslicer_geometry::{AreaOps, EPSILON_MM, Polygon, ROUND, UNITS_PER_MM, convex_hull};

/// Room for the tip of the nozzle in mm.
// Orca: libslic3r.h::MAX_OUTER_NOZZLE_DIAMETER
const NOZZLE_TIP: f64 = 4.0;

/// Something that is printed beside the tower.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Obstacle {
    /// Everything of it seen from above lies in here, on the plate.
    pub hull: Polygon,
    /// mm
    pub top: f64,
}

/// Whether nothing is hit while the nozzle is at the tower. `levels` are the heights of the print and of the tower for
/// each layer of the tower, in mm.
///
/// Next to the tip of the nozzle, nothing may stand out above the tower; within reach of the toolhead's body, nothing
/// above the nozzle; and nothing at all above the rod if it can sweep over it, or else above the lid.
// Orca: Print.cpp::compacted_wipe_tower_zone, compacted_wipe_tower_clearance, validate_compacted_wipe_tower_clearance
pub(super) fn is_clear(
    config: &PrintConfig,
    footprint: &Polygon,
    levels: &[[f64; 2]],
    obstacles: &[Obstacle],
) -> bool {
    let skirt = &config.skirt;
    let has_wall =
        skirt.draft_shield != DraftShield::Disabled || skirt.skirt_loops > 0 && skirt.skirt_height > 1;
    let sinks = levels.iter().any(|[print, tower]| print - tower > EPSILON_MM);
    if !sinks {
        return true;
    }
    if has_wall {
        return false;
    }
    let bed = &config.bed;
    // The nozzle rises along circles that reach beyond the tower.
    let lifts = (0..config.retraction.z_hop.len()).map(|f| {
        let slope = config.retraction.travel_slope.at(f).to_radians().atan();
        if slope > 0.0 { 2.0 * config.retraction.z_hop.at(f) / (TAU * slope) } else { 0.0 }
    });
    let reach = lifts.fold(0.0, f64::max);
    let grown = |by: f64| footprint.offset_with((reach + by) * UNITS_PER_MM, ROUND);
    let zone = grown(0.0);
    let (tip, body) = (grown(NOZZLE_TIP), grown(bed.extruder_clearance_radius));
    let rows = zone.bounds().inflated(bed.extruder_clearance_dist_to_rod * UNITS_PER_MM);
    obstacles.iter().filter(|o| !o.hull.is_empty()).all(|obstacle| {
        let rises = levels.iter().map(|[print, tower]| print.min(obstacle.top) - tower);
        let rise = rises.fold(0.0, f64::max);
        let hull = convex_hull(obstacle.hull.iter().copied());
        let bounds = hull.bounds();
        let is_under_rod = bounds.min.y < rows.max.y && bounds.max.y > rows.min.y;
        let mut allowed = if is_under_rod {
            bed.extruder_clearance_height_to_rod
        } else {
            bed.extruder_clearance_height_to_lid
        };
        if tip.overlaps(&hull) {
            allowed = 0.0;
        } else if body.overlaps(&hull) {
            allowed = allowed.min(bed.nozzle_height);
        }
        rise <= allowed + EPSILON_MM
    })
}

#[cfg(test)]
mod tests {
    use rslicer_config::List;
    use rslicer_geometry::Point;

    use super::*;

    fn square(x: f64, y: f64) -> Polygon {
        let corners = [[x, y], [x + 20.0, y], [x + 20.0, y + 20.0], [x, y + 20.0]];
        corners.into_iter().map(|c| Point::from_mm(c.into())).collect()
    }

    #[test]
    fn the_toolhead_needs_room_beside_a_low_tower() {
        // Orca: test_wipe_tower.cpp, compacted_wipe_tower_clearance
        let mut config = PrintConfig::default();
        config.retraction.z_hop = List::from(vec![0.0]);
        config.skirt.skirt_loops = 0;
        config.bed.extruder_clearance_radius = 60.0;
        config.bed.extruder_clearance_dist_to_rod = 30.0;
        config.bed.extruder_clearance_height_to_rod = 34.0;
        config.bed.extruder_clearance_height_to_lid = 90.0;
        config.bed.nozzle_height = 4.0;
        let tower = square(0.0, 0.0);
        let clear = |config: &PrintConfig, x, y, top, height: f64| {
            let obstacle = Obstacle { hull: square(x, y), top };
            is_clear(config, &tower, &[[0.2, 0.2], [height, 1.0]], &[obstacle])
        };
        // At the nozzle, only what is no higher than the tower.
        assert!(!clear(&config, 23.0, 0.0, 10.0, 10.0));
        assert!(clear(&config, 23.0, 0.0, 1.0, 10.0));
        // Below the body of the toolhead.
        assert!(clear(&config, 50.0, 0.0, 5.0, 10.0));
        assert!(!clear(&config, 50.0, 0.0, 5.5, 10.0));
        // What is not there yet does not matter.
        assert!(clear(&config, 50.0, 0.0, 50.0, 5.0));
        // Under the rod and beside it.
        assert!(clear(&config, 100.0, 0.0, 35.0, 50.0));
        assert!(!clear(&config, 100.0, 0.0, 36.0, 50.0));
        assert!(clear(&config, 100.0, 60.0, 36.0, 50.0));
        assert!(!clear(&config, 100.0, 60.0, 95.0, 95.0));
        config.skirt.draft_shield = DraftShield::Enabled;
        assert!(!clear(&config, 100.0, 60.0, 36.0, 50.0));
    }
}
