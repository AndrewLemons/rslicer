//! OBJ: polygons as text, with colours of vertices or in a material library next to the file.

use std::fmt::Write as _;
use std::io::Write;
use std::sync::Arc;

use rslicer_config::names::clean_name;
use rslicer_geometry::glam::{Vec2, Vec3};
use rslicer_mesh::{Mesh, Monitor};
use rslicer_model::Color;
use rustc_hash::FxHashMap;

use crate::error::{FormatError, Result, check};
use crate::files::Folder;
use crate::number::push_f32;
use crate::polygon;
use crate::scene::{IMAGES_MISSING, Material, Notes, Solid};
use crate::text;

/// Marks numbers that count from the start of a chunk, until it is known how much comes before it.
const RELATIVE: i64 = 1 << 40;
/// A corner without a texture coordinate.
const NONE: i64 = i64::MAX;

#[derive(Default)]
struct Chunk<'a> {
    vertices: Vec<Vec3>,
    colors: Vec<Option<Vec3>>,
    has_colors: bool,
    uvs: Vec<Vec2>,
    /// Vertex and texture coordinate of each corner of the polygons, counted from zero.
    corners: Vec<[i64; 2]>,
    /// Where the corners of each polygon end.
    ends: Vec<u32>,
    /// Libraries, and materials with the number of polygons before them.
    libraries: Vec<&'a [u8]>,
    materials: Vec<(usize, &'a [u8])>,
}

fn read_chunk(data: &[u8]) -> Result<Chunk<'_>> {
    let bad = |problem: &str| FormatError::damaged("OBJ", problem);
    let mut chunk = Chunk::default();
    for line in text::lines(data) {
        let end = line.iter().position(u8::is_ascii_whitespace).unwrap_or(line.len());
        let (word, rest) = line.split_at(end);
        match word {
            b"v" => {
                let (position, rest) =
                    text::numbers::<3>(rest).ok_or_else(|| bad("a vertex does not have three numbers"))?;
                chunk.vertices.push(position.into());
                let color = text::numbers::<3>(rest).map(|(c, _)| Vec3::from(c).clamp(Vec3::ZERO, Vec3::ONE));
                chunk.has_colors |= color.is_some();
                chunk.colors.push(color);
            }
            b"vt" => {
                let uv = text::numbers::<2>(rest).map(|(uv, _)| uv);
                let uv = uv.or_else(|| text::numbers::<1>(rest).map(|([u], _)| [u, 0.0]));
                let [u, v] = uv.ok_or_else(|| bad("a texture coordinate is not a number"))?;
                // From the bottom up in the file.
                chunk.uvs.push(Vec2::new(u, 1.0 - v));
            }
            b"f" => {
                let index = |text: &[u8], count: usize| {
                    let number: i64 = std::str::from_utf8(text).ok()?.parse().ok()?;
                    // Negative numbers count back from what was last defined.
                    match number {
                        1..RELATIVE => Some(number - 1),
                        -0x1_0000_0000..=-1 => Some(count as i64 + number - RELATIVE),
                        _ => None,
                    }
                };
                for word in rest.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty()) {
                    if word.starts_with(b"#") {
                        break;
                    }
                    let mut numbers = word.split(|c| *c == b'/');
                    let vertex = numbers.next().and_then(|n| index(n, chunk.vertices.len()));
                    let vertex = vertex.ok_or_else(|| bad("a corner of a polygon is not a number"))?;
                    let uv = numbers.next().and_then(|n| index(n, chunk.uvs.len())).unwrap_or(NONE);
                    chunk.corners.push([vertex, uv]);
                }
                chunk.ends.push(chunk.corners.len() as u32);
            }
            b"mtllib" => chunk.libraries.push(rest.trim_ascii()),
            b"usemtl" => chunk.materials.push((chunk.ends.len(), rest.trim_ascii())),
            _ => {}
        }
    }
    Ok(chunk)
}

