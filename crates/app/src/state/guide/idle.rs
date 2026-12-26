//! Settings that change nothing as things are, and why. They stay where they are in the lists, because rows that come and go
//! when something else changes are hard to find again.

use std::collections::HashMap;
use std::sync::LazyLock;

use rslicer_config::keys::*;
use rslicer_config::{DynamicConfig, Lookup, OptionId};
use rslicer_model::Object;

use crate::state::catalogue::{self, Scope, Setting};
use crate::state::settings_list::{Editor, Target};

/// The values that conditions ask for.
struct Look<'a> {
    editor: &'a Editor<'a>,
    target: &'a Target,
}

impl Look<'_> {
    fn text(&self, id: OptionId) -> String {
        if Scope::of(id) == Some(Scope::Print) {
            return catalogue::read(
                id.def(),
                self.editor.value(self.target, id),
                self.editor.variant(self.target),
            );
        }
        let value = self.editor.presets.config.value(id);
        self.editor.presets.text(id, value)
    }

    fn number(&self, id: impl Into<OptionId>) -> f64 {
        catalogue::number(&self.text(id.into())).unwrap_or(0.0)
    }

    fn is_on(&self, id: impl Into<OptionId>) -> bool {
        catalogue::is_on(&self.text(id.into()))
    }

    fn is(&self, id: impl Into<OptionId>, values: &[&str]) -> bool {
        values.contains(&self.text(id.into()).as_str())
    }

    fn has_infill(&self) -> bool {
        self.number(SPARSE_INFILL_DENSITY) > 0.0
    }

    fn has_top(&self) -> bool {
        let is_open_vase = self.is_on(SPIRAL_VASE_ENABLED) && self.number(BOTTOM_SHELL_LAYERS) > 1.0;
        self.number(TOP_SHELL_LAYERS) > 0.0 || is_open_vase
    }

    fn has_supports(&self) -> bool {
        self.is_on(SUPPORT_ENABLED) || self.number(RAFT_LAYERS) > 0.0
    }

    fn has_trees(&self) -> bool {
        self.is_on(SUPPORT_ENABLED) && self.is(SUPPORT_TYPE, &["tree_auto", "tree_manual"])
    }

    fn has_organic_trees(&self) -> bool {
        self.has_trees() && self.is(SUPPORT_STYLE, &["organic", "default"])
    }

    fn has_interface(&self) -> bool {
        self.number(SUPPORT_INTERFACE_TOP_LAYERS) > 0.0 || self.number(SUPPORT_INTERFACE_BOTTOM_LAYERS) > 0.0
    }

    fn has_klipper(&self) -> bool {
        self.is(GCODE_FLAVOR, &["klipper"])
    }
}

struct Rule {
    /// Names of settings of the process. With `*` at the end, all that begin like that.
    names: &'static [&'static str],
    applies: fn(&Look) -> bool,
    why: &'static str,
}

const fn r(names: &'static [&'static str], applies: fn(&Look) -> bool, why: &'static str) -> Rule {
    Rule { names, applies, why }
}

