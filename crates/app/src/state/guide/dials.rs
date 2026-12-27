//! Five dials for what most people decide about a print. A choice is a small recipe of real settings, and a dial shows a choice
//! only while the settings are what its recipe makes of the preset. Nothing else is stored.

use rslicer_config::keys::*;
use rslicer_config::{Lookup, OptionId};
use rslicer_model::Document;
use serde::{Deserialize, Serialize};

use crate::state::catalogue::{self, Scope};
use crate::state::command::Command;
use crate::state::resolved::Resolved;
use crate::state::settings_list::{self, Editor, Target};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub enum Dial {
    Strength,
    Supports,
    Surface,
    Speed,
    Adhesion,
}

/// How a dial stands for a target.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Reading {
    /// Which of [`Dial::choices`] the settings match. `None` is *Custom*.
    pub choice: Option<usize>,
    /// Choices that would change nothing about this preset, or that this preset leaves no room for, are not.
    pub is_offered: [bool; 3],
    /// How many settings that belong to the dial the target changes.
    pub changed: usize,
    /// How many objects have settings of their own among them.
    pub objects: usize,
    /// What each choice sets, in numbers: "Strong: 4 walls, 25% infill".
    pub tips: [String; 3],
}

/// A setting of a recipe.
struct Step {
    id: OptionId,
    value: String,
    /// Whether the choice is only what it says with this value. Otherwise it is put in order, and nothing depends on it.
    counts: bool,
}

/// What a recipe can ask about, all as text.
struct Kitchen<'a> {
    editor: Editor<'a>,
    target: &'a Target,
}

/// Quiet and fast, as factors on speeds and accelerations.
const QUIET: f64 = 0.6;
const FAST: f64 = 1.3;
/// Of the surface that is seen.
const FAST_OUTSIDE: f64 = 1.15;
/// In mm, for presets that say nothing.
const BRIM: &str = "5";

const FEEDS: [OptionId; 8] = [
    SPEED_OUTER_WALL.id,
    SPEED_INNER_WALL.id,
    SPEED_SPARSE_INFILL.id,
    SPEED_INTERNAL_SOLID_INFILL.id,
    SPEED_TOP_SURFACE.id,
    SPEED_GAP_FILL.id,
    SPEED_SUPPORT.id,
    SPEED_TRAVEL.id,
];
const PUSHES: [OptionId; 7] = [
    ACCELERATION_DEFAULT.id,
    ACCELERATION_OUTER_WALL.id,
    ACCELERATION_INNER_WALL.id,
    ACCELERATION_SPARSE_INFILL.id,
    ACCELERATION_INTERNAL_SOLID_INFILL.id,
    ACCELERATION_TOP_SURFACE.id,
    ACCELERATION_TRAVEL.id,
];

impl Dial {
    pub const ALL: [Self; 5] = [Self::Strength, Self::Supports, Self::Surface, Self::Speed, Self::Adhesion];

