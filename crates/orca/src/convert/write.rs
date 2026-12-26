//! From the converted presets to the files of a library.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::{fs, io};

use rayon::prelude::*;
use rslicer_config::PresetKind;
use rslicer_config::file_value::EncodeError;
use rslicer_presets as presets;
use rslicer_presets::{Conditions, IdError, PresetId, Reference, Stated};

use super::interop;
use super::model::{DefaultPresets, Facts, Id, NewLibrary, NewPreset, PrinterSection, Section, Settings};
use crate::kind::Kind;
use crate::profiles::PackError;
use crate::profiles::{AssetId, Assets, Format};

/// Everything below these folders comes from the conversion; files there that it does not write are removed.
const FOLDERS: [&str; 5] = ["assets", "filaments", "interop", "printers", "processes"];

const MANIFEST: &str = r#"schema = 1
id = "rslicer"
name = "rslicer presets"
version = "2026.12.0"
description = "Printers, filaments and processes maintained with rslicer."
license = "AGPL-3.0-only"
authors = ["rslicer contributors"]
"#;

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("{}: {error}", .path.display())]
    File { path: PathBuf, error: io::Error },
    #[error("{id}: {error}")]
    Value { id: Id, error: EncodeError },
    #[error(transparent)]
    Id(#[from] IdError),
    #[error(transparent)]
    Pack(#[from] PackError),
}

/// The files of a library, by their path in it.
pub type Files = BTreeMap<String, Vec<u8>>;

/// How a folder was changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub unchanged: usize,
    pub changed: usize,
    pub removed: usize,
}

/// The library as files.
pub fn files(library: &NewLibrary, assets: Assets) -> Result<Files, WriteError> {
    let mut files = Files::from([
        (presets::MANIFEST.to_owned(), MANIFEST.into()),
        (interop::FILE.to_owned(), interop::write(library).into()),
    ]);
    let mut paths: HashMap<(&str, AssetId), String> = HashMap::new();
    let used = library.presets.iter().filter_map(|preset| match &preset.section {
        Section::Printer(section) => Some((&preset.id, section)),
        _ => None,
    });
    for (id, section) in used {
        let parts = [
            ("", section.image),
            ("-bed", section.bed.model),
            ("-bed", section.bed.texture),
            ("-hotend", section.hotend),
        ];
        for (suffix, asset) in parts {
            // Many printers of a maker share a file. It has the name of the first.
            let Some(asset) = asset else { continue };
            let key = (id.brand(), asset);
            if paths.contains_key(&key) {
                continue;
            }
            let (format, bytes) = assets.get(asset)?;
            let extension = match format {
                Format::Png => "png",
                Format::Svg => "svg",
                Format::Stl => "stl",
            };
            let path = format!("assets/{id}{suffix}.{extension}");
            files.insert(path.clone(), bytes.into_owned());
            paths.insert(key, path);
        }
    }

    let offers: HashMap<(Kind, &Id), &NewPreset> =
        library.presets.iter().map(|preset| ((preset.kind, &preset.id), preset)).collect();
    // What a preset is offered for if it does not say so itself.
    let is_limited_above = |preset: &NewPreset| {
        let parent = |preset: &NewPreset| offers.get(&(preset.kind, preset.extends.as_ref()?)).copied();
        std::iter::successors(parent(preset), |preset| parent(preset)).any(|above| !above.offered.is_empty())
    };
    let texts = library.presets.par_iter().map(|old| {
        let mut preset = preset(old, &paths)?;
        if old.offered.is_empty() && !old.is_abstract && is_limited_above(old) {
            preset.offered_for = Some(Vec::new());
        }
        let text = preset.to_toml().map_err(|error| WriteError::Value { id: old.id.clone(), error })?;
        Ok((presets::usual_path(preset.kind(), &preset.id), text.into_bytes()))
    });
    files.extend(texts.collect::<Result<Vec<_>, WriteError>>()?);
    Ok(files)
}

