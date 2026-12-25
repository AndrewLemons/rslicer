//! One-time conversion of Orca's presets into the library of `docs/PRESETS.md`.
//!
//! [`convert`] reads the embedded pack and returns the new presets as data ([`NewLibrary`]), ready to be written to
//! files, with a [`Report`] of what was changed on purpose. [`check`] proves the rest: it resolves every new preset for
//! every printer by the rules of the format and compares the outcome with what Orca's slicer reads.
//!
//! The steps, each in its module:
//!
//! 1. `corpus`: the value of each setting for one tool and nozzle, instead of lists by position;
//! 2. `group`: which presets are the same model, product or quality;
//! 3. `bases`: what presets have in common, as parents for them;
//! 4. `factor`: few conditions for how one setting differs between printers and nozzles;
//! 5. `tables`: few tables for all settings of a preset together;
//! 6. `arrange`: the same, but printer by printer, where that is easier to follow.

mod arrange;
mod bases;
mod build;
mod check;
mod corpus;
mod factor;
mod group;
mod model;
mod names;
mod report;
mod resolve;
mod stats;
mod tables;
mod values;

pub use build::convert;
pub use check::{Verdict, check};
pub use corpus::Corpus;
pub use model::*;
pub use report::{Deviation, Report};
pub use resolve::{Context, Resolver, holds, is_offered};

#[cfg(test)]
mod tests {
    use rslicer_config::{Value, keys};

    use super::*;
    use crate::Library;
    use crate::kind::Kind;

    /// The proof that nothing was lost: every preset of Orca, on every printer that it is offered for.
    #[test]
    fn new_library_says_the_same_as_orca() {
        let (mut library, corpus, mut report) = convert(Library::embedded()).unwrap();
        let verdict = check(&library, &corpus, &mut report).unwrap();
        println!("{report}\n{} printers, {} uses, {} values", verdict.printers, verdict.uses, verdict.values);
        for difference in verdict.differences.iter().take(50) {
            println!("  {difference}");
        }
        assert_eq!(verdict.differences.len(), 0);
        assert_eq!(verdict.printers, corpus.machines.len());
        assert!(verdict.uses > 400_000 && verdict.values > 4_000_000, "{} {}", verdict.uses, verdict.values);

        // Whatever is different on purpose is counted, so that a change of the rules shows.
        let found: Vec<_> =
            Deviation::ALL.into_iter().map(|deviation| (deviation, report.count(deviation))).collect();
        let expected = [
            (Deviation::WrongModel, 1),
            (Deviation::FlowOfModel, 14),
            (Deviation::SplitPrinter, 15),
            (Deviation::MissingTool, 2),
            (Deviation::IdCollision, 0),
            (Deviation::ProcessForAll, 2),
            (Deviation::NeverOffered, 11),
            (Deviation::Spelling, 4),
            (Deviation::HiddenByNarrower, 10),
            (Deviation::SplitFamily, 15),
            (Deviation::Duplicate, 19),
            (Deviation::DanglingDefault, 78),
            (Deviation::UnsuitableDefault, 125),
            (Deviation::UnsuitableStarter, 29),
            (Deviation::NoDefault, 0),
            (Deviation::PlateOfModel, 53),
            (Deviation::UnreachableSlot, 2),
            (Deviation::Misprint, 36),
            (Deviation::NozzleMaterial, 22),
            (Deviation::Ambiguous, 0),
            (Deviation::Unset, 0),
        ];
        assert_eq!(found, expected);

        // The proof notices a wrong value, a missing condition and a preset offered elsewhere.
        let fails = |library: &NewLibrary| {
            let verdict = check(library, &corpus, &mut Report::clone(&report)).unwrap();
            !verdict.differences.is_empty()
        };
        let position = |kind: Kind, id: &str| {
            library.presets.iter().position(|preset| preset.kind == kind && preset.id.0 == id).unwrap()
        };
        let (filament, process) =
            (position(Kind::Filament, "bambu/pla-basic"), position(Kind::Process, "bambu/standard-0.20"));
        let printer = position(Kind::Printer, "bambu/p1s");
        let good = library.clone();
        library.presets[filament].settings.insert(keys::FILAMENT_COST.id, Value::Floats([Some(1.0)].into()));
        assert!(fails(&library));
        library = good.clone();
        library.presets[printer].when.remove(0);
        assert!(fails(&library));
        library = good.clone();
        library.presets[process].offered.pop();
        assert!(fails(&library));
    }
}
