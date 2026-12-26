//! What people call a problem or a goal, what to do about it, and the settings that deal with it.

/// A problem or a goal.
#[derive(PartialEq, Debug)]
pub struct Topic {
    /// Words for the goal, or for what the settings do.
    words: &'static str,
    /// Words that only somebody with the problem uses.
    complaints: &'static str,
    /// What is wrong. Empty if there is nothing to explain.
    pub title: &'static str,
    /// Where it comes from and what helps, the most likely first.
    pub advice: &'static str,
    /// By name, the most useful first.
    pub settings: &'static [&'static str],
}

const fn t(
    words: &'static str,
    complaints: &'static str,
    title: &'static str,
    advice: &'static str,
    settings: &'static [&'static str],
) -> Topic {
    Topic { words, complaints, title, advice, settings }
}

pub const TOPICS: &[Topic] = &[
    t(
        "",
        "stringing strings stringy hairs hairy oozing blobs cobwebs",
        "Strings between parts",
        "Plastic leaks from the nozzle while it travels. Dry the filament first: damp filament is the usual cause. Then pull \
         back a little more, or print 5 °C cooler.",
        &[
            "retraction.length",
            "temperature.nozzle",
            "z_hop.height",
            "wipe.enabled",
            "speed.travel",
            "travel.avoid_crossing_walls",
        ],
    ),
    t(
        "adhesion bed",
        "warping warped curling lifting corners unstick sticking stick loose falls detached",
        "The print comes loose, or its corners lift",
        "Wash the plate with dish soap before anything else. A brim gives the first layer more to hold on to, a warmer plate \
         keeps corners down.",
        &[
            "brim.type",
            "brim.width",
            "temperature.bed.high_temperature",
            "raft.layers",
            "speed.first_layer",
            "elephant_foot.compensation",
        ],
    ),
    t(
        "stronger strength",
        "weak breaks broken brittle snaps",
        "The part breaks too easily",
        "Add walls before infill: they carry most of the load. If it splits between layers, print hotter and with less fan.",
        &[
            "wall.loops",
            "sparse_infill.density",
            "top_shell.layers",
            "bottom_shell.layers",
            "sparse_infill.pattern",
        ],
    ),
    t(
        "faster quick speed up time",
        "slow slowly long takes",
        "It takes too long",
        "Thicker layers save the most. The filament's maximum flow limits every speed, so higher speeds may change nothing.",
        &[
            "layer.height",
            "speed.outer_wall",
            "speed.inner_wall",
            "speed.sparse_infill",
            "acceleration.default",
        ],
    ),
    t(
        "smooth top",
        "pillowing gaps rough holes",
        "The top has gaps or is rough",
        "The top needs enough solid layers to close over the infill. Add one or two; ironing then makes flat tops smooth.",
        &[
            "top_shell.layers",
            "sparse_infill.density",
            "ironing.type",
            "speed.top_surface",
            "wall.single_on_top",
        ],
    ),
    t(
        "scaffolding overhangs",
        "drooping droops sagging saggy hanging",
        "Overhangs sag",
        "Nothing holds up what hangs in the air. Turn on supports, or let the fan cool overhangs more.",
        &[
            "support.enabled",
            "support.type",
            "support.threshold_angle",
            "fan.overhang.speed",
            "flow_ratio.bridge",
        ],
    ),
    t(
        "seam line",
        "zits scar pimples",
        "A line or dots on the surface",
        "Each outline starts and ends somewhere. Put that place in a corner or at the back, or let it fade out as a scarf.",
        &["seam.position", "seam.scarf.walls", "wipe.on_loops"],
    ),
    t("vase lampshade spiral", "", "", "", &["spiral_vase.enabled"]),
    t(
        "",
        "ringing ghosting ripples vibration vibrations echo",
        "Ripples next to corners",
        "The printer shakes after sharp turns. Lower the acceleration of the outer wall. Tight belts and input shaping help \
         more than settings.",
        &["acceleration.outer_wall", "speed.outer_wall", "acceleration.default"],
    ),
    t(
        "fit holes tolerance size accuracy dimensions",
        "tight small inaccurate",
        "Parts do not fit",
        "Holes come out a little small. Widen them by 0.05 to 0.1 mm; do the same to outlines the other way round.",
        &[
            "xy_compensation.hole",
            "xy_compensation.contour",
            "elephant_foot.compensation",
            "wall.precise_outer",
        ],
    ),
    t(
        "elephant foot first layer",
        "bulge bulging squished flared",
        "The first layers bulge",
        "The first layer is pressed wide by the ones above. Compensation makes it a bit smaller. A cooler plate helps too.",
        &["elephant_foot.compensation", "layer.first_layer_height"],
    ),
    t("texture grip hide layer lines", "", "", "", &["fuzzy_skin.walls"]),
    t(
        "color colour change purge multicolor multicolour",
        "waste wasteful wasted poop",
        "Color changes waste filament",
        "Each change flushes the nozzle. Fewer changes save the most: put equal colors on the same layers. Flushing into infill \
         uses plastic that nobody sees.",
        &["prime_tower.enabled", "flush.into_infill", "flush.into_support"],
    ),
    t("timelapse camera", "", "", "", &["timelapse.type"]),
    t("solid fill hollow", "", "", "", &["sparse_infill.density"]),
];

