//! What is known about the printer in use, and the conditions that files put on it.

use serde::{Deserialize, Serialize};

use crate::names::{LibraryId, PresetKey, Reference};

/// Diameters this close to each other, in mm, are the same.
const SAME_DIAMETER: f64 = 1e-3;

/// What is known about the printer being printed with. See [`Libraries::facts`](crate::Libraries::facts).
///
/// A condition on something that is not known here does not hold.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// The preset of the printer and everything it extends, with their former ids.
    pub printer: Vec<PresetKey>,
    pub nozzle: Option<f64>,
    pub nozzle_flow: Option<String>,
    pub nozzle_material: Option<String>,
    pub extruder: Option<String>,
    pub tags: Vec<String>,
    /// The tool that values are for, counted from 1; `None` for printers with one.
    pub tool: Option<u32>,
    /// `normal` or `quiet`; `None` reads as `normal`.
    pub mode: Option<String>,
    /// The chosen process and everything it extends, with their former ids. See
    /// [`Libraries::with_process`](crate::Libraries::with_process).
    pub process: Vec<PresetKey>,
}

impl Facts {
    pub fn with_nozzle(mut self, diameter: f64) -> Self {
        self.nozzle = Some(diameter);
        self
    }

    pub fn with_nozzle_flow(mut self, flow: &str) -> Self {
        self.nozzle_flow = Some(flow.into());
        self
    }

    pub fn with_nozzle_material(mut self, material: &str) -> Self {
        self.nozzle_material = Some(material.into());
        self
    }

    pub fn with_extruder(mut self, extruder: &str) -> Self {
        self.extruder = Some(extruder.into());
        self
    }

    pub fn with_tool(mut self, tool: u32) -> Self {
        self.tool = Some(tool);
        self
    }

    pub fn with_mode(mut self, mode: &str) -> Self {
        self.mode = Some(mode.into());
        self
    }
}

/// The mode of a printer that does not say otherwise.
pub(crate) const NORMAL: &str = "normal";

/// A table of facts: `[for]`, or the head of a `[[when]]`.
///
/// Empty lists put no condition.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Conditions {
    pub printer: Vec<Reference>,
    pub nozzle: Vec<f64>,
    pub nozzle_flow: Vec<String>,
    pub nozzle_material: Vec<String>,
    pub extruder: Vec<String>,
    /// The printer must carry all of them.
    pub tags: Vec<String>,
    pub tool: Vec<u32>,
    pub mode: Vec<String>,
    /// Only in `[for]` of filaments.
    pub process: Vec<Reference>,
    /// Facts that this version does not know or could not read. With any of them, the table never matches.
    pub not_understood: Vec<String>,
}

impl Conditions {
    /// Whether all conditions hold. `home` is the library of the file.
    pub fn hold(&self, facts: &Facts, home: &LibraryId) -> bool {
        self.not_understood.is_empty()
            && is_named(&self.printer, &facts.printer, home)
            && is_named(&self.process, &facts.process, home)
            && (self.nozzle.is_empty()
                || facts.nozzle.is_some_and(|nozzle| contains_diameter(&self.nozzle, nozzle)))
            && any(&self.nozzle_flow, facts.nozzle_flow.as_deref())
            && any(&self.nozzle_material, facts.nozzle_material.as_deref())
            && any(&self.extruder, facts.extruder.as_deref())
            && self.tags.iter().all(|tag| facts.tags.contains(tag))
            && (self.tool.is_empty() || facts.tool.is_some_and(|tool| self.tool.contains(&tool)))
            && any(&self.mode, Some(facts.mode.as_deref().unwrap_or(NORMAL)))
    }
}

/// Whether a list is empty or has one of the names.
pub(crate) fn is_named(list: &[Reference], names: &[PresetKey], home: &LibraryId) -> bool {
    list.is_empty() || list.iter().any(|one| names.iter().any(|key| one.means(home, key)))
}

pub(crate) fn contains_diameter(list: &[f64], diameter: f64) -> bool {
    list.iter().any(|one| (one - diameter).abs() < SAME_DIAMETER)
}

