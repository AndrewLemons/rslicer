//! Shows what is in files with models, how long reading takes, and copies them to other formats.
//!
//! ```sh
//! cargo run --release -p rslicer-formats --example models -- file.stl... [--to copy.obj]
//! ```

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rslicer_formats::{Contents, Format, read, write_drc, write_obj, write_stl};
use rslicer_geometry::glam::DAffine3;
use rslicer_mesh::Mesh;
use rslicer_model::Object;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let copy = files.iter().position(|arg| arg.as_os_str() == "--to").and_then(|i| files.drain(i..).nth(1));
    for file in &files {
        let start = Instant::now();
        let contents = match read(file, Default::default()) {
            Ok(contents) => contents,
            Err(error) => {
                println!("{}: {error}", file.display());
                continue;
            }
        };
        let time = start.elapsed();
        let (objects, surfaces): (Vec<Object>, _) = match contents {
            Contents::Project(project) => {
                (project.document.objects.iter().map(|o| (**o).clone()).collect(), 0)
            }
            Contents::Scene(scene) => (scene.objects, scene.surfaces.len()),
        };
        println!("{}: {surfaces} surfaces with colours, {time:.0?}", file.display());
        for object in &objects {
            let size = object.bounds(&DAffine3::IDENTITY).size();
            println!(
                "    {}: {} parts, {} triangles, {:.3} x {:.3} x {:.3} mm, {:.3} mm³",
                object.name,
                object.parts.len(),
                object.triangles(),
                size.x,
                size.y,
                size.z,
                object.volume()
            );
        }
        if let Some(copy) = &copy {
            let start = Instant::now();
            write(copy, &objects)?;
            println!("    wrote {} in {:.0?}", copy.display(), start.elapsed());
        }
    }
    Ok(())
}

fn write(path: &Path, objects: &[Object]) -> Result<(), Box<dyn std::error::Error>> {
    let meshes: Vec<&Mesh> = objects.iter().flat_map(|o| o.solids()).map(|p| &**p.mesh.mesh()).collect();
    let [first, ..] = meshes[..] else { return Ok(()) };
    let out = BufWriter::new(File::create(path)?);
    match Format::of(path) {
        Some(Format::Obj) => write_obj(meshes.iter().map(|mesh| ("part", *mesh)), out)?,
        Some(Format::Stl) => write_stl(first, out)?,
        Some(Format::Draco) => write_drc(first, 0, out)?,
        _ => return Err("only STL, OBJ and Draco can be written".into()),
    }
    Ok(())
}
