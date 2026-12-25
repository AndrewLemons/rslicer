//! The presets chosen for a print, what was changed since, and the settings that result.

use std::sync::Arc;

use rslicer_config::variants::{apply_override, resize_mixed_filaments};
use rslicer_config::{
    DynamicConfig, Element, Key, List, Lookup, OptionId, Percent, Presets, Scope, SetError, Setting, Value,
    format_thumbnails, keys, parse_thumbnails,
};

use crate::compose::{Part, compose};
use crate::flush::flush_matrix;
use crate::kind::Kind;
use crate::library::Library;
use crate::pack::PackError;
use crate::preset::{Origin, Preset, changes};

/// The options that belong to a project rather than to presets.
///
/// Orca: PresetBundle.cpp::s_project_options
const PROJECT_OPTIONS: &[OptionId] = &[
    keys::FLUSH_VOLUMES_VECTOR.id,
    keys::FLUSH_VOLUMES_MATRIX.id,
    keys::FILAMENT_COLOUR.id,
    keys::FILAMENT_COLOUR_TYPE.id,
    keys::FILAMENT_MULTI_COLOUR.id,
    keys::WIPE_TOWER_X.id,
    keys::WIPE_TOWER_Y.id,
    keys::CURR_BED_TYPE.id,
    keys::FLUSH_MULTIPLIER.id,
    keys::FLUSH_MULTIPLIER_FAST.id,
    keys::PRIME_VOLUME_MODE.id,
    keys::NOZZLE_VOLUME_TYPE.id,
    keys::FILAMENT_MAP_MODE.id,
    keys::FILAMENT_MAP.id,
    keys::FILAMENT_VOLUME_MAP.id,
    keys::FILAMENT_NOZZLE_MAP.id,
    keys::HAS_FILAMENT_SWITCHER.id,
    keys::ENABLE_FILAMENT_DYNAMIC_MAP.id,
    keys::FILAMENT_IS_MIXED.id,
    keys::FILAMENT_MIXED_COMPONENTS.id,
    keys::FILAMENT_MIXED_SUBLAYER_RATIOS.id,
    keys::FILAMENT_MIXED_GRADIENT.id,
    keys::FILAMENT_MIXED_GRADIENT_RANGE.id,
    keys::FILAMENT_MIXED_GRADIENT_CURVE.id,
    keys::FILAMENT_MIXED_GRADIENT_PER_PART.id,
];

/// The colour of filaments nobody chose one for.
pub const DEFAULT_COLOR: &str = "#26A69A";

/// The features that can have a filament of their own.
const FEATURE_FILAMENTS: [Key<i32>; 6] = [
    keys::SPARSE_INFILL_FILAMENT_ID,
    keys::INTERNAL_SOLID_FILAMENT_ID,
    keys::TOP_SURFACE_FILAMENT_ID,
    keys::BOTTOM_SURFACE_FILAMENT_ID,
    keys::OUTER_WALL_FILAMENT_ID,
    keys::INNER_WALL_FILAMENT_ID,
];

/// Whether an option is stored in projects and not in presets.
pub fn is_project_option(id: OptionId) -> bool {
    PROJECT_OPTIONS.contains(&id)
}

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