// Orca: OBJ.cpp::load_obj
pub(crate) fn read(data: &[u8], folder: &Folder, notes: &mut Notes, monitor: Monitor) -> Result<Solid> {
    let chunks = text::in_chunks(data, |chunk| {
        check(monitor)?;
        read_chunk(chunk)
    })?;
    let names = chunks.iter().flat_map(|chunk| &chunk.libraries);
    let mut library: FxHashMap<Vec<u8>, Material> = FxHashMap::default();
    for name in names {
        match folder.read(&String::from_utf8_lossy(name)) {
            Some(data) => read_materials(&data, folder, &mut library, notes),
            None => notes.missing(
                "The file with the materials is missing, so colors are lost",
                String::from_utf8_lossy(name),
            ),
        }
    }

    let vertices: Vec<Vec3> = chunks.iter().flat_map(|chunk| &chunk.vertices).copied().collect();
    let uvs: Vec<Vec2> = chunks.iter().flat_map(|chunk| &chunk.uvs).copied().collect();
    let has_colors = chunks.iter().any(|chunk| chunk.has_colors);
    let colors: Vec<Vec3> = match has_colors {
        true => chunks.iter().flat_map(|chunk| &chunk.colors).map(|c| c.unwrap_or(Vec3::ONE)).collect(),
        false => Vec::new(),
    };
    let mut solid = Solid::default();
    let has_images = library.values().any(|material| material.image.is_some());
    // Polygons before the first material get the first one if it is the only one, as in the reference.
    let used: Vec<&[u8]> = chunks.iter().flat_map(|c| &c.materials).map(|(_, name)| *name).collect();
    let mut numbers: FxHashMap<Vec<u8>, u32> = FxHashMap::default();
    let mut number = |name: &[u8], solid: &mut Solid| {
        if let Some(number) = numbers.get(name) {
            return *number;
        }
        solid.materials.push(library.get(name).cloned().unwrap_or_else(|| Material {
            name: clean_name(&String::from_utf8_lossy(name)),
            color: Color::rgb(255, 255, 255),
            image: None,
        }));
        numbers.insert(name.to_vec(), solid.materials.len() as u32 - 1);
        solid.materials.len() as u32 - 1
    };
    let is_single = used.windows(2).all(|pair| pair[0] == pair[1]);
    let mut name = used.first().copied().filter(|_| is_single).unwrap_or_default();
    // Known once a polygon needs it.
    let mut material = library.is_empty().then_some(0);

    let (mut vertex_base, mut uv_base) = (0i64, 0i64);
    let mut points: Vec<(u32, Option<u32>)> = Vec::new();
    for chunk in &chunks {
        let mut changes = chunk.materials.iter().peekable();
        let mut start = 0;
        for (index, end) in chunk.ends.iter().enumerate() {
            while let Some((_, next)) = changes.next_if(|(at, _)| *at <= index) {
                name = *next;
                material = library.is_empty().then_some(0);
            }
            let material = *material.get_or_insert_with(|| number(name, &mut solid));
            points.clear();
            for [vertex, uv] in &chunk.corners[start..*end as usize] {
                let absolute =
                    |index: i64, base: i64| if index < 0 { index + RELATIVE + base } else { index };
                let vertex =
                    usize::try_from(absolute(*vertex, vertex_base)).ok().filter(|v| *v < vertices.len());
                let vertex = vertex.ok_or_else(|| {
                    FormatError::damaged("OBJ", "a polygon has a corner that does not exist")
                })?;
                let uv = Some(*uv)
                    .filter(|uv| *uv != NONE)
                    .and_then(|uv| usize::try_from(absolute(uv, uv_base)).ok());
                points.push((vertex as u32, uv.filter(|uv| *uv < uvs.len()).map(|uv| uv as u32)));
            }
            start = *end as usize;
            polygon::triangles(
                points.len(),
                |i| vertices[points[i].0 as usize],
                |triangle| {
                    let corners = triangle.map(|i| points[i]);
                    solid.corners.push(corners.map(|(v, _)| vertices[v as usize]));
                    if has_colors {
                        solid.corner_colors.push(corners.map(|(v, _)| colors[v as usize]));
                    }
                    if has_images {
                        solid.uvs.push(corners.map(|(_, uv)| uv.map_or(Vec2::ZERO, |uv| uvs[uv as usize])));
                    }
                    if !library.is_empty() {
                        solid.material_of.push(material);
                    }
                },
            );
        }
        // Materials after the last polygon count for the next chunk.
        if let Some((_, next)) = changes.last() {
            name = *next;
            material = library.is_empty().then_some(0);
        }
        vertex_base += chunk.vertices.len() as i64;
        uv_base += chunk.uvs.len() as i64;
    }
    if solid.materials.len() == 1 {
        solid.material_of = Vec::new();
    }
    Ok(solid)
}

