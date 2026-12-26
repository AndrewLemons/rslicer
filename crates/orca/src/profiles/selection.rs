//! The presets chosen for a print, what was changed since, and the settings that result.

use std::sync::Arc;

use rslicer_config::enums::BedType;
use rslicer_config::normalize::normalize;
use rslicer_config::variants::resize_mixed_filaments;
use rslicer_config::{
    ConfigEnum, DynamicConfig, Element, Key, List, Lookup, OptionId, Per, SetError, Setting, Value,
    format_thumbnails, keys, parse_thumbnails,
};
use rslicer_presets::{DEFAULT_COLOR, flush_matrix};

use super::compose::{Part, compose};
use super::library::Library;
use super::preset::Preset;

/// The options that belong to a project rather than to presets.
///
/// Orca: PresetBundle.cpp::s_project_options
const PROJECT_OPTIONS: &[OptionId] = &[
    keys::PROJECT_FLUSH_LOAD_UNLOAD_VOLUMES.id,
    keys::PROJECT_FLUSH_VOLUMES.id,
    keys::PROJECT_FILAMENT_COLORS.id,
    keys::PROJECT_FILAMENT_COLOR_TYPES.id,
    keys::PROJECT_FILAMENT_MULTI_COLORS.id,
    keys::PROJECT_PRIME_TOWER_X.id,
    keys::PROJECT_PRIME_TOWER_Y.id,
    keys::BED_TYPE.id,
    keys::PROJECT_FLUSH_MULTIPLIER.id,
    keys::PROJECT_FLUSH_FAST_MULTIPLIER.id,
    keys::PROJECT_PRIME_VOLUME_MODE.id,
    keys::NOZZLE_FLOW.id,
    keys::PROJECT_FILAMENT_ASSIGNMENT.id,
    keys::PROJECT_FILAMENT_TO_EXTRUDER.id,
    keys::PROJECT_FILAMENT_TO_NOZZLE_FLOW.id,
    keys::PROJECT_FILAMENT_TO_NOZZLE.id,
    keys::PROJECT_HAS_FILAMENT_SWITCHER.id,
    keys::PROJECT_DYNAMIC_FILAMENT_ASSIGNMENT.id,
    keys::MIXED_FILAMENT_ENABLED.id,
    keys::MIXED_FILAMENT_COMPONENTS.id,
    keys::MIXED_FILAMENT_SUBLAYER_RATIOS.id,
    keys::MIXED_FILAMENT_GRADIENT_ENABLED.id,
    keys::MIXED_FILAMENT_GRADIENT_RANGE.id,
    keys::MIXED_FILAMENT_GRADIENT_CURVE.id,
    keys::MIXED_FILAMENT_GRADIENT_PER_PART.id,
];

/// A preset in use, with changes that are not saved in it.
#[derive(Clone, Debug)]
pub struct Choice {
    pub preset: Arc<Preset>,
    /// Values that replace the preset's.
    pub edits: DynamicConfig,
}

impl From<Arc<Preset>> for Choice {
    fn from(preset: Arc<Preset>) -> Self {
        Self { preset, edits: DynamicConfig::new() }
    }
}

impl From<Preset> for Choice {
    fn from(preset: Preset) -> Self {
        Arc::new(preset).into()
    }
}

impl Lookup for Choice {
    fn value(&self, id: OptionId) -> Option<&Value> {
        self.edits.value(id).or_else(|| self.preset.config.value(id))
    }
}

impl Choice {
    /// Changes a setting. Going back to the saved value removes the edit. Fails for options the preset does not have.
    pub fn set(&mut self, id: OptionId, value: Value) -> Result<(), SetError> {
        match self.preset.config.value(id) {
            Some(saved) if *saved == value => {
                self.edits.remove(id);
                Ok(())
            }
            Some(_) => self.edits.set_value(id, value),
            None => Err(SetError::WrongType { id, value }),
        }
    }