/// A setting that differs from what it would go back to.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub id: OptionId,
    pub value: Value,
    pub original: Value,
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

    /// Goes back to the saved value.
    pub fn revert(&mut self, id: OptionId) {
        self.edits.remove(id);
    }

    /// Goes back to the value of the parent preset, or for presets without one to the saved value.
    pub fn reset(&mut self, id: OptionId) {
        match self.preset.parent.as_ref().and_then(|parent| parent.config.value(id)) {
            Some(value) => self.set(id, value.clone()).expect("parent and child have the same options"),
            None => self.revert(id),
        }
    }

    /// Uses another version of the preset, with the edits that still make a difference.
    pub(crate) fn replace_preset(&mut self, preset: Arc<Preset>) {
        self.edits.retain(|id, value| preset.config.value(id).is_some_and(|saved| saved != value));
        self.preset = preset;
    }

    pub fn is_modified(&self) -> bool {
        !self.edits.is_empty()
    }

    /// Every setting, with the edits.
    pub fn config(&self) -> DynamicConfig {
        let mut config = self.preset.config.clone();
        config.apply(&self.edits);
        config
    }

    /// What is not saved.
    pub fn unsaved_changes(&self) -> Vec<Change> {
        self.compare(&self.preset.config)
    }

    /// What differs from the parent preset, saved or not. For presets without a parent the same as
    /// [`unsaved_changes`](Self::unsaved_changes).
    pub fn changes(&self) -> Vec<Change> {
        self.compare(self.preset.parent.as_ref().map_or(&self.preset.config, |parent| &parent.config))
    }

    fn compare(&self, base: &DynamicConfig) -> Vec<Change> {
        let value = |config: &dyn Lookup, id| config.value(id).expect("listed as different").clone();
        let ids = changes(self, base);
        ids.into_iter().map(|id| Change { id, value: value(self, id), original: value(base, id) }).collect()
    }
}

/// Settings of an object, from the widest to the narrowest scope.
#[derive(Clone, Copy, Debug, Default)]
pub struct Overrides<'a> {
    pub object: Option<&'a DynamicConfig>,
    pub part: Option<&'a DynamicConfig>,
    pub height_range: Option<&'a DynamicConfig>,
}

impl<'a> Overrides<'a> {
    /// In the order in which they are applied: height ranges have the last word.
    fn layers(self) -> impl Iterator<Item = (Layer, &'a DynamicConfig)> {
        [(Layer::Object, self.object), (Layer::Part, self.part), (Layer::HeightRange, self.height_range)]
            .into_iter()
            .filter_map(|(layer, config)| Some((layer, config?)))
    }
}

/// Where a value comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Layer {
    /// No preset says anything.
    Default,
    /// A vendor's preset, or one of the bases it is built on.
    System(Arc<str>),
    /// A preset of the user, a bundle or a project.
    Preset(Arc<str>),
    /// Changed since the preset was chosen.
    Edit,
    Project,
    Object,
    Part,
    HeightRange,
    /// Given for this run, as on the command line.
    Run,
}

/// One of the values that a setting has in different places.
#[derive(Clone, Debug, PartialEq)]
pub struct Traced {
    pub layer: Layer,
    pub value: Value,
}

/// What to print with.
#[derive(Clone, Debug)]
pub struct Selection {
    pub printer: Choice,
    pub process: Choice,
    pub filaments: Vec<Choice>,
    /// Options of the project, such as the colours of the filaments.
    pub project: DynamicConfig,
    /// Values for this run that take precedence over all others, except those of objects.
    pub run: DynamicConfig,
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
            run: DynamicConfig::new(),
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

    /// Presets and options as given on the command line, where nobody is there to choose colours or to say what is
    /// loaded.
    ///
    /// Orca: OrcaSlicer.cpp::CLI::run
    pub fn for_run(
        printer: impl Into<Choice>,
        process: impl Into<Choice>,
        filaments: impl IntoIterator<Item = impl Into<Choice>>,
        mut options: DynamicConfig,
    ) -> Self {
        let mut this = Self::new(printer, process, Vec::<Choice>::new());
        for (key, limit) in bambu_limits(&this.printer.get_or_default(keys::PRINTER_MODEL)) {
            let limits = this.printer.get_or_default(key);
            // The limits are for the first variant, in normal and silent mode.
            let lowered = limits.iter().enumerate().map(|(i, v)| if i < 2 { v.min(limit) } else { *v });
            this.printer.set(key.id, lowered.collect::<List<f64>>().to_value()).expect("a list of numbers");
        }
        if let Some(Value::Enums(types)) = options.remove(keys::NOZZLE_VOLUME_TYPE) {
            let types = Value::Enums(types).select(0..this.nozzle_count());
            this.project.set_value(keys::NOZZLE_VOLUME_TYPE.id, types).expect("taken from the same option");
        }
        let colors = match options.remove(keys::FILAMENT_COLOUR) {
            Some(Value::Strs(colors)) => colors,
            _ => List::Empty,
        };
        for (i, filament) in filaments.into_iter().enumerate() {
            let filament = filament.into();
            let own = filament.get_or_default(keys::FILAMENT_COLOUR);
            let color = colors.get(i).filter(|color| !color.is_empty()).or(own.first()).cloned();
            this.push_filament(filament, color.as_deref().unwrap_or(DEFAULT_COLOR));
        }
        // Unlike the command line of the reference, which heats for a cold plate that the printer may not even have.
        this.use_default_bed();
        this.run = options;
        this.update_flush_volumes();
        this
    }

