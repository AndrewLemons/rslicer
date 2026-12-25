//! Commands that settings want to run on finished files. Settings come with projects and presets of strangers, so the user
//! sees every command before it runs for the first time.

use rslicer_gcode::Scripts;
use rslicer_presets::Origin;

use super::sending::{Finished, Order};
use super::*;
use crate::engine::Scripting;

/// What waits for the answer.
pub(super) enum Held {
    Export(PathBuf),
    Send(Box<Order>),
}

pub struct ScriptQuestion {
    pub scripts: Scripts,
    /// Where they come from, in words.
    pub source: String,
    /// Tells it from the questions before it.
    pub number: u64,
    /// When it came on the screen.
    pub since: Option<f64>,
    finished: Finished,
    held: Held,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScriptAnswer {
    Run,
    Skip,
    Cancel,
}

impl Workspace {
    /// Goes on with a plate, after the user was asked about commands that they have not seen yet.
    pub(super) fn check_scripts(&mut self, finished: Finished, held: Held) {
        let scripts = finished.sliced.gcode.scripts().unwrap_or_default();
        if scripts.is_empty() || self.prefs.approved_scripts.contains(&scripts.fingerprint()) {
            return self.go_on(finished, held, Scripting::Run(scripts.approve()));
        }
        let source = self.source_of_scripts(&finished);
        self.questions += 1;
        let number = self.questions;
        self.script_question = Some(ScriptQuestion { scripts, source, number, since: None, finished, held });
    }

    fn go_on(&mut self, finished: Finished, held: Held, scripting: Scripting) {
        match held {
            Held::Export(path) => self.write_gcode(finished, path, scripting),
            Held::Send(order) => self.pack_order(finished, *order, scripting),
        }
    }

    fn source_of_scripts(&self, finished: &Finished) -> String {
        let process = &finished.request.project.presets.process;
        let is_edited = process.edits.get(keys::POST_PROCESS).is_some();
        match &process.preset.origin {
            Origin::Project | Origin::File => format!("the project “{}”", self.project_name()),
            _ if is_edited => format!("the changed settings of the project “{}”", self.project_name()),
            Origin::Bundle(bundle) => {
                format!("the preset “{}” of the bundle “{bundle}”", process.preset.name)
            }
            _ => format!("the preset “{}”", process.preset.name),
        }
    }

    pub fn answer_scripts(&mut self, answer: ScriptAnswer) {
        let Some(ScriptQuestion { scripts, finished, held, .. }) = self.script_question.take() else {
            return;
        };
        let scripting = match answer {
            ScriptAnswer::Cancel => return,
            ScriptAnswer::Skip => Scripting::Skip,
            ScriptAnswer::Run => {
                // By what they are, not by where they come from: a file must not be able to say that it is trusted.
                self.prefs.approved_scripts.insert(scripts.fingerprint());
                Scripting::Run(scripts.approve())
            }
        };
        self.go_on(finished, held, scripting);
    }
}
