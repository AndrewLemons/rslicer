//! What people call a problem or a goal, what to do about it, and the settings that deal with it.

use crate::state::catalogue::{Setting, number};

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
    /// What can be done with a click, the most likely to help first.
    pub remedies: &'static [Remedy],
}

/// One change that often helps.
#[derive(PartialEq, Debug)]
pub struct Remedy {
    pub label: &'static str,
    /// By name.
    pub setting: &'static str,
    change: Change,
}

#[derive(PartialEq, Debug)]
enum Change {
    By(f64),
    Times(f64),
    To(&'static str),
}

impl Remedy {
    /// The new value of its setting. `None` if it stays the same.
    pub fn value(&self, now: &str, setting: &Setting) -> Option<String> {
        let changed = |new: f64| {
            let def = setting.def();
            let new = new.clamp(def.min.unwrap_or(f64::MIN), def.max.unwrap_or(f64::MAX));
            let percent = if now.trim().ends_with('%') { "%" } else { "" };
            format!("{}{percent}", rslicer_ui::expr::format(new, 3))
        };
        let new = match self.change {
            Change::To(value) => value.to_owned(),
            Change::By(step) => changed(number(now)? + step),
            Change::Times(factor) => changed((number(now)? * factor).round()),
        };
        (new != now.trim()).then_some(new)
    }
}

const fn fix(label: &'static str, setting: &'static str, change: Change) -> Remedy {
    Remedy { label, setting, change }
}

const fn t(
    words: &'static str,
    complaints: &'static str,
    title: &'static str,
    advice: &'static str,
    settings: &'static [&'static str],
    remedies: &'static [Remedy],
) -> Topic {
    Topic { words, complaints, title, advice, settings, remedies }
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
        &[
            fix("Nozzle −5 °C", "temperature.nozzle", Change::By(-5.0)),
            fix("Retraction +0.2 mm", "retraction.length", Change::By(0.2)),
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
        &[fix("Add a brim", "brim.type", Change::To("outer"))],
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
        &[
            fix("One more wall", "wall.loops", Change::By(1.0)),
            fix("Infill +10%", "sparse_infill.density", Change::By(10.0)),
        ],
    ),
    t(
        "faster quick speed up time",
        "slow slowly long takes",
        "It takes too long",
        "Thicker layers save the most. The filament’s maximum flow limits every speed, so higher speeds may change nothing.",
        &[
            "layer.height",
            "speed.outer_wall",
            "speed.inner_wall",
            "speed.sparse_infill",
            "acceleration.default",
        ],
        &[fix("Layers +0.04 mm", "layer.height", Change::By(0.04))],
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
        &[
            fix("One more top layer", "top_shell.layers", Change::By(1.0)),
            fix("Iron the top", "ironing.type", Change::To("top")),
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
        &[fix("Turn on supports", "support.enabled", Change::To("1"))],
    ),
    t(
        "seam line",
        "zits scar pimples",
        "A line or dots on the surface",
        "Each outline starts and ends somewhere. Put that place in a corner or at the back, or let it fade out as a scarf.",
        &["seam.position", "seam.scarf.walls", "wipe.on_loops"],
        &[
            fix("Seam at the back", "seam.position", Change::To("back")),
            fix("Scarf seam", "seam.scarf.walls", Change::To("contour")),
        ],
    ),
    t("vase lampshade spiral", "", "", "", &["spiral_vase.enabled"], &[]),
    t(
        "",
        "ringing ghosting ripples vibration vibrations echo",
        "Ripples next to corners",
        "The printer shakes after sharp turns. Lower the acceleration of the outer wall. Tight belts and input shaping help \
         more than settings.",
        &["acceleration.outer_wall", "speed.outer_wall", "acceleration.default"],
        &[fix("Acceleration −30%", "acceleration.outer_wall", Change::Times(0.7))],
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
        &[fix("Holes +0.05 mm", "xy_compensation.hole", Change::By(0.05))],
    ),
    t(
        "elephant foot first layer",
        "bulge bulging squished flared",
        "The first layers bulge",
        "The first layer is pressed wide by the ones above. Compensation makes it a bit smaller. A cooler plate helps too.",
        &["elephant_foot.compensation", "layer.first_layer_height"],
        &[fix("Compensate 0.05 mm more", "elephant_foot.compensation", Change::By(0.05))],
    ),
    t("texture grip hide layer lines", "", "", "", &["fuzzy_skin.walls"], &[]),
    t(
        "color colour change purge multicolor multicolour",
        "waste wasteful wasted poop",
        "Color changes waste filament",
        "Each change flushes the nozzle. Fewer changes save the most: put equal colors on the same layers. Flushing into infill \
         uses plastic that nobody sees.",
        &["prime_tower.enabled", "flush.into_infill", "flush.into_support"],
        &[fix("Flush into infill", "flush.into_infill", Change::To("1"))],
    ),
    t("timelapse camera", "", "", "", &["timelapse.type"], &[]),
    t("solid fill hollow", "", "", "", &["sparse_infill.density"], &[]),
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
            for remedy in topic.remedies {
                let setting = catalogue().get(remedy.setting).unwrap_or_else(|| panic!("{remedy:?}"));
                if let Change::To(value) = remedy.change {
                    let is_choice = setting.choices().iter().any(|choice| choice.value == value);
                    assert!(is_choice || setting.choices().is_empty(), "{remedy:?}");
                }
            }
            assert_eq!(topic.title.is_empty(), topic.advice.is_empty());
        }
    }
}
