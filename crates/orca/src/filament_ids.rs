//! The ids by which printers of Bambu Lab know filaments. The presets have ids of their own, such as `OFoiVqVM`, while
//! the printer and its spools say `GFA00`.
// Orca: PresetBundle.cpp::PresetBundle::load_bambu_filament_ids

use rslicer_config::{DynamicConfig, Lookup, keys};

use crate::{Kind, Library};

/// The id of the printer, that of the presets, and the name, sorted by the first.
const IDS: &str = include_str!("../data/bambu_filament_ids.tsv");

fn pairs() -> impl Iterator<Item = (&'static str, &'static str)> {
    IDS.lines().filter_map(|line| {
        let mut fields = line.split('\t');
        Some((fields.next()?, fields.next()?))
    })
}

/// What a printer of Bambu Lab calls the filament with this id in the presets. Ids that it does not know stay the same.
pub fn bambu_filament_id(preset: &str) -> &str {
    pairs().find(|(_, own)| *own == preset).map_or(preset, |(bambu, _)| bambu)
}

/// The id in the presets for one that a printer of Bambu Lab reports, for example of a spool.
pub fn preset_filament_id(bambu: &str) -> &str {
    pairs().find(|(id, _)| *id == bambu).map_or(bambu, |(_, own)| own)
}

/// The id by which the printer knows a filament of a project: for packages, and to find the spool that has it. Empty if
/// the filament is not known.
pub fn printer_filament_id(config: &DynamicConfig, slot: usize) -> String {
    let entry = |list: Option<rslicer_config::List<_>>, i: usize| list.and_then(|l| l.get(i).cloned());
    let own = entry(config.get(keys::FILAMENT_IDS), slot).unwrap_or_default();
    let id = if own.is_empty() {
        // Presets given as files, and changed ones, do not say it themselves.
        let names = [
            entry(config.get(keys::FILAMENT_SETTINGS_ID), slot),
            entry(config.get(keys::INHERITS_GROUP), slot + 1),
        ];
        let library = Library::embedded();
        let presets = names.iter().flatten().filter_map(|name| library.find(Kind::Filament, name));
        presets.map(|preset| preset.filament_id()).find(|id| !id.is_empty()).unwrap_or_default()
    } else {
        &own
    };
    let is_bambu = config.get(keys::PRINTER_MODEL).is_some_and(|model| model.starts_with("Bambu Lab"));
    if is_bambu { bambu_filament_id(id) } else { id }.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filaments_have_the_ids_of_the_printer() {
        assert_eq!(bambu_filament_id("OFoiVqVM"), "GFA00");
        assert_eq!(preset_filament_id("GFA00"), "OFoiVqVM");
        assert_eq!((bambu_filament_id("P1234567"), preset_filament_id("")), ("P1234567", ""));
        for (bambu, own) in pairs() {
            assert_eq!((bambu_filament_id(own), preset_filament_id(bambu)), (bambu, own));
        }

        let mut config = DynamicConfig::new();
        config.set(keys::PRINTER_MODEL, "Bambu Lab P1S".into());
        let name = "Bambu PLA Basic @BBL P1S 0.4 nozzle";
        config.set(keys::FILAMENT_SETTINGS_ID, ["My PLA", name].map(Into::into).into_iter().collect());
        let parents = ["", "Generic PLA", ""].map(Into::into);
        config.set(keys::INHERITS_GROUP, parents.into_iter().collect());
        assert_eq!([0, 1, 2].map(|slot| printer_filament_id(&config, slot)), ["GFL99", "GFA00", ""]);
        config.set(keys::FILAMENT_IDS, ["OFFz4TpX", "GFB00"].map(Into::into).into_iter().collect());
        assert_eq!(printer_filament_id(&config, 1), "GFB00");
    }

    /// Fails when the reference knows other filaments.
    #[test]
    #[ignore = "needs .reference"]
    fn ids_are_those_of_the_reference() {
        let path = "../../.reference/orca-v2.5.4/resources/printers/bambu_filament_ids.json";
        let text = std::fs::read_to_string(path).unwrap();
        let root: serde_json::Value = serde_json::from_str(&text).unwrap();
        let filaments = root["filaments"].as_object().unwrap();
        assert_eq!(filaments.len(), pairs().count());
        for (own, filament) in filaments {
            assert_eq!(bambu_filament_id(own), filament["bambu_id"].as_str().unwrap());
        }
    }
}
