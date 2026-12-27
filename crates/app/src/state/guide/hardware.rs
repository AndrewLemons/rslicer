//! Settings that are only for hardware that this printer does not have. The lists put them at the end of their page.

use std::collections::HashMap;
use std::sync::LazyLock;

use rslicer_config::keys::*;
use rslicer_config::{Lookup, OptionId};

use rslicer_model::PlateId;

use crate::state::catalogue::{self, Scope, Setting};
use crate::state::resolved::Resolved;
use crate::state::workspace::{Workspace, listed};

struct Rule {
    /// Names of settings. With `*` at the end, all that begin like that.
    names: &'static [&'static str],
    is_missing: fn(&Resolved) -> bool,
}

const RULES: &[Rule] = &[
    Rule {
        names: &["belt.*", "brim.leading_length", "brim.extra_width"],
        is_missing: |x| !is_on(x, BELT_ENABLED),
    },
    Rule {
        names: &["independent_extruders.*", "parallel_printheads.*", "capabilities.parallel_printheads"],
        is_missing: |x| !is_on(x, INDEPENDENT_EXTRUDERS_ENABLED),
    },
    Rule {
        names: &["capabilities.pellet_extruder", "flow.pellet_coefficient"],
        is_missing: |x| !is_on(x, CAPABILITIES_PELLET_EXTRUDER),
    },
    Rule {
        names: &["acceleration.to_deceleration.*", "output.exclude_object.tolerance"],
        is_missing: |x| text(x, GCODE_FLAVOR) != "klipper",
    },
    Rule { names: &["jerk.junction_deviation"], is_missing: |x| text(x, GCODE_FLAVOR) != "marlin_2" },
    Rule {
        names: &[
            "ooze_prevention.*",
            "ramming.multi_tool.*",
            "ramming.extruder_change.*",
            "ramming.hotend_change.*",
            "prime_volume.hotend_change",
            "retraction.extruder_change.*",
            "temperature.idle_nozzle",
            "time_estimate.hotend_change",
        ],
        is_missing: |x| x.tool_count() < 2,
    },
    Rule {
        names: &["temperature.control_chamber", "temperature.chamber", "temperature.min_chamber"],
        is_missing: |x| !is_on(x, CAPABILITIES_CHAMBER_TEMPERATURE_CONTROL),
    },
    Rule { names: &["exhaust_fan.*"], is_missing: |x| !is_on(x, CAPABILITIES_AIR_FILTRATION) },
    Rule {
        names: &[
            "auxiliary_fan.speed",
            "auxiliary_fan.off_first_layers",
            "auxiliary_fan.first_layers_speed",
            "auxiliary_fan.full_speed_layer",
            "auxiliary_fan.side",
        ],
        is_missing: |x| !is_on(x, CAPABILITIES_AUXILIARY_FAN),
    },
];

fn text(presets: &Resolved, id: impl Into<OptionId>) -> String {
    let id = id.into();
    presets.text(id, presets.config.value(id))
}

fn is_on(presets: &Resolved, id: impl Into<OptionId>) -> bool {
    catalogue::is_on(&text(presets, id))
}

static RULE_OF: LazyLock<HashMap<OptionId, usize>> = LazyLock::new(|| {
    let suits = |name: &str, pattern: &str| match pattern.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => name == pattern,
    };
    let settings = catalogue::catalogue().settings.iter();
    let rule = |setting: &Setting| {
        RULES.iter().position(|rule| rule.names.iter().any(|pattern| suits(setting.name, pattern)))
    };
    settings.filter_map(|setting| Some((setting.id, rule(setting)?))).collect()
});

/// What a printer does not have.
pub struct Missing(Vec<bool>);

impl Missing {
    pub fn of(presets: &Resolved) -> Self {
        Self(RULES.iter().map(|rule| (rule.is_missing)(presets)).collect())
    }

    /// Whether a setting is for other hardware.
    pub fn has(&self, setting: &Setting) -> bool {
        RULE_OF.get(&setting.id).is_some_and(|rule| self.0[*rule])
    }
}

impl Resolved {
    /// Whether the printer surely has a door and a lid. Presets only hint at it: with what makes sense in an enclosure.
    fn is_enclosed(&self) -> bool {
        let states = |id| self.saved(Scope::Printer, 0).and_then(|saved| saved.get(id)) == Some(true);
        states(CAPABILITIES_AIR_FILTRATION) || states(CAPABILITIES_CHAMBER_TEMPERATURE_CONTROL)
    }
}

impl Workspace {
    /// What to do at the printer when a plate is printed with filaments that get soft in a closed one: "Leave the door open
    /// for PLA". Only for printers that have a door.
    pub fn door_advice(&self, plate: PlateId) -> Option<String> {
        let sliced = &self.result(plate).filter(|_| !self.is_stale(plate))?.sliced;
        if self.is_viewing() || !self.presets().is_enclosed() {
            return None;
        }
        let mut materials = Vec::new();
        for slot in &sliced.softened {
            let material = self.presets().filament_text(*slot, MATERIAL_TYPE.id)?;
            if !materials.contains(&material) {
                materials.push(material);
            }
        }
        (!materials.is_empty()).then(|| format!("Leave the door open for {}", listed(&materials)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::workspace::tests::workspace;

    #[test]
    fn rules_only_name_settings_that_exist() {
        for name in RULES.iter().flat_map(|rule| rule.names) {
            let start = name.trim_end_matches('*');
            let is_there = |setting: &Setting| {
                setting.name == *name || (start != *name && setting.name.starts_with(start))
            };
            assert!(catalogue::catalogue().settings.iter().any(is_there), "{name}");
        }
    }

    #[test]
    fn a_common_printer_has_no_belt_and_one_nozzle() {
        let w = workspace();
        let missing = Missing::of(w.presets());
        let is_for_others = |name| missing.has(w.catalogue.get(name).unwrap());
        assert!(is_for_others("belt.tilt_angle") && is_for_others("ooze_prevention.enabled"));
        assert!(!is_for_others("wall.loops") && !is_for_others("retraction.length"));
    }
}
