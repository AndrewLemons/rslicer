//! The problems of the plate on show, as the inspector tells them.

use super::catalogue::catalogue;
use super::workspace::{Workspace, counted};
use crate::engine::{Problem, Severity};

/// All problems of the plate in one line.
#[derive(Clone, PartialEq, Debug)]
pub struct ProblemsInShort {
    pub worst: Severity,
    /// What the worst one says, in a sentence.
    pub text: String,
    pub count: usize,
}

impl ProblemsInShort {
    pub fn title(&self) -> String {
        counted(self.count, "problem")
    }
}

impl Problem {
    /// Its first sentence, and the rest.
    pub fn parts(&self) -> (&str, &str) {
        match self.text.split_once(". ") {
            Some((first, rest)) => (first, rest),
            None => (self.text.trim_end_matches('.'), ""),
        }
    }

    /// Whether *Show me* has something to show.
    pub fn is_somewhere(&self) -> bool {
        self.object.is_some() || self.setting.is_some()
    }
}

impl Workspace {
    /// What the card of a problem says below its title: how to help, or else which setting it is about if there are
    /// several of the kind.
    pub fn problem_detail(&self, problem: &Problem) -> String {
        let (title, detail) = problem.parts();
        let is_one_of_many = || self.problems(self.plate()).filter(|one| one.parts().0 == title).count() > 1;
        match problem.setting.and_then(|id| catalogue().find(id)) {
            Some(setting) if detail.is_empty() && is_one_of_many() => setting.title.clone(),
            _ => detail.to_owned(),
        }
    }

    /// The worst first, otherwise in the order they were found.
    pub fn problem_list(&self) -> Vec<Problem> {
        let mut problems: Vec<Problem> = self.problems(self.plate()).cloned().collect();
        problems.sort_by_key(|problem| std::cmp::Reverse(problem.severity));
        problems
    }

    /// `None` while everything is fine.
    pub fn problems_in_short(&self) -> Option<ProblemsInShort> {
        let problems = self.problem_list();
        let worst = problems.first()?;
        Some(ProblemsInShort {
            worst: worst.severity,
            text: worst.parts().0.to_owned(),
            count: problems.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use glam::DVec3;

    use super::*;
    use crate::state::command::Command;
    use crate::state::settings_list::Target;
    use crate::state::workspace::tests::{settle, workspace};

    #[test]
    fn the_worst_problem_comes_first() {
        let mut w = workspace();
        assert_eq!(w.problems_in_short(), None);
        w.run(Command::AddCube);
        // In the air, and with a layer that is no layer.
        w.transform_selection("Move", None, false, |placed| {
            glam::DAffine3::from_translation(DVec3::Z * 20.0) * placed.transform
        });
        w.set_setting(&Target::Print, "layer.height", Some("0"), None);
        settle(&mut w);
        let problems = w.problem_list();
        assert!(problems.len() > 1, "{problems:?}");
        assert!(problems.windows(2).all(|two| two[0].severity >= two[1].severity));
        let short = w.problems_in_short().unwrap();
        assert_eq!((short.worst, short.count), (Severity::Error, problems.len()));
        assert!(short.title().ends_with("problems") && !short.text.ends_with('.'));
        // Those that sound the same say which setting they are about.
        w.set_setting(&Target::Print, "layer.height", Some("0.5"), None);
        settle(&mut w);
        let problems = w.problem_list();
        let told: BTreeSet<_> = problems.iter().map(|one| (one.parts().0, w.problem_detail(one))).collect();
        assert!(problems.len() > 3 && told.len() == problems.len(), "{told:?}");
    }

    #[test]
    fn a_problem_has_a_title_and_details() {
        let problem = |text: &str| Problem {
            severity: Severity::Note,
            text: text.into(),
            object: None,
            setting: None,
            fix: None,
            is_passable: true,
        };
        assert_eq!(problem("Cube floats. Drop it.").parts(), ("Cube floats", "Drop it."));
        assert_eq!(problem("Cube floats.").parts(), ("Cube floats", ""));
        assert!(!problem("").is_somewhere());
    }
}
