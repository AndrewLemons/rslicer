//! What the presets of a project come to: its configuration, and everything that is asked about it again and again.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use rslicer_config::validate::validate;
use rslicer_config::{DynamicConfig, Lookup, OptionId, Per};
use rslicer_model::{BuildVolume, Document, Setup, Shared};
use rslicer_presets::{
    ChainError, ComposeError, Composition, FilamentOffer, Kind, Libraries, LibraryId, OwnLibrary, Part,
    PresetKey,
};

use super::catalogue::{self, Scope, Variant};

/// The settings of a preset without the changes, once somebody asked.
type Saved = OnceLock<DynamicConfig>;

pub struct Resolved {
    /// Those of the user and the one that came with the project.
    pub libraries: Libraries,
    /// `None` as long as nobody has chosen a printer.
    pub composition: Option<Composition>,
    /// Every setting, from all presets together.
    pub config: Shared<DynamicConfig>,
    pub volume: Arc<BuildVolume>,
    /// Why the value of a setting cannot be used.
    pub invalid: HashMap<OptionId, String>,
    /// Why the presets cannot be used as they are now. All else is as it was when they last could.
    pub failure: Option<String>,
    printer: Saved,
    process: Saved,
    filaments: Vec<Saved>,
}

impl Resolved {
    pub fn new(document: &Document, own: &Libraries) -> Self {
        Self::after(None, document, own)
    }

    /// `last` is what there was before, for when the presets cannot be used.
    pub fn after(last: Option<&Self>, document: &Document, own: &Libraries) -> Self {
        let libraries = document.libraries(own);
        let composed = document.setup.as_ref().map(|setup| libraries.compose(setup)).transpose();
        let (composition, failure) = match composed {
            Ok(composition) => (composition, None),
            Err(error) => {
                tracing::warn!(%error, "the presets of the project cannot be used");
                let failure = in_plain_words(&error, &libraries);
                let fits = |old: &&Composition| old.filaments.len() == document.filament_count();
                (last.and_then(|last| last.composition.as_ref()).filter(fits).cloned(), Some(failure))
            }
        };
        let config = composition.as_ref().map(|composition| composition.config.clone()).unwrap_or_default();
        let invalid = validate(&config, false)
            .into_iter()
            .map(|issue| (issue.id, super::workspace::plainly(&issue.reason)));
        Self {
            volume: Arc::new(BuildVolume::of(&config)),
            invalid: if composition.is_some() { invalid.collect() } else { HashMap::new() },
            filaments: composition.iter().flat_map(|all| &all.filaments).map(|_| Saved::new()).collect(),
            config: config.into(),
            libraries,
            composition,
            failure,
            printer: Saved::new(),
            process: Saved::new(),
        }
    }

    pub fn part(&self, scope: Scope, slot: usize) -> Option<&Part> {
        let composition = self.composition.as_ref()?;
        match scope {
            Scope::Print => Some(&composition.process),
            Scope::Printer => Some(&composition.printer),
            Scope::Filament => composition.filaments.get(slot),
        }
    }

    /// The settings of a preset as it is saved.
    pub fn saved(&self, scope: Scope, slot: usize) -> Option<&DynamicConfig> {
        let part = self.part(scope, slot)?;
        let saved = match scope {
            Scope::Print => &self.process,
            Scope::Printer => &self.printer,
            Scope::Filament => self.filaments.get(slot)?,
        };
        Some(saved.get_or_init(|| part.settings_of(&part.preset).unwrap_or_default()))
    }

    /// The name of a preset as people wrote it, or its id if it is not here.
    pub fn name_of(&self, kind: Kind, key: &PresetKey) -> String {
        name_of(&self.libraries, kind, key)
    }

    pub fn filament_name(&self, slot: usize) -> String {
        let part = self.part(Scope::Filament, slot);
        part.map(|part| self.name_of(Kind::Filament, &part.preset)).unwrap_or_default()
    }

    /// How many nozzles are installed that can have different settings.
    pub fn tool_count(&self) -> usize {
        self.composition.as_ref().map_or(1, |composition| composition.printer.installed.len().max(1))
    }

    /// Which elements of lists belong to the nozzle that is installed in a tool, counted from zero. A filament is printed by
    /// one tool only.
    pub fn variant(&self, scope: Scope, slot: usize, tool: usize) -> Variant {
        let Some(part) = self.part(scope, slot) else { return Variant::default() };
        let at = if scope == Scope::Filament { 0 } else { tool.min(part.installed.len().saturating_sub(1)) };
        let index = part.installed.get(at).copied().unwrap_or_default();
        let tool = part.places.get(index).map_or(0, |place| place.tool.saturating_sub(1) as usize);
        Variant { index, extruder: tool }
    }

