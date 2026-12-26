//! Makes the preset library from the vendor profiles of Orca. `docs/PROFILES.md` tells how.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, ensure};
use rslicer_orca::convert::{self, Written};
use rslicer_orca::profiles::{Assets, Library};
use rslicer_presets::Libraries;
use rslicer_presets::check::{Severity, check_library};

/// How many combinations of a printer, a process and filaments are compared as a whole, besides the usual ones.
const SAMPLES: usize = 2_000;

pub fn convert(folder: &Path) -> anyhow::Result<()> {
    let (library, corpus, mut report) = convert::convert(Library::embedded())?;
    let files = convert::files(&library, Assets::embedded())?;
    fs::create_dir_all(folder).with_context(|| format!("cannot make {}", folder.display()))?;
    let done = convert::store(&files, folder)?;
    println!("{report}");
    println!("files: {} changed, {} removed, {} as before", done.changed, done.removed, done.unchanged);
    let mut sizes: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for (name, content) in &files {
        let size = sizes.entry(name.split('/').next().unwrap_or(name)).or_default();
        *size = (size.0 + 1, size.1 + content.len());
    }
    for (name, (count, size)) in sizes {
        println!("  {name}: {count} files, {} KB", size.div_ceil(1024));
    }

    let findings = check_library(folder, &Libraries::new())?;
    for severity in [Severity::Error, Severity::Warning, Severity::Hint] {
        println!("{severity}s: {}", findings.iter().filter(|finding| finding.severity() == severity).count());
    }
    findings.iter().filter(|finding| finding.severity() > Severity::Hint).for_each(|one| println!("  {one}"));

    let new = Written::open(folder)?;
    let verdict = convert::check(&new, &corpus, &mut report)?;
    println!(
        "compared {} values in {} uses of presets on {} printers: {} differences",
        verdict.values,
        verdict.uses,
        verdict.printers,
        verdict.differences.len()
    );
    verdict.differences.iter().take(40).for_each(|difference| println!("  {difference}"));
    let proof = convert::prove(&new, &corpus, &verdict, &report, SAMPLES)?;
    println!(
        "compared {} values in {} configurations: {} options differ",
        proof.values,
        proof.configurations,
        proof.differences.len()
    );
    println!("  on purpose: {:?}, {} with filaments on other tools", proof.decisions, proof.mapped);
    println!("  left to the user's own printers: {:?}", proof.connections);
    for (option, (count, example)) in &proof.differences {
        println!("  {option} in {count}, such as {example}");
    }
    let is_same = verdict.differences.is_empty() && proof.differences.is_empty();
    ensure!(is_same, "the library does not say the same as Orca's presets");
    ensure!(findings.iter().all(|one| one.severity() < Severity::Error), "the library has errors");
    Ok(())
}
