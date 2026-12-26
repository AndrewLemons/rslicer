//! What a person needs to find and understand settings: the dials for what matters most, plain explanations and everyday words.

pub mod dials;
pub mod effects;
pub mod idle;
pub mod quality;
pub mod topics;

/// A setting in plain words: its name, what it does and which way to turn it, without jargon.
struct Explained {
    name: &'static str,
    plain: &'static str,
}

const fn e(name: &'static str, plain: &'static str) -> Explained {
    Explained { name, plain }
}

/// The plain explanation, for the settings that matter most.
pub fn plain(name: &str) -> Option<&'static str> {
    EXPLAINED.iter().find(|e| e.name == name).map(|e| e.plain)
}

const EXPLAINED: &[Explained] = &[
    e(
        "layer.height",
        "How thick each layer is. Thinner layers look smoother on slopes and take longer; thicker ones print fast. Stay below \
         80% of the nozzle size.",
    ),
    e(
        "wall.loops",
        "How many outlines surround the part. This is the best way to make a print stronger: 2 for decoration, 4 or more for \
         parts under load.",
    ),
    e(
        "sparse_infill.density",
        "How full the inside is. 10 to 20% carries most prints. Above 40%, extra walls add more strength for the same plastic.",
    ),
    e(
        "sparse_infill.pattern",
        "The pattern inside. Gyroid and cubic are strong in every direction, grid is quick, lightning only holds up the top.",
    ),
    e("top_shell.layers", "Solid layers on top. Add some if the infill shows through or the top has gaps."),
    e(
        "ironing.type",
        "Passes the hot nozzle over flat tops to smooth them. Slow, and only useful on level surfaces.",
    ),
    e(
        "seam.position",
        "Where each outline starts and ends, which leaves a faint line. “Back” hides it behind the part, “Aligned” puts it in \
         a corner, “Random” scatters it as small dots.",
    ),
    e("fuzzy_skin.walls", "Roughens the outside so that it hides layer lines and grips better."),
    e(
        "support.enabled",
        "Prints scaffolding under parts that would otherwise hang in the air. You break it off afterwards.",
    ),
    e(
        "support.type",
        "Tree supports use less plastic and leave fewer marks. Normal supports hold large flat undersides better.",
    ),
    e(
        "support.threshold_angle",
        "Undersides flatter than this get supports. Raise it for more supports, lower it for fewer. Most printers manage 30°.",
    ),
    e(
        "support.on_build_plate_only",
        "Only build supports that stand on the plate, never on the part itself, which would leave marks.",
    ),
    e(
        "brim.type",
        "A thin rim around the first layer. It keeps small or tall parts from coming loose, and corners from lifting.",
    ),
    e("layer.first_layer_height", "Thickness of the first layer. A thicker one forgives an uneven plate."),
    e("speed.outer_wall", "Speed of the visible surface. Slow down if you see ripples or a dull finish."),
    e("speed.sparse_infill", "Speed inside the part, where looks do not matter."),
    e("speed.first_layer", "Slower helps the first layer stick."),
    e(
        "sequence.mode",
        "Print all objects together, or finish one before starting the next. One by one saves the rest if one fails, but needs \
         room for the print head.",
    ),
    e(
        "spiral_vase.enabled",
        "One continuous wall without a seam, open at the top. For vases and lampshades.",
    ),
    e(
        "prime_tower.enabled",
        "A small tower that cleans the nozzle after each color change. Leave it on for prints with several filaments.",
    ),
    e(
        "temperature.nozzle",
        "Hotter bonds layers better and flows faster; cooler reduces strings and sagging. Start from what the spool says.",
    ),
    e(
        "temperature.first_layer_nozzle",
        "Temperature while printing the first layer. A few degrees more help it stick.",
    ),
    e("temperature.bed.high_temperature", "Keeps the print stuck to the plate. Raise it if corners lift."),
    e("temperature.first_layer_bed.high_temperature", "Plate temperature while printing the first layer."),
    e("fan.min_speed", "Fan speed for layers that take long enough to cool by themselves."),
    e("fan.max_speed", "Fan speed for small, quick layers. Brittle materials like ABS want less."),
    e(
        "cooling.min_layer_time",
        "Layers that would finish sooner than this are slowed down so that they can harden.",
    ),
    e(
        "flow.ratio",
        "Fine adjustment of how much plastic comes out. Lower it if surfaces bulge, raise it if lines do not touch. The flow \
         calibration finds the right value.",
    ),
    e(
        "flow.max_volumetric_speed",
        "How fast your hotend can melt this filament. It limits every speed; too high a value gives thin, weak walls.",
    ),
    e("material.price", "Price per kilogram, for the cost of a print."),
    e("bed.printable_height", "The tallest print this printer can make."),
    e(
        "retraction.length",
        "How far the filament is pulled back before the nozzle travels. More stops strings; too much clogs. Direct drives need \
         under 1 mm, Bowden tubes 3 to 6 mm.",
    ),
    e("z_hop.height", "Lifts the nozzle while traveling so that it does not knock into the print."),
    e("gcode.start", "Commands sent before the print: heating, homing, priming."),
    e("gcode.end", "Commands sent after the print: cooling down, parking."),
];

/// Names for settings whose label only works under its heading.
const TITLES: &[(&str, &str)] = &[
    ("temperature.nozzle", "Nozzle temperature"),
    ("temperature.first_layer_nozzle", "Nozzle temperature, first layer"),
    ("temperature.bed.high_temperature", "Plate temperature"),
    ("temperature.first_layer_bed.high_temperature", "Plate temperature, first layer"),
    ("temperature.bed.textured_pei", "Plate temperature, textured plate"),
    ("temperature.first_layer_bed.textured_pei", "Plate temperature, textured plate, first layer"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::catalogue::catalogue;

    #[test]
    fn the_guide_only_mentions_settings_that_exist() {
        for explained in EXPLAINED {
            assert!(catalogue().get(explained.name).is_some(), "{}", explained.name);
        }
    }
}