/// What people say around the word that matters.
const FILLER: &[&str] = &[
    "and", "are", "between", "bad", "does", "from", "has", "have", "how", "its", "lot", "lots", "make",
    "many", "much", "not", "object", "part", "parts", "print", "printing", "prints", "stop", "the", "too",
    "very", "why", "with", "won't", "doesn't",
];

impl Topic {
    /// All words, for lists that search by themselves.
    pub fn keywords(&self) -> String {
        format!("{} {}", self.words, self.complaints)
    }

    fn knows(text: &str, word: &str) -> bool {
        text.split(' ').any(|known| known.starts_with(word))
    }
}

/// The words of a query that say something.
fn telling(query: &str) -> Vec<String> {
    let words = query.to_lowercase();
    let words = words.split(|c: char| c.is_whitespace() || ",.!?".contains(c));
    words.filter(|word| word.chars().count() > 2 && !FILLER.contains(word)).map(str::to_owned).collect()
}

/// What a query is about.
pub fn topics(query: &str) -> impl Iterator<Item = &'static Topic> {
    let words = telling(query);
    let is_about = move |topic: &&Topic| {
        !words.is_empty()
            && words
                .iter()
                .all(|word| Topic::knows(topic.words, word) || Topic::knows(topic.complaints, word))
    };
    TOPICS.iter().filter(is_about)
}

/// The explanation for somebody who describes a problem, rather than looking for a setting.
pub fn diagnosis(query: &str) -> Option<&'static Topic> {
    let words = telling(query);
    topics(query).find(|topic| {
        !topic.title.is_empty() && words.iter().any(|word| Topic::knows(topic.complaints, word))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::catalogue::catalogue;

    #[test]
    fn problems_are_told_from_names_of_settings() {
        let title = |query| diagnosis(query).map_or("", |topic| topic.title);
        for (query, wanted) in [
            ("stringing", "Strings between parts"),
            ("strin", "Strings between parts"),
            ("my print has hairs between the parts", "Strings between parts"),
            ("not sticking", "The print comes loose, or its corners lift"),
            ("weak parts", "The part breaks too easily"),
            ("holes too small", "Parts do not fit"),
            ("overhangs sagging", "Overhangs sag"),
            ("speed", ""),
            ("seam", ""),
            ("wall loops", ""),
            ("vase", ""),
            ("", ""),
            ("the", ""),
        ] {
            assert_eq!(title(query), wanted, "{query}");
        }
    }

    #[test]
    fn topics_only_name_settings_that_exist() {
        for topic in TOPICS {
            assert!(topic.settings.iter().all(|name| catalogue().get(name).is_some()), "{topic:?}");
            assert_eq!(topic.title.is_empty(), topic.advice.is_empty());
        }
    }
}
