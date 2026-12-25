//! Converts the embedded presets, checks the result and prints what came of it.

use rslicer_orca::Library;
use rslicer_orca::convert::{check, convert};

fn main() {
    let start = std::time::Instant::now();
    let (library, corpus, mut report) = convert(Library::embedded()).expect("the embedded library is sound");
    eprintln!("converted in {:.1?}", start.elapsed());
    let verdict = check(&library, &corpus, &mut report).expect("the embedded library is sound");
    eprintln!("checked in {:.1?}", start.elapsed());
    println!("{report}");
    println!("{} printers, {} uses, {} values", verdict.printers, verdict.uses, verdict.values);
    println!("{} differences", verdict.differences.len());
    verdict.differences.iter().take(40).for_each(|line| println!("  {line}"));
}