    /// Every setting, with the edits.
    pub fn config(&self) -> DynamicConfig {
        let mut config = self.preset.config.clone();
        config.apply(&self.edits);
        config
    }
}

/// What to print with.
#[derive(Clone, Debug)]
pub struct Selection {
    pub printer: Choice,
    pub process: Choice,
    pub filaments: Vec<Choice>,
    /// Options of the project, such as the colours of the filaments.
    pub project: DynamicConfig,
}

impl Selection {
    /// A new project.
    ///
    /// Orca: PresetBundle.cpp::update_num_filaments, update_selections
    pub fn new(
        printer: impl Into<Choice>,
        process: impl Into<Choice>,
        filaments: impl IntoIterator<Item = impl Into<Choice>>,
    ) -> Self {
        let mut this = Self {
            printer: printer.into(),
            process: process.into(),
            filaments: Vec::new(),
            project: PROJECT_OPTIONS.iter().map(|id| (*id, id.default_value().clone())).collect(),
        };
        for id in PROJECT_OPTIONS.iter().filter(|id| is_per_filament(**id)) {
            let empty = id.default_value().select([]);
            this.project.set_value(*id, empty).expect("an empty list is of every type");
        }
        this.fit_nozzles();
        filaments.into_iter().for_each(|filament| this.push_filament(filament.into(), DEFAULT_COLOR));
        this.update_flush_volumes();
        this
    }

    fn nozzle_count(&self) -> usize {
        self.printer.get(keys::NOZZLE_DIAMETER).map_or(1, |list| list.len().max(1))
    }

    /// Chooses the plate that the printer comes with, as its preset or the profile of its model names it, or else a smooth
    /// PEI plate.
    ///
    /// Orca: Preset.cpp::Preset::get_default_bed_type
    pub fn use_default_bed(&mut self) {
        let mut name = self.printer.get_or_default(keys::BED_DEFAULT_TYPE);
        if name.is_empty() {
            let model = self.printer.get_or_default(keys::BOOKKEEPING_PRINTER_MODEL);
            let mut models = Library::embedded().vendors().flat_map(|v| v.models());
            let model = models.find(|m| m.name() == &*model);
            name = model.and_then(|m| m.field("default_bed_type")).unwrap_or_default().into();
        }
        // Old presets have a number. The first of the enum stands for no choice.
        let number = name.parse().ok().and_then(BedType::from_index);
        let bed = BedType::from_orca_name(&name).or(number).filter(|bed| *bed != BedType::Default);
        self.project.set(keys::BED_TYPE, bed.unwrap_or(BedType::HighTemp));
    }

    /// Gives the options that have a value for each nozzle the right length, and the nozzles their usual types.
    fn fit_nozzles(&mut self) {
        let count = self.nozzle_count();
        let types = self.printer.get_or_default(keys::BOOKKEEPING_DEFAULT_NOZZLE_FLOWS);
        self.project.set(keys::NOZZLE_FLOW, (0..count).map(|i| types.at(i)).collect());
        // The usual factor makes up for flushing into the objects and is only for the first nozzle.
        let factors = self.project.get_or_default(keys::PROJECT_FLUSH_MULTIPLIER);
        let factors = (0..count).map(|i| factors.get(i).copied().unwrap_or(1.0));
        self.project.set(keys::PROJECT_FLUSH_MULTIPLIER, factors.collect());
    }

    pub fn add_filament(&mut self, filament: impl Into<Choice>) {
        self.add_filament_with_color(filament, DEFAULT_COLOR);
    }

    pub fn add_filament_with_color(&mut self, filament: impl Into<Choice>, color: &str) {
        self.push_filament(filament.into(), color);
        self.update_flush_volumes();
    }

