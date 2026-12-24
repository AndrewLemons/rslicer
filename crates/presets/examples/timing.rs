//! Measures how long it takes to open the library and to resolve presets, and how much memory that needs.

use std::hint::black_box;
use std::time::Instant;

use rslicer_presets::{Catalog, Kind, Library, Preset};

/// Memory the process occupies, in KB.
fn resident() -> u64 {
    let pid = std::process::id().to_string();
    let output = std::process::Command::new("ps").args(["-o", "rss=", "-p", &pid]).output();
    output.ok().and_then(|o| String::from_utf8(o.stdout).ok()?.trim().parse().ok()).unwrap_or(0)
}

fn main() {
    let mut last = Instant::now();
    let mut report = |what: &str| {
        println!("{what:<40} {:>9.3} ms  {:>7} KB resident", last.elapsed().as_secs_f64() * 1e3, resident());
        last = Instant::now();
    };
    report("start");
    let library = Library::embedded();
    report("open");
    let first = library.get(Kind::Printer, "Bambu Lab X1 Carbon 0.4 nozzle").expect("a known printer");
    black_box(first.resolve().expect("an intact library"));
    report("first preset of the largest vendor");
    black_box(first.resolve().expect("an intact library"));
    report("again");
    let catalog = Catalog::new(library);
    let printer = Preset::from_system(first).expect("an intact library").into();
    let fit = catalog.fit(&printer);
    let count = fit.filaments(None).len() + fit.processes().len();
    report(&format!("list the {count} presets for a printer"));
    let selection = catalog.start(printer).expect("an intact library");
    report("start a project");
    black_box(selection.full_config());
    report("full config");
    for kind in Kind::ALL {
        let presets: Vec<_> = library.presets(kind).collect();
        for preset in &presets {
            black_box(preset.resolve().expect("an intact library"));
        }
        report(&format!("all {} {kind} presets", presets.len()));
    }
}
