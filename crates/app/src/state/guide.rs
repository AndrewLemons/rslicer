//! What a person needs to find and understand settings: the hand-picked essentials, plain explanations and everyday words.

pub mod dials;
pub mod quality;

use super::catalogue::Scope;

/// A setting on the *Essentials* page.
pub struct Essential {
    pub name: &'static str,
    pub group: &'static str,
    /// What it does and which way to turn it, without jargon.
    pub plain: &'static str,
}

const fn e(name: &'static str, group: &'static str, plain: &'static str) -> Essential {
    Essential { name, group, plain }
}

pub fn essentials(scope: Scope) -> &'static [Essential] {
    match scope {
        Scope::Print => PRINT,
        Scope::Filament => FILAMENT,
        Scope::Printer => PRINTER,
    }
}

/// The plain explanation, for any setting that has one.
pub fn plain(name: &str) -> Option<&'static str> {
    [PRINT, FILAMENT, PRINTER].into_iter().flatten().find(|e| e.name == name).map(|e| e.plain)
}

const PRINT: &[Essential] = &[
    e(
        "layer.height",
        "Look and strength",
        "How thick each layer is. Thinner layers look smoother on slopes and take longer; thicker ones print fast. Stay below \
         80% of the nozzle size.",
    ),
    e(
        "wall.loops",
        "Look and strength",
        "How many outlines surround the part. This is the best way to make a print stronger: 2 for decoration, 4 or more for \
         parts under load.",
    ),
    e(
        "sparse_infill.density",
        "Look and strength",
        "How full the inside is. 10 to 20% carries most prints. Above 40%, extra walls add more strength for the same plastic.",
    ),
    e(
        "sparse_infill.pattern",
        "Look and strength",
        "The pattern inside. Gyroid and cubic are strong in every direction, grid is quick, lightning only holds up the top.",
    ),
    e(
        "top_shell.layers",
        "Look and strength",
        "Solid layers on top. Add some if the infill shows through or the top has gaps.",
    ),
    e(
        "ironing.type",
        "Look and strength",
        "Passes the hot nozzle over flat tops to smooth them. Slow, and only useful on level surfaces.",
    ),
    e(
        "seam.position",
        "Look and strength",
        "Where each outline starts and ends, which leaves a faint line. “Back” hides it behind the part, “Aligned” puts it in \
         a corner, “Random” scatters it as small dots.",
    ),
    e(
        "fuzzy_skin.walls",
        "Look and strength",
        "Roughens the outside so that it hides layer lines and grips better.",
    ),
    e(
        "support.enabled",
        "Supports and sticking",
        "Prints scaffolding under parts that would otherwise hang in the air. You break it off afterwards.",
    ),
    e(
        "support.type",
        "Supports and sticking",
        "Tree supports use less plastic and leave fewer marks. Normal supports hold large flat undersides better.",
    ),
    e(
        "support.threshold_angle",
        "Supports and sticking",
        "Undersides flatter than this get supports. Raise it for more supports, lower it for fewer. Most printers manage 30°.",
    ),
    e(
        "support.on_build_plate_only",
        "Supports and sticking",
        "Only build supports that stand on the plate, never on the part itself, which would leave marks.",
    ),
    e(
        "brim.type",
        "Supports and sticking",
        "A thin rim around the first layer. It keeps small or tall parts from coming loose, and corners from lifting.",
    ),
    e(
        "layer.first_layer_height",
        "Supports and sticking",
        "Thickness of the first layer. A thicker one forgives an uneven plate.",
    ),
    e(
        "speed.outer_wall",
        "Speed",
        "Speed of the visible surface. Slow down if you see ripples or a dull finish.",
    ),
    e("speed.sparse_infill", "Speed", "Speed inside the part, where looks do not matter."),
    e("speed.first_layer", "Speed", "Slower helps the first layer stick."),
    e(
        "sequence.mode",
        "Special",
        "Print all objects together, or finish one before starting the next. One by one saves the rest if one fails, but needs \
         room for the print head.",
    ),
    e(
        "spiral_vase.enabled",
        "Special",
        "One continuous wall without a seam, open at the top. For vases and lampshades.",
    ),
    e(
        "prime_tower.enabled",
        "Special",
        "A small tower that cleans the nozzle after each color change. Leave it on for prints with several filaments.",
    ),
];

const FILAMENT: &[Essential] = &[
    e(
        "temperature.nozzle",
        "Temperature",
        "Hotter bonds layers better and flows faster; cooler reduces strings and sagging. Start from what the spool says.",
    ),
    e(
        "temperature.first_layer_nozzle",
        "Temperature",
        "Temperature while printing the first layer. A few degrees more help it stick.",
    ),
    e(
        "temperature.bed.high_temperature",
        "Temperature",
        "Keeps the print stuck to the plate. Raise it if corners lift.",
    ),
    e(
        "temperature.first_layer_bed.high_temperature",
        "Temperature",
        "Plate temperature while printing the first layer.",
    ),
    e("fan.min_speed", "Cooling", "Fan speed for layers that take long enough to cool by themselves."),
    e("fan.max_speed", "Cooling", "Fan speed for small, quick layers. Brittle materials like ABS want less."),
    e(
        "cooling.min_layer_time",
        "Cooling",
        "Layers that would finish sooner than this are slowed down so that they can harden.",
    ),
    e(
        "flow.ratio",
        "Flow",
        "Fine adjustment of how much plastic comes out. Lower it if surfaces bulge, raise it if lines do not touch. The flow \
         calibration finds the right value.",
    ),
    e(
        "flow.max_volumetric_speed",
        "Flow",
        "How fast your hotend can melt this filament. It limits every speed; too high a value gives thin, weak walls.",
    ),
    e("material.price", "Spool", "Price per kilogram, for the cost of a print."),
];

