//! `rslicer info`: what is in model files.

use std::path::PathBuf;

use anyhow::Result;
use rslicer_config::{Lookup, keys};
use rslicer_geometry::glam::DAffine3;
use rslicer_model::Object;
use serde_json::{Value, json};

use crate::models::{self, Model, Reading};
use crate::{print_json, visible};

pub fn run(paths: &[PathBuf], reading: &Reading, as_json: bool) -> Result<()> {
    let mut files = Vec::new();
    for path in paths {
        let (objects, plates, settings, problems) = match models::read(path, reading)? {
            Model::Objects(models) => (models.scene.objects, None, None, models.scene.problems),
            Model::Project(project) => {
                let document = &project.document;
                let objects = document.objects.iter().map(|o| (**o).clone()).collect();
                let config = &project.config;
                let names = match project.presets.as_ref().map(|presets| &presets.setup) {
                    Some(setup) => json!({
                        "printer": setup.printer.preset.to_string(),
                        "process": setup.process.preset.to_string(),
                        "filaments": setup.filaments.iter().map(|one| one.preset.to_string()).collect::<Vec<_>>(),
                    }),
                    None => json!({
                        "printer": &*config.get_or_default(keys::BOOKKEEPING_PRINTER_PRESET),
                        "process": &*config.get_or_default(keys::BOOKKEEPING_PROCESS_PRESET),
                        "filaments": config.get_or_default(keys::BOOKKEEPING_FILAMENT_PRESETS).iter().map(|one| &**one).collect::<Vec<_>>(),
                    }),
                };
                (objects, Some(document.plates.len()), Some(names), project.problems)
            }
        };
        if !as_json {
            print(path, &objects, plates, settings.as_ref());
            models::tell(path, &problems);
        }
        files.push(json!({
            "file": path.display().to_string(),
            "plates": plates,
            "presets": settings,
            "problems": problems.iter().map(models::describe).collect::<Vec<_>>(),
            "objects": objects.iter().map(describe).collect::<Vec<_>>(),
        }));
    }
    if as_json { print_json(&Value::Array(files)) } else { Ok(()) }
}

fn describe(object: &Object) -> Value {
    let size = object.bounds(&DAffine3::IDENTITY).size();
    let parts = object.parts.iter().map(|part| {
        let stats = part.mesh.mesh().stats();
        json!({
            "name": part.name,
            "kind": format!("{:?}", part.kind).to_lowercase(),
            "triangles": part.mesh.mesh().triangles().len(),
            "open_edges": stats.open_edges,
        })
    });
    json!({
        "name": object.name,
        "size": size.to_array().map(|v| (v * 1e3).round() / 1e3),
        "volume": (object.volume() * 1e3).round() / 1e3,
        "triangles": object.triangles(),
        "copies": object.instances.len(),
        "parts": parts.collect::<Vec<_>>(),
    })
}

fn print(path: &std::path::Path, objects: &[Object], plates: Option<usize>, settings: Option<&Value>) {
    println!("{}", path.display());
    if let Some(plates) = plates {
        println!("  project with {plates} plate{}", if plates == 1 { "" } else { "s" });
    }
    for (kind, name) in settings.and_then(Value::as_object).into_iter().flatten() {
        let name = match name {
            Value::Array(names) => names.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
            name => name.as_str().unwrap_or_default().to_owned(),
        };
        println!("  {kind}: {}", visible(&name));
    }
    for object in objects {
        let size = object.bounds(&DAffine3::IDENTITY).size();
        println!(
            "  {}: {:.2} × {:.2} × {:.2} mm, {:.2} cm³, {} triangles",
            visible(&object.name),
            size.x,
            size.y,
            size.z,
            object.volume() / 1000.0,
            object.triangles()
        );
        for part in object.parts.iter() {
            if object.parts.len() > 1 {
                println!("    {} ({:?})", visible(&part.name), part.kind);
            }
            let open = part.mesh.mesh().stats().open_edges;
            if open > 0 {
                println!("    {open} edges have a triangle on one side only");
            }
        }
    }
}
