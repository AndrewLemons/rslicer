//! Developer automation: `cargo xtask <command>`.

use std::path::{Path, PathBuf};
use std::{env, fs};

use anyhow::{Context, bail};
use rslicer_orca::{Assets, Library};

mod bundle;
mod library;
mod licenses;
mod settings;

const USAGE: &str = "\
usage: cargo xtask <command>

  pack-profiles [<profiles>]   rebuild crates/orca/data from a tree of vendor profiles,
                               by default the one of the reference in .reference/
  unpack-profiles <directory>  write the vendor profiles as files, to edit them
  convert-orca [<folder>]      write the preset library, by default library/, anew from the embedded vendor profiles,
                               and prove that it says the same; this undoes all changes made there by hand
  settings                     write docs/SETTINGS.md and library/schema/preset.schema.json from the option table
  bundle [<folder>]            build rslicer.app for macOS, by default in target/bundle/
  icons                        draw assets/icon.png and assets/icon.ico from assets/icon.svg
  licenses                     check that all dependencies go with our license and contain no C or C++
  notice <target> <file>       write what is to be said about the work of others in the programs";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["pack-profiles"] => pack_profiles(&root().join(".reference/orca-v2.5.4/resources/profiles")),
        ["pack-profiles", profiles] => pack_profiles(Path::new(profiles)),
        ["unpack-profiles", directory] => {
            Ok(rslicer_orca::unpack(Library::embedded(), Assets::embedded(), Path::new(directory))?)
        }
        ["convert-orca"] => library::convert(&root().join("library")),
        ["convert-orca", folder] => library::convert(Path::new(folder)),
        ["settings"] => settings::write(),
        ["bundle"] => bundle::bundle(&bundle::usual_folder()),
        ["bundle", folder] => bundle::bundle(Path::new(folder)),
        ["icons"] => bundle::icons(),
        ["licenses"] => licenses::check(),
        ["notice", target, file] => Ok(fs::write(file, licenses::notice(target)?)?),
        _ => bail!("{USAGE}"),
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Turns vendor profiles, and the purge volumes beside them, into the files that `rslicer-orca` embeds. See docs/PROFILES.md.
fn pack_profiles(profiles: &Path) -> anyhow::Result<()> {
    let packed =
        rslicer_orca::pack(profiles).with_context(|| format!("cannot pack {}", profiles.display()))?;
    for warning in &packed.warnings {
        eprintln!("warning: {warning}");
    }
    let data = root().join("crates/orca/data");
    fs::create_dir_all(&data)?;
    for (name, content) in [("profiles.pack", &packed.presets), ("assets.pack", &packed.assets)] {
        let path = data.join(name);
        fs::write(&path, content).with_context(|| format!("cannot write {}", path.display()))?;
        println!("{name}: {} KB", content.len() / 1024);
    }
    let flush = data.join("flush");
    fs::create_dir_all(&flush)?;
    for name in ["flush_data_standard.txt", "flush_data_dual_standard.txt", "flush_data_dual_highflow.txt"] {
        let source = profiles.join("../flush").join(name);
        fs::copy(&source, flush.join(name)).with_context(|| format!("cannot copy {}", source.display()))?;
    }
    println!("{} warnings", packed.warnings.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use rslicer_orca::{Kind, pack, unpack};

    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Two vendors: `Maker` with one printer, and the filament library it uses.
    fn profiles(root: &Path) {
        write(
            root,
            "Maker.json",
            r#"{"name": "The Maker", "version": "1.2", "machine_model_list": [
                {"name": "One", "sub_path": "machine/One.json"}],
              "machine_list": [
                {"name": "base", "sub_path": "machine/base.json"},
                {"name": "start gcode", "sub_path": "machine/start.json"},
                {"name": "One 0.4", "sub_path": "machine/One 0.4.json"}],
              "filament_list": [
                {"name": "PLA @One", "sub_path": "filament/PLA.json"},
                {"name": "Lost", "sub_path": "filament/Lost.json"}],
              "process_list": []}"#,
        );
        write(
            root,
            "Maker/machine/One.json",
            r#"{"name": "One", "nozzle_diameter": "0.4;0.6", "bed_model": "bed.stl", "extra": "7",
                "default_materials": "PLA @One;Nothing"}"#,
        );
        write(root, "Maker/bed.stl", "solid bed");
        write(
            root,
            "Maker/machine/base.json",
            "\u{feff}{\"name\": \"base\", \"instantiation\": \"false\", \"retraction_length\": [\"3\"], \
             \"printer_notes\": \"base\"}",
        );
        write(
            root,
            "Maker/machine/start.json",
            r#"{"machine_start_gcode": "G28\\nG1", "printer_notes": "s"}"#,
        );
        write(
            root,
            "Maker/machine/One 0.4.json",
            r#"{"name": "One 0.4", "instantiation": "true", "inherits": "base", "include": ["start gcode"],
                "printer_model": "One", "printer_variant": "0.4", "renamed_from": "Uno", "no_such_option": "1"}"#,
        );
        write(
            root,
            "Maker/filament/PLA.json",
            r#"{"name": "PLA @One", "instantiation": "true", "inherits": "Generic", "filament_id": "",
                "compatible_printers": ["Uno"]}"#,
        );
        write(root, "Maker/filament/Lost.json", r#"{"name": "Lost", "inherits": "gone"}"#);
        write(
            root,
            "OrcaFilamentLibrary.json",
            r#"{"name": "Library", "machine_model_list": [], "filament_list": [
                {"name": "Generic", "sub_path": "filament/Generic.json"}]}"#,
        );
        write(
            root,
            "OrcaFilamentLibrary/filament/Generic.json",
            r#"{"name": "Generic", "instantiation": "false", "filament_type": ["PLA"], "filament_id": "F1"}"#,
        );
    }

    #[test]
    fn profiles_survive_packing() {
        let temp = tempfile::tempdir().unwrap();
        let (source, copy) = (temp.path().join("source"), temp.path().join("copy"));
        profiles(&source);
        let packed = pack(&source).unwrap();
        for expected in ["Lost: no parent gone", "no default material Nothing", "no_such_option"] {
            assert!(packed.warnings.iter().any(|w| w.contains(expected)), "{:?}", packed.warnings);
        }
        assert_eq!(packed.warnings.len(), 3, "{:?}", packed.warnings);

        let library = Library::open(packed.presets.clone()).unwrap();
        let vendor = library.find_vendor("Maker").unwrap();
        assert_eq!((vendor.name(), vendor.version()), ("The Maker", "1.2"));
        let model = vendor.models().next().unwrap();
        assert_eq!(model.variants().collect::<Vec<_>>(), ["0.4", "0.6"]);
        assert_eq!(model.field("extra"), Some("7"));
        assert_eq!(model.default_materials().map(|p| p.name()).collect::<Vec<_>>(), ["PLA @One"]);

        let printer = library.find(Kind::Printer, "Uno").unwrap();
        assert_eq!(printer.name(), "One 0.4");
        assert_eq!(printer.model().unwrap().name(), "One");
        let config = printer.resolve().unwrap();
        let text = |key: &str| config.text(rslicer_config::OptionId::from_key(key).unwrap()).unwrap();
        assert_eq!(text("retraction_length"), "3");
        assert_eq!(text("machine_start_gcode"), "G28\\nG1");
        // What is included comes on top of the parent.
        assert_eq!(text("printer_notes"), "s");
        let filament = library.get(Kind::Filament, "PLA @One").unwrap();
        assert_eq!((filament.material(), filament.filament_id()), ("PLA", "F1"));
        assert!(library.get(Kind::Filament, "Generic").is_none());

        let assets = Assets::open(packed.assets.clone().leak()).unwrap();
        assert_eq!(&*assets.get(model.bed_model().unwrap()).unwrap().1, b"solid bed");
        unpack(&library, assets, &copy).unwrap();
        let again = pack(&copy).unwrap();
        assert!(again.warnings.is_empty(), "{:?}", again.warnings);
        assert!(again.presets == packed.presets && again.assets == packed.assets);
    }
}
