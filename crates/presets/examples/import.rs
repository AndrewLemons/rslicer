//! Tries an import of an installed OrcaSlicer or Bambu Studio, into a folder that is thrown away:
//! `cargo run -p rslicer-presets --example import -- ~/Library/Application\ Support/OrcaSlicer`

use std::path::PathBuf;

use rslicer_presets::{Catalog, Kind, Library, OrcaSettings};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source: PathBuf = std::env::args_os().nth(1).ok_or("which data folder?")?.into();
    let target = tempfile::tempdir()?;
    let (mut catalog, _) = Catalog::open(Library::embedded(), target.path());
    let imported = catalog.import_installation(&source)?;
    for kind in Kind::ALL {
        println!("{}: {}", kind, imported.presets.iter().filter(|preset| preset.kind == kind).count());
    }
    for warning in &imported.warnings {
        println!("{}: {}", warning.file.display(), warning.issue);
    }
    let settings = OrcaSettings::read(&source)?;
    let missing = |last: &&_| !matches!(catalog.restore(last), Ok(Some(_)));
    let lost = settings.last_used.iter().filter(missing).map(|last| &last.printer);
    println!("printers used: {}, not found: {:?}", settings.last_used.len(), lost.collect::<Vec<_>>());

    let start = std::time::Instant::now();
    let (again, warnings) = Catalog::open(Library::embedded(), target.path());
    let count: usize = Kind::ALL.iter().map(|kind| again.own(*kind).count()).sum();
    println!("read back: {count} in {:.1?}, {} warnings", start.elapsed(), warnings.len());
    Ok(())
}
