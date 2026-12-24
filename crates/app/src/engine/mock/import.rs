use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::engine::{EngineError, ImportedObject, JobCtx, Mesh, Values};

pub fn read(path: &Path, ctx: &JobCtx) -> Result<Vec<ImportedObject>, EngineError> {
    let bytes = std::fs::read(path).map_err(|source| EngineError::Read { path: path.into(), source })?;
    ctx.progress(0.3, "Reading");
    ctx.check()?;
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let mesh = match extension.as_str() {
        "stl" => stl(&bytes),
        "obj" => obj(&String::from_utf8_lossy(&bytes)),
        _ => Err("the demo engine reads STL and OBJ only"),
    };
    let mesh = mesh.map_err(|reason| EngineError::Format { path: path.into(), reason: reason.into() })?;
    ctx.progress(0.8, "Preparing");
    ctx.check()?;
    mesh.bvh();
    let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    Ok(vec![ImportedObject { parts: vec![(name.clone(), Arc::new(mesh))], name, changes: Values::default() }])
}

fn stl(bytes: &[u8]) -> Result<Mesh, &'static str> {
    let count = bytes.get(80..84).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let mut soup = Soup::default();
    match count {
        // Binary files may start with "solid" too, so their length decides.
        Some(count) if count > 0 && bytes.len() >= count.saturating_mul(50).saturating_add(84) => {
            for facet in bytes[84..].as_chunks::<50>().0.iter().take(count) {
                let f =
                    |at: usize| f32::from_le_bytes([facet[at], facet[at + 1], facet[at + 2], facet[at + 3]]);
                soup.triangle([12, 24, 36].map(|at| [f(at), f(at + 4), f(at + 8)]));
            }
        }
        _ => {
            let text = std::str::from_utf8(bytes).map_err(|_| "it is damaged or cut short")?;
            let mut corners = Vec::with_capacity(3);
            for line in text.lines() {
                if let Some(rest) = line.trim_start().strip_prefix("vertex") {
                    let mut numbers = rest.split_whitespace().map(|n| n.parse().unwrap_or(f32::NAN));
                    corners.push([(); 3].map(|()| numbers.next().unwrap_or(f32::NAN)));
                    if corners.len() == 3 {
                        soup.triangle([corners[0], corners[1], corners[2]]);
                        corners.clear();
                    }
                }
            }
        }
    }
    soup.finish()
}

fn obj(text: &str) -> Result<Mesh, &'static str> {
    let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("v") => {
                let mut numbers = words.map(|n| n.parse().unwrap_or(f32::NAN));
                vertices.push([(); 3].map(|()| numbers.next().unwrap_or(f32::NAN)));
            }
            Some("f") => {
                let corners: Vec<u32> = words
                    .filter_map(|w| w.split('/').next()?.parse::<i64>().ok())
                    // Negative indices count back from the latest vertex.
                    .map(|i| if i < 0 { vertices.len() as i64 + i } else { i - 1 })
                    .map(|i| u32::try_from(i).unwrap_or(u32::MAX))
                    .collect();
                triangles.extend(corners.windows(2).skip(1).map(|w| [corners[0], w[0], w[1]]));
            }
            _ => {}
        }
    }
    let mesh = Mesh::new(vertices, triangles);
    if mesh.is_empty() { Err("it contains no triangles") } else { Ok(mesh) }
}

/// Joins loose triangles at identical corners.
#[derive(Default)]
struct Soup {
    vertices: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    index: HashMap<[u32; 3], u32>,
}

impl Soup {
    fn triangle(&mut self, corners: [[f32; 3]; 3]) {
        let t = corners.map(|v| {
            // Adding zero turns -0 into 0.
            *self.index.entry(v.map(|c| (c + 0.0).to_bits())).or_insert_with(|| {
                self.vertices.push(v);
                self.vertices.len() as u32 - 1
            })
        });
        if t[0] != t[1] && t[1] != t[2] && t[2] != t[0] {
            self.triangles.push(t);
        }
    }

    fn finish(self) -> Result<Mesh, &'static str> {
        let mesh = Mesh::new(self.vertices, self.triangles);
        if mesh.is_empty() { Err("it contains no triangles") } else { Ok(mesh) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_kinds_of_stl() {
        let ascii = "solid a\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\n\
                     endloop\nendfacet\nendsolid";
        assert_eq!(stl(ascii.as_bytes()).unwrap().triangles(), [[0, 1, 2]]);
        let mut binary = b"solid but binary".to_vec();
        binary.resize(80, 0);
        binary.extend(2u32.to_le_bytes());
        for t in [[[0f32; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], [[0.0; 3], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]]
        {
            binary.extend([0; 12]);
            t.iter().flatten().for_each(|c| binary.extend(c.to_le_bytes()));
            binary.extend([0; 2]);
        }
        let mesh = stl(&binary).unwrap();
        assert_eq!((mesh.vertices().len(), mesh.triangles().len()), (4, 2));
        for broken in [&binary[..100], b"", b"\xff\xfe"] {
            assert!(stl(broken).is_err());
        }
    }

    #[test]
    fn reads_obj_polygons() {
        let mesh =
            obj("v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1/1 2/2 3/3 4/4\nf -4 -3 -2\nf 1 2 99").unwrap();
        assert_eq!(mesh.triangles(), [[0, 1, 2], [0, 2, 3], [0, 1, 2]]);
    }
}
