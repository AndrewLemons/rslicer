//! What this crate asks the option table.

use rslicer_config::enums::{BedType, ExtruderType, NozzleType, NozzleVolumeType};
use rslicer_config::{ConfigEnum, EnumValue, OptionId, keys};

use crate::names::Kind;

/// The words that conditions can use.
pub(crate) const EXTRUDERS: &[&str] = ExtruderType::INFO.canonical;
pub(crate) const NOZZLE_FLOWS: &[&str] = NozzleVolumeType::INFO.canonical;

pub(crate) const NOZZLE_MATERIALS: &[&str] = NozzleType::INFO.canonical;
pub(crate) const PLATES: &[&str] = BedType::INFO.canonical;

/// How printers can be reached, as `host_type` in `[printer]` names it. Others can be added; programs that do not know one
/// let the user choose.
///
/// The names of Orca's `host_type`, and of what it calls the agent of a printer where that tells more.
pub const HOST_TYPES: &[&str] = &[
    "prusalink",
    "prusaconnect",
    "octoprint",
    "moonraker",
    "duet",
    "flashair",
    "astrobox",
    "repetier",
    "mks",
    "esp3d",
    "crealityprint",
    "obico",
    "flashforge",
    "elegoolink",
    "3dprinteros",
    "ultimaker",
    "qidi",
    "snapmaker",
    "bambu",
];

/// Settings of a printer that say what is installed.
pub(crate) const DERIVED: [OptionId; 3] =
    [keys::NOZZLE_DIAMETER.id, keys::NOZZLE_VOLUME_TYPE.id, keys::NOZZLE_TYPE.id];

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Found {
    Option(OptionId),
    /// It is filled in from what is installed in the printer.
    Derived,
    /// Presets of other kinds have it, or none.
    Elsewhere(Vec<Kind>),
    Nothing,
}

pub(crate) fn find(kind: Kind, name: &str) -> Found {
    if kind == Kind::Printer && OptionId::from_name(name).is_some_and(|id| DERIVED.contains(&id)) {
        return Found::Derived;
    }
    if let Some(id) = OptionId::from_name_in(kind, name) {
        return Found::Option(id);
    }
    match OptionId::from_name(name) {
        Some(_) => {
            let has = |kind: &Kind| OptionId::from_name_in(*kind, name).is_some();
            Found::Elsewhere(Kind::ALL.into_iter().filter(has).collect())
        }
        None => Found::Nothing,
    }
}

/// Whether a name is that of an address or a password, which have no name for presets.
pub(crate) fn is_connection(name: &str) -> bool {
    OptionId::from_key(name).is_some_and(OptionId::is_connection)
}

/// The setting that someone who wrote `name` probably meant.
pub(crate) fn similar(kind: Kind, name: &str) -> Option<String> {
    let of_kind = || kind.settings().map(OptionId::name);
    if let Some(id) = OptionId::from_key(name).filter(|id| id.is_in(kind)) {
        return Some(id.name().into());
    }
    // Names are long; three typing mistakes in a short one make another word.
    let limit = (name.len() / 4).clamp(1, 3);
    let near = of_kind().map(|other| (strsim::osa_distance(name, other), other));
    let nearest = near.filter(|(distance, _)| *distance <= limit).min();
    // Or the right word in the wrong group.
    let last = name.rsplit('.').next().filter(|last| last.len() > 3);
    let mut same_word = of_kind().filter(|other| last.is_some() && other.rsplit('.').next() == last);
    let only = same_word.next().filter(|_| same_word.next().is_none());
    nearest.map(|(_, other)| other).or(only).map(Into::into)
}

pub(crate) fn word(value: EnumValue) -> &'static str {
    value.canonical()
}