    pub fn label(self) -> &'static str {
        match self {
            Self::Strength => "Strength",
            Self::Supports => "Supports",
            Self::Surface => "Surface",
            Self::Speed => "Speed",
            Self::Adhesion => "Adhesion",
        }
    }

    pub fn choices(self) -> [&'static str; 3] {
        match self {
            Self::Strength => ["Light", "Normal", "Strong"],
            Self::Supports => ["Off", "Auto", "Painted"],
            Self::Surface => ["Plain", "No seam", "Ironed"],
            Self::Speed => ["Quiet", "Normal", "Fast"],
            Self::Adhesion => ["Off", "Auto", "Brim"],
        }
    }

    /// What a choice does, in a sentence.
    pub fn explain(self, choice: usize) -> &'static str {
        let all = match self {
            Self::Strength => [
                "Fewer walls and less infill, for models that nobody pulls at.",
                "As the quality preset has it.",
                "Two more walls and more infill, for parts under load.",
            ],
            Self::Supports => [
                "Nothing holds up parts that hang in the air.",
                "Supports wherever the model needs them.",
                "Supports only where you paint them.",
            ],
            Self::Surface => [
                "As the quality preset has it.",
                "Seams go into corners, and fade out where there are none.",
                "The hot nozzle smooths flat tops. Takes longer.",
            ],
            Self::Speed => [
                "Slower and gentler, so that the printer makes less noise.",
                "As the quality preset has it.",
                "Faster, within what the printer can do. Surfaces may suffer a little.",
            ],
            Self::Adhesion => [
                "No rim around the first layer.",
                "A rim for models that could come loose.",
                "A rim around every model. You peel it off afterwards.",
            ],
        };
        all[choice.min(2)]
    }

    /// The choice that leaves the preset as it is, if there is one.
    pub fn of_preset(self) -> Option<usize> {
        match self {
            Self::Strength | Self::Speed => Some(1),
            Self::Surface => Some(0),
            Self::Supports | Self::Adhesion => None,
        }
    }

    /// What has to be done next for a choice to come to anything.
    pub fn next_step(self, choice: usize) -> Option<Command> {
        (self == Self::Supports && choice == 2).then_some(Command::PaintSupports)
    }

    /// The settings to list while the dial is open.
    pub fn settings(self) -> &'static [OptionId] {
        match self {
            Self::Strength => &[
                WALL_LOOPS.id,
                SPARSE_INFILL_DENSITY.id,
                SPARSE_INFILL_PATTERN.id,
                TOP_SHELL_LAYERS.id,
                BOTTOM_SHELL_LAYERS.id,
            ],
            Self::Supports => &[
                SUPPORT_TYPE.id,
                SUPPORT_STYLE.id,
                SUPPORT_THRESHOLD_ANGLE.id,
                SUPPORT_ON_BUILD_PLATE_ONLY.id,
                SUPPORT_INTERFACE_TOP_LAYERS.id,
            ],
            Self::Surface => {
                &[SEAM_POSITION.id, SEAM_SCARF_WALLS.id, IRONING_TYPE.id, WALL_ORDER.id, FUZZY_SKIN_WALLS.id]
            }
            Self::Speed => &[
                SPEED_OUTER_WALL.id,
                SPEED_INNER_WALL.id,
                SPEED_SPARSE_INFILL.id,
                SPEED_TRAVEL.id,
                ACCELERATION_DEFAULT.id,
            ],
            Self::Adhesion => &[
                BRIM_TYPE.id,
                BRIM_WIDTH.id,
                SKIRT_LOOPS.id,
                RAFT_LAYERS.id,
                SPEED_FIRST_LAYER.id,
                LAYER_FIRST_LAYER_HEIGHT.id,
            ],
        }
    }

    /// The sections of *All* that belong to the dial, by page and title.
    fn sections(self) -> &'static [(&'static str, &'static [&'static str])] {
        match self {
            Self::Strength => &[("Strength", &["Walls", "Top and bottom", "Infill", "Advanced"])],
            Self::Supports => {
                &[("Supports", &["General", "Gaps and pattern", "Tree supports", "Filament", "Ironing"])]
            }
            Self::Surface => &[("Layers and lines", &["Seam", "Ironing", "Fuzzy skin"])],
            Self::Speed => &[(
                "Speed",
                &[
                    "First layer",
                    "Other layers",
                    "Overhangs and bridges",
                    "Travel",
                    "Acceleration",
                    "Junction deviation",
                    "Jerk (X and Y)",
                    "Smoothing",
                ],
            )],
            Self::Adhesion => &[("Adhesion", &["Brim", "Skirt", "Raft"])],
        }
    }

    /// Where the settings of the dial are in *All*: pairs of page and section of the catalogue, the first to scroll to.
    pub fn group(self) -> Vec<(usize, usize)> {
        let pages = &catalogue::catalogue().pages;
        let mut places = Vec::new();
        for (title, sections) in self.sections() {
            let page = pages.iter().position(|page| page.scope == Scope::Print && page.title == *title);
            let Some(page) = page else { continue };
            for section in *sections {
                let found = pages[page].groups.iter().position(|group| group.title == *section);
                places.extend(found.map(|group| (page, group)));
            }
        }
        places
    }

    /// All settings that belong to the dial, as indices into the catalogue.
    pub fn all_settings(self) -> Vec<usize> {
        let catalogue = catalogue::catalogue();
        let of_group = |(page, group): (usize, usize)| &catalogue.pages[page].groups[group].settings;
        let mut all: Vec<usize> = self.group().into_iter().flat_map(of_group).copied().collect();
        // Some of the settings on show live elsewhere, such as the height of the first layer.
        all.extend(self.settings().iter().filter_map(|id| catalogue.index_of(*id)));
        all.sort_unstable();
        all.dedup();
        all
    }
}