    pub fn nozzle_count(&self) -> usize {
        self.printer.get(keys::NOZZLE_DIAMETER).map_or(1, |list| list.len().max(1))
    }

    /// Chooses the plate that the printer comes with, as its preset or the profile of its model names it, or else a smooth
    /// PEI plate.
    ///
    /// Orca: Preset.cpp::Preset::get_default_bed_type
    pub fn use_default_bed(&mut self) {
        let mut name = self.printer.get_or_default(keys::DEFAULT_BED_TYPE);
        if name.is_empty() {
            let model = self.printer.get_or_default(keys::PRINTER_MODEL);
            let mut models = Library::embedded().vendors().flat_map(|v| v.models());
            let model = models.find(|m| m.name() == &*model);
            name = model.and_then(|m| m.field("default_bed_type")).unwrap_or_default().into();
        }
        let choices = keys::CURR_BED_TYPE.id.def().choices;
        // Old presets count the plates from one.
        let number = name.parse().ok().and_then(|i: usize| i.checked_sub(1));
        let bed = choices.iter().enumerate().find(|(i, c)| c.value == &*name || number == Some(*i));
        let bed = bed.map_or("High Temp Plate", |(_, choice)| choice.value);
        self.project.set_text(keys::CURR_BED_TYPE.id, bed).expect("one of the choices");
    }

    /// Switches to another printer. The other presets may not go with it; see
    /// [`Catalog::adapt`](crate::Catalog::adapt).
    pub fn set_printer(&mut self, printer: impl Into<Choice>) {
        self.printer = printer.into();
        self.fit_nozzles();
        self.update_flush_volumes();
    }

    /// Gives the options that have a value for each nozzle the right length, and the nozzles their usual types.
    fn fit_nozzles(&mut self) {
        let count = self.nozzle_count();
        let types = self.printer.get_or_default(keys::DEFAULT_NOZZLE_VOLUME_TYPE);
        self.project.set(keys::NOZZLE_VOLUME_TYPE, (0..count).map(|i| types.at(i)).collect());
        // The usual factor makes up for flushing into the objects and is only for the first nozzle.
        let factors = self.project.get_or_default(keys::FLUSH_MULTIPLIER);
        let factors = (0..count).map(|i| factors.get(i).copied().unwrap_or(1.0));
        self.project.set(keys::FLUSH_MULTIPLIER, factors.collect());
    }

    pub fn add_filament(&mut self, filament: impl Into<Choice>) {
        self.add_filament_with_color(filament, DEFAULT_COLOR);
    }

    pub fn add_filament_with_color(&mut self, filament: impl Into<Choice>, color: &str) {
        self.push_filament(filament.into(), color);
        self.update_flush_volumes_of(self.filaments.len() - 1);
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
        push(project, keys::FILAMENT_COLOUR, count, || color.into());
        push(project, keys::FILAMENT_MULTI_COLOUR, count, || color.into());
        push(project, keys::FILAMENT_COLOUR_TYPE, count, || "1".into());
        push(project, keys::FILAMENT_MAP, count, || 1);
        push(project, keys::FILAMENT_VOLUME_MAP, count, || 0);
        push(project, keys::FILAMENT_NOZZLE_MAP, count, || 0);
        resize_mixed_filaments(project, count, count + 1);
        self.resize_flush_vector();
    }

