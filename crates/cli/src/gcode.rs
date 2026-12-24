//! `rslicer gcode`: what is in G-code files.

use std::io;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use rslicer_formats::Format;
use rslicer_formats::threemf::Package;
use rslicer_gcode::emit::duration;
use rslicer_gcode::{Counter, EstimateConfig, Estimator, Feature, GcodeFile};

use crate::{hinted, print_json, visible};

#[derive(clap::Subcommand)]
pub enum Command {
    /// Show time, filament and features of G-code from any slicer.
    Info {
        /// G-code, or a `.gcode.3mf` that contains some.
        file: PathBuf,
        /// Only this plate of a `.gcode.3mf`, counted from 1.
        #[arg(long, value_name = "NUMBER")]
        plate: Option<usize>,
    },
}

pub fn run(command: Command, as_json: bool) -> Result<()> {
    let Command::Info { file, plate } = command;
    let place = || file.display().to_string();
    if Format::of(&file) != Some(Format::ThreeMf) {
        if plate.is_some() {
            bail!("{}: only .gcode.3mf files have plates", place());
        }
        if let Some(format) = Format::of(&file) {
            let error = anyhow!("{}: {format} files have no G-code in them", place());
            return Err(hinted(error, "`rslicer info` shows what is in models"));
        }
        let gcode = GcodeFile::open(&file).with_context(place)?;
        return show(&place(), &gcode, as_json);
    }
    let package = Package::open(&file).with_context(place)?;
    let plates = package.gcode_plates();
    if plates.is_empty() {
        let error = anyhow!("{}: there is no G-code in the project", place());
        return Err(hinted(
            error,
            "`rslicer slice` makes some, and `rslicer info` shows what is in the project",
        ));
    }
    let listed = || plates.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
    let wanted = match plate {
        Some(plate) if plates.contains(&plate) => vec![plate],
        Some(plate) => {
            let error = anyhow!("{}: there is no G-code for plate {plate}", place());
            return Err(hinted(error, format!("there is some for {}", listed())));
        }
        None if as_json && plates.len() > 1 => {
            let error = anyhow!("{}: there is G-code for several plates", place());
            return Err(hinted(error, format!("add --plate with one of {}", listed())));
        }
        None => plates.clone(),
    };
    for plate in wanted {
        let title = if plates.len() > 1 { format!("{}, plate {plate}", place()) } else { place() };
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let gcode = GcodeFile::from_stream(|| package.gcode(plate).ok_or_else(missing));
        show(&title, &gcode.with_context(|| title.clone())?, as_json)?;
    }
    Ok(())
}

fn show(title: &str, gcode: &GcodeFile, as_json: bool) -> Result<()> {
    // Any text can be read as G-code that does nothing.
    if !gcode.layers.iter().flat_map(|layer| &layer.ops).any(|op| op.is_move()) {
        bail!("{title}: there are no moves in the file, so it is hardly G-code for a print");
    }
    let config = gcode.probe.print_config();
    let (times, estimate) = Estimator::run(EstimateConfig::new(&config, false), &gcode.layers);
    let mut counter = Counter::new(&config);
    for (layer, times) in gcode.layers.iter().zip(&times) {
        counter.add(layer, times);
    }
    let statistics = counter.finish();
    if as_json {
        let generator = format!("rslicer {}", env!("CARGO_PKG_VERSION"));
        return print_json(&statistics.json(&estimate, &gcode.objects, &generator));
    }
    println!("{}", visible(title));
    println!("  layers      {}", statistics.layers.len());
    println!("  time        {}", duration(estimate.normal.time));
    println!("  first layer {}", duration(estimate.normal.first_layer));
    let (weight, cost) = statistics.weight_and_cost();
    for (i, filament) in statistics.filaments.iter().enumerate().filter(|(_, f)| f.total() > 0.0) {
        let length = filament.length(filament.total()) / 1000.0;
        println!("  filament {:<2} {length:.2} m, {:.2} g", i + 1, filament.weight(filament.total()));
    }
    println!("  weight      {weight:.2} g");
    if cost > 0.0 {
        println!("  cost        {cost:.2}");
    }
    println!("  {:<22} {:>10} {:>9}", "feature", "time", "cm³");
    for feature in Feature::ALL {
        let usage = statistics.feature(feature);
        if usage.volume > 0.0 {
            println!("  {:<22} {:>10} {:>9.3}", feature.name(), duration(usage.time), usage.volume / 1000.0);
        }
    }
    println!("  {:<22} {:>10}", "travel", duration(statistics.travel_time));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    fn info(file: &std::path::Path, plate: Option<usize>, as_json: bool) -> Result<(), String> {
        run(Command::Info { file: file.into(), plate }, as_json).map_err(|error| format!("{error:#}"))
    }

    #[test]
    fn tells_what_a_file_is() {
        let folder = std::env::temp_dir().join(format!("rslicer-gcode-info-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let package = |name: &str, plates: &[(&str, &str)]| {
            let path = folder.join(name);
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            let model = "<model><resources/><build/></model>";
            for (name, text) in [("3D/3dmodel.model", model)].iter().chain(plates) {
                zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                zip.write_all(text.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
            path
        };
        let (moves, none) = ("G1 X10 E1\nG1 X20 E1\n", "M400\n");
        let two = [("Metadata/plate_1.gcode", moves), ("Metadata/plate_3.gcode", moves)];
        let one = package("one.gcode.3mf", &two[..1]);
        let two = package("two.gcode.3mf", &two);
        assert_eq!((info(&one, None, false), info(&one, None, true)), (Ok(()), Ok(())));
        assert_eq!((info(&two, None, false), info(&two, Some(3), true)), (Ok(()), Ok(())));
        assert!(info(&two, Some(2), false).unwrap_err().contains("no G-code for plate 2"));
        assert!(info(&two, None, true).unwrap_err().contains("several plates"));
        assert!(info(&package("p.3mf", &[]), None, false).unwrap_err().contains("no G-code in the project"));
        let empty = package("e.gcode.3mf", &[("Metadata/plate_1.gcode", none)]);
        assert!(info(&empty, None, false).unwrap_err().contains("no moves"));
        for (name, text, message) in [
            ("a.gcode", none, "no moves"),
            ("a.stl", "solid", "STL files have no G-code"),
            ("a.txt", "hello", "no moves"),
        ] {
            let path = folder.join(name);
            std::fs::write(&path, text).unwrap();
            assert!(info(&path, None, false).unwrap_err().contains(message), "{name}");
        }
        let reading = <crate::Cli as clap::Parser>::parse_from(["rslicer", "info", "x"]);
        let crate::Command::Info { reading, .. } = reading.command else { panic!("that is info") };
        for path in [&one, &folder.join("a.gcode")] {
            let Err(error) = crate::models::read(path, &reading) else { panic!("there are no models") };
            let hint = &error.downcast_ref::<crate::Hinted>().unwrap().hint;
            assert!(hint.contains("rslicer gcode info"), "{hint}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
