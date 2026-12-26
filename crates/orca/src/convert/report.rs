//! What the conversion changed on purpose, and what it did in numbers.

use std::collections::BTreeMap;
use std::fmt;

/// Everything in which the new library differs from Orca's presets by decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Deviation {
    /// A printer preset states the model of another one and belongs to the model of its name.
    WrongModel,
    /// A model or a preset that stood for high-flow nozzles without saying so to the slicer became a type of nozzle.
    FlowOfModel,
    /// Presets for the same model and nozzle became printers of their own.
    SplitPrinter,
    /// A printer preset for one nozzle has fewer tools than those for others, though the printer is the same.
    MissingTool,
    /// Two things had the same id, and one of them got a number.
    IdCollision,
    /// A process that names no printer, so that Orca offers it for all, is only offered for those in its name.
    ProcessForAll,
    /// A preset that Orca offers for no printer.
    NeverOffered,
    /// Presets whose names differ in spelling only became one.
    Spelling,
    /// Orca offers two presets of the same name; the one made for fewer printers is kept.
    HiddenByNarrower,
    /// Two presets of the same name for the same printers became two, with names that tell them apart.
    SplitFamily,
    /// Two presets of the same name for the same printers with the same settings became one.
    Duplicate,
    /// The default process of a printer does not exist; the closest one took its place.
    DanglingDefault,
    /// The default process or filament of a printer is not offered for it; the closest one took its place.
    UnsuitableDefault,
    /// A filament that Orca puts on the list of a new printer, though it is offered for none of its nozzles.
    UnsuitableStarter,
    /// A printer whose default could not be replaced.
    NoDefault,
    /// The build plate that Orca keeps in the model became a setting.
    PlateOfModel,
    /// Values of slots for nozzles that no printer has where the preset is offered.
    UnreachableSlot,
    /// A number that no printer can use, in place of the one that was meant.
    Misprint,
    /// Nozzles of some sizes are made of something else than the one that the printer comes with. `[installed]` has no
    /// word for that.
    NozzleMaterial,
    /// Facts cannot tell two presets apart.
    Ambiguous,
    /// A child takes back a value that its parent sets.
    Unset,
}

impl Deviation {
    pub const ALL: [Self; 21] = [
        Self::WrongModel,
        Self::FlowOfModel,
        Self::SplitPrinter,
        Self::MissingTool,
        Self::IdCollision,
        Self::ProcessForAll,
        Self::NeverOffered,
        Self::Spelling,
        Self::HiddenByNarrower,
        Self::SplitFamily,
        Self::Duplicate,
        Self::DanglingDefault,
        Self::UnsuitableDefault,
        Self::UnsuitableStarter,
        Self::NoDefault,
        Self::PlateOfModel,
        Self::UnreachableSlot,
        Self::Misprint,
        Self::NozzleMaterial,
        Self::Ambiguous,
        Self::Unset,
    ];
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    notes: BTreeMap<Deviation, Vec<String>>,
    pub lines: Vec<String>,
}

impl Report {
    pub fn note(&mut self, deviation: Deviation, what: impl Into<String>) {
        self.notes.entry(deviation).or_default().push(what.into());
    }

    pub fn count(&self, deviation: Deviation) -> usize {
        self.notes(deviation).len()
    }

    pub fn notes(&self, deviation: Deviation) -> &[String] {
        self.notes.get(&deviation).map_or(&[], Vec::as_slice)
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for line in &self.lines {
            writeln!(f, "{line}")?;
        }
        writeln!(f, "\ndeviations on purpose:")?;
        for (deviation, notes) in &self.notes {
            writeln!(f, "{:>5} {deviation:?}: {}", notes.len(), notes[..notes.len().min(3)].join("; "))?;
        }
        Ok(())
    }
}
