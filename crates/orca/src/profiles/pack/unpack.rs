//! Turns a preset library back into the files it was made from.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rslicer_config::{ConfigFile, Metadata, keys, text};
use serde_json::{Map, Value as Json, json};

use super::PackError;
use crate::kind::Kind;
use crate::profiles::assets::{Assets, Format};
use crate::profiles::library::{Library, SystemPreset, Vendor};

#[derive(Debug, thiserror::Error)]
pub enum UnpackError {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Pack(#[from] PackError),
}

/// Writes the profiles of all vendors to a directory, in the form that [`pack`](super::write::pack) reads.
pub fn unpack(library: &Library, assets: Assets, root: &Path) -> Result<(), UnpackError> {
    library.vendors().try_for_each(|vendor| unpack_vendor(library, vendor, assets, root))
}

fn write(path: &Path, data: &[u8]) -> Result<(), UnpackError> {
    let write = || {
        fs::create_dir_all(path.parent().expect("a file is in a directory"))?;
        fs::write(path, data)
    };
    write().map_err(|source| UnpackError::Io { path: path.to_owned(), source })
}

fn write_json(path: &Path, fields: Map<String, Json>) -> Result<(), UnpackError> {
    write(path, format!("{:#}\n", Json::Object(fields)).as_bytes())
}

/// A file name for a preset or model.
fn file_name(name: &str) -> String {
    name.replace(['/', '\\', ':'], "-")
}

fn unpack_vendor(library: &Library, vendor: Vendor, assets: Assets, root: &Path) -> Result<(), UnpackError> {
    let folder = root.join(vendor.id());
    let entry = |name: &str, path: &str| json!({ "name": name, "sub_path": path });
    let mut models = Vec::new();
    for model in vendor.models() {
        let mut fields = Map::new();
        let mut put = |key: &str, value: &str| fields.insert(key.into(), value.into());
        put("type", "machine_model");
        put("name", model.name());
        put("model_id", model.model_id());
        put("family", model.family());
        put("machine_tech", "FFF");
        put("nozzle_diameter", &text::join_strings(&model.variants().collect::<Vec<_>>()));
        let materials: Vec<_> = model.default_materials().map(SystemPreset::name).collect();
        put("default_materials", &text::join_strings(&materials));
        let name = file_name(model.name());
        for (key, asset) in [
            ("cover", model.cover()),
            ("bed_model", model.bed_model()),
            ("bed_texture", model.bed_texture()),
            ("hotend_model", model.hotend_model()),
        ] {
            let Some(asset) = asset else { continue };
            let (format, data) = assets.get(asset)?;
            let extension = match format {
                Format::Png => "png",
                Format::Svg => "svg",
                Format::Stl => "stl",
            };
            let file = format!("{name}_{key}.{extension}");
            write(&folder.join(&file), &data)?;
            // Covers are found by their name.
            if key != "cover" {
                put(key, &file);
            }
        }
        model.fields().for_each(|(key, value)| drop(put(key, value)));
        let path = format!("machine/{name}.json");
        write_json(&folder.join(&path), fields)?;
        models.push(entry(model.name(), &path));
    }

    let mut manifest = Map::new();
    for (key, value) in [
        ("name", vendor.name()),
        ("version", vendor.version()),
        ("url", vendor.url()),
        ("description", vendor.description()),
    ] {
        manifest.insert(key.into(), value.into());
    }
    manifest.insert("machine_model_list".into(), models.into());
    for kind in Kind::ALL {
        let mut entries = Vec::new();
        for preset in library.all(kind).filter(|preset| preset.vendor().key == vendor.key) {
            // Some presets are named like the model.
            let path = format!(
                "{kind}/{}{}.json",
                file_name(preset.name()),
                if kind == Kind::Printer { " preset" } else { "" }
            );
            write(&folder.join(&path), to_file(preset)?.to_json().as_bytes())?;
            entries.push(entry(preset.name(), &path));
        }
        manifest.insert(format!("{kind}_list"), entries.into());
    }
    write_json(&root.join(format!("{}.json", vendor.id())), manifest)
}

fn to_file(preset: SystemPreset) -> Result<ConfigFile, PackError> {
    let own_id = |preset: SystemPreset| preset.filament_id().to_owned();
    let mut config = preset.own()?;
    if let Some(parent) = preset.parent() {
        config.set(keys::BOOKKEEPING_INHERITS, parent.name().into());
    }
    let setting_id = preset.setting_id()?;
    let description = preset.description()?;
    let some = |text: String| Some(text).filter(|text| !text.is_empty());
    Ok(ConfigFile {
        meta: Metadata {
            name: preset.name().to_owned(),
            from: "system".to_owned(),
            kind: Some(preset.kind().name().to_owned()),
            setting_id: some(setting_id),
            filament_id: some(own_id(preset)).filter(|id| preset.parent().map(own_id).as_ref() != Some(id)),
            description: some(description),
            instantiation: Some(preset.is_visible()),
            include: preset.includes()?.map(|include| include.name().to_owned()).collect(),
            renamed_from: preset.stated_old_names(),
            ..Metadata::default()
        },
        config,
    })
}