    /// Changes the colour of a filament, and with it how much to purge.
    pub fn set_color(&mut self, filament: usize, color: &str) {
        self.put_color(filament, color);
        self.update_flush_volumes_of(filament);
    }

    /// Leaves out how much to purge.
    pub(crate) fn put_color(&mut self, filament: usize, color: &str) {
        for key in [keys::FILAMENT_COLOUR, keys::FILAMENT_MULTI_COLOUR] {
            let mut list = self.project.get_or_default(key).to_vec();
            if let Some(entry) = list.get_mut(filament) {
                *entry = color.into();
                self.project.set(key, list.into());
            }
        }
    }

    /// Removes a filament, counted from zero. Those after it move up; features printed with it go to the default.
    pub fn remove_filament(&mut self, index: usize) {
        if index >= self.filaments.len() {
            return;
        }
        let count = self.filaments.len();
        self.filaments.remove(index);
        let kept = || (0..count).filter(|i| *i != index);
        for id in PROJECT_OPTIONS.iter().copied().filter(|id| is_per_filament(*id)) {
            if let Some(list) = self.project.value(id).filter(|v| v.list_len() == Some(count)) {
                let list = list.select(kept());
                self.project.set_value(id, list).expect("the type stays the same");
            }
        }
        // Edited volumes between the others stay.
        let matrix = self.project.get_or_default(keys::FLUSH_VOLUMES_MATRIX);
        if matrix.len() == count * count * self.nozzle_count() {
            let cells = matrix.iter().enumerate();
            let kept = cells.filter(|(i, _)| i % count != index && i / count % count != index);
            self.project.set(keys::FLUSH_VOLUMES_MATRIX, kept.map(|(_, volume)| *volume).collect());
        }
        self.resize_flush_vector();
        for config in [&mut self.process.edits, &mut self.run] {
            let features = FEATURE_FILAMENTS.into_iter().chain([
                keys::SUPPORT_FILAMENT,
                keys::SUPPORT_INTERFACE_FILAMENT,
                keys::WIPE_TOWER_FILAMENT,
            ]);
            for key in features {
                match config.get(key).map(|filament| filament - 1 - index as i32) {
                    Some(0) => config.set(key, 0),
                    Some(1..) => config.set(key, config.get_or_default(key) - 1),
                    _ => {}
                }
            }
        }
    }

    /// Two values for each filament: loading and unloading.
    fn resize_flush_vector(&mut self) {
        let key = keys::FLUSH_VOLUMES_VECTOR;
        let list = self.project.get_or_default(key);
        let value = list.first().copied().unwrap_or(140.0);
        let count = self.filaments.len() * 2;
        self.project.set(key, (0..count).map(|i| list.get(i).copied().unwrap_or(value)).collect());
    }

    /// Computes from colours and materials how much to purge between filaments, replacing any edited volumes.
    pub fn update_flush_volumes(&mut self) {
        let matrix = flush_matrix(&self.merge());
        self.project.set(keys::FLUSH_VOLUMES_MATRIX, matrix);
    }

    /// As [`update_flush_volumes`](Self::update_flush_volumes), only for changes from and to one filament.
    pub fn update_flush_volumes_of(&mut self, filament: usize) {
        let count = self.filaments.len();
        let old = self.project.get_or_default(keys::FLUSH_VOLUMES_MATRIX);
        let new = flush_matrix(&self.merge());
        // While a filament is being added, the matrix is for one less.
        let old_count = (1..=count).rev().find(|n| n * n * self.nozzle_count() == old.len());
        let cell = |i: usize| {
            let (nozzle, from, to) = (i / (count * count), i / count % count, i % count);
            let old_count = old_count.filter(|n| from != filament && to != filament && from.max(to) < *n)?;
            old.get((nozzle * old_count + from) * old_count + to).copied()
        };
        let cells = new.iter().enumerate().map(|(i, fresh)| cell(i).unwrap_or(*fresh));
        self.project.set(keys::FLUSH_VOLUMES_MATRIX, cells.collect());
    }

