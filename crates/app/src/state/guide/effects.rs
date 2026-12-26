//! What happens when a setting goes up or down, in a few words each.

/// What more and what less of a setting do, for those where that is not in the name.
pub fn effects(name: &str) -> Option<(&'static str, &'static str)> {
    EFFECTS.iter().find(|(known, ..)| *known == name).map(|(_, up, down)| (*up, *down))
}

/// By the name of the setting: what more does, and what less does.
const EFFECTS: &[(&str, &str, &str)] = &[
    ("layer.height", "Faster, with steps that show more", "Smoother, and slower"),
    ("layer.first_layer_height", "Forgives an uneven plate", "A smoother underside"),
    ("wall.loops", "Stronger, more filament and time", "Lighter and faster"),
    ("top_shell.layers", "A closed, even top", "Infill can show through"),
    ("bottom_shell.layers", "Stiffer and tighter", "Faster"),
    ("sparse_infill.density", "Stiffer, more filament and time", "Lighter and faster, tops can sag"),
    ("sparse_infill.wall_overlap", "Infill holds on to the walls better", "Less shows on the outside"),
    ("line_width.default", "Fewer, stronger lines", "Finer details"),
    ("line_width.outer_wall", "Stronger walls", "Finer details"),
    ("support.threshold_angle", "More supports", "Fewer supports, more risk of sagging"),
    ("support.top_z_distance", "Supports come off more easily", "Smoother undersides"),
    ("support.xy_distance", "Supports come off more easily", "Holds up more, can touch the walls"),
    ("support.interface.top_layers", "Smoother undersides", "Less to break off"),
    ("support.interface.top_spacing", "Comes off more easily", "Smoother undersides"),
    ("support.pattern_spacing", "Less filament, easier to remove", "Sturdier supports"),
    ("brim.width", "Holds better", "Less to peel off"),
    ("brim.gap", "Peels off more easily", "Holds better"),
    ("skirt.loops", "Primes the nozzle longer", "Less filament"),
    ("raft.layers", "Holds on difficult plates", "Less filament and time"),
    ("elephant_foot.compensation", "A straighter bottom edge", "Holds the plate better"),
    ("speed.first_layer", "Faster", "Sticks better"),
    ("speed.outer_wall", "Faster, with more ripples", "Cleaner surfaces"),
    ("speed.inner_wall", "Faster", "Stronger, more even walls"),
    ("speed.sparse_infill", "Faster", "Less noise, better bonding"),
    ("speed.internal_solid_infill", "Faster", "Fewer gaps"),
    ("speed.top_surface", "Faster", "A more even top"),
    ("speed.bridge", "Less time to sag", "Lines hold on better"),
    ("speed.travel", "Faster, fewer strings", "Quieter"),
    ("speed.support", "Faster", "Supports fall over less"),
    ("acceleration.default", "Faster", "Less ringing and noise"),
    ("acceleration.outer_wall", "Faster", "Less ringing at corners"),
    ("jerk.default", "Faster corners", "Less ringing"),
    ("fuzzy_skin.thickness", "Rougher", "Finer texture"),
    ("fuzzy_skin.point_distance", "Coarser texture", "Finer texture, larger files"),
    ("ironing.flow", "Fills more gaps, can leave ridges", "Can leave gaps"),
    ("ironing.line_spacing", "Faster", "Smoother"),
    ("ironing.speed", "Faster", "Smoother"),
    ("prime_tower.width", "A steadier tower", "Takes less room"),
    ("prime_volume.default", "Cleaner colors", "Less waste"),
    ("flow_ratio.overall", "Closes gaps, can bulge", "Cleaner edges, can leave gaps"),
    ("flow.ratio", "Closes gaps, can bulge", "Cleaner edges, can leave gaps"),
    ("flow.max_volumetric_speed", "Faster, can leave thin walls", "Slower and safer"),
    ("pressure_advance.value", "Sharper corners, can leave gaps", "Fuller corners, can bulge"),
    ("temperature.nozzle", "Bonds better, more strings", "Fewer strings, weaker bonds"),
    ("temperature.first_layer_nozzle", "Sticks better", "Less spreading"),
    ("temperature.bed.high_temperature", "Sticks better, corners stay down", "A cleaner bottom edge"),
    ("temperature.bed.textured_pei", "Sticks better, corners stay down", "A cleaner bottom edge"),
    ("fan.min_speed", "Better overhangs", "Stronger bonds"),
    ("fan.max_speed", "Better overhangs", "Stronger bonds, less warping"),
    ("cooling.min_layer_time", "Small parts harden better", "Faster"),
    ("retraction.length", "Fewer strings, can clog", "Less wear, more strings"),
    ("retraction.speed", "Fewer strings", "Gentler to the filament"),
    ("retraction.min_travel", "Fewer pullbacks, more strings", "Cleaner, more wear"),
    ("z_hop.height", "Clears parts that curl up", "Fewer strings"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::catalogue::catalogue;

    #[test]
    fn effects_are_short_and_about_settings_that_exist() {
        for (name, up, down) in EFFECTS {
            assert!(catalogue().get(name).is_some(), "{name}");
            assert!(up != down && up.len().max(down.len()) < 42, "{name}");
        }
        assert_eq!(effects("wall.loops").unwrap().1, "Lighter and faster");
        assert_eq!(effects("notes.process"), None);
    }
}