/// The first that applies to a setting explains it, so the more general ones come first.
// Orca: ConfigManipulation.cpp::toggle_print_fff_options
const RULES: &[Rule] = &[
    r(
        &[
            "support.*",
            "raft.first_layer_density",
            "raft.first_layer_expansion",
            "speed.support",
            "speed.support_interface",
        ],
        |x| !x.has_supports(),
        "Supports are off.",
    ),
    r(&["raft.contact_distance", "raft.expansion"], |x| x.number(RAFT_LAYERS) == 0.0, "There is no raft."),
    r(
        &["speed.small_support_wall", "speed.small_support_wall_threshold"],
        |x| !x.is_on(SUPPORT_ENABLED),
        "Supports are off.",
    ),
    r(
        &["support.threshold_angle", "support.threshold_overlap", "support.critical_regions_only"],
        |x| x.is(SUPPORT_TYPE, &["normal_manual", "tree_manual"]),
        "Supports are only where you paint them.",
    ),
    r(&["support.threshold_overlap"], |x| x.has_trees(), "Tree supports go by the angle."),
    r(
        &["support.threshold_overlap"],
        |x| x.number(SUPPORT_THRESHOLD_ANGLE) > 0.0,
        "Counts only while the overhang angle is 0.",
    ),
    r(
        &[
            "support.critical_regions_only",
            "support.max_bridge_length",
            "support.tree.*",
            "support.organic.*",
        ],
        |x| !x.has_trees(),
        "Supports are not trees.",
    ),
    r(&["support.organic.*"], |x| !x.has_organic_trees(), "The trees are not organic ones."),
    r(&["support.tree.*"], |x| x.has_organic_trees(), "Organic trees have settings of their own."),
    r(&["support.tree.brim_width"], |x| x.is_on(SUPPORT_TREE_AUTO_BRIM), "The brim of trees is automatic."),
    r(&["support.skip_bridges"], |x| x.has_trees(), "Trees go by the longest bridge instead."),
    r(
        &["support.independent_layer_height"],
        |x| x.has_organic_trees(),
        "Organic trees have the layers of the print.",
    ),
    r(
        &["support.interface.loops", "support.interface.top_spacing", "support.interface.bottom_spacing"],
        |x| !x.has_interface(),
        "Supports have no interface layers.",
    ),
    r(
        &["support.ironing.pattern", "support.ironing.flow", "support.ironing.line_spacing"],
        |x| !x.is_on(SUPPORT_IRONING_ENABLED),
        "Supports are not ironed.",
    ),
    r(
        &["support.interface.top_spacing"],
        |x| x.is_on(SUPPORT_IRONING_ENABLED),
        "Ironing needs an interface without gaps.",
    ),
    r(
        &[
            "wall.detect_thin",
            "wall.detect_overhang",
            "wall.order",
            "seam.position",
            "seam.staggered_inner",
            "overhang.extra_walls",
            "shell.vertical_thickness",
            "line_width.outer_wall",
            "speed.outer_wall",
            "speed.inner_wall",
            "speed.small_wall",
            "speed.small_wall_threshold",
            "speed.gap_fill",
        ],
        |x| x.number(WALL_LOOPS) == 0.0,
        "There are no walls.",
    ),
    r(&["wall.detect_thin"], |x| x.is(WALL_GENERATOR, &["arachne"]), "Arachne prints thin walls by itself."),
    r(
        &[
            "wall.transition_*",
            "wall.distribution_count",
            "wall.min_first_layer_width",
            "wall.min_width",
            "wall.min_feature_size",
            "wall.min_length",
            "wall.max_resolution",
            "wall.max_deviation",
        ],
        |x| !x.is(WALL_GENERATOR, &["arachne"]),
        "Only for walls by Arachne.",
    ),
    r(&["wall.unsupported_last"], |x| !x.is_on(WALL_DETECT_OVERHANG), "Overhanging walls are not detected."),
    r(
        &["wall.single_on_top", "wall.single_on_top_threshold", "top_shell.thickness", "top_surface.*"],
        |x| !x.has_top(),
        "There are no top layers.",
    ),
    r(&["line_width.top_surface", "speed.top_surface"], |x| !x.has_top(), "There are no top layers."),
    r(
        &["top_surface.expansion_margin", "top_surface.expansion_direction"],
        |x| x.number(TOP_SURFACE_EXPANSION) == 0.0,
        "The top surface is not expanded.",
    ),
    r(
        &["bottom_shell.thickness", "bottom_surface.*", "wall.single_on_first_layer"],
        |x| x.number(BOTTOM_SHELL_LAYERS) == 0.0,
        "There are no bottom layers.",
    ),
    r(
        &[
            "sparse_infill.pattern",
            "sparse_infill.line_count",
            "sparse_infill.adaptive.*",
            "sparse_infill.optimize_gyroid",
            "sparse_infill.smoothing",
            "sparse_infill.rotation_template",
            "sparse_infill.skin.*",
            "sparse_infill.skeleton.*",
            "sparse_infill.symmetric_y",
            "sparse_infill.complete_tops",
            "sparse_infill.shift_step",
            "sparse_infill.lateral_lattice.*",
            "sparse_infill.overhang_angle",
            "sparse_infill.lightning.*",
            "sparse_infill.max_anchor_length",
            "sparse_infill.anchor_length",
            "sparse_infill.min_area",
            "sparse_infill.combination.*",
            "filament_for.sparse_infill",
        ],
        |x| !x.has_infill(),
        "There is no infill.",
    ),
    r(
        &["sparse_infill.adaptive.*"],
        |x| !x.is(SPARSE_INFILL_PATTERN, &["gyroid", "tpms_d", "tpms_fk"]),
        "Only for infill with Gyroid, TPMS-D or TPMS-FK.",
    ),
    r(
        &["sparse_infill.adaptive.*"],
        |x| x.number(SPARSE_INFILL_DENSITY) >= 100.0,
        "The infill is solid already.",
    ),
    r(
        &["sparse_infill.adaptive.interior_density", "sparse_infill.adaptive.gradient"],
        |x| x.is(SPARSE_INFILL_ADAPTIVE_MODE, &["disabled"]),
        "Adaptive density is off.",
    ),
    r(
        &["sparse_infill.optimize_gyroid"],
        |x| !x.is(SPARSE_INFILL_PATTERN, &["gyroid"]),
        "Only for Gyroid infill.",
    ),
    r(
        &["sparse_infill.skin.*", "sparse_infill.skeleton.*"],
        |x| !x.is(SPARSE_INFILL_PATTERN, &["locked_zag"]),
        "Only for Locked Zag infill.",
    ),
    r(
        &["sparse_infill.shift_step"],
        |x| !x.is(SPARSE_INFILL_PATTERN, &["cross_zag", "locked_zag"]),
        "Only for Cross Zag and Locked Zag infill.",
    ),
    r(
        &["sparse_infill.symmetric_y"],
        |x| !x.is(SPARSE_INFILL_PATTERN, &["zig_zag", "cross_zag", "locked_zag"]),
        "Only for Zig Zag, Cross Zag and Locked Zag infill.",
    ),
    r(
        &["sparse_infill.complete_tops"],
        |x| !x.is(SPARSE_INFILL_PATTERN, &["honeycomb_3d"]),
        "Only for 3D Honeycomb infill.",
    ),
    r(
        &["sparse_infill.lateral_lattice.*"],
        |x| !x.is(SPARSE_INFILL_PATTERN, &["lateral_lattice"]),
        "Only for Lateral Lattice infill.",
    ),
    r(
        &["sparse_infill.overhang_angle"],
        |x| !x.is(SPARSE_INFILL_PATTERN, &["lateral_honeycomb"]),
        "Only for Lateral Honeycomb infill.",
    ),
    r(
        &["sparse_infill.lightning.*"],
        |x| !x.is(SPARSE_INFILL_PATTERN, &["lightning"]),
        "Only for Lightning infill.",
    ),
    r(
        &["sparse_infill.max_anchor_length", "sparse_infill.anchor_length"],
        |x| x.is(SPARSE_INFILL_PATTERN, &["concentric", "spiral_inset", "line"]),
        "This infill pattern has no anchors.",
    ),
    r(
        &["sparse_infill.anchor_length"],
        |x| x.number(SPARSE_INFILL_MAX_ANCHOR_LENGTH) == 0.0,
        "The maximum length of anchors is 0.",
    ),
    r(
        &["sparse_infill.combination.max_layer_height"],
        |x| !x.is_on(SPARSE_INFILL_COMBINATION_ENABLED),
        "Infill is not combined.",
    ),
    r(
        &["ironing.pattern", "ironing.flow", "ironing.line_spacing", "ironing.inset"],
        |x| x.is(IRONING_TYPE, &["none"]),
        "Ironing is off.",
    ),
    r(
        &["ironing.direction", "ironing.fixed_direction"],
        |x| x.is(IRONING_TYPE, &["none"]),
        "Ironing is off.",
    ),
    r(
        &["ironing.direction", "ironing.fixed_direction"],
        |x| !x.is(IRONING_PATTERN, &["rectilinear"]),
        "Only for ironing in straight lines.",
    ),
    r(
        &["ironing.speed"],
        |x| x.is(IRONING_TYPE, &["none"]) && !(x.has_supports() && x.is_on(SUPPORT_IRONING_ENABLED)),
        "Ironing is off.",
    ),
    r(
        &[
            "ironing.expansion",
            "z_contouring.wall_height_angle",
            "z_contouring.min_height",
            "z_contouring.constant_fill_direction",
        ],
        |x| !x.is_on(Z_CONTOURING_ENABLED),
        "Z contouring is off.",
    ),
    r(
        &[
            "acceleration.outer_wall",
            "acceleration.inner_wall",
            "acceleration.bridge",
            "acceleration.sparse_infill",
            "acceleration.internal_solid_infill",
            "acceleration.first_layer",
            "acceleration.first_layer_travel",
            "acceleration.top_surface",
            "acceleration.travel",
        ],
        |x| x.number(ACCELERATION_DEFAULT) == 0.0,
        "The acceleration is left to the printer while the normal one is 0.",
    ),
    r(&["acceleration.to_deceleration.*"], |x| !x.has_klipper(), "Only for printers with Klipper."),
    r(
        &["acceleration.to_deceleration.factor"],
        |x| !x.is_on(ACCELERATION_TO_DECELERATION_ENABLED),
        "Acceleration to deceleration is off.",
    ),
    r(
        &["jerk.junction_deviation"],
        |x| !x.is(GCODE_FLAVOR, &["marlin_2"]) || x.number(LIMITS_MAX_JUNCTION_DEVIATION) == 0.0,
        "This printer does not use junction deviation.",
    ),
    r(
        &[
            "jerk.outer_wall",
            "jerk.inner_wall",
            "jerk.infill",
            "jerk.top_surface",
            "jerk.first_layer",
            "jerk.first_layer_travel",
            "jerk.travel",
        ],
        |x| x.number(JERK_DEFAULT) == 0.0,
        "The jerk is left to the printer while the normal one is 0.",
    ),
    r(
        &["speed.overhang.slow_curled_walls", "speed.overhang.from_*"],
        |x| !x.is_on(SPEED_OVERHANG_ENABLED),
        "Overhangs are not slowed down.",
    ),
    r(
        &[
            "skirt.type",
            "skirt.min_length",
            "skirt.distance",
            "skirt.start_angle",
            "speed.skirt",
            "skirt.layers",
            "skirt.draft_shield",
            "skirt.single_loop_after_first_layer",
        ],
        |x| x.number(SKIRT_LOOPS) == 0.0,
        "There is no skirt.",
    ),
    r(
        &["skirt.layers"],
        |x| x.is(SKIRT_DRAFT_SHIELD, &["enabled"]),
        "The draft shield is as high as the print.",
    ),
    r(
        &[
            "brim.width",
            "brim.gap",
            "brim.follow_compensated_outline",
            "brim.combine",
            "flow_ratio.brim",
            "brim.ears.*",
        ],
        |x| x.is(BRIM_TYPE, &["none"]),
        "There is no brim.",
    ),
    r(&["brim.width"], |x| x.is(BRIM_TYPE, &["auto"]), "The brim finds its own width."),
    r(&["brim.width"], |x| x.is(BRIM_TYPE, &["painted"]), "Each ear has a size of its own."),
    r(
        &["brim.ears.max_angle", "brim.ears.detection_radius"],
        |x| !x.is(BRIM_TYPE, &["ears"]),
        "Only for ears in all sharp corners.",
    ),
    r(&["brim.ears.outer_only"], |x| !x.is(BRIM_TYPE, &["ears", "painted"]), "Only for brim ears."),
    r(&["brim.leading_length", "brim.extra_width"], |x| !x.is_on(BELT_ENABLED), "Only for belt printers."),
    r(&["belt.purge_tower.width"], |x| !x.is_on(BELT_PURGE_TOWER_ENABLED), "Only for belt printers."),
    r(
        &["elephant_foot.layers"],
        |x| x.number(ELEPHANT_FOOT_COMPENSATION) == 0.0 && x.number(ELEPHANT_FOOT_DENSITY) >= 100.0,
        "The elephant foot is not compensated.",
    ),
    r(
        &["polyhole.threshold", "polyhole.twisted", "polyhole.max_edges"],
        |x| !x.is_on(POLYHOLE_ENABLED),
        "Holes stay as they are.",
    ),
    r(&["seam.scarf.*"], |x| x.is_on(SPIRAL_VASE_ENABLED), "A vase has no seams."),
    r(
        &[
            "seam.scarf.conditional",
            "seam.scarf.speed",
            "seam.scarf.start_height",
            "seam.scarf.entire_loop",
            "seam.scarf.min_length",
            "seam.scarf.steps",
            "seam.scarf.flow_ratio",
            "seam.scarf.inner_walls",
            "seam.scarf.angle_threshold",
            "seam.scarf.overhang_threshold",
        ],
        |x| x.is(SEAM_SCARF_WALLS, &["none"]),
        "Scarf seams are off.",
    ),
    r(
        &["seam.scarf.angle_threshold", "seam.scarf.overhang_threshold"],
        |x| !x.is_on(SEAM_SCARF_CONDITIONAL),
        "All seams are scarf seams.",
    ),
    r(&["wipe.speed"], |x| x.is_on(WIPE_ROLE_BASED_SPEED), "Wiping is as fast as the line before it."),
    r(&["wipe.inward.distance"], |x| !x.is_on(WIPE_INWARD_ENABLED), "Wiping inward is off."),
    r(
        &["travel.max_detour"],
        |x| !x.is_on(TRAVEL_AVOID_CROSSING_WALLS),
        "Travel moves take the straight way.",
    ),
    r(
        &["small_area_flow.model"],
        |x| !x.is_on(SMALL_AREA_FLOW_ENABLED),
        "The flow of small areas is not adapted.",
    ),
    r(
        &[
            "flow_ratio.first_layer",
            "flow_ratio.outer_wall",
            "flow_ratio.inner_wall",
            "flow_ratio.overhang",
            "flow_ratio.sparse_infill",
            "flow_ratio.internal_solid_infill",
            "flow_ratio.gap_fill",
            "flow_ratio.support",
            "flow_ratio.support_interface",
        ],
        |x| !x.is_on(FLOW_RATIO_PER_FEATURE),
        "All features have the same flow.",
    ),
    r(
        &["overhang.make_printable.max_angle", "overhang.make_printable.max_hole_area"],
        |x| !x.is_on(OVERHANG_MAKE_PRINTABLE_ENABLED),
        "Overhangs stay as they are.",
    ),
    r(&["overhang.reversal.*"], |x| x.is_on(SPIRAL_VASE_ENABLED), "A vase goes one way only."),
    r(
        &["overhang.reversal.inner_walls_only", "overhang.reversal.threshold"],
        |x| !x.is_on(OVERHANG_REVERSAL_ENABLED),
        "Overhangs are not reversed.",
    ),
    r(
        &[
            "spiral_vase.smooth",
            "spiral_vase.max_xy_smoothing",
            "spiral_vase.starting_flow_ratio",
            "spiral_vase.finishing_flow_ratio",
        ],
        |x| !x.is_on(SPIRAL_VASE_ENABLED),
        "Vase mode is off.",
    ),
    r(&["spiral_vase.max_xy_smoothing"], |x| !x.is_on(SPIRAL_VASE_SMOOTH), "The spiral is not smoothed."),
    r(
        &["sequence.object_order"],
        |x| x.is(SEQUENCE_MODE, &["by_object"]),
        "Objects are printed one by one, in the order of the list.",
    ),
    r(
        &["sequence.cyclic_tool_order", "sequence.cyclic_first_layer"],
        |x| !x.is(SEQUENCE_TOOL_ORDER, &["cyclic"]),
        "The order of filaments is not cyclic.",
    ),
    r(
        &[
            "fuzzy_skin.mode",
            "fuzzy_skin.noise",
            "fuzzy_skin.point_distance",
            "fuzzy_skin.thickness",
            "fuzzy_skin.feature_size",
            "fuzzy_skin.octaves",
            "fuzzy_skin.persistence",
            "fuzzy_skin.ripples_per_layer",
            "fuzzy_skin.ripple_offset",
            "fuzzy_skin.layers_between_ripple_offsets",
            "fuzzy_skin.on_first_layer",
        ],
        |x| x.is(FUZZY_SKIN_WALLS, &["disabled"]),
        "Fuzzy skin is off.",
    ),
    r(
        &[
            "fuzzy_skin.ripples_per_layer",
            "fuzzy_skin.ripple_offset",
            "fuzzy_skin.layers_between_ripple_offsets",
        ],
        |x| !x.is(FUZZY_SKIN_NOISE, &["ripple"]),
        "Only for Ripple noise.",
    ),
    r(
        &["fuzzy_skin.feature_size", "fuzzy_skin.octaves", "fuzzy_skin.persistence"],
        |x| x.is(FUZZY_SKIN_NOISE, &["classic", "ripple"]),
        "This noise has no such setting.",
    ),
    r(
        &["fuzzy_skin.octaves", "fuzzy_skin.persistence"],
        |x| x.is(FUZZY_SKIN_NOISE, &["voronoi"]),
        "This noise has no such setting.",
    ),
    r(
        &["fuzzy_skin.persistence"],
        |x| !x.is(FUZZY_SKIN_NOISE, &["perlin", "billow"]),
        "This noise has no such setting.",
    ),
    r(
        &["output.exclude_object.tolerance"],
        |x| !x.has_klipper() || !x.is_on(OUTPUT_EXCLUDE_OBJECT_ENABLED),
        "Only for printers with Klipper that can skip objects.",
    ),
    r(
        &[
            "ooze_prevention.temperature_change",
            "ooze_prevention.preheat_time",
            "ooze_prevention.preheat_steps",
        ],
        |x| !x.is_on(OOZE_PREVENTION_ENABLED),
        "Ooze prevention is off.",
    ),
    r(
        &[
            "prime_tower.skip_points",
            "prime_tower.interface.*",
            "prime_tower.internal_ribs",
            "prime_tower.width",
            "prime_volume.default",
            "prime_tower.brim_width",
            "prime_tower.infill_gap",
            "prime_tower.rotation_angle",
            "prime_tower.max_bridge_length",
            "prime_tower.purge_line_spacing",
            "prime_tower.purge_flow",
            "prime_tower.max_speed",
            "prime_tower.wall_type",
            "prime_tower.cone_angle",
            "prime_tower.extra_rib_length",
            "prime_tower.rib_width",
            "prime_tower.fillet_wall",
            "prime_tower.skip_sparse_layers",
            "prime_tower.combine_sparse_layers",
            "flush.*",
        ],
        |x| !x.is_on(PRIME_TOWER_ENABLED),
        "There is no prime tower.",
    ),
    r(
        &["prime_tower.interface.cool_down"],
        |x| !x.is_on(PRIME_TOWER_INTERFACE_ENABLED),
        "The tower has no interface layers.",
    ),
    r(
        &["prime_tower.extra_rib_length", "prime_tower.rib_width", "prime_tower.fillet_wall"],
        |x| !x.is(PRIME_TOWER_WALL_TYPE, &["rib"]),
        "The tower has no ribs.",
    ),
    r(
        &["prime_tower.width"],
        |x| x.is(PRIME_TOWER_WALL_TYPE, &["rib"]),
        "A tower with ribs finds its own width.",
    ),
    r(&["prime_tower.cone_angle"], |x| !x.is(PRIME_TOWER_WALL_TYPE, &["cone"]), "The tower is not a cone."),
    r(
        &["prime_tower.combine_sparse_layers"],
        |x| x.is_on(PRIME_TOWER_SKIP_SPARSE_LAYERS),
        "Layers without a change are skipped.",
    ),
];

