//! Looks through G-code, or the plates of a `.gcode.3mf`, for what would harm a printer: `inspect bambu/p1s lamp.gcode`.

use std::fs::File;
use std::io::BufReader;
use std::time::Instant;

use rslicer_engine::inspect::{LONGEST, Machine};
use rslicer_formats::threemf::{Package, write_anew};
use rslicer_presets::{Libraries, PresetId, PresetKey};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [printer, path] = args.as_slice() else { return Err("expected a printer preset and a file".into()) };
    let official = rslicer_library::official();
    let printer = PresetKey { library: official.id().clone(), id: PresetId::new(printer)? };
    let mut libraries = Libraries::new();
    libraries.insert(official);
    let start = Instant::now();
    let machine = Machine::of(&libraries, &printer.into())?;
    println!("printer: {:.1} ms", start.elapsed().as_secs_f64() * 1e3);
    let start = Instant::now();
    let mut left = LONGEST;
    let mut found = Vec::new();
    if path.ends_with(".3mf") {
        // As the app does it: only what is written anew counts.
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("plate.gcode.3mf");
        write_anew(path.as_ref(), &file, Default::default())?;
        println!("written anew: {:.2} s", start.elapsed().as_secs_f64());
        let package = Package::open_on_disk(&file)?;
        for plate in package.gcode_plates() {
            let source = package.gcode(plate).ok_or("the G-code cannot be read")?;
            found.extend(machine.inspect(BufReader::with_capacity(1 << 18, source), &mut left, || true)?);
        }
    } else {
        found = machine.inspect(BufReader::with_capacity(1 << 18, File::open(path)?), &mut left, || true)?;
    }
    println!("file: {:.2} s", start.elapsed().as_secs_f64());
    for found in found {
        println!("{found:?}");
    }
    Ok(())
}