const PRINTER: &[Essential] = &[
    e("bed.printable_height", "Space", "The tallest print this printer can make."),
    e(
        "retraction.length",
        "Nozzle",
        "How far the filament is pulled back before the nozzle travels. More stops strings; too much clogs. Direct drives need \
         under 1 mm, Bowden tubes 3 to 6 mm.",
    ),
    e("z_hop.height", "Nozzle", "Lifts the nozzle while traveling so that it does not knock into the print."),
    e("gcode.start", "G-code", "Commands sent before the print: heating, homing, priming."),
    e("gcode.end", "G-code", "Commands sent after the print: cooling down, parking."),
];

/// Names for settings whose label only works under its heading.
const TITLES: &[(&str, &str)] = &[
    ("temperature.nozzle", "Nozzle temperature"),
    ("temperature.first_layer_nozzle", "Nozzle temperature, first layer"),
    ("temperature.bed.high_temperature", "Bed temperature"),
    ("temperature.first_layer_bed.high_temperature", "Bed temperature, first layer"),
    ("temperature.bed.textured_pei", "Bed temperature, textured plate"),
    ("temperature.first_layer_bed.textured_pei", "Bed temperature, textured plate, first layer"),
    ("fan.min_speed", "Slowest fan speed"),
    ("fan.max_speed", "Fastest fan speed"),
    ("cooling.min_layer_time", "Minimum layer time"),
    ("fan.max_layer_time", "Layer time for fan"),
    ("retraction.length", "Retraction length"),
    ("retraction.length", "Retraction length for this filament"),
    ("support.type", "Support type"),
    ("support.style", "Support style"),
    ("support.threshold_angle", "Support overhang angle"),
    ("support.on_build_plate_only", "Supports on plate only"),
    ("support.enabled", "Supports"),
    ("prime_tower.enabled", "Prime tower"),
    ("brim.type", "Brim"),
    ("ironing.type", "Ironing"),
    ("spiral_vase.enabled", "Vase mode"),
    ("sparse_infill.density", "Infill density"),
    ("sparse_infill.pattern", "Infill pattern"),
    ("line_width.default", "Line width"),
    ("speed.outer_wall", "Outer wall speed"),
    ("speed.inner_wall", "Inner wall speed"),
    ("speed.sparse_infill", "Infill speed"),
    ("speed.top_surface", "Top surface speed"),
    ("speed.travel", "Travel speed"),
    ("speed.first_layer", "First layer speed"),
    ("acceleration.default", "Acceleration"),
    ("elephant_foot.compensation", "Elephant foot compensation"),
    ("material.type", "Material"),
    ("material.price", "Filament price"),
    ("material.density", "Filament density"),
    ("flow.max_volumetric_speed", "Maximum flow"),
];

/// A name that stands on its own, for settings whose label does not.
pub fn title(key: &str) -> Option<&'static str> {
    TITLES.iter().find(|(k, _)| *k == key).map(|(_, title)| *title)
}

/// What people call a problem or a goal, and the settings that deal with it.
pub const EVERYDAY: &[(&str, &[&str])] = &[
    (
        "stringing strings hairs oozing blobs",
        &[
            "retraction.length",
            "temperature.nozzle",
            "z_hop.height",
            "wipe.enabled",
            "speed.travel",
            "travel.avoid_crossing_walls",
        ],
    ),
    (
        "warping curling lifting corners unstick not sticking adhesion bed loose falls over",
        &[
            "brim.type",
            "brim.width",
            "temperature.bed.high_temperature",
            "raft.layers",
            "speed.first_layer",
            "elephant_foot.compensation",
        ],
    ),
    (
        "stronger strength weak breaks brittle",
        &[
            "wall.loops",
            "sparse_infill.density",
            "top_shell.layers",
            "bottom_shell.layers",
            "sparse_infill.pattern",
        ],
    ),
    (
        "faster quick speed up time slow",
        &[
            "layer.height",
            "speed.outer_wall",
            "speed.inner_wall",
            "speed.sparse_infill",
            "acceleration.default",
        ],
    ),
    (
        "smooth top pillowing gaps holes in top rough",
        &["top_shell.layers", "ironing.type", "speed.top_surface", "wall.single_on_top"],
    ),
    (
        "scaffolding overhang drooping sagging",
        &[
            "support.enabled",
            "support.type",
            "support.threshold_angle",
            "fan.overhang.speed",
            "flow_ratio.bridge",
        ],
    ),
    ("seam line zits scar", &["seam.position", "wipe.on_loops"]),
    ("vase lampshade spiral", &["spiral_vase.enabled"]),
    (
        "ringing ghosting ripples vibration echo",
        &["speed.outer_wall", "acceleration.outer_wall", "acceleration.default"],
    ),
    (
        "tight fit too small holes tolerance size accuracy dimensions",
        &[
            "xy_compensation.hole",
            "xy_compensation.contour",
            "elephant_foot.compensation",
            "wall.precise_outer",
        ],
    ),
    ("elephant foot bulge first layer squished", &["elephant_foot.compensation", "layer.first_layer_height"]),
    ("texture grip hide layer lines", &["fuzzy_skin.walls"]),
    ("color colour change waste purge multicolor multicolour", &["prime_tower.enabled", "flush.into_infill"]),
    ("timelapse camera", &["timelapse.type"]),
    ("solid fill hollow", &["sparse_infill.density"]),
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
                let setting = catalogue.get(essential.name).unwrap_or_else(|| panic!("{}", essential.name));
                assert_eq!(setting.scope, scope, "{}", essential.name);
            }
        }
        for key in EVERYDAY.iter().flat_map(|(_, keys)| *keys) {
            assert!(catalogue.get(key).is_some(), "{key}");
        }
    }
}
