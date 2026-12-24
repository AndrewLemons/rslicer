//! Commands that settings want to run on finished files. Settings come with projects and presets of strangers, so the user
//! sees every command before it runs for the first time.

use rslicer_gcode::Scripts;
use rslicer_presets::Origin;

use super::sending::Order;
use super::*;
use crate::engine::Scripting;

/// What waits for the answer.
pub(super) enum Held {
    Export(PathBuf),
    Send(Order),
}

pub struct ScriptQuestion {
    pub scripts: Scripts,
    /// Where they come from, in words.
    pub source: String,
    held: Held,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScriptAnswer {
    Run,
    Skip,
    Cancel,
}

impl Workspace {
    /// Whether the file may be written now. If not, the user is asked first and `held` goes on after that.
    pub(super) fn may_run_scripts(&mut self, held: Held) -> Option<(Held, Scripting)> {
        let scripts = self.results.get(&self.plate).and_then(|outcome| outcome.sliced.gcode.scripts());
        let scripts = scripts.unwrap_or_default();
        if scripts.is_empty() || self.prefs.approved_scripts.contains(&scripts.fingerprint()) {
            return Some((held, Scripting::Run(scripts.approve())));
        }
        self.script_question = Some(ScriptQuestion { scripts, source: self.source_of_scripts(), held });
        None
    }

    fn source_of_scripts(&self) -> String {
        let process = &self.presets().process;
        let is_edited = process.edits.get(keys::POST_PROCESS).is_some();
        match &process.preset.origin {
            Origin::Project | Origin::File => format!("the project “{}”", self.name()),
            _ if is_edited => format!("the changed settings of the project “{}”", self.name()),
            Origin::Bundle(bundle) => {
                format!("the preset “{}” of the bundle “{bundle}”", process.preset.name)
            }
            _ => format!("the preset “{}”", process.preset.name),
        }
    }

    pub fn answer_scripts(&mut self, answer: ScriptAnswer) {
        let Some(ScriptQuestion { scripts, held, .. }) = self.script_question.take() else { return };
        let scripting = match answer {
            ScriptAnswer::Cancel => return,
            ScriptAnswer::Skip => Scripting::Skip,
            ScriptAnswer::Run => {
                // By what they are, not by where they come from: a file must not be able to say that it is trusted.
                self.prefs.approved_scripts.insert(scripts.fingerprint());
                Scripting::Run(scripts.approve())
            }
        };
        match held {
            Held::Export(path) => self.write_gcode(&path, scripting),
            Held::Send(order) => self.pack_order(order, scripting),
        }
    }
}
