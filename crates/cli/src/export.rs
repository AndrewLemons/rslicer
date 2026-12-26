//! `rslicer export-3mf` and `rslicer export-stl`: models and projects in other formats.

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use rslicer_formats::presets::Carried;
use rslicer_formats::threemf::Export;
use rslicer_formats::write_stl;
use rslicer_geometry::glam::DAffine3;
use rslicer_mesh::Mesh;
use rslicer_model::{Object, PlateId};
use serde_json::json;

use crate::models::{self, Model, Models, Reading};
use crate::slice::{self, Input};
use crate::{hinted, print_json};

#[derive(clap::Args)]
pub struct ProjectArgs {
    #[command(flatten)]
    input: Input,
    /// The project to write.
    #[arg(long, short, value_name = "FILE.3mf")]
    output: PathBuf,
}

#[derive(clap::Args)]
pub struct StlArgs {
    /// Models, or one 3MF project.
    #[arg(required = true)]
    models: Vec<PathBuf>,
    #[command(flatten)]
    reading: Reading,
    /// The plate of a project, counted from 1.
    #[arg(long, value_name = "NUMBER")]
    plate: Option<usize>,
    /// The file to write.
    #[arg(long, short, value_name = "FILE.stl")]
    output: PathBuf,
}

/// Puts models on plates and saves them with all settings.
pub fn project(args: &ProjectArgs, as_json: bool) -> Result<()> {
    let given = args.input.settings.read()?;
    let slice::Loaded { document, chosen, .. } = slice::load(&args.input, &given, 0.0)?;
    let presets = Carried::of(&document, &chosen.libraries, given.addresses());
    let mut export = Export::new(&document, Some(&chosen.config));
    (export.presets, export.foreign) = (presets.as_ref(), chosen.foreign);
    export.save(&args.output).with_context(|| format!("cannot write {}", args.output.display()))?;
    if as_json {
        let file = args.output.display().to_string();
        return print_json(&json!({ "file": file, "plates": document.plates.len() }));
    }
    Ok(())
}

/// Joins all solid parts to one mesh.
pub fn stl(args: &StlArgs, as_json: bool) -> Result<()> {
    let mut meshes = Vec::new();
    for path in &args.models {
        match models::read(path, &args.reading)? {
            Model::Objects(Models { scene, .. }) => {
                models::tell(path, &scene.problems);
                for object in &scene.objects {
                    add(&mut meshes, object, &DAffine3::IDENTITY)?;
                }
            }
            Model::Project(project) => {
                if args.models.len() > 1 {
                    bail!("{} is a project, which has to be exported on its own", path.display());
                }
                models::tell(path, &project.problems);
                let document = &project.document;
                let plate = choose(document.plates.iter().map(|p| p.id).collect(), args.plate)?;
                for (object, copy) in document.on_plate(plate) {
                    add(&mut meshes, object, &copy.transform)?;
                }
            }
        }
    }
    let mesh = Mesh::merged(&meshes)?;
    if mesh.is_empty() {
        bail!("there is nothing to export");
    }
    let write = || -> Result<()> { Ok(write_stl(&mesh, BufWriter::new(File::create(&args.output)?))?) };
    write().with_context(|| format!("cannot write {}", args.output.display()))?;
    if as_json {
        let file = args.output.display().to_string();
        return print_json(&json!({ "file": file, "triangles": mesh.triangles().len() }));
    }
    Ok(())
}

fn add(meshes: &mut Vec<Mesh>, object: &Object, transform: &DAffine3) -> Result<()> {
    for part in object.solids() {
        meshes.push(part.mesh.mesh().transformed(&(*transform * part.transform))?);
    }
    Ok(())
}

fn choose(plates: Vec<PlateId>, number: Option<usize>) -> Result<PlateId> {
    let count = plates.len();
    match (number, &plates[..]) {
        (None, [only]) => Ok(*only),
        (None, _) => {
            Err(hinted(anyhow!("the project has {count} plates"), "choose one with --plate <NUMBER>"))
        }
        (Some(number), _) => {
            let plate = number.checked_sub(1).and_then(|i| plates.get(i)).copied();
            plate.ok_or_else(|| hinted(anyhow!("there is no plate {number}"), format!("there are {count}")))
        }
    }
}
