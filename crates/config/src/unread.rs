//! The options that slicing does not look at, and why that is right.
//!
//! An option that silently does nothing is a bug, so the option table says `unread` for each where that is right, not where
//! something is only missing. A test of `rslicer-engine` searches all crates for each option and fails if one is neither read
//! nor marked.

use crate::option::OptionId;

/// Why no code that slices reads an option.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unread {
    /// Replaces another option for a filament, before anything reads that one.
    Override,
    /// Says how to reach a printer, or how it wants its files.
    Connection,
    /// Only the G-code templates of a printer ask for it, by its name.
    Template,
    /// About choosing, placing and showing things rather than slicing them.
    Workspace,
    /// Facts for the firmware or for dryers, which are written into the file like all settings.
    Facts,
    /// OrcaSlicer knows the name, but nothing depends on it there either.
    Inert,
    /// Belongs to a kind of printer that is refused as a whole.
    Refused,
}

impl OptionId {
    /// Why slicing does not look at this option, or `None` if it does.
    pub fn unread(self) -> Option<Unread> {
        self.def().unread
    }
}
