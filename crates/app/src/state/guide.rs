//! What a person needs to find and understand settings: the hand-picked essentials, plain explanations and everyday words.

use super::catalogue::Scope;

/// A setting on the *Essentials* page.
pub struct Essential {
    pub key: &'static str,
    pub group: &'static str,
    /// What it does and which way to turn it, without jargon.
    pub plain: &'static str,
}

const fn e(key: &'static str, group: &'static str, plain: &'static str) -> Essential {
    Essential { key, group, plain }
}

pub fn essentials(scope: Scope) -> &'static [Essential] {
    match scope {
        Scope::Print => PRINT,
        Scope::Filament => FILAMENT,
        Scope::Printer => PRINTER,
    }
}

/// The plain explanation, for any setting that has one.
pub fn plain(key: &str) -> Option<&'static str> {
    [PRINT, FILAMENT, PRINTER].into_iter().flatten().find(|e| e.key == key).map(|e| e.plain)
}

const PRINT: &[Essential] = &[
    e(
        "layer_height",
        "Look and strength",
        "How thick each layer is. Thinner layers look smoother on slopes and take longer; thicker ones print fast. Stay below \
         80% of the nozzle size.",
    ),
    e(
        "wall_loops",
        "Look and strength",
        "How many outlines surround the part. This is the best way to make a print stronger: 2 for decoration, 4 or more for \
         parts under load.",
    ),
    e(
        "sparse_infill_density",
        "Look and strength",
        "How full the inside is. 10 to 20% carries most prints. Above 40%, extra walls add more strength for the same plastic.",
    ),
    e(
        "sparse_infill_pattern",
        "Look and strength",
        "The pattern inside. Gyroid and cubic are strong in every direction, grid is quick, lightning only holds up the top.",
    ),
    e(
        "top_shell_layers",
        "Look and strength",
        "Solid layers on top. Add some if the infill shows through or the top has gaps.",
    ),
    e(
        "ironing_type",
        "Look and strength",
        "Passes the hot nozzle over flat tops to smooth them. Slow, and only useful on level surfaces.",
    ),
    e(
        "seam_position",
        "Look and strength",
        "Where each outline starts and ends, which leaves a faint line. “Back” hides it behind the part, “Aligned” puts it in \
         a corner, “Random” scatters it as small dots.",
    ),
    e(
        "fuzzy_skin",
        "Look and strength",
        "Roughens the outside so that it hides layer lines and grips better.",
    ),
    e(
        "enable_support",
        "Supports and sticking",
        "Prints scaffolding under parts that would otherwise hang in the air. You break it off afterwards.",
    ),
    e(
        "support_type",
        "Supports and sticking",
        "Tree supports use less plastic and leave fewer marks. Normal supports hold large flat undersides better.",
    ),
    e(
        "support_threshold_angle",
        "Supports and sticking",
        "Undersides flatter than this get supports. Raise it for more supports, lower it for fewer. Most printers manage 30°.",
    ),
    e(
        "support_on_build_plate_only",
        "Supports and sticking",
        "Only build supports that stand on the plate, never on the part itself, which would leave marks.",
    ),
    e(
        "brim_type",
        "Supports and sticking",
        "A thin rim around the first layer. It keeps small or tall parts from coming loose, and corners from lifting.",
    ),
    e(
        "initial_layer_print_height",
        "Supports and sticking",
        "Thickness of the first layer. A thicker one forgives an uneven plate.",
    ),
    e(
        "outer_wall_speed",
        "Speed",
        "Speed of the visible surface. Slow down if you see ripples or a dull finish.",
    ),
    e("sparse_infill_speed", "Speed", "Speed inside the part, where looks do not matter."),
    e("initial_layer_speed", "Speed", "Slower helps the first layer stick."),
    e(
        "print_sequence",
        "Special",
        "Print all objects together, or finish one before starting the next. One by one saves the rest if one fails, but needs \
         room for the print head.",
    ),
    e(
        "spiral_mode",
        "Special",
        "One continuous wall without a seam, open at the top. For vases and lampshades.",
    ),
    e(
        "enable_prime_tower",
        "Special",
        "A small tower that cleans the nozzle after each colour change. Leave it on for prints with several filaments.",
    ),
];

const FILAMENT: &[Essential] = &[
    e(
        "nozzle_temperature",
        "Temperature",
        "Hotter bonds layers better and flows faster; cooler reduces strings and sagging. Start from what the spool says.",
    ),
    e(
        "nozzle_temperature_initial_layer",
        "Temperature",
        "Temperature while printing the first layer. A few degrees more help it stick.",
    ),
    e("hot_plate_temp", "Temperature", "Keeps the print stuck to the plate. Raise it if corners lift."),
    e("hot_plate_temp_initial_layer", "Temperature", "Plate temperature while printing the first layer."),
    e("fan_min_speed", "Cooling", "Fan speed for layers that take long enough to cool by themselves."),
    e("fan_max_speed", "Cooling", "Fan speed for small, quick layers. Brittle materials like ABS want less."),
    e(
        "slow_down_layer_time",
        "Cooling",
        "Layers that would finish sooner than this are slowed down so that they can harden.",
    ),
    e(
        "filament_flow_ratio",
        "Flow",
        "Fine adjustment of how much plastic comes out. Lower it if surfaces bulge, raise it if lines do not touch. The flow \
         calibration finds the right value.",
    ),
    e(
        "filament_max_volumetric_speed",
        "Flow",
        "How fast your hotend can melt this filament. It limits every speed; too high a value gives thin, weak walls.",
    ),
    e("filament_cost", "Spool", "Price per kilogram, for the cost of a print."),
];