fn any(list: &[String], fact: Option<&str>) -> bool {
    list.is_empty() || fact.is_some_and(|fact| list.iter().any(|one| one == fact))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> LibraryId {
        LibraryId::new("home").unwrap()
    }

    fn key(text: &str) -> PresetKey {
        text.parse::<Reference>().unwrap().within(&home())
    }

    fn facts() -> Facts {
        Facts {
            printer: vec![key("my:garage"), key("bambu/p1s"), key("bambu/base")],
            nozzle: Some(0.4),
            nozzle_flow: Some("high".into()),
            extruder: Some("direct_drive".into()),
            tags: vec!["enclosed".into(), "ams".into()],
            tool: Some(2),
            mode: None,
            process: vec![key("fine")],
            nozzle_material: Some("brass".into()),
        }
    }

    fn hold(change: impl FnOnce(&mut Conditions)) -> bool {
        let mut conditions = Conditions::default();
        change(&mut conditions);
        conditions.hold(&facts(), &home())
    }

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|word| (*word).into()).collect()
    }

    #[test]
    fn printers_match_with_what_they_extend() {
        let printer = |list: &[&str]| list.iter().map(|one| one.parse().unwrap()).collect::<Vec<_>>();
        assert!(hold(|c| c.printer = printer(&["bambu/p1s"])));
        assert!(hold(|c| c.printer = printer(&["other/one", "bambu/base"])));
        assert!(hold(|c| c.printer = printer(&["my:garage"])));
        assert!(!hold(|c| c.printer = printer(&["garage"])), "that is another library");
        assert!(!hold(|c| c.printer = printer(&["bambu/x1c"])));
    }

    #[test]
    fn nozzles_match_despite_rounding() {
        assert!(hold(|c| c.nozzle = vec![0.2, 0.1 + 0.3]));
        assert!(hold(|c| c.nozzle = vec![f64::from(0.4f32)]));
        assert!(!hold(|c| c.nozzle = vec![0.2, 0.42]));
    }

    #[test]
    fn a_list_means_any_but_for_tags_all() {
        assert!(hold(|c| c.nozzle_flow = words(&["standard", "high"])));
        assert!(!hold(|c| c.nozzle_flow = words(&["standard"])));
        assert!(hold(|c| c.nozzle_material = words(&["brass"])));
        assert!(!hold(|c| c.nozzle_material = words(&["hardened_steel"])));
        assert!(hold(|c| c.process = vec!["x".parse().unwrap(), "fine".parse().unwrap()]));
        assert!(!hold(|c| c.process = vec!["x".parse().unwrap()]));
        assert!(hold(|c| c.extruder = words(&["direct_drive"])));
        assert!(!hold(|c| c.extruder = words(&["bowden"])));
        assert!(hold(|c| c.tags = words(&["ams", "enclosed"])));
        assert!(!hold(|c| c.tags = words(&["ams", "heated_chamber"])));
        assert!(hold(|c| c.tool = vec![1, 2]));
        assert!(!hold(|c| c.tool = vec![1]));
    }

    #[test]
    fn printers_are_in_normal_mode_unless_told() {
        let mut conditions = Conditions { mode: words(&["normal"]), ..Default::default() };
        assert!(conditions.hold(&facts(), &home()));
        assert!(!conditions.hold(&facts().with_mode("quiet"), &home()));
        conditions.mode = words(&["quiet"]);
        assert!(!conditions.hold(&facts(), &home()));
        assert!(conditions.hold(&facts().with_mode("quiet"), &home()));
    }

    #[test]
    fn all_facts_of_a_table_must_hold() {
        assert!(hold(|_| {}));
        assert!(!hold(|c| {
            c.nozzle = vec![0.4];
            c.tool = vec![1];
        }));
    }

    #[test]
    fn unknown_facts_and_unknown_answers_never_match() {
        assert!(!hold(|c| c.not_understood = words(&["plate"])));
        let unknown = Facts::default();
        for conditions in [
            Conditions { nozzle: vec![0.4], ..Default::default() },
            Conditions { tool: vec![1], ..Default::default() },
            Conditions { extruder: words(&["bowden"]), ..Default::default() },
            Conditions { printer: vec!["a".parse().unwrap()], ..Default::default() },
        ] {
            assert!(!conditions.hold(&unknown, &home()), "{conditions:?}");
        }
    }
}