    fn merge(&self) -> DynamicConfig {
        let configs: Vec<_> = self.filaments.iter().map(Choice::config).collect();
        let filaments = self.filaments.iter().zip(&configs);
        let filaments: Vec<_> =
            filaments.map(|(choice, config)| Part { preset: &choice.preset, config }).collect();
        let (printer, process) = (self.printer.config(), self.process.config());
        let mut config = compose(
            &Part { preset: &self.printer.preset, config: &printer },
            &Part { preset: &self.process.preset, config: &process },
            &filaments,
            &self.project,
        );
        self.record_run(&mut config);
        config.apply(&self.run);
        config
    }

    /// Notes the options given for this run as differences from the presets they belong to, so that opening a project
    /// made from the config does not lose them.
    ///
    /// Orca: OrcaSlicer.cpp::CLI::run
    fn record_run(&self, config: &mut DynamicConfig) {
        let columns = self.filaments.len() + 2;
        let list = config.get(keys::DIFFERENT_SETTINGS_TO_SYSTEM).unwrap_or_default();
        let mut entries: Vec<String> =
            (0..columns).map(|i| list.get(i).map_or_else(String::new, |s| s.to_string())).collect();
        for (id, _) in self.run.iter().filter(|(id, value)| !reads_same(config.value(*id), value)) {
            let presets = id.def().presets;
            for (i, entry) in entries.iter_mut().enumerate() {
                let group = match i {
                    0 => Presets::PROCESS,
                    i if i == columns - 1 => Presets::PRINTER,
                    _ => Presets::FILAMENT,
                };
                if presets.contains(group) && !entry.split(';').any(|key| key == id.key()) {
                    let separator = if entry.is_empty() { "" } else { ";" };
                    entry.push_str(separator);
                    entry.push_str(id.key());
                }
            }
        }
        if entries.iter().any(|entry| !entry.is_empty()) {
            let entries = entries.into_iter().map(Into::into).collect();
            config.set(keys::DIFFERENT_SETTINGS_TO_SYSTEM, entries);
        }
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

    /// The choice that holds an option: for filaments, the one at `filament`.
    pub fn owner(&self, id: OptionId, filament: usize) -> Option<&Choice> {
        let presets = id.def().presets;
        if is_project_option(id) {
            None
        } else if presets.contains(Presets::PRINTER) {
            Some(&self.printer)
        } else if presets.contains(Presets::PROCESS) {
            Some(&self.process)
        } else if presets.contains(Presets::FILAMENT) {
            self.filaments.get(filament)
        } else {
            None
        }
    }

    /// All values an option has, from the most general to the one that counts. The first is always the default.
    ///
    /// `filament` selects one for the options of filaments.
    pub fn trace(
        &self,
        id: OptionId,
        filament: usize,
        overrides: Overrides,
        library: &Library,
    ) -> Result<Vec<Traced>, PackError> {
        let mut layers = vec![Traced { layer: Layer::Default, value: id.default_value().clone() }];
        let mut push = |layer, value: &Value| layers.push(Traced { layer, value: value.clone() });
        if let Some(choice) = self.owner(id, filament) {
            let chain: Vec<_> =
                std::iter::successors(Some(&choice.preset), |preset| preset.parent.as_ref()).collect();
            let mut inherited: Option<&Value> = None;
            for preset in chain.into_iter().rev() {
                let Some(value) = preset.config.value(id) else { continue };
                match preset.origin {
                    Origin::Default => {}
                    Origin::System(system) => {
                        if let Some(origin) = library.preset(system).origin(id)? {
                            push(Layer::System(origin.name().into()), value);
                        }
                    }
                    _ if inherited == Some(value) => {}
                    // Without a parent there is no telling a stated value from a default.
                    _ if inherited.is_none() && Some(value) == preset.kind.defaults().value(id) => {}
                    _ => push(Layer::Preset(preset.name.clone()), value),
                }
                inherited = Some(value);
            }
            if let Some(value) = choice.edits.value(id) {
                push(Layer::Edit, value);
            }
        } else if let Some(value) = self.project.value(id).filter(|value| *value != id.default_value()) {
            push(Layer::Project, value);
        }
        if let Some(value) = self.run.value(id) {
            push(Layer::Run, value);
        }
        if matches!(id.def().scope, Scope::Region | Scope::Object) {
            for (layer, config) in overrides.layers() {
                if let Some(value) = config.value(id) {
                    push(layer, value);
                }
            }
        }
        Ok(layers)
    }
}

/// Slower limits for printers that nobody watches: those of Bambu Lab with a moving bed.
///
/// Orca: resources/profiles/BBL/cli_config.json
fn bambu_limits(model: &str) -> Vec<(Key<List<f64>>, f64)> {
    let travel = match model {
        "Bambu Lab A1" | "Bambu Lab A1 mini" => 6000.0,
        "Bambu Lab A2L" => 8000.0,
        _ => return Vec::new(),
    };
    vec![
        (keys::MACHINE_MAX_ACCELERATION_X, 6000.0),
        (keys::MACHINE_MAX_ACCELERATION_Y, 6000.0),
        (keys::MACHINE_MAX_ACCELERATION_TRAVEL, travel),
    ]
}

/// Whether lists that apply their first value to missing slots mean the same.
fn reads_same(a: Option<&Value>, b: &Value) -> bool {
    let Some(a) = a else { return false };
    let (Some(x), Some(y)) = (a.list_len(), b.list_len()) else { return a == b };
    let slots = x.max(y);
    if x == 0 || y == 0 { x == y } else { a.select(0..slots) == b.select(0..slots) }
}

/// Whether a project option has a value for each filament.
fn is_per_filament(id: OptionId) -> bool {
    id.key().starts_with("filament_") && id.def().is_list
}

/// Switches off what contradicts a spiral vase, and brings values into their usual form.
///
/// Orca: PrintConfig.cpp::DynamicPrintConfig::normalize_fdm_1
pub fn settle(config: &mut DynamicConfig) {
    if config.get_or_default(keys::SPIRAL_MODE) {
        for key in [keys::RETRACT_WHEN_CHANGING_LAYER.id, keys::FILAMENT_RETRACT_WHEN_CHANGING_LAYER.id] {
            let len = config.value(key).and_then(Value::list_len).unwrap_or(1);
            let off = Value::Bools((0..len).map(|_| Some(false)).collect::<List<_>>());
            config.set_value(key, off).expect("both are lists of switches");
        }
        config.set(keys::WALL_LOOPS, 1);
        config.set(keys::ALTERNATE_EXTRA_WALL, false);
        config.set(keys::TOP_SHELL_LAYERS, 0);
        config.set(keys::SPARSE_INFILL_DENSITY, Percent(0.0));
    }
    if let Some(resolution) = config.get(keys::RESOLUTION) {
        /// One micrometre.
        const FINEST: f64 = 0.001;
        config.set(keys::RESOLUTION, resolution.max(FINEST));
    }
    let nozzles = config.get(keys::NOZZLE_DIAMETER).map_or(1, |list| list.len());
    if nozzles > 1 && config.get_or_default(keys::EXTRUDER_AMS_COUNT).is_empty() {
        // One filament changer with four slots for each nozzle, until somebody says what is there.
        config.set(keys::EXTRUDER_AMS_COUNT, (0..nozzles).map(|_| "1#0|4#1".into()).collect());
    }
    let format = config.get_or_default(keys::THUMBNAILS_FORMAT);
    if let Ok(thumbnails) = parse_thumbnails(&config.get_or_default(keys::THUMBNAILS), format) {
        config.set(keys::THUMBNAILS, format_thumbnails(&thumbnails).into());
    }
}

/// The settings for a part of an object: those of the print with the overrides on top.
///
/// `config` and `process_slots` come from
/// [`expand_to_extruders`](rslicer_config::variants::expand_to_extruders). For modifiers, pass the result for the
/// part they modify as `config` and their settings as [`Overrides::part`].
///
/// Orca: PrintObject.cpp::region_config_from_model_volume, object_config_from_model_object
pub fn apply_overrides(
    config: &DynamicConfig,
    overrides: Overrides,
    process_slots: &[usize],
) -> DynamicConfig {
    let mut out = config.clone();
    let mut stated = FEATURE_FILAMENTS.map(|key| config.get_or_default(key) > 0);
    for (_, layer) in overrides.layers() {
        for (id, value) in layer.iter() {
            if !matches!(id.def().scope, Scope::Region | Scope::Object) || id == keys::EXTRUDER.id {
                continue;
            }
            if let Some(feature) = FEATURE_FILAMENTS.iter().position(|key| key.id == id) {
                // Zero gives the feature back to the filament of the part.
                let filament = layer.get_or_default(FEATURE_FILAMENTS[feature]);
                stated[feature] = filament > 0;
                if filament == 0 {
                    continue;
                }
            }
            let Some(ours) = out.value(id) else { continue };
            let combined = apply_override(id, ours, value, process_slots);
            out.set_value(id, combined).expect("both are values of the option");
        }
        let filament = layer.get(keys::EXTRUDER).unwrap_or(0);
        if filament > 0 {
            for (key, _) in FEATURE_FILAMENTS.iter().zip(stated).filter(|(_, stated)| !stated) {
                out.set(*key, filament);
            }
        }
    }
    out
}

/// Presets of each kind, for code that treats them alike.
impl Selection {
    pub fn choices(&self) -> impl Iterator<Item = (Kind, &Choice)> {
        let filaments = self.filaments.iter().map(|filament| (Kind::Filament, filament));
        [(Kind::Printer, &self.printer), (Kind::Process, &self.process)].into_iter().chain(filaments)
    }
}

#[cfg(test)]
mod tests {
    use rslicer_config::MAX_FILAMENTS;