    /// The text of a setting in a configuration of the whole print: for the nozzle that is installed first.
    pub fn text(&self, id: OptionId, value: Option<&rslicer_config::Value>) -> String {
        let scope = Scope::of(id).unwrap_or(Scope::Print);
        let value = value.unwrap_or_else(|| id.default_value());
        catalogue::read(id.def(), value, self.variant(scope, 0, 0))
    }

    /// A setting of the filament in a slot, as text.
    pub fn filament_text(&self, slot: usize, id: OptionId) -> Option<String> {
        let part = self.part(Scope::Filament, slot)?;
        Some(catalogue::read(id.def(), part.settings.value(id)?, self.variant(Scope::Filament, slot, 0)))
    }

    /// Which element of the whole configuration belongs to a nozzle, for [`Composition::trace`].
    pub fn index(&self, id: OptionId, scope: Scope, slot: usize, tool: usize) -> usize {
        let variant = self.variant(scope, slot, tool);
        let Some(composition) = &self.composition else { return 0 };
        match (scope, id.def().per) {
            (Scope::Filament, Some(Per::Filament) | None) => slot,
            (Scope::Filament, _) => {
                let before = composition.filaments.iter().take(slot).map(|part| part.places.len());
                before.sum::<usize>() + variant.index
            }
            (_, Some(Per::Extruder)) => variant.extruder,
            (_, Some(Per::MachineMode)) => variant.index * 2,
            _ => variant.index,
        }
    }
}

pub fn name_of(libraries: &Libraries, kind: Kind, key: &PresetKey) -> String {
    let Some(found) = libraries.find(kind, key) else { return key.id.to_string() };
    let name = &*found.entry().name;
    // What users called something themselves is its name.
    if kind != Kind::Filament || key.library == OwnLibrary::id() || is_foreign(key) {
        return name.to_owned();
    }
    let brand = libraries.summary(found).ok().and_then(|summary| summary.shown.brand);
    filament_name(brand.as_deref().unwrap_or_default(), name)
}

/// A filament as people call it, with its maker first: "Elegoo PETG", "Bambu PLA Basic". The name of a preset leaves the
/// maker out as often as not.
pub fn filament_name(brand: &str, name: &str) -> String {
    let brand = brand.trim();
    let brand = brand.strip_suffix(" Lab").unwrap_or(brand);
    let is_said = name.get(..brand.len()).is_some_and(|start| start.eq_ignore_ascii_case(brand));
    if is_said { name.to_owned() } else { format!("{brand} {name}") }
}

/// The same for one that can be chosen.
pub fn offer_name(offer: &FilamentOffer) -> String {
    if offer.is_own { offer.name.clone() } else { filament_name(&offer.brand, &offer.name) }
}

/// Whether a preset came with the project.
pub fn is_foreign(key: &PresetKey) -> bool {
    key.library.is_project()
}

/// The presets of a setup in the order of their places.
pub fn keys_of(setup: &Setup) -> impl Iterator<Item = (Kind, &PresetKey)> {
    let filaments = setup.filaments.iter().map(|filament| (Kind::Filament, &filament.preset));
    [(Kind::Printer, &setup.printer.preset), (Kind::Process, &setup.process.preset)]
        .into_iter()
        .chain(filaments)
}

fn in_plain_words(error: &ComposeError, libraries: &Libraries) -> String {
    let what = |kind: &Kind| match kind {
        Kind::Printer => "printer",
        Kind::Filament => "filament",
        Kind::Process => "quality",
    };
    match error {
        ComposeError::Chain(ChainError::Missing { kind, key, by: None }) => {
            format!("The {} “{}” is not here any more. Choose another one.", what(kind), key.id)
        }
        ComposeError::Chain(ChainError::Missing { kind, key, by: Some(by) }) => format!(
            "“{}” builds on “{}”, which is not here any more. Choose another {}.",
            name_of(libraries, *kind, by),
            key.id,
            what(kind)
        ),
        ComposeError::Chain(ChainError::MissingLibrary { library, .. }) => {
            let whose = if library.as_str() == LibraryId::OWN { "Your own presets are" } else { "It is" };
            format!("A preset comes from the library “{library}”. {whose} not here, or switched off.")
        }
        ComposeError::Slots { id, .. } => format!(
            "Your change to “{}” is for another number of nozzles. Revert it and set it again.",
            super::catalogue::catalogue().find(*id).map_or(id.name(), |setting| &setting.title)
        ),
        error => format!("The presets cannot be used: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filament_is_called_by_its_maker_and_its_kind() {
        assert_eq!(filament_name("Elegoo", "PETG"), "Elegoo PETG");
        assert_eq!(filament_name("Bambu Lab", "PLA Basic"), "Bambu PLA Basic");
        assert_eq!(filament_name("Bambu Lab", "Bambu PLA Basic"), "Bambu PLA Basic");
        assert_eq!(filament_name("eSUN", "ESUN PLA+"), "ESUN PLA+");
        assert_eq!(filament_name("", "My PLA"), "My PLA");
    }
}
