//! Shows what is in 3MF files, and copies them to check that nothing gets lost.
//!
//! ```sh
//! cargo run --release -p rslicer-formats --example project -- file.3mf... [--to copy.3mf]
//! ```

use std::path::PathBuf;
use std::time::Instant;

use rslicer_formats::threemf::{Export, Package, SlicedPlate};
use rslicer_model::Document;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let copy = files.iter().position(|arg| arg.as_os_str() == "--to").and_then(|i| files.drain(i..).nth(1));
    for file in &files {
        let start = Instant::now();
        let package = match Package::open(file) {
            Ok(package) => package,
            Err(error) => {
                println!("{}: {error}", file.display());
                continue;
            }
        };
        let project = match package.project(Default::default()) {
            Ok(project) => project,
            Err(error) => {
                println!("{}: {error}", file.display());
                continue;
            }
        };
        let document = &project.document;
        println!(
            "{}: {:?}, {} plates, {} objects, {} copies, {} triangles, {} settings, {} filaments, {} G-code, {:.0?}",
            file.display(),
            project.program,
            document.plates.len(),
            document.objects.len(),
            document.instances().count(),
            document.objects.iter().map(|o| o.triangles()).sum::<usize>(),
            document.profiles.project.len(),
            document.profiles.filaments.len(),
            project.sliced.len(),
            start.elapsed()
        );
        if !project.report.is_clean() {
            println!("  {:?}", project.report);
        }
        for object in &document.objects {
            let on = object.instances.iter().filter_map(|i| i.plate.map(|p| p.0)).collect::<Vec<_>>();
            println!("  {:?} on {on:?}, {} settings", object.name, object.settings.len());
            for part in &object.parts {
                let painted = part.paint.all().map(|p| p.triangles().len());
                let kind = part.kind;
                println!(
                    "    {:?} {kind:?}, {} triangles, painted {painted:?}",
                    part.name,
                    part.mesh.triangles().len()
                );
            }
        }
        let settings = Some(&document.profiles.project).filter(|settings| !settings.is_empty());
        let mut export = Export::new(document, settings);
        for info in &project.sliced {
            if let Some(gcode) = package.gcode(info.plate) {
                export.sliced.push(SlicedPlate { info: info.clone(), gcode: Box::new(gcode), layout: None });
            }
        }
        if let Some(copy) = &copy {
            let start = Instant::now();
            export.save(copy)?;
            println!("  wrote {} in {:.0?}", copy.display(), start.elapsed());
            let again = Package::open(copy)?.project(Default::default())?;
            let same_gcode = again.sliced == project.sliced;
            println!("  same document: {}, same G-code: {same_gcode}", again.document == *document);
            if again.document != *document {
                show_difference(document, &again.document);
            }
        }
    }
    Ok(())
}

/// Prints the first few lines that differ.
fn show_difference(a: &Document, b: &Document) {
    let (a, b) = (format!("{a:#?}"), format!("{b:#?}"));
    println!("  {} and {} lines", a.lines().count(), b.lines().count());
    for (a, b) in a.lines().zip(b.lines()).filter(|(a, b)| a != b).take(8) {
        println!("  - {}\n  + {}", a.trim(), b.trim());
    }
}
