//! What OrcaSlicer and Bambu Studio call the presets of the official library: `library/interop/orca.toml`.
//!
//! One of our presets stands for many of Orca's, which has one for each printer or nozzle. So a name of theirs is a preset of
//! ours with the facts under which it is that one, and the other way round a preset has a name for each set of facts.

use rslicer_presets::{Conditions, Facts, Kind, Libraries, PresetId, PresetKey};

/// The names, read once when somebody asks. Only opening and saving for other programs needs them.
#[derive(Debug)]
pub struct Names {}

/// A preset of Orca or Bambu Studio.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub kind: Kind,
    /// The current name; it may have been found by an earlier one.
    pub name: String,
    /// The preset of the official library that it became.
    pub id: PresetId,
    /// Where it is that one. One of the tables is enough, and none at all is everywhere.
    pub facts: Vec<Conditions>,
    /// `setting_id`, for presets that the cloud of Bambu Lab knows.
    pub setting_id: Option<String>,
}

impl Names {
    /// The names for the official library that the program was built with.
    pub fn get() -> &'static Self {
        todo!("read the table")
    }

    /// Finds a preset by its name now, or one that it had before.
    pub fn find(&self, _kind: Kind, _name: &str) -> Option<&Known> {
        todo!("read the table")
    }

    /// The preset of ours that comes closest to one that Orca only uses for others to inherit from.
    pub fn base(&self, _kind: Kind, _name: &str) -> Option<&PresetId> {
        todo!("read the table")
    }

    /// The printer for a `printer_model`.
    pub fn model(&self, _name: &str) -> Option<&PresetId> {
        todo!("read the table")
    }

    /// What a preset is called for a printer. Those of other libraries go by the nearest official one that they extend, which
    /// `is_exact` tells apart. `None` if there is none.
    pub fn name_of(
        &self,
        _libraries: &Libraries,
        _kind: Kind,
        _key: &PresetKey,
        _facts: &Facts,
    ) -> Option<Named<'_>> {
        todo!("search the table by facts")
    }
}

/// See [`Names::name_of`].
#[derive(Clone, Copy, Debug)]
pub struct Named<'a> {
    pub preset: &'a Known,
    /// Whether it is this very preset, and not one that it extends.
    pub is_exact: bool,
}