/// These turn on what they belong to.
const SWITCHES: &[&str] = &["support.enabled"];

/// Which rules could explain a setting.
static RULES_OF: LazyLock<HashMap<OptionId, Vec<usize>>> = LazyLock::new(|| {
    let mut rules_of: HashMap<OptionId, Vec<usize>> = HashMap::new();
    let settings = catalogue::catalogue().settings.iter().filter(|setting| setting.scope == Scope::Print);
    for setting in settings.filter(|setting| !SWITCHES.contains(&setting.name)) {
        let is_named = |pattern: &&'static str| match pattern.strip_suffix('*') {
            Some(start) => setting.name.starts_with(start),
            None => setting.name == *pattern,
        };
        let rules = RULES.iter().enumerate().filter(|(_, rule)| rule.names.iter().any(is_named));
        let rules: Vec<usize> = rules.map(|(index, _)| index).collect();
        if !rules.is_empty() {
            rules_of.insert(setting.id, rules);
        }
    }
    rules_of
});

/// Which settings of a target do nothing.
#[derive(Default, Debug)]
pub struct Idle(Vec<bool>);

impl Idle {
    /// Why a setting does nothing, if so.
    pub fn why(&self, setting: &Setting) -> Option<&'static str> {
        let rules = RULES_OF.get(&setting.id)?;
        rules
            .iter()
            .find(|&&rule| self.0.get(rule).is_some_and(|applies| *applies))
            .map(|&rule| RULES[rule].why)
    }
}

