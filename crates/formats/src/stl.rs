//! STL: loose triangles, as text or in binary.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use memchr::memchr2_iter;
use rayon::prelude::*;
use rslicer_geometry::glam::Vec3;
use rslicer_mesh::{Mesh, Monitor};

use crate::error::{FormatError, Result, check};
use crate::number::push_f32;
use crate::text;
use crate::weld::{PIECE, Piece};

/// Bytes of a triangle: normal, corners and two that are not used.
const TRIANGLE: usize = 50;
/// Bytes before the number of triangles.
pub(crate) const HEADER: usize = 80;
/// The same for OLTP files.
pub(crate) const LONG_HEADER: usize = 256;

/// Reads the triangles. `header` is the number of bytes before their count in binary files.
// Orca: stlinit.cpp::stl_open
pub(crate) fn read(data: &[u8], header: usize, monitor: Monitor) -> Result<Vec<Piece>> {
    check(monitor)?;
    let start = header + 4;
    let body = data.get(start..).unwrap_or_default();
    let count = data.get(header..start).and_then(|c| c.first_chunk()).map_or(0, |c| u32::from_le_bytes(*c));
    // Not all binary files say how many triangles they have, and some of them start like text.
    let is_right_size = body.len() as u64 == count as u64 * TRIANGLE as u64 && count > 0;
    let is_text = !is_right_size && data[..data.len().min(start + 512)].iter().all(|c| *c < 128 && *c != 0);
    if is_text {
        let corners = read_text(data)?;
        return corners.par_chunks(PIECE).map(|corners| Piece::new(corners.iter().copied())).collect();
    }
    if !is_right_size && !body.len().is_multiple_of(TRIANGLE) && body.len() / TRIANGLE < count.max(1) as usize
    {
        return Err(FormatError::damaged("STL", "the file is cut off"));
    }
    let count = if body.len().is_multiple_of(TRIANGLE) { body.len() / TRIANGLE } else { count as usize };
    pieces(&body.as_chunks().0[..count], monitor)
}

/// Reads a binary file in parts, without holding all of it. `None` if it has another size than such files have.
pub(crate) fn read_binary(path: &Path, header: usize, monitor: Monitor) -> Result<Option<Vec<Piece>>> {
    // Opening something else can block for ever.
    if !path.metadata()?.is_file() {
        return Ok(None);
    }
    let mut file = File::open(path)?;
    let mut start = vec![0; header + 4];
    let size = file.metadata()?.len();
    if size <= start.len() as u64 {
        return Ok(None);
    }
    file.read_exact(&mut start)?;
    let count = start.last_chunk().map_or(0, |c| u32::from_le_bytes(*c)) as usize;
    if size - start.len() as u64 != count as u64 * TRIANGLE as u64 {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(count.div_ceil(PIECE));
    let mut data = Vec::new();
    for first in (0..count).step_by(AT_ONCE) {
        data.resize((count - first).min(AT_ONCE), [0; TRIANGLE]);
        file.read_exact(data.as_flattened_mut())?;
        out.append(&mut pieces(&data, monitor)?);
    }
    Ok(Some(out))
}

/// Triangles of a binary file that are held at once: 50 MB.
const AT_ONCE: usize = 16 * PIECE;

fn pieces(triangles: &[[u8; TRIANGLE]], monitor: Monitor) -> Result<Vec<Piece>> {
    let number = |bytes: &[u8]| bytes.first_chunk().map_or(0.0, |b| f32::from_le_bytes(*b));
    let corner = |bytes: &[u8]| Vec3::new(number(bytes), number(&bytes[4..]), number(&bytes[8..]));
    let read = |piece: &[[u8; TRIANGLE]]| {
        check(monitor)?;
        Piece::new(piece.iter().map(|t| [12, 24, 36].map(|at| corner(&t[at..]))))
    };
    triangles.par_chunks(PIECE).map(read).collect()
}

fn read_text(data: &[u8]) -> Result<Vec<[Vec3; 3]>> {
    let chunks = text::in_chunks(data, |chunk| {
        let mut corners = Vec::with_capacity(chunk.len() / 80);
        for at in memchr2_iter(b'v', b'V', chunk) {
            // The word can also be in the name of the solid.
            let starts_line = chunk[..at].iter().rev().find(|c| !matches!(c, b' ' | b'\t'));
            let word = chunk[at..].get(..6).is_some_and(|word| word.eq_ignore_ascii_case(b"vertex"));
            if !word || !starts_line.is_none_or(|c| matches!(c, b'\n' | b'\r')) {
                continue;
            }
            let (corner, _) = text::numbers::<3>(&chunk[at + 6..])
                .ok_or_else(|| FormatError::damaged("STL", "a vertex does not have three numbers"))?;
            corners.push(Vec3::from(corner));
        }
        Ok(corners)
    })?;
    let corners = chunks.concat();
    let (triangles, rest) = corners.as_chunks();
    if !rest.is_empty() {
        return Err(FormatError::damaged("STL", "the last triangle lacks corners"));
    }
    Ok(triangles.to_vec())
}

/// Writes a binary STL file.
// Orca: TriangleMesh.cpp::its_write_stl_binary
pub fn write_stl(mesh: &Mesh, mut out: impl Write) -> Result<()> {
    let mut header = [0; 80];
    let text = b"Binary STL by rslicer";
    header[..text.len()].copy_from_slice(text);
    out.write_all(&header)?;
    out.write_all(&(mesh.triangles().len() as u32).to_le_bytes())?;
    for start in (0..mesh.triangles().len()).step_by(WRITTEN) {
        let piece = start..mesh.triangles().len().min(start + WRITTEN);
        let mut bytes = vec![0; piece.len() * TRIANGLE];
        bytes.par_chunks_mut(TRIANGLE).zip(piece).for_each(|(bytes, triangle)| {
            let [a, b, c] = mesh.corners(triangle);
            let numbers = [mesh.normal(triangle), a, b, c].into_iter().flat_map(|v| v.to_array());
            for (bytes, number) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(numbers) {
                *bytes = number.to_le_bytes();
            }
        });
        out.write_all(&bytes)?;
    }
    Ok(out.flush()?)
}

/// Triangles that are written at once.
const WRITTEN: usize = 1 << 18;

/// Writes an STL file as text.
// Orca: TriangleMesh.cpp::its_write_stl_ascii
pub fn write_stl_text(mesh: &Mesh, name: &str, mut out: impl Write) -> Result<()> {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    writeln!(out, "solid {name}")?;
    let mut text = String::new();
    for triangle in 0..mesh.triangles().len() {
        text.clear();
        text.push_str("facet normal");
        push(&mut text, mesh.normal(triangle));
        text.push_str(" outer loop\n");
        for corner in mesh.corners(triangle) {
            text.push_str("  vertex");
            push(&mut text, corner);
        }
        let _ = writeln!(text, " endloop\nendfacet");
        out.write_all(text.as_bytes())?;
    }
    writeln!(out, "endsolid {name}")?;
    Ok(out.flush()?)
}

fn push(text: &mut String, v: Vec3) {
    for number in v.to_array() {
        text.push(' ');
        push_f32(text, number);
    }
    text.push('\n');
}
