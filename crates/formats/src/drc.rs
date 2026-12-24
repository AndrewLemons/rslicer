//! Draco: compressed triangles, on their own or in glTF.

use draco_core::decode_limits::DecodeLimits;
use draco_core::decoder_buffer::DecoderBuffer;
use draco_core::draco_types::DataType;
use draco_core::encoder_options::EncoderOptions;
use draco_core::geometry_attribute::{GeometryAttributeType, PointAttribute};
use draco_core::geometry_indices::{FaceIndex, PointIndex};
use draco_core::mesh::Mesh;
use draco_core::mesh_decoder::MeshDecoder;
use draco_core::mesh_encoder::MeshEncoder;
use rslicer_geometry::glam::{Vec2, Vec3};

use crate::error::{FormatError, Result};
use crate::scene::Solid;

fn damaged(problem: impl Into<String>) -> FormatError {
    FormatError::damaged("Draco", problem)
}

pub(crate) fn decode(data: &[u8]) -> Result<Mesh> {
    let mut mesh = Mesh::new();
    // The leanest of sensible files take more than a byte for each triangle.
    let limit = data.len() as u64 * 4 + (1 << 20);
    let limits = DecodeLimits::default();
    let limits = limits
        .with_max_points(limits.max_points.min(limit))
        .with_max_faces(limits.max_faces.min(limit))
        .with_max_decoded_bytes(limits.max_decoded_bytes.min(limit * 64));
    MeshDecoder::new()
        .decode(&mut DecoderBuffer::new(data).with_limits(limits), &mut mesh)
        .map_err(|error| damaged(error.to_string()))?;
    Ok(mesh)
}

/// The corners of each triangle as numbers of points.
pub(crate) fn triangles(mesh: &Mesh) -> Result<Vec<[u32; 3]>> {
    let count = mesh.num_points();
    let triangles = (0..mesh.num_faces()).map(|face| {
        let corners = mesh.face(FaceIndex(face as u32)).map(|point| point.0);
        // The decoder does not check this.
        corners.iter().all(|point| (*point as usize) < count).then_some(corners)
    });
    triangles.collect::<Option<_>>().ok_or_else(|| damaged("a triangle has a corner that does not exist"))
}

/// The values of an attribute for each point.
pub(crate) fn values<const N: usize>(mesh: &Mesh, attribute: &PointAttribute) -> Result<Vec<[f32; N]>> {
    let count = mesh.num_points();
    if (attribute.num_components() as usize) < N {
        return Err(damaged("an attribute has too few numbers"));
    }
    if (0..count).any(|point| attribute.mapped_index(PointIndex(point as u32)).0 as usize >= attribute.size())
    {
        return Err(damaged("a point lacks an attribute"));
    }
    Ok(attribute.read_f32s(count, N).as_chunks().0.to_vec())
}

// Orca: DRC.cpp::load_drc
pub(crate) fn read(data: &[u8]) -> Result<Solid> {
    let mesh = decode(data)?;
    let positions = mesh
        .named_attribute(GeometryAttributeType::Position)
        .ok_or_else(|| damaged("there are no positions"))?;
    let positions = values::<3>(&mesh, positions)?;
    let triangles = triangles(&mesh)?;
    let mut solid = Solid {
        corners: triangles.iter().map(|t| t.map(|i| Vec3::from(positions[i as usize]))).collect(),
        ..Solid::default()
    };
    if let Some(colors) = mesh.named_attribute(GeometryAttributeType::Color)
        && let Ok(mut colors) = values::<3>(&mesh, colors)
    {
        let is_bytes = colors.as_flattened().iter().any(|c| *c > 1.0);
        if is_bytes {
            colors.as_flattened_mut().iter_mut().for_each(|c| *c /= 255.0);
        }
        solid.corner_colors = triangles.iter().map(|t| t.map(|i| Vec3::from(colors[i as usize]))).collect();
    }
    Ok(solid)
}

/// The texture coordinates of each point, if there are any.
pub(crate) fn uvs(mesh: &Mesh, attribute: &PointAttribute) -> Result<Vec<Vec2>> {
    Ok(values::<2>(mesh, attribute)?.into_iter().map(Vec2::from).collect())
}

/// Writes a Draco file. Coordinates are rounded to `bits` binary digits within the size of the mesh; the reference uses 0 by
/// default, which keeps them exact.
// Orca: DRC.cpp::store_drc
pub fn write_drc(mesh: &rslicer_mesh::Mesh, bits: u8, mut out: impl std::io::Write) -> Result<()> {
    let count = mesh.vertices().len();
    let mut packed = Mesh::new();
    packed.set_num_points(count);
    let bytes: Vec<u8> =
        mesh.vertices().iter().flat_map(|v| v.to_array()).flat_map(f32::to_le_bytes).collect();
    let mut positions = PointAttribute::new();
    let bad = |error: draco_core::status::DracoError| damaged(error.to_string());
    positions.try_init(GeometryAttributeType::Position, 3, DataType::Float32, false, count).map_err(bad)?;
    positions.buffer_mut().data_mut()[..bytes.len()].copy_from_slice(&bytes);
    let id = packed.add_attribute(positions);
    packed.try_set_num_faces(mesh.triangles().len()).map_err(bad)?;
    packed.set_faces_from_flat_indices(mesh.triangles().as_flattened());
    let mut options = EncoderOptions::new();
    options.set_attribute_quantization(id, bits.min(30) as i32);
    let data = MeshEncoder::encode_to_vec(packed, &options).map_err(bad)?;
    Ok(out.write_all(&data)?)
}
