//! The problems of the plate on show, as the inspector tells them: those of one kind together, with one way out for all.

use std::cmp::Reverse;

use rslicer_config::{Lookup, OptionId, keys};
use rslicer_model::ObjectId;

use super::catalogue::catalogue;
use super::command::Command;
use super::settings_list::Target;
use super::workspace::{Workspace, counted, listed, lower_first};
use crate::engine::{Fix, Problem, ProblemKind, Severity};

/// A longer name takes more of a title than what is wrong with the object.
const NAME: usize = 28;
/// More objects than this are counted, not named.
const NAMED: usize = 6;

/// Everything on the plate that is wrong in the same way.
#[derive(Clone, PartialEq, Debug)]
pub struct ProblemGroup {
    pub severity: Severity,
    /// What is wrong, in a few words: "3 objects need supports".
    pub title: String,
    /// Why it matters, and what it is about.
    pub detail: String,
    /// Repairs all of it.
    pub fix: Option<Fix>,
    /// Never empty.
    pub members: Vec<Problem>,
}

impl ProblemGroup {
    /// Whether *Show me* has something to show.
    pub fn is_somewhere(&self) -> bool {
        self.members.iter().any(|one| one.object.is_some() || one.setting.is_some())
    }

    /// Without repeats.
    fn objects(&self) -> Vec<ObjectId> {
        let mut ids = Vec::new();
        for one in &self.members {
            let other = match one.kind {
                ProblemKind::Overlap(other) => Some(other),
                _ => None,
            };
            for id in one.object.into_iter().chain(other) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        ids
    }

    fn settings(&self) -> Vec<OptionId> {
        let mut ids = Vec::new();
        for id in self.members.iter().filter_map(|one| one.setting) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids
    }
}

fn blockers(groups: &[ProblemGroup]) -> usize {
    groups.iter().filter(|group| group.severity == Severity::Error).count()
}

/// "1 problem and 2 warnings". A *problem* keeps the plate from being sliced, as on the primary button; the rest are
/// *warnings*. Whoever counts them says it with this.
pub fn problem_count(groups: &[ProblemGroup]) -> String {
    in_numbers(groups, ["problem", "warning"])
}

/// What there is besides the first: "1 more problem and 2 warnings".
pub fn more_problems(groups: &[ProblemGroup]) -> Option<String> {
    let (first, rest) = groups.split_first()?;
    let is_blocked = first.severity == Severity::Error;
    let nouns = if is_blocked { ["more problem", "warning"] } else { ["problem", "more warning"] };
    (!rest.is_empty()).then(|| in_numbers(rest, nouns))
}

fn in_numbers(groups: &[ProblemGroup], nouns: [&str; 2]) -> String {
    let blockers = blockers(groups);
    let numbers = [blockers, groups.len() - blockers];
    let told = numbers.into_iter().zip(nouns).filter(|(count, _)| *count > 0);
    told.map(|(count, noun)| counted(count, noun)).collect::<Vec<_>>().join(" and ")
}

impl Problem {
    /// Its first sentence, and the rest.
    fn parts(&self) -> (&str, &str) {
        match self.text.split_once(". ") {
            Some((first, rest)) => (first, rest),
            None => (self.text.trim_end_matches('.'), ""),
        }
    }
}

/// What several objects have in common, after their number.
fn in_common(kind: ProblemKind) -> Option<&'static str> {
    Some(match kind {
        ProblemKind::Empty => "are empty",
        ProblemKind::Gaps => "have gaps in their surface",
        ProblemKind::TooTall => "are too tall for this printer",
        ProblemKind::Blocked => "reach into an area the nozzle must not enter",
        ProblemKind::BelowPlate => "are below the plate",
        ProblemKind::TooLarge => "are larger than the plate",
        ProblemKind::OffPlate => "reach over the edge of the plate",
        ProblemKind::Floating => "float above the plate",
        ProblemKind::NearEdge => "are too close to the edge",
        ProblemKind::Overhang => "need supports",
        ProblemKind::Overlap(_) => "overlap",
        ProblemKind::ThickLayers | ProblemKind::ThickFirstLayer | ProblemKind::Other => return None,
    })
}

fn shortened(name: &str) -> String {
    let letters: Vec<char> = name.chars().collect();
    if letters.len() <= NAME {
        return name.to_owned();
    }
    let (start, end) = (NAME / 2, NAME / 2 - 1);
    let start: String = letters[..start].iter().collect();
    let end: String = letters[letters.len() - end..].iter().collect();
    format!("{}…{}", start.trim_end(), end.trim_start())
}

