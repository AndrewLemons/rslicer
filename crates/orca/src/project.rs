//! Taking the settings of a project apart into the presets they came from.
//!
//! Projects store one config for everything. It names the presets, their parents and the settings that differ, which
//! is enough to find the presets again and to tell what was changed.

use std::path::Path;
use std::sync::Arc;

use rslicer_config::names::{MAX_NAME, clean_name};
use rslicer_config::variants::{Table, refresh_from_base, resize_mixed_filaments};
use rslicer_config::{
    ConfigFile, DynamicConfig, List, LoadReport, Lookup, MAX_FILAMENTS, OptionId, Value, keys,
};

use crate::bundle::drop_bed_files;
use crate::catalog::{Catalog, Entry, Files, Pending, Warning};
use crate::kind::Kind;
use crate::pack::PackError;
use crate::preset::{Origin, Preset, is_identity};
use crate::selection::{Choice, DEFAULT_COLOR, Selection, is_project_option, settle};
use crate::store::{Info, Stored};

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("the settings do not say which {} they are for", list(missing))]
    Incomplete { missing: Vec<Kind> },
    #[error("the settings of {found} nozzle variants do not fit {filaments} filaments")]
    Variants { filaments: usize, found: usize },
    #[error("{found} {what} are more than the {MAX_FILAMENTS} that can be used")]
    TooMany { what: &'static str, found: usize },
    #[error(transparent)]
    Library(#[from] PackError),
}

impl Catalog {
    /// Adds the presets that a project contains, instead of those of the last one.
    ///
    /// Orca: Preset.cpp::PresetCollection::load_project_embedded_presets
    pub fn set_project_presets(
        &mut self,
        presets: impl IntoIterator<Item = (Kind, ConfigFile, LoadReport)>,
    ) -> Vec<Warning> {
        self.drop_own(|origin| *origin != Origin::Project);
        let mut files = Files::default();
        for (kind, mut file, report) in presets {
            drop_bed_files(&mut file.config);
            let name = file.meta.name.clone();
            let path = Path::new(kind.name()).join(&name);
            files.add(Pending {
                kind,
                name,
                origin: Origin::Project,
                path,
                file,
                report,
                info: Info::default(),
                is_stored: false,
            });
        }
        self.add_files(files)
    }

    /// The presets to store in the project.
    ///
    /// Orca: Preset.cpp::PresetCollection::get_project_embedded_presets
    pub fn project_presets(&self) -> Vec<(Kind, ConfigFile)> {
        let own = Kind::ALL.into_iter().flat_map(|kind| self.own(kind));
        let own = own.filter(|stored| stored.preset.origin == Origin::Project);
        own.map(|stored| (stored.preset.kind, self.file_of(&stored.preset))).collect()
    }

    /// Finds the presets of a project's settings, and what was changed in them. Settings that a project did not change
    /// follow the current version of its presets. Presets that are neither here nor based on one that is become
    /// part of the project; `file` tells them apart from others of the same name.
    ///
    /// Orca: PresetBundle.cpp::load_config_file_config
    pub fn open_project(&mut self, config: DynamicConfig, file: &str) -> Result<Selection, ProjectError> {
        let missing = missing_presets(&config);
        if !missing.is_empty() {
            return Err(ProjectError::Incomplete { missing });
        }
        self.load_project(config, file, None)
    }

    /// The same for settings that may lack a printer, a process or filaments, which are then those of `base`. Somebody may
    /// have cleaned the file up to share just the models.
    pub fn complete_project(
        &mut self,
        config: DynamicConfig,
        file: &str,
        base: &Selection,
    ) -> Result<Selection, ProjectError> {
        self.load_project(config, file, Some(base))
    }

    fn load_project(
        &mut self,
        mut config: DynamicConfig,
        file: &str,
        base: Option<&Selection>,
    ) -> Result<Selection, ProjectError> {
        check_counts(&config)?;
        let missing = missing_presets(&config);
        let base_of = |kind| base.filter(|_| missing.contains(&kind));
        let count = match base_of(Kind::Filament) {
            Some(base) => base.filaments.len(),
            None => filament_count(&config),
        };
        // Tells what a printer had loaded when the project was saved.
        config.remove(keys::ENABLE_FILAMENT_DYNAMIC_MAP);
        config.retain(|id, _| !id.is_connection());
        drop_bed_files(&mut config);

        let parents = config.get_or_default(keys::INHERITS_GROUP);
        let changed = config.get_or_default(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
        let printer_conditions = config.get_or_default(keys::COMPATIBLE_MACHINE_EXPRESSION_GROUP);
        let process_conditions = config.get_or_default(keys::COMPATIBLE_PROCESS_EXPRESSION_GROUP);
        let text = |list: &List<Arc<str>>, index: usize| list.get(index).cloned().unwrap_or_default();
        let part = |kind, index: usize, mut config: DynamicConfig, name: Arc<str>| {
            config.set(keys::COMPATIBLE_PRINTERS_CONDITION, text(&printer_conditions, index));
            if kind == Kind::Filament {
                config.set(keys::COMPATIBLE_PRINTS_CONDITION, text(&process_conditions, index - 1));
            }
            Saved { kind, name, parent: text(&parents, index), changed: text(&changed, index), config }
        };
        let own = |kind: Kind, config: &DynamicConfig| {
            let mut own = DynamicConfig::new();
            own.apply_only(
                config,
                config.ids().filter(|id| kind.has(*id) && !is_group(*id) && !is_project_option(*id)),
            );
            own
        };

        let mut process = own(Kind::Process, &config);
        process.set(keys::COMPATIBLE_PRINTERS, config.get_or_default(keys::PRINT_COMPATIBLE_PRINTERS));
        let process = part(Kind::Process, 0, process, config.get_or_default(keys::PRINT_SETTINGS_ID));
        let printer_name = config.get_or_default(keys::PRINTER_SETTINGS_ID);
        let printer = part(Kind::Printer, count + 1, own(Kind::Printer, &config), printer_name.clone());

        let names = config.get_or_default(keys::FILAMENT_SETTINGS_ID);
        let ids = config.get_or_default(keys::FILAMENT_IDS);
        let mut filaments = Vec::new();
        let split = match base_of(Kind::Filament) {
            Some(_) => Vec::new(),
            None => split_filaments(&own(Kind::Filament, &config), &config, count, self)?,
        };
        for (i, own) in split.into_iter().enumerate() {
            let mut saved = part(Kind::Filament, i + 1, own, text(&names, i));
            let name = if saved.parent.is_empty() { &mut saved.name } else { &mut saved.parent };
            if let Some(new) = split_preset(&printer_name, name) {
                *name = new.into();
            }
            filaments.push((saved, text(&ids, i)));
        }

        let printer = match base_of(Kind::Printer) {
            Some(base) => with_own(&base.printer, &printer.config),
            None => self.recognize(printer, "".into(), file)?,
        };
        let process = match base_of(Kind::Process) {
            Some(base) => with_own(&base.process, &process.config),
            None => self.recognize(process, "".into(), file)?,
        };
        let filaments = match base_of(Kind::Filament) {
            Some(base) => base.filaments.clone(),
            None => {
                let saved = filaments.into_iter().map(|(saved, id)| self.recognize(saved, id, file));
                saved.collect::<Result<_, _>>()?
            }
        };
        let mut selection = Selection::new(printer, process, filaments);
        if let Some(base) = base_of(Kind::Filament) {
            for (slot, color) in
                base.project.get_or_default(keys::FILAMENT_COLOUR).iter().enumerate().take(count)
            {
                selection.put_color(slot, color);
            }
            selection.update_flush_volumes();
        }
        let mut computed = selection.project.clone();
        for (id, value) in config.iter().filter(|(id, _)| is_project_option(*id)) {
            // Lists for each filament, nozzle or pair of them cannot be used with another length.
            let has_length = |config: &DynamicConfig| config.value(id).and_then(Value::list_len);
            let is_sized = !id.key().starts_with("filament_mixed") && id != keys::FILAMENT_IS_MIXED.id;
            if !is_sized || value.list_len() == has_length(&computed) || is_free(id) {
                computed.set_value(id, value.clone()).expect("both are values of the option");
            }
        }
        let colors = computed.get_or_default(keys::FILAMENT_COLOUR);
        let colors = colors.iter().map(|c| if c.is_empty() { DEFAULT_COLOR.into() } else { c.clone() });
        let colors: List<Arc<str>> = colors.collect();
        computed.set(keys::FILAMENT_COLOUR, colors);
        resize_mixed_filaments(&mut computed, count, count);
        selection.project = computed;
        Ok(selection)
    }

    /// Orca: Preset.cpp::PresetCollection::load_external_preset, Preset::load_external_config
    fn recognize(&mut self, saved: Saved, filament_id: Arc<str>, file: &str) -> Result<Choice, PackError> {
        let Saved { kind, name, parent, changed, config: own } = saved;
        let named = self.find(kind, &name).map(Entry::preset).transpose()?;
        let parent = match (&named, &*parent) {
            (Some(preset), "") if preset.origin.is_system() => Some(preset.clone()),
            (_, "") => None,
            (_, parent) => self.find(kind, parent).map(Entry::preset).transpose()?,
        };
        let mut config = kind.defaults().clone();
        config.apply(&own);
        let changed: Vec<_> = changed.split(';').map(str::trim).filter(|key| !key.is_empty()).collect();
        if let Some(parent) = parent.as_ref().filter(|_| !changed.is_empty()) {
            let is_changed = |id: OptionId| changed.contains(&id.key());
            let options: Vec<_> = config.ids().filter(|id| !id.is_connection()).collect();
            refresh_from_base(&mut config, &parent.config, options, is_changed, kind.table());
        }
        if let Some(preset) = named.or_else(|| parent.clone()) {
            let mut choice = Choice::from(preset);
            // What belongs to a preset but not to projects stays as it is in the preset.
            let mut edits = config;
            // `settle` brings this into its usual form, which is no change.
            let thumbnails = settled_thumbnails(&choice);
            if edits.get(keys::THUMBNAILS) == Some(thumbnails) {
                edits.remove(keys::THUMBNAILS);
            }
            edits.retain(|id, _| own.contains(id) && !is_identity(id) && !is_group(id));
            if kind == Kind::Filament && !own.contains(keys::FILAMENT_EXTRUDER_VARIANT) {
                repeat_for_variants(&mut edits, &choice.preset.config);
            }
            if edits.iter().any(|(id, v)| !is_label(id) && choice.preset.config.value(id) != Some(v)) {
                for (id, value) in edits.iter() {
                    choice.set(id, value.clone()).expect("the options of a kind are the same everywhere");
                }
            }
            return Ok(choice);
        }
        let base = if name.is_empty() { "Unnamed".into() } else { name.replace(['/', '\\'], "_") };
        // Together no longer than a name may be, so that it stays the same when the project is saved and read again.
        let part = |text: &str| text.chars().take(MAX_NAME / 2 - 8).collect::<String>();
        let (base, file) = (part(&base), part(&clean_name(file)));
        let mut unique = format!("{base} ({file})");
        for i in 2.. {
            match self.get(kind, &unique) {
                None => break,
                // The project was opened before.
                Some(Entry::Own(old))
                    if old.preset.config.diff(&config).iter().all(|id| is_identity(*id)) =>
                {
                    return Ok(old.preset.clone().into());
                }
                Some(_) => unique = format!("{base}-{i} ({file})"),
            }
        }
        config.set(keys::INHERITS, "".into());
        let name = unique.into();
        let preset = Preset { kind, name, origin: Origin::Project, parent: None, filament_id, config };
        Ok(self.insert(Stored::new(Arc::new(preset))).into())
    }
}

/// Files from before there were variants of nozzles have one value where the preset has one for each by now. It holds for all
/// of them.
fn repeat_for_variants(filament: &mut DynamicConfig, preset: &DynamicConfig) {
    let count = preset.get_or_default(keys::FILAMENT_EXTRUDER_VARIANT).len();
    for id in filament.ids().collect::<Vec<_>>() {
        let Some((Table::Filament, stride)) = Table::of(id) else { continue };
        if let Some(value) = filament.value(id).filter(|value| value.list_len() == Some(stride)) {
            let repeated = value.select((0..count * stride).map(|i| i % stride));
            filament.set_value(id, repeated).expect("the type stays the same");
        }
    }
}

fn settled_thumbnails(config: &impl Lookup) -> Arc<str> {
    let ids = [keys::THUMBNAILS.id, keys::THUMBNAILS_FORMAT.id];
    let mut settled: DynamicConfig =
        ids.iter().filter_map(|id| Some((*id, config.value(*id)?.clone()))).collect();
    settle(&mut settled);
    settled.get_or_default(keys::THUMBNAILS)
}

/// What the settings of a project say nothing about. Most settings may be missing, but one that every project has must be
/// there, or the name of the preset.
pub fn missing_presets(config: &DynamicConfig) -> Vec<Kind> {
    let has = |kind: Kind| match kind {
        Kind::Printer => {
            config.contains(keys::PRINTABLE_AREA)
                || !config.get_or_default(keys::PRINTER_SETTINGS_ID).is_empty()
        }
        Kind::Process => {
            config.contains(keys::LAYER_HEIGHT) || !config.get_or_default(keys::PRINT_SETTINGS_ID).is_empty()
        }
        Kind::Filament => filament_count(config) > 0,
    };
    Kind::ALL.into_iter().filter(|kind| !has(*kind)).collect()
}

/// Purging needs a volume for each pair of filaments on each nozzle.
pub fn check_counts(config: &DynamicConfig) -> Result<(), ProjectError> {
    let nozzles = config.value(keys::NOZZLE_DIAMETER.id).and_then(Value::list_len).unwrap_or(0);
    for (what, found) in [("filaments", filament_count(config)), ("nozzles", nozzles)] {
        if found > MAX_FILAMENTS {
            return Err(ProjectError::TooMany { what, found });
        }
    }
    Ok(())
}

fn filament_count(config: &DynamicConfig) -> usize {
    let length = |id| config.value(id).and_then(Value::list_len).unwrap_or(0);
    match length(keys::FILAMENT_COLOUR.id) {
        0 => length(keys::FILAMENT_SETTINGS_ID.id).max(length(keys::FILAMENT_TYPE.id)),
        colors => colors,
    }
}

fn list(kinds: &[Kind]) -> String {
    let names = kinds.iter().map(|kind| match kind {
        Kind::Printer => "printer",
        Kind::Filament => "filament",
        Kind::Process => "process",
    });
    names.collect::<Vec<_>>().join(" and ")
}

/// A preset with the settings of a project that does not name one.
fn with_own(base: &Choice, own: &DynamicConfig) -> Choice {
    let mut choice = base.clone();
    for (id, value) in own.iter().filter(|(id, _)| !is_identity(*id) && !is_group(*id)) {
        // Lists for each nozzle cannot be used with another number of them.
        if choice.value(id).is_some_and(|old| old.list_len() == value.list_len()) {
            choice.set(id, value.clone()).expect("both are values of the option");
        }
    }
    choice
}

/// The part of a project's settings that belongs to one preset.
struct Saved {
    kind: Kind,
    name: Arc<str>,
    parent: Arc<str>,
    /// The options that differ from the parent, separated by semicolons.
    changed: Arc<str>,
    config: DynamicConfig,
}

/// Options that hold something about all presets in projects.
fn is_group(id: OptionId) -> bool {
    [
        keys::INHERITS.id,
        keys::COMPATIBLE_PRINTERS.id,
        keys::COMPATIBLE_PRINTS.id,
        keys::COMPATIBLE_PRINTERS_CONDITION.id,
        keys::COMPATIBLE_PRINTS_CONDITION.id,
    ]
    .contains(&id)
}

/// Options that make no difference to prints.
///
/// Orca: Preset.cpp::profile_print_params_same
fn is_label(id: OptionId) -> bool {
    [
        keys::PRINTER_MODEL.id,
        keys::PRINTER_VARIANT.id,
        keys::DEFAULT_PRINT_PROFILE.id,
        keys::DEFAULT_FILAMENT_PROFILE.id,
    ]
    .contains(&id)
}

/// Lists of the project whose length says nothing about filaments or nozzles.
fn is_free(id: OptionId) -> bool {
    [keys::WIPE_TOWER_X.id, keys::WIPE_TOWER_Y.id].contains(&id)
}

/// Orca: PresetBundle.cpp::load_config_file_config, FilamentDevValueSplitter
fn split_filaments(
    config: &DynamicConfig,
    project: &DynamicConfig,
    count: usize,
    catalog: &Catalog,
) -> Result<Vec<DynamicConfig>, ProjectError> {
    let names = project.get_or_default(keys::FILAMENT_SETTINGS_ID);
    let parents = project.get_or_default(keys::INHERITS_GROUP);
    // Files from before there were variants have one slot for each filament, and none of the tables.
    let variants = project.get_or_default(keys::FILAMENT_EXTRUDER_VARIANT);
    let slots = if variants.len() < count { count } else { variants.len() };
    let owners = project.get(keys::FILAMENT_SELF_INDEX).filter(|list| list.len() >= count);
    let owners = owners.unwrap_or_else(|| (1..=count as i32).collect());
    if slots != owners.len() {
        return Err(ProjectError::Variants { filaments: count, found: slots });
    }
    let counts = project.get_or_default(keys::FILAMENT_DEV_VALUE_COUNT);
    let presets: Vec<_> = (0..count)
        .map(|i| {
            let named =
                |name: Option<&Arc<str>>| catalog.find(Kind::Filament, name.filter(|n| !n.is_empty())?);
            let entry = named(names.get(i)).or_else(|| named(parents.get(i + 1)));
            entry.map(Entry::preset).transpose()
        })
        .collect::<Result<_, _>>()?;
    let mut out = vec![DynamicConfig::new(); count];
    for (id, value) in config.iter() {
        let drying = id.key().starts_with("filament_dev_");
        let len = value.list_len();
        let ranges = len.filter(|_| drying).and_then(|len| {
            let prefix = format!("{id}:");
            let stated = counts.iter().find_map(|entry| entry.strip_prefix(&prefix));
            let stated = stated.and_then(|list| list.split(',').map(|n| n.trim().parse().ok()).collect());
            ranges(len, count, stated, |i| {
                presets[i].as_ref().and_then(|p| p.config.value(id)?.list_len()).unwrap_or(0)
            })
        });
        for (i, own) in out.iter_mut().enumerate() {
            let part = match (len, &ranges, Table::of(id)) {
                (None, ..) => value.clone(),
                (_, Some(ranges), _) => value.select(ranges[i].clone()),
                (Some(1..), None, Some((Table::Filament, stride))) => {
                    let mine = (0..slots).filter(|slot| owners[*slot] == i as i32 + 1);
                    value.select(mine.flat_map(|slot| slot * stride..(slot + 1) * stride))
                }
                (Some(1..), ..) => value.select([i]),
                (Some(0), ..) => continue,
            };
            own.set_value(id, part).expect("the type stays the same");
        }
    }
    if variants.len() < count {
        for own in &mut out {
            own.remove(keys::FILAMENT_EXTRUDER_VARIANT);
        }
    }
    Ok(out)
}

/// Where each filament's part of a list of any length lies: as the project says, or else by the lengths in the
/// presets. Filaments without one share the rest evenly.
fn ranges(
    len: usize,
    count: usize,
    stated: Option<Vec<usize>>,
    in_preset: impl Fn(usize) -> usize,
) -> Option<Vec<std::ops::Range<usize>>> {
    let fits = |counts: &Vec<usize>| {
        counts.len() == count && counts.iter().try_fold(0usize, |sum, n| sum.checked_add(*n)) == Some(len)
    };
    let guess = |known: Vec<usize>| {
        let unknown = known.iter().filter(|n| **n == 0).count();
        let rest = len.checked_sub(known.iter().sum())?;
        if unknown == 0 {
            return Some(known);
        }
        let share = rest / unknown;
        (share > 0).then(|| known.into_iter().map(|n| if n == 0 { share } else { n }).collect())
    };
    let counts = stated.filter(|counts| fits(counts) && !counts.contains(&0));
    let counts = counts.or_else(|| guess((0..count).map(in_preset).collect()).filter(fits));
    let counts = counts.or_else(|| guess(vec![0; count]).filter(fits))?;
    let mut end = 0;
    let ranges = counts.into_iter().map(|n| {
        end += n;
        end - n..end
    });
    Some(ranges.collect())
}

/// Some filaments once had one preset for several nozzles, which now have their own.
///
/// Orca: PresetBundle.cpp::filament_preset_convert
fn split_preset(printer: &str, filament: &str) -> Option<&'static str> {
    Some(match (printer, filament) {
        ("Bambu Lab H2D 0.6 nozzle", "Bambu PLA Basic @BBL H2D") => "Bambu PLA Basic @BBL H2D 0.6 nozzle",
        ("Bambu Lab H2D 0.6 nozzle", "Bambu PLA Matte @BBL H2D") => "Bambu PLA Matte @BBL H2D 0.6 nozzle",
        ("Bambu Lab H2D 0.6 nozzle", "Bambu ABS @BBL H2D") => "Bambu ABS @BBL H2D 0.6 nozzle",
        ("Bambu Lab H2D 0.8 nozzle", "Bambu PETG HF @BBL H2D 0.6 nozzle") => {
            "Bambu PETG HF @BBL H2D 0.8 nozzle"
        }
        ("Bambu Lab H2D 0.8 nozzle", "Bambu ASA @BBL H2D 0.6 nozzle") => "Bambu ASA @BBL H2D 0.8 nozzle",
        _ => return None,
    })
}
