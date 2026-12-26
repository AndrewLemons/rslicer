//! What templates can use besides the options, for the G-code editor.
//!
//! Orca: PrintConfig.cpp (CustomGcodeSpecificConfigDef, OtherSlicingStatesConfigDef, PrintStatisticsConfigDef, ...)

use crate::option::{Kind, OptionId};

/// A variable that the G-code generator sets for templates.
#[derive(Debug)]
pub struct Placeholder {
    pub name: &'static str,
    pub group: PlaceholderGroup,
    pub kind: Kind,
    pub is_list: bool,
    /// Untranslated.
    pub label: &'static str,
    pub tooltip: &'static str,
    /// The [paths](crate::OptionDef::path) of the options whose templates have an [`PlaceholderGroup::Event`] variable.
    pub templates: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlaceholderGroup {
    /// The state of the printer where the template starts.
    State,
    /// Like `State`, but templates can assign to it to tell the slicer what their commands did.
    WritableState,
    /// About the print as a whole.
    Slicing,
    Statistics,
    Objects,
    Dimensions,
    Temperatures,
    Timestamps,
    Presets,
    /// About the event that the template belongs to, such as a tool change.
    Event,
    /// Set by Orca, but not offered by its editor.
    Undocumented,
}

impl Placeholder {
    pub fn all() -> &'static [Placeholder] {
        PLACEHOLDERS
    }

    /// The variables that the template in an option can use.
    pub fn in_template(id: OptionId) -> impl Iterator<Item = &'static Placeholder> {
        PLACEHOLDERS
            .iter()
            .filter(move |p| p.group != PlaceholderGroup::Event || p.templates.contains(&id.path()))
    }
}

include!(concat!(env!("OUT_DIR"), "/placeholders.rs"));