impl Kitchen<'_> {
    fn text(&self, id: OptionId, value: &rslicer_config::Value) -> String {
        catalogue::read(id.def(), value, self.editor.variant(self.target))
    }

    /// Of the preset, whatever the project or an object changed.
    fn preset(&self, id: OptionId) -> String {
        let saved = self.editor.presets.saved(Scope::Print, 0).and_then(|saved| saved.value(id));
        self.text(id, saved.unwrap_or_else(|| id.default_value()))
    }

    fn now(&self, id: OptionId) -> String {
        self.text(id, self.editor.value(self.target, id))
    }

    fn preset_number(&self, id: OptionId) -> f64 {
        catalogue::number(&self.preset(id)).unwrap_or(0.0)
    }

    /// The least of these limits of the printer. Those that are 0 are none.
    fn limit(&self, ids: &[OptionId]) -> f64 {
        let presets = self.editor.presets;
        let variant = presets.variant(Scope::Printer, 0, self.editor.tool);
        let of = |id: &OptionId| {
            let value = presets.config.value(*id).unwrap_or_else(|| id.default_value());
            catalogue::number(&catalogue::read(id.def(), value, variant)).filter(|limit| *limit > 0.0)
        };
        ids.iter().filter_map(of).fold(f64::INFINITY, f64::min)
    }

    /// A speed or an acceleration of the preset times a factor, without going beyond a limit that the preset keeps.
    fn scaled(&self, id: OptionId, factor: f64, limit: f64) -> String {
        let text = self.preset(id);
        // A share of something else follows it by itself, and 0 means that something else decides.
        let Some(base) = catalogue::number(&text).filter(|base| *base > 0.0 && !text.contains('%')) else {
            return text;
        };
        let wanted = if factor > 1.0 { (base * factor).min(limit).max(base) } else { base * factor };
        let round = if wanted >= 10.0 { wanted.round() } else { (wanted * 10.0).round() / 10.0 };
        round.to_string()
    }

    fn steps(&self, dial: Dial, choice: usize) -> Vec<Step> {
        let mut steps: Vec<Step> = Vec::new();
        let mut set = |id: OptionId, value: String| steps.push(Step { id, value, counts: true });
        match (dial, choice) {
            (Dial::Strength, 0) => {
                let (walls, infill) =
                    (self.preset_number(WALL_LOOPS.id), self.preset_number(SPARSE_INFILL_DENSITY.id));
                set(WALL_LOOPS.id, (walls - 1.0).max(2.0).min(walls).to_string());
                // Much less than 10% leaves nothing for the top to rest on.
                let least = if infill > 10.0 { 10.0 } else { 5.0 };
                let less = (infill * 0.6).round().max(least).min(infill);
                set(SPARSE_INFILL_DENSITY.id, format!("{less}%"));
            }
            (Dial::Strength, 2) => {
                let (walls, infill) =
                    (self.preset_number(WALL_LOOPS.id), self.preset_number(SPARSE_INFILL_DENSITY.id));
                set(WALL_LOOPS.id, (walls + 2.0).to_string());
                set(SPARSE_INFILL_DENSITY.id, format!("{}%", (infill + 15.0).min(100.0)));
                // Lightning holds up the top and nothing else.
                if self.preset(SPARSE_INFILL_PATTERN.id) == "lightning" {
                    set(SPARSE_INFILL_PATTERN.id, "gyroid".into());
                }
            }
            (Dial::Supports, 0) => set(SUPPORT_ENABLED.id, "0".into()),
            (Dial::Supports, _) => {
                set(SUPPORT_ENABLED.id, "1".into());
                // Whoever wants trees keeps them.
                let kind = if self.now(SUPPORT_TYPE.id).starts_with("tree") { "tree" } else { "normal" };
                set(SUPPORT_TYPE.id, format!("{kind}_{}", if choice == 1 { "auto" } else { "manual" }));
            }
            (Dial::Surface, 1) => {
                // In corners, where there are some; and faded out along the wall where there are none.
                set(SEAM_POSITION.id, "aligned".into());
                set(SEAM_SCARF_WALLS.id, "contour".into());
                set(SEAM_SCARF_CONDITIONAL.id, "1".into());
            }
            (Dial::Surface, 2) => set(IRONING_TYPE.id, "top".into()),
            (Dial::Speed, 0 | 2) => {
                let x_and_y = [LIMITS_MAX_SPEED_X.id, LIMITS_MAX_SPEED_Y.id];
                let fastest = self.limit(&x_and_y);
                let axes = [LIMITS_MAX_ACCELERATION_X.id, LIMITS_MAX_ACCELERATION_Y.id];
                let extruding = [axes[0], axes[1], LIMITS_MAX_ACCELERATION_EXTRUDING.id];
                let travel = [axes[0], axes[1], LIMITS_MAX_ACCELERATION_TRAVEL.id];
                for id in FEEDS.into_iter().chain(PUSHES) {
                    let is_outside = [
                        SPEED_OUTER_WALL.id,
                        SPEED_TOP_SURFACE.id,
                        ACCELERATION_OUTER_WALL.id,
                        ACCELERATION_TOP_SURFACE.id,
                    ]
                    .contains(&id);
                    let factor = match (choice, is_outside) {
                        (0, _) => QUIET,
                        (_, true) => FAST_OUTSIDE,
                        _ => FAST,
                    };
                    let limit = match id {
                        id if FEEDS.contains(&id) => fastest,
                        id if id == ACCELERATION_TRAVEL.id => self.limit(&travel),
                        _ => self.limit(&extruding),
                    };
                    set(id, self.scaled(id, factor, limit));
                }
            }
            (Dial::Adhesion, _) => {
                let kind = match (choice, self.now(BRIM_TYPE.id).as_str()) {
                    (0, _) => "none",
                    (1, _) => "auto",
                    (_, "outer_and_inner") => "outer_and_inner",
                    _ => "outer",
                };
                set(BRIM_TYPE.id, kind.into());
                // Something else to stand on makes all three choices untrue.
                set(RAFT_LAYERS.id, "0".into());
                let width = if choice == 2 { self.now(BRIM_WIDTH.id) } else { self.preset(BRIM_WIDTH.id) };
                let is_none = catalogue::number(&width).unwrap_or(0.0) <= 0.0;
                let value = if choice == 2 && is_none { BRIM.into() } else { width };
                steps.push(Step { id: BRIM_WIDTH.id, value, counts: choice == 2 });
            }
            _ => {}
        }
        if dial.of_preset().is_some() {
            // What the recipe does not name is as in the preset, or it would not be what the choice says.
            let others = self.touched(dial).into_iter().filter(|id| steps.iter().all(|step| step.id != *id));
            let others: Vec<_> = others.collect();
            let of_preset = |id| Step { id, value: self.preset(id), counts: true };
            steps.extend(others.into_iter().map(of_preset));
        }
        steps.retain(|step| self.is_allowed(step.id));
        steps
    }

    /// What a choice comes to, in the words of a tooltip.
    fn numbers(&self, dial: Dial, choice: usize) -> String {
        let steps = self.steps(dial, choice);
        let value = |id: OptionId| {
            let own = steps.iter().find(|step| step.id == id);
            own.map_or_else(|| self.now(id), |step| step.value.clone())
        };
        let told = |id: OptionId| {
            let value = value(id);
            self.editor.catalogue.find(id).map_or_else(|| value.clone(), |setting| setting.display(&value))
        };
        let is_tree = || value(SUPPORT_TYPE.id).starts_with("tree");
        match (dial, choice) {
            (Dial::Strength, _) => {
                format!("{} walls, {} infill", told(WALL_LOOPS.id), told(SPARSE_INFILL_DENSITY.id))
            }
            (Dial::Supports, 0) => "nothing is held up".into(),
            (Dial::Supports, _) => {
                let kind = if is_tree() { "tree" } else { "normal" };
                let place = if choice == 1 {
                    format!("under overhangs flatter than {}", told(SUPPORT_THRESHOLD_ANGLE.id))
                } else {
                    "only where you paint them".into()
                };
                format!("{kind} supports, {place}")
            }
            (Dial::Surface, 1) => "seams in corners, faded out on curves".into(),
            (Dial::Surface, 2) => format!("top surfaces ironed at {}", told(IRONING_SPEED.id)),
            (Dial::Surface, _) => format!("seam: {}, no ironing", told(SEAM_POSITION.id).to_lowercase()),
            (Dial::Speed, _) => format!(
                "outer walls {}, inner walls {}, infill {}",
                told(SPEED_OUTER_WALL.id),
                told(SPEED_INNER_WALL.id),
                told(SPEED_SPARSE_INFILL.id)
            ),
            (Dial::Adhesion, 0) => "no brim".into(),
            (Dial::Adhesion, 1) => "a brim only where the model needs one".into(),
            (Dial::Adhesion, _) => format!("a brim of {} around every model", told(BRIM_WIDTH.id)),
        }
    }

    /// Every setting that a recipe of a relative dial changes, and those that it lists.
    fn touched(&self, dial: Dial) -> Vec<OptionId> {
        let more: &[OptionId] = match dial {
            Dial::Surface => &[SEAM_SCARF_CONDITIONAL.id],
            _ => &[],
        };
        let mut all = [dial.settings(), more].concat();
        if dial == Dial::Speed {
            all.extend(FEEDS.into_iter().chain(PUSHES));
        }
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Whether the target can have a value of its own for a setting.
    fn is_allowed(&self, id: OptionId) -> bool {
        !self.target.is_override() || self.editor.catalogue.find(id).is_some_and(|s| s.per_object)
    }

    fn matches(&self, steps: &[Step]) -> bool {
        steps.iter().filter(|step| step.counts).all(|step| is_same(&self.now(step.id), &step.value))
    }

    /// Whether the choice says something about this preset that the others do not.
    fn is_offered(&self, dial: Dial, choice: usize) -> bool {
        let steps = self.steps(dial, choice);
        dial.of_preset().is_none_or(|own| own == choice)
            || steps.iter().any(|step| !is_same(&self.preset(step.id), &step.value))
    }

    fn choice(&self, dial: Dial) -> Option<usize> {
        // Where a preset leaves no room for a choice, its own values are what they are.
        let first = dial.of_preset().unwrap_or(0);
        let order = [first, (first + 1) % 3, (first + 2) % 3];
        order.into_iter().find(|choice| self.matches(&self.steps(dial, *choice)))
    }
}

