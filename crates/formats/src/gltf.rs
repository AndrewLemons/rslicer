//! glTF 2 and its binary form GLB: scenes of the web and of games, with materials.
//!
//! The up axis is Y there and Z here, so that models are turned. Lengths should be in metres, but few models for printing
//! follow that. The numbers stay as they are; `rslicer_model::edit::guess_unit` finds models that are tiny because of it.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use image::RgbaImage;
use rayon::prelude::*;
use rslicer_config::names::clean_name;
use rslicer_geometry::glam::{DAffine3, DMat3, DMat4, DQuat, DVec3, Vec2, Vec3, Vec4};
use rslicer_mesh::Monitor;
use rslicer_model::{Color, SharedMesh};
use serde::Deserialize;

use crate::drc;
use crate::error::{FormatError, Result, check};
use crate::files::Folder;
use crate::scene::{Body, Group, IMAGES_MISSING, Looks, Material, Notes, Solid};

/// Extensions that change geometry and are known here, or that do not matter to it.
const KNOWN: [&str; 5] =
    [DRACO, "KHR_mesh_quantization", "KHR_texture_transform", "KHR_lights_punctual", "KHR_animation_pointer"];
/// What any file may have. Beyond that it is limited by its size.
const MIN_CORNERS: usize = 3 << 19;
const DRACO: &str = "KHR_draco_mesh_compression";

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Root {
    asset: Asset,
    extensions_required: Vec<String>,
    scene: Option<usize>,
    scenes: Vec<SceneNodes>,
    nodes: Vec<Node>,
    meshes: Vec<MeshInfo>,
    accessors: Vec<Accessor>,
    buffer_views: Vec<View>,
    buffers: Vec<Buffer>,
    materials: Vec<MaterialInfo>,
    textures: Vec<Texture>,
    images: Vec<Image>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Asset {
    version: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SceneNodes {
    nodes: Vec<usize>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Node {
    name: String,
    children: Vec<usize>,
    mesh: Option<usize>,
    matrix: Option<[f64; 16]>,
    translation: Option<[f64; 3]>,
    rotation: Option<[f64; 4]>,
    scale: Option<[f64; 3]>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct MeshInfo {
    name: String,
    primitives: Vec<Primitive>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Primitive {
    attributes: BTreeMap<String, usize>,
    indices: Option<usize>,
    material: Option<usize>,
    mode: Option<u32>,
    extensions: PrimitiveExtensions,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PrimitiveExtensions {
    #[serde(rename = "KHR_draco_mesh_compression")]
    draco: Option<Draco>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Draco {
    buffer_view: usize,
    attributes: BTreeMap<String, u32>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Accessor {
    buffer_view: Option<usize>,
    byte_offset: usize,
    component_type: u32,
    normalized: bool,
    count: usize,
    #[serde(rename = "type")]
    shape: String,
    sparse: Option<Sparse>,
}

#[derive(Deserialize)]
struct Sparse {
    count: usize,
    indices: SparsePart,
    values: SparsePart,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SparsePart {
    buffer_view: usize,
    #[serde(default)]
    byte_offset: usize,
    #[serde(default)]
    component_type: u32,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct View {
    buffer: usize,
    byte_offset: usize,
    byte_length: usize,
    byte_stride: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Buffer {
    uri: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct MaterialInfo {
    name: String,
    pbr_metallic_roughness: Surface,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Surface {
    base_color_factor: Option<[f32; 4]>,
    base_color_texture: Option<TextureUse>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct TextureUse {
    index: usize,
    tex_coord: u32,
    extensions: TextureExtensions,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TextureExtensions {
    #[serde(rename = "KHR_texture_transform")]
    transform: Option<TextureTransform>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct TextureTransform {
    offset: Option<[f32; 2]>,
    rotation: f32,
    scale: Option<[f32; 2]>,
    tex_coord: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Texture {
    source: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Image {
    uri: Option<String>,
    buffer_view: Option<usize>,
}

fn damaged(problem: impl Into<String>) -> FormatError {
    FormatError::damaged("glTF", problem)
}

fn missing(what: &str) -> FormatError {
    damaged(format!("{what} does not exist"))
}

struct File<'a> {
    root: Root,
    buffers: Vec<Cow<'a, [u8]>>,
    size: usize,
    /// Corners that may still be read. Many primitives can share the same data.
    corners: AtomicUsize,
}

/// Splits a GLB file into its description and data.
fn parts(data: &[u8]) -> Result<(&[u8], Option<&[u8]>)> {
    let Some(rest) = data.strip_prefix(b"glTF") else { return Ok((data, None)) };
    let (mut json, mut binary) = (None, None);
    let number = |bytes: &[u8]| bytes.first_chunk().map(|b| u32::from_le_bytes(*b));
    if number(rest) != Some(2) {
        return Err(FormatError::Unsupported("versions of glTF other than 2".into()));
    }
    let mut rest = rest.get(8..).unwrap_or_default();
    while let (Some(length), Some(kind)) = (number(rest), rest.get(4..8)) {
        let end = 8 + length as usize;
        let chunk = rest.get(8..end).ok_or_else(|| damaged("the file is cut off"))?;
        match kind {
            b"JSON" => json = json.or(Some(chunk)),
            b"BIN\0" => binary = binary.or(Some(chunk)),
            _ => {}
        }
        rest = rest.get(end..).unwrap_or_default();
    }
    Ok((json.ok_or_else(|| damaged("the description is missing"))?, binary))
}

/// Reads what an address refers to: data in the address itself, or a file in the folder.
fn load(uri: &str, folder: &Folder) -> Option<Vec<u8>> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (kind, data) = rest.split_once(',')?;
        return if kind.ends_with(";base64") { base64(data) } else { Some(unescape(data)) };
    }
    if uri.contains("://") {
        return None;
    }
    folder.read(&String::from_utf8(unescape(uri)).ok()?)
}

fn unescape(uri: &str) -> Vec<u8> {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |at: usize| bytes.get(at).and_then(|c| (*c as char).to_digit(16));
        match (bytes[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            (c, ..) => {
                out.push(c);
                at += 1;
            }
        }
    }
    out
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        bits = bits << 6 | value as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

impl File<'_> {
    fn view(&self, index: usize) -> Result<(&[u8], Option<usize>)> {
        let view = self.root.buffer_views.get(index).ok_or_else(|| missing("a view"))?;
        let buffer = self.buffers.get(view.buffer).ok_or_else(|| missing("a buffer"))?;
        let end = view.byte_offset.checked_add(view.byte_length);
        let data = end.and_then(|end| buffer.get(view.byte_offset..end));
        Ok((data.ok_or_else(|| damaged("a buffer is too short"))?, view.byte_stride.filter(|s| *s > 0)))
    }

    /// Reads items with `N` numbers. Those that the file does not have are one.
    fn items<const N: usize>(
        data: &[u8],
        stride: Option<usize>,
        count: usize,
        (kind, width): (u32, usize),
        normalized: bool,
    ) -> Result<Vec<[f32; N]>> {
        let size = match kind {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return Err(damaged("the type of an accessor is unknown")),
        };
        let stride = stride.unwrap_or(size * width);
        let needed =
            count.checked_sub(1).map_or(Some(0), |n| n.checked_mul(stride)?.checked_add(size * width));
        if needed.is_none_or(|needed| needed > data.len()) {
            return Err(damaged("an accessor reaches beyond its data"));
        }
        let number = |at: usize| {
            let bytes = &data[at..at + size];
            let (value, full) = match (kind, bytes) {
                (5120, [a]) => (*a as i8 as f32, 127.0),
                (5121, [a]) => (*a as f32, 255.0),
                (5122, [a, b]) => (i16::from_le_bytes([*a, *b]) as f32, 32767.0),
                (5123, [a, b]) => (u16::from_le_bytes([*a, *b]) as f32, 65535.0),
                (5125, [a, b, c, d]) => (u32::from_le_bytes([*a, *b, *c, *d]) as f32, 1.0),
                (_, [a, b, c, d]) => return f32::from_le_bytes([*a, *b, *c, *d]),
                _ => return 0.0,
            };
            if normalized { (value / full).max(-1.0) } else { value }
        };
        let item =
            |i: usize| std::array::from_fn(|c| if c < width { number(i * stride + c * size) } else { 1.0 });
        Ok((0..count).map(item).collect())
    }

    fn floats<const N: usize>(&self, index: usize) -> Result<Vec<[f32; N]>> {
        let accessor = self.root.accessors.get(index).ok_or_else(|| missing("an accessor"))?;
        let width = match accessor.shape.as_str() {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            _ => return Err(damaged("the shape of an accessor is unknown")),
        };
        let kind = (accessor.component_type, width);
        let mut items = match accessor.buffer_view {
            Some(view) => {
                let (data, stride) = self.view(view)?;
                let data = data.get(accessor.byte_offset..).unwrap_or_default();
                Self::items(data, stride, accessor.count, kind, accessor.normalized)?
            }
            // All zero, which a small file must not claim to have billions of.
            None if accessor.count > self.size => return Err(FormatError::TooLarge("an accessor".into())),
            None => vec![[0.0; N]; accessor.count],
        };
        if let Some(sparse) = &accessor.sparse {
            let part = |part: &SparsePart| {
                Ok::<_, FormatError>(self.view(part.buffer_view)?.0.get(part.byte_offset..))
            };
            let indices = part(&sparse.indices)?.unwrap_or_default();
            let indices = Self::whole(indices, None, sparse.count, sparse.indices.component_type)?;
            let values = part(&sparse.values)?.unwrap_or_default();
            let values = Self::items(values, None, sparse.count, kind, accessor.normalized)?;
            for (index, value) in indices.into_iter().zip(values) {
                *items.get_mut(index as usize).ok_or_else(|| missing("a replaced item"))? = value;
            }
        }
        Ok(items)
    }

    /// Reads numbers of vertices, which are too large for `f32`.
    fn whole(data: &[u8], stride: Option<usize>, count: usize, kind: u32) -> Result<Vec<u32>> {
        let size = match kind {
            5121 => 1,
            5123 => 2,
            5125 => 4,
            _ => return Err(damaged("indices have a wrong type")),
        };
        let stride = stride.unwrap_or(size);
        let needed = count.checked_sub(1).map_or(Some(0), |n| n.checked_mul(stride)?.checked_add(size));
        if needed.is_none_or(|needed| needed > data.len()) {
            return Err(damaged("indices reach beyond their data"));
        }
        let number = |i: usize| {
            data[i * stride..][..size].iter().rev().fold(0, |number, byte| number << 8 | *byte as u32)
        };
        Ok((0..count).map(number).collect())
    }

    fn indices(&self, index: usize) -> Result<Vec<u32>> {
        let accessor = self.root.accessors.get(index).ok_or_else(|| missing("an accessor"))?;
        let view = accessor.buffer_view.ok_or_else(|| missing("the data of indices"))?;
        let (data, stride) = self.view(view)?;
        let data = data.get(accessor.byte_offset..).unwrap_or_default();
        Self::whole(data, stride, accessor.count, accessor.component_type)
    }

    fn charge(&self, corners: usize) -> Result<()> {
        let take = |left: usize| left.checked_sub(corners);
        match self.corners.try_update(Ordering::Relaxed, Ordering::Relaxed, take) {
            Ok(_) => Ok(()),
            Err(_) => Err(FormatError::TooLarge("the geometry".into())),
        }
    }

    /// Adds the triangles of a primitive to a solid.
    fn add(&self, primitive: &Primitive, materials: &[Material], solid: &mut Solid) -> Result<()> {
        let mode = primitive.mode.unwrap_or(4);
        // Points and lines have no volume.
        if !(4..=6).contains(&mode) {
            return Ok(());
        }
        let info = primitive.material.map(|index| {
            let known = self.root.materials.get(index).zip(materials.get(index));
            known.ok_or_else(|| missing("a material"))
        });
        let info = info.transpose()?;
        let image_use = info.filter(|(_, m)| m.image.is_some());
        let image_use =
            image_use.and_then(|(info, _)| info.pbr_metallic_roughness.base_color_texture.as_ref());
        let transform = image_use.and_then(|image| image.extensions.transform.as_ref());
        let set = image_use.map(|image| transform.and_then(|t| t.tex_coord).unwrap_or(image.tex_coord));
        let uv_name = set.map(|set| format!("TEXCOORD_{set}"));

        let positions: Vec<Vec3>;
        let mut uvs: Vec<Vec2> = Vec::new();
        let mut colors: Vec<Vec3> = Vec::new();
        let order: Vec<u32>;
        if let Some(draco) = &primitive.extensions.draco {
            let mesh = drc::decode(self.view(draco.buffer_view)?.0)?;
            let find =
                |name: &str| draco.attributes.get(name).and_then(|id| mesh.attribute_by_unique_id(*id));
            let position = find("POSITION").ok_or_else(|| damaged("there are no positions"))?;
            positions = drc::values::<3>(&mesh, position)?.into_iter().map(Vec3::from).collect();
            if let Some(uv) = uv_name.as_deref().and_then(find) {
                uvs = drc::uvs(&mesh, uv)?;
            }
            order = drc::triangles(&mesh)?.into_flattened();
            // Compressed corners take a part of a byte.
            self.charge(order.len() / 3)?;
        } else {
            let find = |name: &str| primitive.attributes.get(name).copied();
            let Some(position) = find("POSITION") else { return Ok(()) };
            for accessor in [Some(position), primitive.indices].into_iter().flatten() {
                self.charge(self.root.accessors.get(accessor).map_or(0, |a| a.count))?;
            }
            positions = self.floats::<3>(position)?.into_iter().map(Vec3::from).collect();
            if let Some(uv) = uv_name.as_deref().and_then(find) {
                uvs = self.floats::<2>(uv)?.into_iter().map(Vec2::from).collect();
            }
            if let Some(color) = find("COLOR_0") {
                colors = self.floats::<3>(color)?.into_iter().map(Vec3::from).collect();
            }
            order = match primitive.indices {
                Some(indices) => self.indices(indices)?,
                None => (0..positions.len() as u32).collect(),
            };
        }
        if order.iter().any(|i| *i as usize >= positions.len()) {
            return Err(damaged("a triangle has a corner that does not exist"));
        }
        if let Some(transform) = transform {
            let (scale, offset) = (transform.scale.unwrap_or([1.0; 2]), transform.offset.unwrap_or([0.0; 2]));
            let turn = Vec2::from_angle(-transform.rotation);
            uvs.iter_mut().for_each(|uv| *uv = turn.rotate(*uv * Vec2::from(scale)) + Vec2::from(offset));
        }
        let triangles: Vec<[u32; 3]> = match mode {
            4 => order.as_chunks().0.to_vec(),
            // Every other triangle of a strip is the other way round.
            5 => order
                .windows(3)
                .enumerate()
                .map(|(i, t)| if i % 2 == 0 { [t[0], t[1], t[2]] } else { [t[1], t[0], t[2]] })
                .collect(),
            _ => order.windows(2).skip(1).map(|t| [order[0], t[0], t[1]]).collect(),
        };
        let material = info.map(|(_, material)| material.clone()).unwrap_or_else(plain);
        let factor =
            info.and_then(|(info, _)| info.pbr_metallic_roughness.base_color_factor).unwrap_or([1.0; 4]);
        let factor = Vec4::from(factor).truncate();
        let count = triangles.len();
        solid.material_of.resize(solid.corners.len() + count, solid.materials.len() as u32);
        solid.materials.push(material);
        for triangle in triangles {
            let corners = triangle.map(|i| i as usize);
            solid.corners.push(corners.map(|i| positions[i]));
            solid.uvs.push(corners.map(|i| uvs.get(i).copied().unwrap_or_default()));
            solid
                .corner_colors
                .push(corners.map(|i| encode(colors.get(i).copied().unwrap_or(Vec3::ONE) * factor)));
        }
        Ok(())
    }

    fn mesh(&self, info: &MeshInfo, materials: &[Material]) -> Result<Option<(SharedMesh, Arc<Looks>)>> {
        let mut solid = Solid::default();
        for primitive in &info.primitives {
            self.add(primitive, materials, &mut solid)?;
        }
        let has_images = solid.materials.iter().any(|material| material.image.is_some());
        let is_colored = info.primitives.iter().any(|p| p.attributes.contains_key("COLOR_0"));
        if !has_images {
            solid.uvs = Vec::new();
        }
        if has_images || !is_colored {
            solid.corner_colors = Vec::new();
        }
        if solid.materials.len() < 2 {
            solid.material_of = Vec::new();
        }
        match solid.build() {
            Ok((mesh, looks)) => Ok(Some((mesh.into(), Arc::new(looks)))),
            // Helpers of a scene may be flat or empty.
            Err(FormatError::Empty) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn image(&self, info: &Image, folder: &Folder) -> Option<Arc<RgbaImage>> {
        match (&info.uri, info.buffer_view) {
            (Some(uri), _) => load(uri, folder).and_then(|data| folder.decode(&data)),
            (None, Some(view)) => folder.decode(self.view(view).ok()?.0),
            _ => None,
        }
    }
}

fn plain() -> Material {
    Material { name: String::new(), color: Color::rgb(255, 255, 255), image: None }
}

/// Colours are linear in the file.
fn encode(color: Vec3) -> Vec3 {
    let channel = |c: f32| if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    Vec3::from(color.clamp(Vec3::ZERO, Vec3::ONE).to_array().map(channel))
}

fn transform_of(node: &Node) -> Result<DAffine3> {
    let transform = match &node.matrix {
        Some(matrix) => DAffine3::from_mat4(DMat4::from_cols_array(matrix)),
        None => {
            let turn = node.rotation.map_or(DQuat::IDENTITY, DQuat::from_array);
            let turn = if turn.length_squared() > 0.0 { turn.normalize() } else { DQuat::IDENTITY };
            let scale = node.scale.map_or(DVec3::ONE, DVec3::from);
            DAffine3::from_scale_rotation_translation(
                scale,
                turn,
                node.translation.unwrap_or_default().into(),
            )
        }
    };
    if !transform.is_finite() {
        return Err(damaged("a transform is not finite"));
    }
    Ok(transform)
}

// Orca: AssimpImport.cpp::load_assimp_textured_model
pub(crate) fn read(data: &[u8], folder: &Folder, notes: &mut Notes, monitor: Monitor) -> Result<Group> {
    let (json, binary) = parts(data)?;
    let json = json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json);
    let root: Root = serde_json::from_slice(json.trim_ascii()).map_err(|error| damaged(error.to_string()))?;
    if !root.asset.version.starts_with("2.") {
        return Err(FormatError::Unsupported("versions of glTF other than 2".into()));
    }
    // Those for looks and images can be left out without changing the shape.
    let is_known =
        |name: &str| KNOWN.contains(&name) || name.contains("_materials_") || name.contains("_texture_");
    if let Some(name) = root.extensions_required.iter().find(|name| !is_known(name)) {
        return Err(FormatError::Unsupported(format!("glTF with {name}")));
    }
    let mut buffers = Vec::with_capacity(root.buffers.len());
    for (index, buffer) in root.buffers.iter().enumerate() {
        buffers.push(match &buffer.uri {
            Some(uri) => {
                Cow::Owned(load(uri, folder).ok_or_else(|| damaged(format!("buffer {index} is missing")))?)
            }
            None => Cow::Borrowed(binary.unwrap_or_default()),
        });
    }
    let size = data.len() + buffers.iter().map(|b| b.len()).sum::<usize>();
    let corners = AtomicUsize::new(size.saturating_add(MIN_CORNERS));
    let file = File { root, buffers, size, corners };
    let root = &file.root;

    // Which nodes are there, before any work is done for their meshes.
    let scene = root.scenes.get(root.scene.unwrap_or(0));
    let top: Vec<usize> = match scene {
        Some(scene) => scene.nodes.clone(),
        None => {
            let mut is_top = vec![true; root.nodes.len()];
            for child in root.nodes.iter().flat_map(|node| &node.children) {
                *is_top.get_mut(*child).ok_or_else(|| missing("a node"))? = false;
            }
            (0..root.nodes.len()).filter(|node| is_top[*node]).collect()
        }
    };
    let mut is_seen = vec![false; root.nodes.len()];
    let mut is_used = vec![false; root.meshes.len()];
    let mut placed = Vec::new();
    let mut open: Vec<_> = top.iter().rev().map(|node| (*node, DAffine3::IDENTITY)).collect();
    while let Some((index, outer)) = open.pop() {
        let node = root.nodes.get(index).ok_or_else(|| missing("a node"))?;
        if std::mem::replace(&mut is_seen[index], true) {
            return Err(damaged("a node is in more than one place"));
        }
        let transform = outer * transform_of(node)?;
        if let Some(mesh) = node.mesh {
            *is_used.get_mut(mesh).ok_or_else(|| missing("a mesh"))? = true;
            placed.push((node, mesh, transform));
        }
        open.extend(node.children.iter().rev().map(|child| (*child, transform)));
    }

    let mut images = Vec::with_capacity(root.images.len());
    for (index, info) in root.images.iter().enumerate() {
        let image = file.image(info, folder);
        if image.is_none() {
            let uri = info.uri.as_deref().filter(|uri| !uri.starts_with("data:"));
            notes.missing(IMAGES_MISSING, uri.map_or_else(|| format!("image {index}"), str::to_owned));
        }
        images.push(image);
    }
    let materials = root.materials.iter().map(|info| {
        let surface = &info.pbr_metallic_roughness;
        let texture = surface.base_color_texture.as_ref().and_then(|t| root.textures.get(t.index));
        let image = texture.and_then(|t| images.get(t.source?)?.clone());
        let color = encode(Vec4::from(surface.base_color_factor.unwrap_or([1.0; 4])).truncate());
        Material { name: clean_name(&info.name), color: crate::obj::color_of(color), image }
    });
    let materials: Vec<Material> = materials.collect();
    let meshes = root.meshes.par_iter().zip(&is_used).map(|(info, is_used)| {
        check(monitor)?;
        if *is_used { file.mesh(info, &materials) } else { Ok(None) }
    });
    let meshes: Vec<_> = meshes.collect::<Result<_>>()?;

    // Y points up in the file.
    let turn = DAffine3::from_mat3(DMat3::from_cols(DVec3::X, DVec3::Z, DVec3::NEG_Y));
    let mut all = Group { transform: turn, ..Group::default() };
    for (node, index, transform) in placed {
        let Some((mesh, looks)) = &meshes[index] else { continue };
        if transform.matrix3.determinant() == 0.0 {
            continue;
        }
        let name = if node.name.is_empty() { &root.meshes[index].name } else { &node.name };
        let body = Body { name: name.clone(), mesh: mesh.clone(), looks: looks.clone() };
        all.groups.push(Group { transform, bodies: vec![body], ..Group::default() });
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_can_hold_data() {
        let folder = Folder::new(None);
        assert_eq!(load("data:application/octet-stream;base64,SGVsbG8=", &folder).unwrap(), b"Hello");
        assert_eq!(load("data:,a%20b%2", &folder).unwrap(), b"a b%2");
        assert_eq!(load("data:;base64,?", &folder), None);
        assert_eq!(load("https://example.com/a.bin", &folder), None);
    }
}
