//! The ids by which printers of Bambu Lab know filaments and themselves. They are in the presets: `codes.bambu`.
//!
//! Only [`setting_id`] needs the names of Orca. Whoever wants nothing else can ask [`Libraries::summary`] directly.

use rslicer_presets::{Facts, Kind, Libraries, PresetKey, Section};

use crate::interop::Names;

const MAKER: &str = "bambu";

/// What the printer calls a filament or itself: `GFA00`, `C12`. `None` if it does not know it. Presets of the user have the
/// code of what they extend.
pub fn code(libraries: &Libraries, kind: Kind, key: &PresetKey) -> Option<String> {
    let mut codes = match libraries.summary(libraries.find(kind, key)?).ok()?.section {
        Section::Printer(section) => section.codes,
        Section::Filament(section) => section.codes,
        Section::Process => return None,
    };
    codes.remove(MAKER)
}

/// The presets with a code that can be chosen, by library and id. Several have the same: makers tune a filament for their
/// printers, and users have presets of their own. [`Libraries::is_offered`] tells which of them go with a printer.
pub fn with_code(libraries: &Libraries, kind: Kind, wanted: &str) -> Vec<PresetKey> {
    let all = libraries.all(kind).filter(|found| !found.entry().is_abstract).map(|found| found.key());
    all.filter(|key| code(libraries, kind, key).as_deref() == Some(wanted)).collect()
}

/// The id of a preset in the cloud of Bambu Lab for a printer, which printers want together with that of the filament. Presets
/// of users have none, and the printer does without.
// Orca: AMSMaterialsSetting.cpp::AMSMaterialsSetting::on_select_ok
pub fn setting_id(libraries: &Libraries, kind: Kind, key: &PresetKey, facts: &Facts) -> Option<String> {
    let named = Names::get().name_of(libraries, kind, key, facts).filter(|named| named.is_exact)?;
    named.preset.setting_id.as_deref().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interop::official;

    #[test]
    fn printers_know_the_presets() {
        let mut libraries = Libraries::new();
        libraries.insert(rslicer_library::official());
        let key = |id: &str| official(&id.parse().unwrap());
        assert_eq!(code(&libraries, Kind::Printer, &key("bambu/p1s")).as_deref(), Some("C12"));
        assert_eq!(code(&libraries, Kind::Filament, &key("bambu/pla-basic")).as_deref(), Some("GFA00"));
        assert_eq!(with_code(&libraries, Kind::Printer, "C12"), [key("bambu/p1s")]);
        assert!(with_code(&libraries, Kind::Filament, "GFA00").contains(&key("bambu/pla-basic")));
        assert_eq!(with_code(&libraries, Kind::Filament, "nobody"), []);

        let facts = libraries.facts(&key("bambu/p1s"), Some(1)).unwrap();
        let id = setting_id(&libraries, Kind::Filament, &key("bambu/pla-basic"), &facts).unwrap();
        assert!(id.starts_with("GFSA00"), "{id}");
        assert_eq!(setting_id(&libraries, Kind::Filament, &key("generic/pla"), &facts), None);
    }

    /// The table of Orca, as it was before the ids were in the presets.
    #[test]
    fn all_filaments_of_the_maker_are_there() {
        let mut libraries = Libraries::new();
        libraries.insert(rslicer_library::official());
        let ids =
            include_str!("../data/bambu_filament_ids.tsv").lines().filter_map(|line| line.split('\t').next());
        let missing: Vec<&str> =
            ids.filter(|id| with_code(&libraries, Kind::Filament, id).is_empty()).collect();
        assert_eq!(missing, [""; 0]);
    }
}
