//! Commands that settings want to run on finished files. Settings come with projects and presets of strangers, so the user
//! sees every command before it runs for the first time.

use rslicer_gcode::Scripts;
use rslicer_presets::ScriptSource;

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
    /// Exactly these commands are to run without a question from now on.
    pub is_trusted: bool,
    finished: Finished,
    held: Held,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScriptAnswer {
    /// Runs them, and does not ask again for exactly these if the user wants that.
    Run {
        always: bool,
    },
    Skip,
    Cancel,
}

impl ScriptQuestion {
    /// What goes on without them.
    pub fn without(&self) -> &'static str {
        match self.held {
            Held::Export(_) => "Export without running",
            Held::Send(_) => "Send without running",
        }
    }
}

impl Workspace {
    /// Goes on with a plate, after the user was asked about commands that they have not seen yet.
    pub(super) fn check_scripts(&mut self, finished: Finished, held: Held) {
        let scripts = finished.sliced.gcode.scripts().unwrap_or_default();
        if scripts.is_empty() || self.is_approved(&scripts) {
            return self.go_on(finished, held, Scripting::Run(scripts.approve()));
        }
        let source = self.source_of_scripts(&finished);
        self.asked += 1;
        let number = self.asked;
        let (since, is_trusted) = (None, false);
        self.script_question =
            Some(ScriptQuestion { scripts, source, number, since, is_trusted, finished, held });
    }

    fn is_approved(&self, scripts: &Scripts) -> bool {
        self.shelf.approvals.as_ref().is_some_and(|known| known.has(&scripts.fingerprint()))
    }

    fn go_on(&mut self, finished: Finished, held: Held, scripting: Scripting) {
        match held {
            Held::Export(path) => self.write_gcode(finished, path, scripting),
            Held::Send(order) => self.pack_order(finished, *order, scripting),
        }
    }

    fn source_of_scripts(&self, finished: &Finished) -> String {
        let presets = &finished.request.presets;
        let source = presets.composition.as_ref().and_then(|composition| composition.source_of_scripts());
        match source {
            Some(ScriptSource::Edit) => {
                format!("the changed settings of the project “{}”", self.project_name())
            }
            Some(ScriptSource::Preset { key, name }) if !key.library.is_project() => {
                let library = presets.libraries.get(&key.library).filter(|_| !key.library.is_reserved());
                match library {
                    Some(library) => {
                        format!("the preset “{name}” of the library “{}”", library.manifest().name)
                    }
                    None => format!("the preset “{name}”"),
                }
            }
            _ => format!("the project “{}”", self.project_name()),
        }
    }

    pub fn answer_scripts(&mut self, answer: ScriptAnswer) {
        let Some(ScriptQuestion { scripts, finished, held, .. }) = self.script_question.take() else {
            return;
        };
        let scripting = match answer {
            ScriptAnswer::Cancel => return,
            ScriptAnswer::Skip => Scripting::Skip,
            ScriptAnswer::Run { always } => {
                // By what they are, not by where they come from: a file must not be able to say that it is trusted.
                if always
                    && let Some(approvals) = &mut self.shelf.approvals
                    && let Err(error) = approvals.add(&scripts.fingerprint())
                {
                    tracing::warn!(%error, "the user will be asked about the commands again");
                }
                Scripting::Run(scripts.approve())
            }
        };
        self.go_on(finished, held, scripting);
    }
}