fn is_same(a: &str, b: &str) -> bool {
    match (catalogue::number(a), catalogue::number(b)) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-6 && a.contains('%') == b.contains('%'),
        _ => a == b,
    }
}

/// The objects one by one, because each has values of its own.
fn single(target: &Target) -> Vec<Target> {
    match target {
        Target::Objects(ids) => ids.iter().map(|id| Target::Objects(vec![*id])).collect(),
        target => vec![target.clone()],
    }
}

impl Editor<'_> {
    fn kitchens<'b>(&'b self, targets: &'b [Target]) -> impl Iterator<Item = Kitchen<'b>> {
        let tools = 0..self.presets.tool_count();
        targets.iter().flat_map(move |target| {
            tools.clone().map(move |tool| {
                let Editor { document, presets, catalogue, .. } = *self;
                Kitchen { editor: Editor { document, presets, tool, catalogue }, target }
            })
        })
    }

    /// How a dial stands for the whole print, or for objects and parts.
    pub fn dial(&self, target: &Target, dial: Dial) -> Reading {
        let targets = single(target);
        let mut choices = self.kitchens(&targets).map(|kitchen| kitchen.choice(dial));
        let first = choices.next().flatten();
        let choice = first.filter(|first| choices.all(|other| other == Some(*first)));
        let is_offered = [0, 1, 2].map(|choice| self.kitchens(&targets).any(|k| k.is_offered(dial, choice)));
        let all = dial.all_settings();
        let changed = self.changed(target).into_iter().filter(|i| all.binary_search(i).is_ok()).count();
        let is_own =
            |id: OptionId| self.catalogue.index_of(id).is_some_and(|i| all.binary_search(&i).is_ok());
        let has_own = |object: &rslicer_model::Object| {
            let parts = object.parts.iter().map(|part| &part.settings);
            let ranges = object.height_ranges.iter().map(|range| &range.settings);
            parts.chain(ranges).chain([&object.settings]).any(|own| own.ids().any(is_own))
        };
        let objects = self.document.objects.iter().filter(|object| has_own(object)).count();
        let kitchen = self.kitchens(&targets).next();
        let tips = [0, 1, 2].map(|choice| {
            let numbers = kitchen.as_ref().map(|kitchen| kitchen.numbers(dial, choice)).unwrap_or_default();
            format!("{}: {numbers}", dial.choices()[choice])
        });
        Reading { choice, is_offered, changed, objects, tips }
    }
}