impl Workspace {
    /// The worst first, otherwise in the order they were found.
    pub fn problem_list(&self) -> Vec<Problem> {
        let mut problems: Vec<Problem> = self.problems(self.plate()).cloned().collect();
        problems.sort_by_key(|problem| Reverse(problem.severity));
        problems
    }

    /// The worst first, and none twice.
    pub fn problem_groups(&self) -> Vec<ProblemGroup> {
        let mut groups: Vec<(String, ProblemGroup)> = Vec::new();
        for problem in self.problem_list() {
            let sentence = self.without_name(&problem);
            let is_same = |(told, group): &&mut (String, ProblemGroup)| {
                let kind = group.members[0].kind;
                std::mem::discriminant(&kind) == std::mem::discriminant(&problem.kind)
                    && (kind != ProblemKind::Other || *told == sentence)
            };
            match groups.iter_mut().find(is_same) {
                Some((_, group)) => group.members.push(problem),
                None => {
                    let group = ProblemGroup {
                        severity: problem.severity,
                        title: String::new(),
                        detail: String::new(),
                        fix: None,
                        members: vec![problem],
                    };
                    groups.push((sentence, group));
                }
            }
        }
        groups.into_iter().map(|(sentence, group)| self.in_words(&sentence, group)).collect()
    }

    /// How many things keep the plate from being sliced.
    pub fn obstacle_count(&self) -> usize {
        blockers(&self.problem_groups())
    }

    /// What a problem says about its object, whichever that is.
    fn without_name(&self, problem: &Problem) -> String {
        match self.problem_name(problem.object) {
            Some(name) => problem.text.replacen(&format!("“{name}”"), "", 1),
            None => problem.text.clone(),
        }
    }

    fn problem_name(&self, object: Option<ObjectId>) -> Option<&str> {
        Some(self.document().object(object?)?.name.as_str())
    }

    fn in_words(&self, sentence: &str, mut group: ProblemGroup) -> ProblemGroup {
        let objects = group.objects();
        let names: Vec<String> =
            objects.iter().filter_map(|id| self.problem_name(Some(*id))).map(shortened).collect();
        let first = &group.members[0];
        let (title, detail) = first.parts();
        let is_pair = matches!(first.kind, ProblemKind::Overlap(_)) && objects.len() == 2;
        let is_one = objects.len() < 2 || is_pair;
        let about = if names.len() > NAMED {
            format!("{} and {} more", names[..NAMED].join(", "), names.len() - NAMED)
        } else {
            listed(&names)
        };
        let mut said: Vec<String> = Vec::new();
        if let (Some(common), false) = (in_common(first.kind), is_one) {
            group.title = format!("{} {common}", counted(objects.len(), "object"));
            said.push(format!("{about}."));
        } else {
            let own = title.starts_with('“');
            group.title = if objects.len() > 1 && !is_pair {
                let rest = sentence.split(". ").next().unwrap_or(sentence);
                rest.trim_start_matches(':').trim().trim_end_matches('.').to_owned()
            } else {
                objects
                    .iter()
                    .filter_map(|id| self.problem_name(Some(*id)))
                    .fold(title.to_owned(), |title, name| {
                        title.replace(&format!("“{name}”"), &shortened(name))
                    })
            };
            said.extend((!detail.is_empty()).then(|| detail.to_owned()));
            if !names.is_empty() && !own || objects.len() > 1 && !is_pair {
                said.push(format!("Found in {about}."));
            }
        }
        // Many lines that are too narrow are one thing that is wrong.
        let settings = group.settings();
        let titles: Vec<String> = settings
            .iter()
            .filter(|id| **id != keys::LAYER_HEIGHT.id)
            .filter_map(|id| catalogue().find(*id))
            .map(|setting| lower_first(&setting.title))
            .collect();
        if first.kind == ProblemKind::ThickLayers && !titles.is_empty() {
            said.push(match titles.len() {
                1 | 2 => format!("Too narrow: {}.", listed(&titles)),
                _ => "Most line widths are too narrow.".to_owned(),
            });
        }
        group.detail = said.join(" ");
        group.fix = first.fix.or_else(|| {
            let layers = (first.kind == ProblemKind::ThickLayers).then_some(keys::LAYER_HEIGHT.id);
            let candidates = layers.into_iter().chain(settings);
            candidates.into_iter().find(|id| !self.changed_places(&objects, *id).is_empty()).map(Fix::Reset)
        });
        group
    }

