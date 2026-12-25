//! Looks through G-code, or the first plate of a `.gcode.3mf`, for what would harm a printer: `inspect "Bambu Lab P1S 0.4 nozzle" lamp.gcode`.

use std::fs::File;
use std::io::BufReader;
use std::time::Instant;

use rslicer_engine::inspect::Machine;
use rslicer_formats::threemf::Package;
use rslicer_presets::{Catalog, Kind, Library};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [printer, path] = args.as_slice() else { return Err("expected a printer preset and a file".into()) };
    let library = Library::embedded();
    let catalog = Catalog::new(library);
    let printer = catalog.find(Kind::Printer, printer).ok_or("there is no such printer")?.preset()?;
    let start = Instant::now();
    let machine = Machine::of(library, &printer.into(), &[])?;
    println!("printer: {:.1} ms", start.elapsed().as_secs_f64() * 1e3);
    let start = Instant::now();
    let found = if path.ends_with(".3mf") {
        let package = Package::open_on_disk(path.as_ref())?;
        let plate = *package.gcode_plates().first().ok_or("there is no G-code in it")?;
        let source = package.gcode(plate).ok_or("the G-code cannot be read")?;
        machine.inspect(BufReader::with_capacity(1 << 18, source), || true)
    } else {
        machine.inspect(BufReader::with_capacity(1 << 18, File::open(path)?), || true)
    };
    println!("file: {:.2} s", start.elapsed().as_secs_f64());
    for found in found? {
        println!("{found:?}");
    }
    Ok(())
}
