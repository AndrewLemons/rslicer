//! Reads model files.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use rslicer_formats::threemf::{Package, Project};
use rslicer_geometry::glam::Vec3;
use rslicer_mesh::Mesh;
use rslicer_model::{Object, Part};

use crate::hinted;

/// What a file holds.
pub enum Model {
    /// A project with plates, on which its objects have their places.
    Project(Box<Project>),
    Objects(Vec<Object>),
}

pub fn read(path: &Path) -> Result<Model> {
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let context = || path.display().to_string();
    if extension == "3mf" {
        let project =
            Package::open(path).with_context(context)?.project(Default::default()).with_context(context)?;
        if project.program.has_plates() {
            return Ok(Model::Project(Box::new(project)));
        }
        let objects = project.document.objects.iter().map(|o| (**o).clone()).collect();
        return Ok(Model::Objects(objects));
    }
    // TODO: these belong to `rslicer-formats`, which is being written, along with the other formats.
    let mesh = match extension.as_str() {
        "stl" => std::fs::read(path).map_err(anyhow::Error::from).and_then(|data| stl(&data)),
        "obj" => std::fs::read_to_string(path).map_err(anyhow::Error::from).and_then(|text| obj(&text)),
        _ => Err(hinted(anyhow!("not a model file that can be read"), "it can be .stl, .obj or .3mf")),
    };
    let mesh = mesh.map_err(|error| match error.downcast::<crate::Hinted>() {
        Ok(hint) => hinted(hint.error.context(context()), hint.hint),
        Err(error) => error.context(context()),
    })?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut object = Object::new(name.clone(), [Part::new(name, mesh)]);
    object.file = Some(Arc::from(path));
    Ok(Model::Objects(vec![object]))
}

fn stl(data: &[u8]) -> Result<Mesh> {
    let number = |bytes: &[u8]| bytes.first_chunk().map_or(0.0, |b| f32::from_le_bytes(*b));
    let count = data.get(80..84).and_then(|c| c.first_chunk()).map_or(0, |c| u32::from_le_bytes(*c) as usize);
    let corners: Vec<[Vec3; 3]> = if data.len() >= 84 && (data.len() - 84) / 50 >= count && !is_text(data) {
        let corner = |bytes: &[u8]| Vec3::new(number(bytes), number(&bytes[4..]), number(&bytes[8..]));
        let triangle = |t: &[u8]| [corner(&t[12..]), corner(&t[24..]), corner(&t[36..])];
        data[84..].as_chunks::<50>().0.iter().take(count).map(|t| triangle(t)).collect()
    } else {
        let text = std::str::from_utf8(data).map_err(|_| anyhow!("the file is damaged"))?;
        let lines = text.lines().filter_map(|l| l.trim_start().strip_prefix("vertex"));
        let vertices = lines.map(vertex).collect::<Result<Vec<Vec3>>>()?;
        vertices.as_chunks::<3>().0.to_vec()
    };
    checked(Mesh::from_soup(&corners)?)
}

fn is_text(data: &[u8]) -> bool {
    data.starts_with(b"solid") && data[..data.len().min(1000)].windows(5).any(|w| w == b"facet")
}

fn vertex(text: &str) -> Result<Vec3> {
    let mut numbers = text.split_ascii_whitespace().map(str::parse::<f32>);
    match (numbers.next(), numbers.next(), numbers.next()) {
        (Some(Ok(x)), Some(Ok(y)), Some(Ok(z))) => Ok(Vec3::new(x, y, z)),
        _ => bail!("`{}` is not a vertex", text.trim()),
    }
}

fn obj(text: &str) -> Result<Mesh> {
    let mut vertices = Vec::new();
    let mut corners: Vec<[Vec3; 3]> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("v ") {
            vertices.push(vertex(rest)?);
        } else if let Some(rest) = line.strip_prefix("f ") {
            let corner = |word: &str| {
                let index: i64 = word.split('/').next().and_then(|n| n.parse().ok()).unwrap_or(0);
                // Negative numbers count from the end.
                let index = if index < 0 { vertices.len() as i64 + index } else { index - 1 };
                let vertex = usize::try_from(index).ok().and_then(|i| vertices.get(i)).copied();
                vertex.with_context(|| format!("`{line}` refers to a vertex that is not there"))
            };
            let face = rest.split_ascii_whitespace().map(corner).collect::<Result<Vec<Vec3>>>()?;
            corners.extend((2..face.len()).map(|i| [face[0], face[i - 1], face[i]]));
        }
    }
    checked(Mesh::from_soup(&corners)?)
}

fn checked(mesh: Mesh) -> Result<Mesh> {
    if mesh.is_empty() {
        bail!("there is no model in the file");
    }
    Ok(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_meshes() {
        let text = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1/1 2/2 3/3 4/4\nf -4 -2 -3\n";
        assert_eq!(obj(text).unwrap().triangles().len(), 3);
        assert!(obj("v 0 0 0\nf 1 2 3").is_err());
        let text = "solid x\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet";
        assert_eq!(stl(text.as_bytes()).unwrap().triangles().len(), 1);
        let mut binary = vec![0; 84 + 50];
        binary[80] = 1;
        binary[84 + 24..84 + 28].copy_from_slice(&1f32.to_le_bytes());
        binary[84 + 40..84 + 44].copy_from_slice(&1f32.to_le_bytes());
        assert_eq!(stl(&binary).unwrap().triangles().len(), 1);
        assert!(stl(b"what is this").is_err());
    }
}