    /// Where a setting is changed: in the objects themselves, or else in the presets.
    fn changed_places(&self, objects: &[ObjectId], id: OptionId) -> Vec<Target> {
        let has_own = |object: &&ObjectId| {
            self.document().object(**object).is_some_and(|object| object.settings.value(id).is_some())
        };
        let own: Vec<ObjectId> = objects.iter().filter(has_own).copied().collect();
        if !own.is_empty() {
            return vec![Target::Objects(own)];
        }
        let Some(setting) = catalogue().find(id) else { return Vec::new() };
        let target = match self.target_of(setting) {
            Target::Objects(_) | Target::Part(_) | Target::Range(..) => Target::Print,
            target => target,
        };
        if self.editor().row(&target, setting).changed { vec![target] } else { Vec::new() }
    }

    /// Repairs everything in a group, in one step.
    pub fn fix_problems(&mut self, group: &ProblemGroup) {
        let objects = group.objects();
        match group.fix {
            Some(Fix::Arrange) => self.run(Command::Arrange),
            Some(Fix::DropToPlate) => {
                self.select_objects(&objects);
                self.transform_selection("Drop to plate", None, true, |placed| placed.transform);
            }
            Some(Fix::Repair) => {
                self.select_objects(&objects);
                self.repair();
            }
            Some(Fix::TurnOn(id)) => {
                let target = if objects.is_empty() { Target::Print } else { Target::Objects(objects) };
                self.set_option(&target, id, Some("1"), None);
            }
            Some(Fix::Reset(id)) => {
                for target in self.changed_places(&objects, id) {
                    self.set_option(&target, id, None, None);
                }
            }
            None => {}
        }
    }

    /// Frames the objects of a group, and opens its setting.
    pub fn show_problems(&mut self, group: &ProblemGroup) {
        let objects = group.objects();
        if !objects.is_empty() {
            self.look_at(&objects);
        }
        if let Some(id) = group.settings().first() {
            self.show_setting(*id);
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use super::*;
    use crate::state::workspace::tests::{for_printer, settle, workspace};

    fn lift(w: &mut Workspace) {
        w.transform_selection("Move", None, false, |placed| {
            glam::DAffine3::from_translation(DVec3::Z * 20.0) * placed.transform
        });
    }

    #[test]
    fn the_worst_problem_comes_first() {
        let mut w = workspace();
        assert_eq!(w.problem_groups(), []);
        w.run(Command::AddCube);
        lift(&mut w);
        w.set_setting(&Target::Print, "layer.height", Some("0"), None);
        settle(&mut w);
        let groups = w.problem_groups();
        assert!(groups.len() > 1, "{groups:?}");
        assert!(groups.windows(2).all(|two| two[0].severity >= two[1].severity));
        assert_eq!(groups[0].severity, Severity::Error);
        assert!(groups.iter().all(|group| !group.title.ends_with('.') && !group.title.contains('“')));
    }

    #[test]
    fn only_what_stops_the_slicing_is_counted_as_a_problem() {
        let group = |severity| ProblemGroup {
            severity,
            title: String::new(),
            detail: String::new(),
            fix: None,
            members: Vec::new(),
        };
        let told = |blockers: usize, warnings: usize| {
            let errors = std::iter::repeat_n(Severity::Error, blockers);
            let groups: Vec<_> =
                errors.chain(std::iter::repeat_n(Severity::Warning, warnings)).map(group).collect();
            (problem_count(&groups), more_problems(&groups))
        };
        let with = |count: &str, more: Option<&str>| (count.to_owned(), more.map(str::to_owned));
        assert_eq!(told(0, 0), with("", None));
        assert_eq!(told(1, 0), with("1 problem", None));
        assert_eq!(told(1, 2), with("1 problem and 2 warnings", Some("2 warnings")));
        assert_eq!(told(2, 2), with("2 problems and 2 warnings", Some("1 more problem and 2 warnings")));
        assert_eq!(told(0, 3), with("3 warnings", Some("2 more warnings")));
    }

    #[test]
    fn many_objects_with_one_problem_are_repaired_in_one_step() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::AddCube);
        w.run(Command::SelectAll);
        lift(&mut w);
        settle(&mut w);
        let titles = |w: &Workspace| w.problem_groups().into_iter().map(|g| g.title).collect::<Vec<_>>();
        assert_eq!(titles(&w), ["2 objects float above the plate", "2 objects need supports"]);
        let needs = &w.problem_groups()[1];
        assert_eq!(needs.fix.map(Fix::label).as_deref(), Some("Turn on supports"));
        let undo = w.undo_label().map(str::to_owned);
        w.fix_problems(&w.problem_groups()[0]);
        settle(&mut w);
        assert_eq!(titles(&w), [""; 0]);
        w.run(Command::Undo);
        settle(&mut w);
        assert_eq!(w.undo_label().map(str::to_owned), undo, "one step");
        assert_eq!(titles(&w).len(), 2);
    }

