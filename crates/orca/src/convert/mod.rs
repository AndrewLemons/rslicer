//! One-time conversion of Orca's presets into the library of `docs/PRESETS.md`.
//!
//! [`convert`] reads the embedded pack and returns the new presets as data ([`NewLibrary`]) with a [`Report`] of what was
//! changed on purpose. [`files`] and [`store`] make a folder of them. [`check`] proves the rest: it reads the folder,
//! resolves every new preset for every printer and compares the outcome with what Orca's slicer reads.
//!
//! The steps, each in its module:
//!
//! 1. `corpus`: the value of each setting for one tool and nozzle, instead of lists by position;
//! 2. `group`: which presets are the same model, product or quality;
//! 3. `bases`: what presets have in common, as parents for them;
//! 4. `factor`: few conditions for how one setting differs between printers and nozzles;
//! 5. `tables`: few tables for all settings of a preset together;
//! 6. `arrange`: the same, but printer by printer, where that is easier to follow.
//!
//! [`prove`] goes one step further and compares whole configurations, as the slicer gets them.

mod arrange;
mod bases;
mod build;
mod check;
mod corpus;
mod factor;
mod group;
mod interop;
mod model;
mod names;
mod proof;
mod report;
mod stats;
mod tables;
mod values;
mod write;

pub use build::convert;
pub use check::{CheckError, Verdict, Written, check};
pub use corpus::Corpus;
pub use model::*;
pub use proof::{Proof, prove};
pub use report::{Deviation, Report};
pub use write::{Files, WriteError, files, store};

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rslicer_presets::check::{FindingKind, check_library};
    use rslicer_presets::{Kind, Libraries};

    use super::*;
    use crate::{Assets, Library};

    /// Warnings of the library check that are wrong.
    const NO_PRINTER: usize = 7;

    /// The proof that nothing was lost: every preset of Orca, on every printer that it is offered for.
    #[test]
    fn new_library_says_the_same_as_orca() {
        let (library, corpus, mut report) = convert(Library::embedded()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let files = files(&library, Assets::embedded()).unwrap();
        let written = store(&files, folder).unwrap();
        assert_eq!((written.changed, written.unchanged, written.removed), (files.len(), 0, 0));

        let new = Written::open(folder).unwrap();
        let verdict = check(&new, &corpus, &mut report).unwrap();
        println!("{report}\n{} printers, {} uses, {} values", verdict.printers, verdict.uses, verdict.values);
        for difference in verdict.differences.iter().take(50) {
            println!("  {difference}");
        }
        assert_eq!(verdict.differences.len(), 0);
        assert_eq!(verdict.printers, corpus.machines.len());
        assert!(verdict.uses > 400_000 && verdict.values > 4_000_000, "{} {}", verdict.uses, verdict.values);
        assert_eq!(new.names.presets, library.interop);
        assert_eq!((&new.names.bases, &new.names.models), (&library.bases, &library.models));
        assert_eq!(new.names.filament_ids, library.filament_ids);

        // Whatever is different on purpose is counted, so that a change of the rules shows.
        let found: Vec<_> =
            Deviation::ALL.into_iter().map(|deviation| (deviation, report.count(deviation))).collect();
        let expected = [
            (Deviation::WrongModel, 1),
            (Deviation::FlowOfModel, 22),
            (Deviation::SplitPrinter, 15),
            (Deviation::MissingTool, 2),
            (Deviation::IdCollision, 0),
            (Deviation::ProcessForAll, 2),
            (Deviation::NeverOffered, 11),
            (Deviation::Spelling, 4),
            (Deviation::HiddenByNarrower, 10),
            (Deviation::SplitFamily, 15),
            (Deviation::Duplicate, 19),
            (Deviation::DanglingDefault, 117),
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

        // The check does not know yet that some nozzles only fit certain tools, which `[when.printer]` says.
        let findings = check_library(folder, &Libraries::new()).unwrap();
        assert!(
            findings.iter().all(|finding| matches!(finding.kind, FindingKind::NoPrinter)),
            "{findings:#?}"
        );
        assert_eq!(findings.len(), NO_PRINTER);

        // What lists show is in the files, even where it is the default of the program.
        let libraries = &new.libraries;
        for found in Kind::ALL.into_iter().flat_map(|kind| libraries.all(kind)) {
            let shown = libraries.summary(found).unwrap().shown;
            let is_complete = match found.entry().kind() {
                _ if found.entry().is_abstract => true,
                Kind::Printer => shown.brand.is_some(),
                Kind::Filament => shown.brand.is_some() && shown.material.is_some(),
                Kind::Process => shown.layer_height.is_some(),
            };
            assert!(is_complete, "{}: {shown:?}", found.key());
        }

        let proof = prove(&new, &corpus, &verdict, &report, 2_000).unwrap();
        println!("{proof:#?}");
        assert!(proof.differences.is_empty());
        assert_eq!(proof.configurations, 1_199 + 2_000);

        // The proof notices a wrong value, a missing condition and a preset offered elsewhere.
        let fails = |file: &str, old: &str, new: &str| {
            let path = folder.join(file);
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains(old), "{file} has no {old}:\n{text}");
            std::fs::write(&path, text.replacen(old, new, 1)).unwrap();
            let changed = Written::open(folder).unwrap();
            let verdict = check(&changed, &corpus, &mut Report::clone(&report)).unwrap();
            assert!(!verdict.differences.is_empty(), "{file}: {old} -> {new} was not noticed");
        };
        fails("filaments/bambu/pla-basic.toml", "price = 15.99", "price = 16");
        assert_eq!(repaired(&files, folder), 1);
        fails("printers/bambu/p1s.toml", "[[when]]\nnozzle = 0.2", "[[when]]\nnozzle = 0.3");
        assert_eq!(repaired(&files, folder), 1);
        fails("processes/bambu/standard-0.20.toml", "[for]", "[for]\nnozzle_flow = \"high\"");
        // Files that nothing wrote do not stay.
        std::fs::write(folder.join("printers/old.toml"), "").unwrap();
        assert_eq!(repaired(&files, folder), 2);
    }

    fn repaired(files: &Files, folder: &Path) -> usize {
        let written = store(files, folder).unwrap();
        written.changed + written.removed
    }
}
