//! Vendor profiles as Orca ships them: a directory with a manifest, `<vendor>.json`, and a folder of JSON files for
//! each vendor.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rslicer_config::{ConfigFile, text};
use serde_json::{Map, Value as Json};

use crate::kind::Kind;

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: std::io::Error },
    #[error("{}: {message}", path.display())]
    Malformed { path: PathBuf, message: String },
}

#[derive(Debug)]
pub struct Vendor {
    /// The name of the manifest and the folder.
    pub id: String,
    pub name: String,
    pub version: String,
    pub url: String,
    pub description: String,
    pub models: Vec<Model>,
    pub presets: Vec<Preset>,
}

/// A printer model. Values are the texts from its file.
#[derive(Debug)]
pub struct Model {
    pub name: String,
    pub fields: BTreeMap<String, String>,
    pub cover: Option<PathBuf>,
}

#[derive(Debug)]
pub struct Preset {
    pub kind: Kind,
    pub file: ConfigFile,
}

/// Reads all vendors in a directory. Problems that lose settings go to `warnings`.
///
/// Orca: PresetBundle.cpp::parse_vendor_subfiles
pub fn read(root: &Path, warnings: &mut Vec<String>) -> Result<Vec<Vendor>, SourceError> {
    let failed = |path: &Path| {
        let path = path.to_owned();
        move |source| SourceError::Io { path, source }
    };
    let mut manifests = Vec::new();
    for entry in fs::read_dir(root).map_err(failed(root))? {
        let path = entry.map_err(failed(root))?.path();
        if path.extension().is_some_and(|e| e == "json") {
            manifests.push(path);
        }
    }
    manifests.sort();
    let mut vendors = Vec::new();
    let mut unknown = BTreeMap::new();
    for path in manifests {
        let manifest = read_json(&path)?;
        // `blacklist.json` lies among the manifests.
        if manifest.contains_key("machine_model_list") {
            vendors.push(read_vendor(&path, &manifest, &mut unknown, warnings)?);
        }
    }
    warnings.extend(unknown.into_iter().map(|(key, n)| format!("{n} presets set the unknown option {key}")));
    Ok(vendors)
}

fn read_text(path: &Path) -> Result<String, SourceError> {
    fs::read_to_string(path).map_err(|source| SourceError::Io { path: path.to_owned(), source })
}

fn malformed(path: &Path, message: impl ToString) -> SourceError {
    SourceError::Malformed { path: path.to_owned(), message: message.to_string() }
}

fn read_json(path: &Path) -> Result<Map<String, Json>, SourceError> {
    let text = read_text(path)?;
    match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(Json::Object(fields)) => Ok(fields),
        Ok(_) => Err(malformed(path, "not a JSON object")),
        Err(error) => Err(malformed(path, error)),
    }
}

fn string(fields: &Map<String, Json>, key: &str) -> String {
    fields.get(key).and_then(Json::as_str).unwrap_or_default().to_owned()
}

fn read_vendor(
    path: &Path,
    manifest: &Map<String, Json>,
    unknown: &mut BTreeMap<String, usize>,
    warnings: &mut Vec<String>,
) -> Result<Vendor, SourceError> {
    let folder = path.with_extension("");
    let files = |list: &str| -> Result<Vec<(String, PathBuf)>, SourceError> {
        let entries = manifest.get(list).and_then(Json::as_array).map_or(&[][..], Vec::as_slice);
        entries
            .iter()
            .map(|entry| {
                let field = |key| entry.get(key).and_then(Json::as_str);
                match (field("name"), field("sub_path")) {
                    (Some(name), Some(file)) => Ok((name.to_owned(), folder.join(file))),
                    _ => Err(malformed(path, format!("an entry of {list} has no name or path"))),
                }
            })
            .collect()
    };

    let mut models = Vec::new();
    for (name, path) in files("machine_model_list")? {
        let fields = read_json(&path)?;
        let mut texts = BTreeMap::new();
        for (key, value) in &fields {
            let text = match value {
                Json::String(text) => text.clone(),
                Json::Array(items) => {
                    let items: Vec<_> = items.iter().filter_map(Json::as_str).collect();
                    text::join_strings(&items)
                }
                other => other.to_string(),
            };
            texts.insert(key.clone(), text);
        }
        if texts.get("nozzle_diameter").is_none_or(String::is_empty) {
            warnings.push(format!("{}: ignoring a model without nozzles", path.display()));
            continue;
        }
        let file = format!("{name}_cover.png");
        let covers = [folder.join(&file), folder.join("../../web/image/printer").join(&file)];
        let cover = covers.into_iter().find(|path| path.is_file());
        models.push(Model { name, fields: texts, cover });
    }

    let mut presets = Vec::new();
    for kind in Kind::ALL {
        for (name, path) in files(&format!("{kind}_list"))? {
            let (mut file, report) =
                ConfigFile::from_json(&read_text(&path)?).map_err(|error| malformed(&path, error))?;
            for problem in report.substituted.iter().chain(&report.invalid) {
                let (id, text) = (problem.id, &problem.text);
                warnings.push(format!("{}: unusable value for {id}: `{text}`", path.display()));
            }
            for key in report.unknown {
                *unknown.entry(key).or_default() += 1;
            }
            // A nameless file, or one named as G-code, is a template that only serves to be included.
            if file.meta.name.is_empty() || file.meta.name.contains("gcode") {
                file.meta.instantiation.get_or_insert(false);
            }
            if file.meta.name.is_empty() {
                file.meta.name = name;
            }
            presets.push(Preset { kind, file });
        }
    }
    Ok(Vendor {
        id: folder.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        name: string(manifest, "name"),
        version: string(manifest, "version"),
        url: string(manifest, "url"),
        description: string(manifest, "description"),
        models,
        presets,
    })
}