/// Makes a folder hold these files, touching only what is different. Other folders in it stay.
pub fn store(files: &Files, folder: &Path) -> Result<Written, WriteError> {
    fn at<T>(path: &Path, result: io::Result<T>) -> Result<T, WriteError> {
        result.map_err(|error| WriteError::File { path: path.to_owned(), error })
    }
    fn clear(folder: &Path, name: &str, files: &Files) -> Result<usize, WriteError> {
        let entries = match fs::read_dir(folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            entries => at(folder, entries)?,
        };
        let mut removed = 0;
        for entry in entries {
            let entry = at(folder, entry)?;
            let path = entry.path();
            let name = format!("{name}/{}", entry.file_name().to_string_lossy());
            if at(&path, entry.file_type())?.is_dir() {
                removed += clear(&path, &name, files)?;
                // This fails for folders that are still in use, as it should.
                _ = fs::remove_dir(&path);
            } else if !files.contains_key(&name) {
                at(&path, fs::remove_file(&path))?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    let mut written = Written::default();
    for name in FOLDERS {
        written.removed += clear(&folder.join(name), name, files)?;
    }
    for (name, content) in files {
        let path = folder.join(name);
        if fs::read(&path).is_ok_and(|known| known == *content) {
            written.unchanged += 1;
            continue;
        }
        let parent = path.parent().unwrap_or(folder);
        at(parent, fs::create_dir_all(parent))?;
        at(&path, fs::write(&path, content))?;
        written.changed += 1;
    }
    Ok(written)
}

pub fn kind(kind: Kind) -> PresetKind {
    PresetKind::ALL[kind as usize]
}

fn millimetres(diameter: u32) -> f64 {
    f64::from(diameter) / 1000.0
}

fn reference(id: &Id) -> Result<Reference, IdError> {
    PresetId::new(&id.0).map(Into::into)
}

fn references(ids: &[Id]) -> Result<Vec<Reference>, IdError> {
    ids.iter().map(reference).collect()
}

fn texts<T: Copy>(list: &[T], name: impl Fn(T) -> &'static str) -> Vec<String> {
    list.iter().map(|one| name(*one).to_owned()).collect()
}

fn stated(settings: &Settings) -> Vec<Stated> {
    settings.iter().map(|(id, value)| Stated { id: *id, value: value.clone(), line: 0 }).collect()
}

pub fn conditions(facts: &Facts) -> Result<Conditions, IdError> {
    Ok(Conditions {
        printer: references(&facts.printer)?,
        nozzle: facts.nozzle.iter().copied().map(millimetres).collect(),
        nozzle_flow: texts(&facts.nozzle_flow, |flow| flow.name()),
        nozzle_material: texts(&facts.nozzle_material, |material| material),
        extruder: texts(&facts.extruder, |extruder| extruder.name()),
        tags: Vec::new(),
        tool: facts.tool.iter().copied().map(u32::from).collect(),
        mode: texts(&facts.mode, |mode| mode.name()),
        process: references(&facts.process)?,
        not_understood: Vec::new(),
    })
}

fn preset(old: &NewPreset, assets: &HashMap<(&str, AssetId), String>) -> Result<presets::Preset, WriteError> {
    let mut preset = presets::Preset::new(kind(old.kind), PresetId::new(&old.id.0)?, &*old.name);
    preset.extends = old.extends.as_ref().map(reference).transpose()?;
    preset.is_abstract = old.is_abstract;
    preset.description.clone_from(&old.description);
    preset.replaces = old.replaces.as_ref().map(reference).transpose()?;
    if !old.offered.is_empty() {
        preset.offered_for = Some(old.offered.iter().map(conditions).collect::<Result<_, _>>()?);
    }
    preset.settings = stated(&old.settings);
    match &old.section {
        Section::None => {}
        Section::Filament(section) => {
            let codes = section.codes.clone();
            preset.section = presets::Section::Filament(presets::FilamentSection { codes });
        }
        Section::Printer(section) => {
            preset.section = presets::Section::Printer(Box::new(printer(&old.id, section, assets)?));
        }
    }
    let usual = match &old.section {
        Section::Printer(section) => section.default.clone(),
        _ => DefaultPresets::default(),
    };
    // Fields of `[when.printer]` are put on top of each other one by one, so a table has to state what an earlier one
    // may have changed.
    let (mut is_process_stated, mut are_filaments_stated) = (false, false);
    for when in &old.when {
        let mut section = presets::PrinterSection::default();
        if let Some(flows) = &when.nozzle_flows {
            section.nozzle_flows = texts(flows, |flow| flow.name());
        }
        section.model.clone_from(&when.model);
        if let Some(materials) = &when.nozzle_materials {
            section.default_nozzle_material = texts(materials, |material| material);
        }
        if let Some(default) = &when.default {
            is_process_stated |= default.process != usual.process;
            are_filaments_stated |= default.filaments != usual.filaments;
            if is_process_stated {
                section.default.process = default.process.as_ref().map(reference).transpose()?;
            }
            if are_filaments_stated {
                section.default.filaments = Some(references(&default.filaments)?);
            }
        }
        preset.when.push(presets::When {
            conditions: conditions(&when.facts)?,
            printer: (section != presets::PrinterSection::default()).then(|| Box::new(section)),
            settings: stated(&when.settings),
            line: 0,
        });
    }
    Ok(preset)
}

fn printer(
    id: &Id,
    old: &PrinterSection,
    assets: &HashMap<(&str, AssetId), String>,
) -> Result<presets::PrinterSection, IdError> {
    fn some<T>(list: Vec<T>) -> Option<Vec<T>> {
        (!list.is_empty()).then_some(list)
    }
    let path = |asset: Option<AssetId>| asset.and_then(|asset| assets.get(&(id.brand(), asset)).cloned());
    let nozzle = |list: &[u32]| list.iter().copied().map(millimetres).collect::<Vec<_>>();
    Ok(presets::PrinterSection {
        maker: Some(old.maker.clone()),
        model: old.model.clone(),
        nozzles: nozzle(&old.nozzles),
        default_nozzle: Some(millimetres(old.default_nozzle)),
        nozzle_flows: texts(&old.nozzle_flows, |flow| flow.name()),
        tools: (old.tools > 1).then_some(old.tools.into()),
        tags: some(old.tags.clone()),
        image: path(old.image),
        bed: presets::Bed { model: path(old.bed.model), texture: path(old.bed.texture) },
        default: presets::Selection {
            process: old.default.process.as_ref().map(reference).transpose()?,
            filaments: some(references(&old.default.filaments)?),
        },
        starter_filaments: some(references(&old.starter_filaments)?),
        runs_gcode_of: some(references(&old.runs_gcode_of)?),
        unsupported_plates: some(old.bed.unsupported_plates.clone()),
        codes: old.codes.clone(),
        default_nozzle_material: texts(&old.nozzle_materials, |material| material),
        hotend_model: path(old.hotend),
        host_type: old.host.map(str::to_owned),
        installed: presets::Installed { nozzle: nozzle(&old.tool_nozzles), ..presets::Installed::default() },
    })
}