impl Editor<'_> {
    /// Asked once for all rows.
    pub fn idle(&self, target: &Target) -> Idle {
        if target.scope() != Scope::Print {
            return Idle::default();
        }
        // What does nothing for the print can still do something for an object that differs from it.
        let mut targets = vec![target.clone()];
        let mut objects = self.document.objects.iter();
        let is_complete = match target {
            Target::Print => objects.all(|object| add_different(object, true, &mut targets)),
            Target::Objects(ids) => {
                targets = ids.iter().map(|id| Target::Objects(vec![*id])).collect();
                objects
                    .filter(|o| ids.contains(&o.id))
                    .all(|object| add_different(object, false, &mut targets))
            }
            _ => true,
        };
        if !is_complete {
            return Idle::default();
        }
        let looks: Vec<Look> = targets.iter().map(|target| Look { editor: self, target }).collect();
        Idle(RULES.iter().map(|rule| looks.iter().all(|look| (rule.applies)(look))).collect())
    }
}

/// With more kinds of settings than this in a project, nothing is said to be without effect.
const MOST: usize = 100;

/// An object and what is in it, as far as it has settings of its own. Those with the same ones count once. Returns whether
/// there was room for all of them.
fn add_different(object: &Object, is_with_itself: bool, targets: &mut Vec<Target>) -> bool {
    if is_with_itself && !object.settings.is_empty() {
        targets.push(Target::Objects(vec![object.id]));
    }
    let parts = object.parts.iter().map(|part| (&part.settings, Target::Part(part.id)));
    let ranges = object.height_ranges.iter().enumerate();
    let ranges = ranges.map(|(index, range)| (&range.settings, Target::Range(object.id, index)));
    let mut known: Vec<&DynamicConfig> = Vec::new();
    for (settings, target) in parts.chain(ranges).filter(|(settings, _)| !settings.is_empty()) {
        if known.contains(&settings) {
            continue;
        }
        if targets.len() >= MOST {
            return false;
        }
        known.push(settings);
        targets.push(target);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::command::Command;
    use crate::state::workspace::Workspace;
    use crate::state::workspace::tests::workspace;

    fn why(w: &Workspace, target: &Target, name: &str) -> Option<&'static str> {
        w.editor().idle(target).why(w.catalogue.get(name).unwrap())
    }

    #[test]
    fn rules_only_name_settings_that_exist() {
        for rule in RULES {
            for name in rule.names {
                let is_there = |setting: &&Setting| match name.strip_suffix('*') {
                    Some(start) => setting.name.starts_with(start),
                    None => setting.name == *name,
                };
                let found = catalogue::catalogue().settings.iter().filter(|s| s.scope == Scope::Print);
                assert!(found.clone().any(|setting| is_there(&setting)), "{name}");
            }
        }
        // Values that conditions compare with are values.
        for (id, values) in [
            (
                SPARSE_INFILL_PATTERN.id,
                &["gyroid", "locked_zag", "honeycomb_3d", "lateral_honeycomb", "line"][..],
            ),
            (SUPPORT_STYLE.id, &["organic", "default"]),
            (SUPPORT_TYPE.id, &["tree_auto", "tree_manual", "normal_manual"]),
            (BRIM_TYPE.id, &["none", "auto", "painted", "ears"]),
            (GCODE_FLAVOR.id, &["klipper", "marlin_2"]),
            (FUZZY_SKIN_NOISE.id, &["classic", "ripple", "voronoi", "perlin", "billow"]),
            (FUZZY_SKIN_WALLS.id, &["disabled"]),
            (SKIRT_DRAFT_SHIELD.id, &["enabled"]),
            (PRIME_TOWER_WALL_TYPE.id, &["rib", "cone"]),
            (SEQUENCE_TOOL_ORDER.id, &["cyclic"]),
            (IRONING_PATTERN.id, &["rectilinear"]),
        ] {
            for value in values {
                assert!(
                    id.def().choices.iter().any(|choice| choice.value == *value),
                    "{}: {value}",
                    id.name()
                );
            }
        }
    }

    #[test]
    fn settings_of_supports_do_nothing_while_there_are_none() {
        let mut w = workspace();
        let angle = "support.threshold_angle";
        assert_eq!(why(&w, &Target::Print, angle), Some("Supports are off."));
        assert_eq!(why(&w, &Target::Print, "support.enabled"), None);
        assert_eq!(why(&w, &Target::Print, "wall.loops"), None);
        w.set_setting(&Target::Print, "support.enabled", Some("1"), None);
        assert_eq!(why(&w, &Target::Print, angle), None);
        w.set_setting(&Target::Print, "support.type", Some("tree_manual"), None);
        assert_eq!(why(&w, &Target::Print, angle), Some("Supports are only where you paint them."));
    }

    #[test]
    fn what_one_object_uses_is_not_idle_for_the_print() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::AddSphere);
        let ids: Vec<_> = w.document().objects.iter().map(|object| object.id).collect();
        let [one, other] = [ids[0], ids[1]].map(|id| Target::Objects(vec![id]));
        w.set_setting(&one, "support.enabled", Some("1"), None);
        let angle = "support.threshold_angle";
        assert_eq!(why(&w, &Target::Print, angle), None);
        assert_eq!(why(&w, &one, angle), None);
        assert_eq!(why(&w, &other, angle), Some("Supports are off."));
        assert_eq!(why(&w, &Target::Objects(ids), angle), None);
    }
}
