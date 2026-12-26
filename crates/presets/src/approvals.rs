//! Which programs the user lets run after slicing.
//!
//! Settings that come from strangers can name any program, so the user sees all commands before they run for the first time,
//! wherever they come from. Neither that a library is agreed to nor that a file is imported stands for this answer.
//!
//! ```ignore
//! let scripts = Scripts::of(&composition.config); // of `rslicer-gcode`
//! let is_fine = scripts.is_empty() || approvals.has(&scripts.fingerprint()) || {
//!     let is_yes = ask(&scripts, composition.source_of_scripts());
//!     if is_yes { approvals.add(&scripts.fingerprint())?; }
//!     is_yes
//! };
//! let approval = if is_fine { scripts.approve() } else { return };
//! ```

use std::fmt;
use std::path::Path;

use rslicer_config::keys;

use crate::compose::{Composition, Source};
use crate::lists::{ListError, ListFile};
use crate::names::PresetKey;

const HEAD: &str = "\
# Commands after slicing that you allowed to run, as SHA-256 of their exact text.
# Take a line out to be asked again. Do not add lines that somebody sent you.

";
const LIST: &str = "scripts";

/// `<data>/approvals.toml`: the answers that were yes. It is never part of a project or a library, so none can bring its own.
#[derive(Clone, Debug)]
pub struct Approvals(ListFile);

impl Approvals {
    /// The file need not exist. If it cannot be read, nothing is approved.
    pub fn open(data: &Path) -> Result<Self, ListError> {
        ListFile::open(data, "approvals.toml", HEAD).map(Self)
    }

    /// Whether the user has allowed exactly these commands. `fingerprint` is that of `rslicer_gcode::Scripts`, which stands for
    /// the text of all of them in their order, and for nothing about where they come from: a file could lie about that.
    pub fn has(&self, fingerprint: &str) -> bool {
        self.0.get("", LIST).any(|known| known == fingerprint)
    }

    /// Remembers a yes. Only call this after the user has seen the commands.
    pub fn add(&mut self, fingerprint: &str) -> Result<(), ListError> {
        self.0.change("", LIST, |all| {
            if !all.iter().any(|known| known == fingerprint) {
                all.push(fingerprint.to_owned());
            }
        })
    }

    /// Asks for everything again.
    pub fn clear(&mut self) -> Result<(), ListError> {
        self.0.change("", LIST, Vec::clear)
    }
}

/// Who wants commands to run, for the question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptSource {
    Project,
    /// Changed in the process and not saved. Such changes come with projects too.
    Edit,
    Preset {
        key: PresetKey,
        name: String,
    },
}

impl fmt::Display for ScriptSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Project => f.write_str("the project"),
            Self::Edit => f.write_str("changed settings of the process"),
            Self::Preset { key, name } => write!(f, "the preset “{name}” ({key})"),
        }
    }
}

impl Composition {
    /// Where the commands to run after slicing come from; `None` if nothing states any.
    pub fn source_of_scripts(&self) -> Option<ScriptSource> {
        let trace = self.trace(keys::OUTPUT_POST_PROCESSING_SCRIPTS.id, 0)?;
        let stated = trace.layers.iter().rev().find(|layer| layer.source != Source::Computed)?;
        match &stated.source {
            Source::Project => Some(ScriptSource::Project),
            Source::Edit => Some(ScriptSource::Edit),
            Source::Preset(origin) => {
                let preset = self.process.chain.presets().find(|(key, _)| *key == origin.preset);
                let name = preset.map(|(_, preset)| crate::trust::shown(&preset.name)).unwrap_or_default();
                Some(ScriptSource::Preset { key: origin.preset.clone(), name })
            }
            Source::Default | Source::Computed => None,
        }
    }
}