    use super::*;
    use crate::flush::COMPUTED;
    use crate::{Catalog, Kind, Preset, ProjectError};

    fn plain(filaments: usize) -> Selection {
        let default = |kind| Preset::default(kind);
        let filaments = std::iter::repeat_n(default(Kind::Filament), filaments);
        Selection::new(default(Kind::Printer), default(Kind::Process), filaments)
    }

    #[test]
    fn volumes_are_computed_once_for_all_filaments() {
        COMPUTED.set(0);
        let selection = plain(MAX_FILAMENTS);
        assert_eq!(COMPUTED.get(), 1);
        let count = MAX_FILAMENTS * MAX_FILAMENTS;
        assert_eq!(selection.project.get_or_default(keys::FLUSH_VOLUMES_MATRIX).len(), count);
        // One more by hand gives the same as all at once.
        let mut one_by_one = plain(2);
        one_by_one.add_filament(Preset::default(Kind::Filament));
        assert_eq!(one_by_one.project, plain(3).project);
    }

    #[test]
    fn projects_have_a_limited_number_of_filaments_and_nozzles() {
        let open = |filaments: usize, nozzles: usize| {
            let mut config = plain(1).full_config();
            config.set(keys::FILAMENT_COLOUR, (0..filaments).map(|_| "#FFFFFF".into()).collect());
            config.set(keys::NOZZLE_DIAMETER, (0..nozzles).map(|_| 0.4).collect());
            Catalog::new(Library::embedded()).open_project(config, "a").map(|s| s.filaments.len())
        };
        assert_eq!(open(MAX_FILAMENTS, 1).unwrap(), MAX_FILAMENTS);
        let error = open(400, 1).unwrap_err();
        assert!(matches!(error, ProjectError::TooMany { what: "filaments", found: 400 }), "{error}");
        assert!(matches!(open(1, 400), Err(ProjectError::TooMany { what: "nozzles", .. })));
    }
}