const PRINTER: &[Essential] = &[
    e("printable_height", "Space", "The tallest print this printer can make."),
    e(
        "retraction_length",
        "Nozzle",
        "How far the filament is pulled back before the nozzle travels. More stops strings; too much clogs. Direct drives need \
         under 1 mm, Bowden tubes 3 to 6 mm.",
    ),
    e("z_hop", "Nozzle", "Lifts the nozzle while travelling so that it does not knock into the print."),
    e("machine_start_gcode", "G-code", "Commands sent before the print: heating, homing, priming."),
    e("machine_end_gcode", "G-code", "Commands sent after the print: cooling down, parking."),
];

/// Names for settings whose label only works under its heading.
const TITLES: &[(&str, &str)] = &[
    ("nozzle_temperature", "Nozzle temperature"),
    ("nozzle_temperature_initial_layer", "Nozzle temperature, first layer"),
    ("hot_plate_temp", "Bed temperature"),
    ("hot_plate_temp_initial_layer", "Bed temperature, first layer"),
    ("textured_plate_temp", "Bed temperature, textured plate"),
    ("textured_plate_temp_initial_layer", "Bed temperature, textured plate, first layer"),
    ("fan_min_speed", "Slowest fan speed"),
    ("fan_max_speed", "Fastest fan speed"),
    ("slow_down_layer_time", "Minimum layer time"),
    ("fan_cooling_layer_time", "Layer time for fan"),
    ("retraction_length", "Retraction length"),
    ("filament_retraction_length", "Retraction length for this filament"),
    ("support_type", "Support type"),
    ("support_style", "Support style"),
    ("support_threshold_angle", "Support overhang angle"),
    ("support_on_build_plate_only", "Supports on plate only"),
    ("enable_support", "Supports"),
    ("enable_prime_tower", "Prime tower"),
    ("brim_type", "Brim"),
    ("ironing_type", "Ironing"),
    ("spiral_mode", "Vase mode"),
    ("sparse_infill_density", "Infill density"),
    ("sparse_infill_pattern", "Infill pattern"),
    ("line_width", "Line width"),
    ("outer_wall_speed", "Outer wall speed"),
    ("inner_wall_speed", "Inner wall speed"),
    ("sparse_infill_speed", "Infill speed"),
    ("top_surface_speed", "Top surface speed"),
    ("travel_speed", "Travel speed"),
    ("initial_layer_speed", "First layer speed"),
    ("default_acceleration", "Acceleration"),
    ("elefant_foot_compensation", "Elephant foot compensation"),
    ("filament_type", "Material"),
    ("filament_cost", "Filament price"),
    ("filament_density", "Filament density"),
    ("filament_max_volumetric_speed", "Maximum flow"),
];

/// A name that stands on its own, for settings whose label does not.
pub fn title(key: &str) -> Option<&'static str> {
    TITLES.iter().find(|(k, _)| *k == key).map(|(_, title)| *title)
}

/// What people call a problem or a goal, and the settings that deal with it.
pub const EVERYDAY: &[(&str, &[&str])] = &[
    (
        "stringing strings hairs oozing blobs",
        &["retraction_length", "nozzle_temperature", "z_hop", "wipe", "travel_speed", "reduce_crossing_wall"],
    ),
    (
        "warping curling lifting corners unstick not sticking adhesion bed loose falls over",
        &[
            "brim_type",
            "brim_width",
            "hot_plate_temp",
            "raft_layers",
            "initial_layer_speed",
            "elefant_foot_compensation",
        ],
    ),
    (
        "stronger strength weak breaks brittle",
        &[
            "wall_loops",
            "sparse_infill_density",
            "top_shell_layers",
            "bottom_shell_layers",
            "sparse_infill_pattern",
        ],
    ),
    (
        "faster quick speed up time slow",
        &[
            "layer_height",
            "outer_wall_speed",
            "inner_wall_speed",
            "sparse_infill_speed",
            "default_acceleration",
        ],
    ),
    (
        "smooth top pillowing gaps holes in top rough",
        &["top_shell_layers", "ironing_type", "top_surface_speed", "only_one_wall_top"],
    ),
    (
        "scaffolding overhang drooping sagging",
        &["enable_support", "support_type", "support_threshold_angle", "overhang_fan_speed", "bridge_flow"],
    ),
    ("seam line zits scar", &["seam_position", "wipe_on_loops"]),
    ("vase lampshade spiral", &["spiral_mode"]),
    (
        "ringing ghosting ripples vibration echo",
        &["outer_wall_speed", "outer_wall_acceleration", "default_acceleration"],
    ),
    (
        "tight fit too small holes tolerance size accuracy dimensions",
        &[
            "xy_hole_compensation",
            "xy_contour_compensation",
            "elefant_foot_compensation",
            "precise_outer_wall",
        ],
    ),
    (
        "elephant foot bulge first layer squished",
        &["elefant_foot_compensation", "initial_layer_print_height"],
    ),
    ("texture grip hide layer lines", &["fuzzy_skin"]),
    ("colour change waste purge multicolour", &["enable_prime_tower", "flush_into_infill"]),
    ("timelapse camera", &["timelapse_type"]),
    ("solid fill hollow", &["sparse_infill_density"]),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::catalogue::catalogue;

    #[test]
    fn the_guide_only_mentions_settings_that_exist() {
        let catalogue = catalogue();
        for scope in [Scope::Print, Scope::Filament, Scope::Printer] {
            for essential in essentials(scope) {
                let setting = catalogue.get(essential.key).unwrap_or_else(|| panic!("{}", essential.key));
                assert_eq!(setting.scope, scope, "{}", essential.key);
            }
        }
        for key in EVERYDAY.iter().flat_map(|(_, keys)| *keys) {
            assert!(catalogue.get(key).is_some(), "{key}");
        }
    }
}
