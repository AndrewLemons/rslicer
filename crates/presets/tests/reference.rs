//! Compares full configs with those the reference put into its G-code. Needs `.reference/`; run with
//! `cargo nextest run -p rslicer-presets --run-ignored all reference`.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use rslicer_config::variants::{expand_to_extruders, select_filament_variants};
use rslicer_config::{DynamicConfig, Loader, Lookup, OptionId, Value, files, keys, text};
use rslicer_presets::{Library, Selection, load_file};

fn cases() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.reference/cases");
    let entries =
        std::fs::read_dir(root).expect("the reference's results").map(|entry| entry.unwrap().path());
    let mut cases: Vec<_> = entries.filter(|path| path.join("reference/plate_1.gcode").is_file()).collect();
    cases.sort();
    cases
}

/// The selection that the arguments of a run describe.
fn select(args: &[String]) -> Selection {
    let library = Library::embedded();
    let after = |name: &str| {
        let at = args.iter().position(|arg| arg == name).unwrap_or_else(|| panic!("no {name}"));
        args[at + 1].split(';').map(|path| {
            let loaded = load_file(Path::new(path), library).unwrap();
            loaded.preset
        })
    };
    let mut settings = after("--load-settings");
    let (machine, process) = (settings.next().unwrap(), settings.next().unwrap());
    let filaments: Vec<_> = after("--load-filaments").collect();
    let mut run = Loader::new();
    for (key, value) in args.iter().filter_map(|arg| arg.strip_prefix("--")?.split_once('=')) {
        run.add(&key.replace('-', "_"), value);
    }
    let (run, report) = run.finish();
    assert!(report.is_clean(), "{report:?}");
    Selection::for_run(machine, process, filaments, run)
}

/// Why the G-code of the reference has another value than the settings it was given.
fn explanation(case: &str, id: OptionId, value: &Value) -> Option<&'static str> {
    let slicing = "decided while slicing";
    let empty = match value {
        Value::Strs(list) => list.iter().all(|text| text.is_empty()),
        Value::Str(text) => text.is_empty(),
        _ => false,
    };
    Some(match id.key() {
        "enable_prime_tower" | "independent_support_layer_height" => slicing,
        "wipe_tower_x" | "wipe_tower_y" => "moved to fit on the plate",
        "filament_map" | "filament_map_2" | "filament_nozzle_map" | "has_scarf_joint_seam" => slicing,
        "extruder_colour" => "replaced by the colours of the filaments when written",
        "flush_volumes_vector" => "left at its default for eight filaments; nothing reads it",
        "compatible_machine_expression_group"
        | "compatible_process_expression_group"
        | "inherits_group"
        | "different_settings_to_system"
        | "extruder_bed_exclude_volumes"
            if empty =>
        {
            "a list of empty strings instead of none"
        }
        "compatible_machine_expression_group" | "compatible_printers_condition" => {
            "the reference's command line leaves the condition of the process where it was"
        }
        "different_settings_to_system" if case == "adaptive-layers" => "the 3MF brings a setting",
        "flush_volumes_matrix" if case == "dual-nozzle" => {
            "the reference's command line takes the volume of the first nozzle for all; its interface does not"
        }
        _ => return None,
    })
}

/// The slicer writes the volumes that it purges, not those before the factors of the nozzles.
fn scale_flush_volumes(config: &mut DynamicConfig) {
    let matrix = config.get_or_default(keys::FLUSH_VOLUMES_MATRIX);
    let factors = config.get_or_default(keys::FLUSH_MULTIPLIER);
    let per_nozzle = matrix.len() / config.get_or_default(keys::NOZZLE_DIAMETER).len();
    let scaled = matrix.iter().enumerate().map(|(i, v)| (v * factors.at(i / per_nozzle)).round());
    config.set(keys::FLUSH_VOLUMES_MATRIX, scaled.collect());
}

#[test]
#[ignore = "needs .reference/"]
fn full_configs_match_the_reference() {
    // Differences by key, with the cases they are in.
    let mut different = BTreeMap::<String, Vec<String>>::new();
    let cases = cases();
    assert!(!cases.is_empty());
    for case in &cases {
        let name = case.file_name().unwrap().to_string_lossy().into_owned();
        let run = std::fs::read_to_string(case.join("reference/run.json")).unwrap();
        let run: serde_json::Value = serde_json::from_str(&run).unwrap();
        let args: Vec<String> = serde_json::from_value(run["args"].clone()).unwrap();
        let mut ours = select(&args).full_config();
        // The slicer writes the values of the mounted nozzles.
        expand_to_extruders(&mut ours);
        select_filament_variants(&mut ours, &[]);
        scale_flush_volumes(&mut ours);
        let gcode = BufReader::new(File::open(case.join("reference/plate_1.gcode")).unwrap());
        let (mut theirs, _) = files::from_gcode(gcode).unwrap();
        // Reading takes the factors out again.
        scale_flush_volumes(&mut theirs);
        for (id, value) in theirs.iter() {
            // Lists apply their first value to missing slots.
            let slots = value.list_len().max(ours.value(id).and_then(Value::list_len)).unwrap_or(0);
            let same = |own: &Value| own.select(0..slots).is_close(&value.select(0..slots));
            if !ours.value(id).is_some_and(same) && explanation(&name, id, value).is_none() {
                let short = |text: String| text.chars().take(120).collect::<String>();
                let own = ours.text(id).map_or("(none)".into(), short);
                let entry = format!("{id}: ours {own} theirs {}", short(text::format_value(value)));
                different.entry(entry).or_default().push(name.clone());
            }
        }
    }
    for (entry, names) in &different {
        println!("{:>3} {entry} [{}..]", names.len(), names[0]);
    }
    assert!(different.is_empty(), "{} differences in {} cases", different.len(), cases.len());
}