/// Reads a material library.
// Orca: objparser.cpp::mtl_parseline
fn read_materials(
    data: &[u8],
    folder: &Folder,
    library: &mut FxHashMap<Vec<u8>, Material>,
    notes: &mut Notes,
) {
    #[derive(Default)]
    struct Raw {
        ambient: Vec3,
        diffuse: Option<Vec3>,
        image: Option<String>,
    }
    let mut raw: Vec<(Vec<u8>, Raw)> = Vec::new();
    for line in text::lines(data) {
        let end = line.iter().position(u8::is_ascii_whitespace).unwrap_or(line.len());
        let (word, rest) = line.split_at(end);
        if word.eq_ignore_ascii_case(b"newmtl") {
            raw.push((rest.trim_ascii().to_vec(), Raw::default()));
        }
        let Some((_, material)) = raw.last_mut() else { continue };
        let color = || text::numbers::<3>(rest).map(|(c, _)| Vec3::from(c));
        match word {
            b"Ka" => material.ambient = color().unwrap_or_default(),
            b"Kd" => material.diffuse = color(),
            b"map_Kd" => material.image = image_name(&String::from_utf8_lossy(rest)),
            _ => {}
        }
    }
    let mut images: FxHashMap<String, Option<Arc<image::RgbaImage>>> = FxHashMap::default();
    for (name, Raw { ambient, diffuse, image }) in raw {
        let diffuse = diffuse.unwrap_or(Vec3::splat(if image.is_some() { 1.0 } else { 0.8 }));
        let sum = ambient + diffuse;
        let color = if sum.max_element() > 1.0 { diffuse } else { sum };
        let mut load = |name: &String| {
            let image = folder.image(name);
            if image.is_none() {
                notes.missing(IMAGES_MISSING, name);
            }
            image
        };
        let image = image.and_then(|name| images.entry(name).or_insert_with_key(&mut load).clone());
        let material =
            Material { name: clean_name(&String::from_utf8_lossy(&name)), color: color_of(color), image };
        library.insert(name, material);
    }
}

pub(crate) fn color_of(color: Vec3) -> Color {
    let [r, g, b] = (color.clamp(Vec3::ZERO, Vec3::ONE) * 255.0).round().to_array().map(|c| c as u8);
    Color::rgb(r, g, b)
}

/// The file name after options like `-s 1 1 1`. Names can have spaces.
fn image_name(text: &str) -> Option<String> {
    let mut rest = text.trim();
    while rest.starts_with('-') {
        let (option, after) = rest.split_once([' ', '\t'])?;
        rest = after.trim_start();
        let is_vector = matches!(option, "-o" | "-s" | "-t");
        let count = if is_vector || option == "-mm" { 3 } else { 1 };
        for index in 0..count {
            let (word, after) = rest.split_once([' ', '\t'])?;
            if (is_vector && index > 0 || index > 1) && word.parse::<f32>().is_err() {
                break;
            }
            if option == "-mm" && index == 2 {
                break;
            }
            rest = after.trim_start();
        }
    }
    Some(rest.to_owned()).filter(|name| !name.is_empty())
}

/// Writes meshes one after the other, each as an object with its name.
// Orca: TriangleMesh.cpp::its_write_obj
pub fn write_obj<'a>(
    meshes: impl IntoIterator<Item = (&'a str, &'a Mesh)>,
    mut out: impl Write,
) -> Result<()> {
    let mut base = 1u64;
    let mut text = String::new();
    for (name, mesh) in meshes {
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        writeln!(out, "o {name}")?;
        for vertices in mesh.vertices().chunks(1 << 14) {
            text.clear();
            for v in vertices {
                text.push('v');
                for number in v.to_array() {
                    text.push(' ');
                    push_f32(&mut text, number);
                }
                text.push('\n');
            }
            out.write_all(text.as_bytes())?;
        }
        for triangles in mesh.triangles().chunks(1 << 14) {
            text.clear();
            for [a, b, c] in triangles.iter().map(|t| t.map(|v| v as u64 + base)) {
                let _ = writeln!(text, "f {a} {b} {c}");
            }
            out.write_all(text.as_bytes())?;
        }
        base += mesh.vertices().len() as u64;
    }
    Ok(out.flush()?)
}