    /// Leaves out how much to purge, which takes long and is needed only once for several filaments.
    fn push_filament(&mut self, filament: Choice, color: &str) {
        fn push<E: Element>(
            config: &mut DynamicConfig,
            key: Key<List<E>>,
            count: usize,
            value: impl Fn() -> E,
        ) where
            List<E>: Setting,
        {
            let mut list: Vec<E> = config.get_or_default(key).iter().take(count).cloned().collect();
            list.resize_with(count + 1, &value);
            config.set(key, list.into());
        }
        let count = self.filaments.len();
        self.filaments.push(filament);
        let project = &mut self.project;
        push(project, keys::PROJECT_FILAMENT_COLORS, count, || color.into());
        push(project, keys::PROJECT_FILAMENT_MULTI_COLORS, count, || color.into());
        push(project, keys::PROJECT_FILAMENT_COLOR_TYPES, count, || "1".into());
        push(project, keys::PROJECT_FILAMENT_TO_EXTRUDER, count, || 1);
        push(project, keys::PROJECT_FILAMENT_TO_NOZZLE_FLOW, count, || 0);
        push(project, keys::PROJECT_FILAMENT_TO_NOZZLE, count, || 0);
        resize_mixed_filaments(project, count, count + 1);
        self.resize_flush_vector();
    }

    /// Two values for each filament: loading and unloading.
    fn resize_flush_vector(&mut self) {
        let key = keys::PROJECT_FLUSH_LOAD_UNLOAD_VOLUMES;
        let list = self.project.get_or_default(key);
        let value = list.first().copied().unwrap_or(140.0);
        let count = self.filaments.len() * 2;
        self.project.set(key, (0..count).map(|i| list.get(i).copied().unwrap_or(value)).collect());
    }

    /// Computes from colours and materials how much to purge between filaments, replacing any edited volumes.
    pub fn update_flush_volumes(&mut self) {
        let matrix = flush_matrix(&self.merge());
        self.project.set(keys::PROJECT_FLUSH_VOLUMES, matrix);
    }

    fn merge(&self) -> DynamicConfig {
        let configs: Vec<_> = self.filaments.iter().map(Choice::config).collect();
        let filaments = self.filaments.iter().zip(&configs);
        let filaments: Vec<_> =
            filaments.map(|(choice, config)| Part { preset: &choice.preset, config }).collect();
        let (printer, process) = (self.printer.config(), self.process.config());
        compose(
            &Part { preset: &self.printer.preset, config: &printer },
            &Part { preset: &self.process.preset, config: &process },
            &filaments,
            &self.project,
        )
    }

    /// The settings to slice with and to store in projects, without how to reach a printer.
    ///
    /// Lists still have a value for each nozzle variant that the presets support. The slicer picks those of the
    /// mounted nozzles with [`expand_to_extruders`](rslicer_config::variants::expand_to_extruders).
    ///
    /// Orca: PresetBundle.cpp::full_fff_config
    pub fn full_config(&self) -> DynamicConfig {
        let mut config = self.merge();
        settle(&mut config);
        config.retain(|id, _| !id.is_connection());
        config
    }
}

/// Whether a project option has a value for each filament.
fn is_per_filament(id: OptionId) -> bool {
    id.def().per == Some(Per::Filament)
}

/// Brings values into their usual form.
fn settle(config: &mut DynamicConfig) {
    normalize(config);
    let nozzles = config.get(keys::NOZZLE_DIAMETER).map_or(1, |list| list.len());
    if nozzles > 1 && config.get_or_default(keys::EXTRUDER_AMS_COUNT).is_empty() {
        // One filament changer with four slots for each nozzle, until somebody says what is there.
        config.set(keys::EXTRUDER_AMS_COUNT, (0..nozzles).map(|_| "1#0|4#1".into()).collect());
    }
    let format = config.get_or_default(keys::OUTPUT_THUMBNAIL_FORMAT);
    if let Ok(thumbnails) = parse_thumbnails(&config.get_or_default(keys::OUTPUT_THUMBNAILS), format) {
        config.set(keys::OUTPUT_THUMBNAILS, format_thumbnails(&thumbnails).into());
    }
}