/// Writes the recipe of a choice. Returns false if a value could not be used, which no recipe should bring about.
pub(in crate::state) fn turn(
    document: &mut Document,
    presets: &Resolved,
    target: &Target,
    dial: Dial,
    choice: usize,
) -> bool {
    let mut done = true;
    for target in single(target) {
        // All values follow from how things are before the first of them is written.
        let editor = Editor { document, presets, tool: 0, catalogue: catalogue::catalogue() };
        let targets = [target];
        let recipes: Vec<_> = editor
            .kitchens(&targets)
            .map(|kitchen| (kitchen.editor.tool, kitchen.steps(dial, choice)))
            .collect();
        let [target] = &targets;
        // The values of all nozzles together, or the last one would win.
        let mut values: Vec<(OptionId, rslicer_config::Value)> = Vec::new();
        for (tool, steps) in &recipes {
            let variant = presets.variant(target.scope(), target.slot(), *tool);
            for Step { id, value: text, .. } in steps {
                let at = values.iter().position(|(other, _)| other == id).unwrap_or_else(|| {
                    values.push((*id, editor.value(target, *id).clone()));
                    values.len() - 1
                });
                match catalogue::write(id.def(), &values[at].1, variant, text) {
                    Some(value) => values[at].1 = value,
                    None => done = false,
                }
            }
        }
        // What is inherited anyway needs no value of its own.
        let values: Vec<_> = values
            .into_iter()
            .map(|(id, value)| (id, (!value.is_close(editor.base(target, id))).then_some(value)))
            .collect();
        for (id, value) in values {
            done &= settings_list::put(document, presets, target, id, value);
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::workspace::Workspace;
    use crate::state::workspace::tests::{for_printer, workspace};

    /// From a maker each, with one nozzle and with two.
    const PRINTERS: [&str; 7] = [
        "rslicer:bambu/x1-carbon",
        "rslicer:bambu/a1-mini",
        "rslicer:bambu/h2d",
        "rslicer:prusa/mk4s",
        "rslicer:creality/ender-3-v2",
        "rslicer:creality/k1",
        "rslicer:generic/klipper-printer",
    ];

    fn read(w: &Workspace, target: &Target, dial: Dial) -> Reading {
        w.editor().dial(target, dial)
    }

    fn text(w: &Workspace, target: &Target, id: OptionId) -> String {
        let editor = w.editor();
        catalogue::read(id.def(), editor.value(target, id), editor.variant(target))
    }

    #[test]
    fn choices_show_what_was_chosen_on_every_printer() {
        for printer in PRINTERS {
            let mut w = for_printer(printer);
            assert!(!w.needs_printer(), "{printer}");
            for dial in Dial::ALL {
                for choice in 0..3 {
                    let before = read(&w, &Target::Print, dial);
                    w.turn(&Target::Print, dial, choice);
                    let now = read(&w, &Target::Print, dial);
                    let name = format!("{printer}: {} {}", dial.label(), dial.choices()[choice]);
                    assert!(w.presets().invalid.is_empty(), "{name}: {:?}", w.presets().invalid);
                    assert!(w.notes.iter().all(|n| n.kind != crate::state::workspace::NoteKind::Error));
                    if now.is_offered[choice] {
                        assert_eq!(now.choice, Some(choice), "{name}");
                        if before.choice != now.choice {
                            w.undo();
                            assert_eq!(
                                read(&w, &Target::Print, dial).choice,
                                before.choice,
                                "{name}: one step"
                            );
                            w.redo();
                        }
                    }
                }
                if let Some(own) = dial.of_preset() {
                    w.turn(&Target::Print, dial, own);
                    assert_eq!(read(&w, &Target::Print, dial).changed, 0, "{printer}: {}", dial.label());
                }
            }
        }
    }

    #[test]
    fn a_dial_never_claims_what_is_not_so() {
        let mut w = workspace();
        for dial in Dial::ALL {
            assert_ne!(read(&w, &Target::Print, dial).choice, None, "presets match: {}", dial.label());
        }
        w.turn(&Target::Print, Dial::Strength, 2);
        assert_eq!(w.number(Scope::Print, 0, WALL_LOOPS), 4.0);
        w.set_option(&Target::Print, TOP_SHELL_LAYERS.id, Some("9"), None);
        let reading = read(&w, &Target::Print, Dial::Strength);
        assert_eq!((reading.choice, reading.changed), (None, 3), "Custom");
        w.turn(&Target::Print, Dial::Strength, 1);
        assert_eq!(w.change_count(Scope::Print, 0), 0);
        // A raft is neither a brim nor nothing.
        w.set_option(&Target::Print, RAFT_LAYERS.id, Some("3"), None);
        assert_eq!(read(&w, &Target::Print, Dial::Adhesion).choice, None);
        // What has no effect is no lie.
        w.turn(&Target::Print, Dial::Supports, 0);
        w.set_option(&Target::Print, SUPPORT_TYPE.id, Some("tree_manual"), None);
        assert_eq!(read(&w, &Target::Print, Dial::Supports).choice, Some(0));
        w.turn(&Target::Print, Dial::Supports, 1);
        assert_eq!(text(&w, &Target::Print, SUPPORT_TYPE.id), "tree_auto", "still trees");
    }

    #[test]
    fn fast_stays_within_what_the_printer_can_do() {
        for printer in PRINTERS {
            let mut w = for_printer(printer);
            let limit = |w: &Workspace, id| w.number(Scope::Printer, 0, id);
            let before = FEEDS.map(|id| w.number(Scope::Print, 0, id));
            w.turn(&Target::Print, Dial::Speed, 2);
            let fastest = limit(&w, LIMITS_MAX_SPEED_X.id).min(limit(&w, LIMITS_MAX_SPEED_Y.id));
            for (id, before) in FEEDS.into_iter().zip(before) {
                let now = w.number(Scope::Print, 0, id);
                let most = if fastest > 0.0 { fastest.max(before) } else { f64::INFINITY };
                assert!(now >= before && now <= most, "{printer} {}: {before} to {now}", id.name());
            }
            w.turn(&Target::Print, Dial::Speed, 0);
            for (id, before) in FEEDS.into_iter().zip(before) {
                assert!(w.number(Scope::Print, 0, id) < before, "{printer} {}", id.name());
            }
        }
    }

    #[test]
    fn objects_have_dials_of_their_own() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::AddCylinder);
        let ids: Vec<_> = w.document().objects.iter().map(|object| object.id).collect();
        let [one, other] = [ids[0], ids[1]].map(|id| Target::Objects(vec![id]));
        let both = Target::Objects(ids);
        w.turn(&Target::Print, Dial::Strength, 2);
        assert_eq!(read(&w, &one, Dial::Strength).choice, Some(2), "it is as strong as all of the print");
        w.turn(&one, Dial::Strength, 1);
        assert_eq!(text(&w, &one, WALL_LOOPS.id), "2");
        let reading = read(&w, &Target::Print, Dial::Strength);
        assert_eq!((reading.choice, reading.objects), (Some(2), 1));
        assert_eq!(read(&w, &both, Dial::Strength).choice, None, "they differ");
        // What the print says already needs no saying.
        w.turn(&both, Dial::Strength, 2);
        assert!(w.document().objects.iter().all(|object| object.settings.is_empty()));
        for dial in Dial::ALL {
            for choice in 0..3 {
                w.turn(&other, dial, choice);
                let reading = read(&w, &other, dial);
                assert!(!reading.is_offered[choice] || reading.choice == Some(choice), "{dial:?} {choice}");
            }
        }
        let own = &w.document().objects[1].settings;
        assert!(!own.contains(SPEED_TRAVEL.id), "that is not up to an object");
    }

    #[test]
    fn every_dial_lists_settings_that_exist() {
        for dial in Dial::ALL {
            let sections: usize = dial.sections().iter().map(|(_, sections)| sections.len()).sum();
            assert_eq!(dial.group().len(), sections, "{}", dial.label());
            let all = dial.all_settings();
            let c = catalogue::catalogue();
            for id in dial.settings() {
                assert_eq!(c.find(*id).unwrap().scope, Scope::Print);
                assert!(all.contains(&c.index_of(*id).unwrap()));
            }
            assert!((4..=6).contains(&dial.settings().len()));
        }
    }
}