    #[test]
    fn layers_that_are_too_thick_are_one_problem() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.set_setting(&Target::Print, "layer.height", Some("0.5"), None);
        settle(&mut w);
        assert!(w.problem_list().iter().all(|problem| problem.object.is_none()), "it is about the print");
        let groups = w.problem_groups();
        assert_eq!(groups.len(), 1, "{groups:#?}");
        assert_eq!(groups[0].title, "Layers of 0.5 mm are too thick for a 0.4 mm nozzle");
        assert_eq!(groups[0].fix.map(Fix::label).as_deref(), Some("Reset layer height"));
        w.fix_problems(&groups[0]);
        settle(&mut w);
        assert_eq!(w.problem_groups(), []);
    }

    #[test]
    fn no_object_is_blamed_for_a_value_of_the_print() {
        let mut w = workspace();
        w.run(Command::AddTorus);
        w.set_setting(&Target::Print, "layer.height", Some("0"), None);
        settle(&mut w);
        let blamed: Vec<_> = w.problem_list().into_iter().filter(|p| p.object.is_some()).collect();
        assert!(blamed.iter().all(|p| p.kind == ProblemKind::Overhang), "{blamed:#?}");
    }

    #[test]
    fn long_names_keep_both_ends() {
        assert_eq!(shortened("Cube"), "Cube");
        let name = shortened("Bracket for the left side of the shelf, version 12.stl");
        assert!(name.starts_with("Bracket") && name.ends_with("12.stl") && name.chars().count() <= NAME);
    }

    /// Slices something simple with what a printer comes with. A warning then would be about the presets, not about what
    /// somebody did.
    fn warnings_of_defaults(printers: impl IntoIterator<Item = String>) -> Vec<String> {
        let mut found = Vec::new();
        for printer in printers {
            let mut w = for_printer(&printer);
            w.run(Command::AddCube);
            settle(&mut w);
            if w.config().get_or_default(keys::BELT_ENABLED) {
                continue;
            }
            w.run(Command::Slice);
            settle(&mut w);
            let told = w.problem_groups().into_iter().filter(|group| group.severity > Severity::Note);
            found.extend(told.map(|group| format!("{printer}: {}. {}", group.title, group.detail)));
            if !w.is_sliced(w.plate()) {
                found.push(format!("{printer}: not sliced"));
            }
        }
        found
    }

    #[test]
    fn defaults_never_warn() {
        let printers = [
            "bambu/p1s",
            "bambu/a1-mini",
            "bambu/h2d",
            "prusa/mk4s",
            "prusa/core-one",
            "creality/ender-3-v2",
            "creality/k1",
            "anycubic/kobra-3",
            "elegoo/centauri-carbon",
            "elegoo/neptune-4",
            "qidi/x-plus-4",
            "sovol/sv08",
            "voron/2.4-300",
            "flashforge/adventurer-5m",
            "artillery/sidewinder-x2",
            "kingroon/kp3s-pro-v2",
            "snapmaker/u1",
            "ratrig/v-core-4-300",
            "anker/m5",
            "flsun/v400",
            "twotrees/sk1",
        ];
        let found = warnings_of_defaults(printers.map(|id| format!("rslicer:{id}")));
        assert_eq!(found, [""; 0]);
    }

    #[test]
    #[ignore = "slices for every printer"]
    fn defaults_of_no_printer_warn() {
        let libraries = workspace().presets().libraries.clone();
        let printers = libraries.all(rslicer_presets::Kind::Printer).filter(|one| !one.entry().is_abstract);
        let printers: Vec<String> = printers.map(|one| one.key().to_string()).collect();
        assert!(printers.len() > 100);
        let found = warnings_of_defaults(printers);
        assert!(found.is_empty(), "{}:\n{}", found.len(), found.join("\n"));
    }

    #[test]
    fn a_warm_bed_is_something_to_do_at_a_printer_with_a_door() {
        for (printer, advice) in [
            ("rslicer:bambu/p1s", Some("Leave the door open for PLA")),
            ("rslicer:bambu/a1", None),
            ("rslicer:creality/ender-3-v2", None),
        ] {
            let mut w = for_printer(printer);
            w.run(Command::AddCube);
            settle(&mut w);
            assert_eq!(w.door_advice(w.plate()), None, "{printer}: not sliced yet");
            w.run(Command::Slice);
            settle(&mut w);
            assert_eq!(w.door_advice(w.plate()).as_deref(), advice, "{printer}");
        }
    }

    #[test]
    fn a_wrong_value_is_told_in_a_sentence() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.set_setting(&Target::Print, "layer.height", Some("0"), None);
        settle(&mut w);
        assert_eq!(w.problem_groups()[0].title, "Layer height must be more than 0");
    }
}
