//! PLY: polygons in text or binary, often from scanners, with colours of vertices or faces.

use rslicer_geometry::glam::Vec3;
use rslicer_mesh::Monitor;

use crate::error::{FormatError, Result, check};
use crate::number::f64_prefix;
use crate::polygon;
use crate::scene::Solid;

#[derive(Clone, Copy, PartialEq)]
enum Type {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

struct Property<'a> {
    name: &'a [u8],
    /// The type of the number of items, if it is a list.
    count: Option<Type>,
    kind: Type,
}

struct Element<'a> {
    name: &'a [u8],
    count: usize,
    properties: Vec<Property<'a>>,
}

#[derive(Clone, Copy)]
enum Encoding {
    Text,
    Little,
    Big,
}

struct Source<'a> {
    data: &'a [u8],
    encoding: Encoding,
}

fn damaged(problem: &str) -> FormatError {
    FormatError::damaged("PLY", problem)
}

impl Type {
    fn of(name: &[u8]) -> Result<Self> {
        Ok(match name {
            b"char" | b"int8" => Self::I8,
            b"uchar" | b"uint8" => Self::U8,
            b"short" | b"int16" => Self::I16,
            b"ushort" | b"uint16" => Self::U16,
            b"int" | b"int32" => Self::I32,
            b"uint" | b"uint32" => Self::U32,
            b"float" | b"float32" => Self::F32,
            b"double" | b"float64" => Self::F64,
            _ => return Err(damaged("a property has an unknown type")),
        })
    }

    /// What stands for full brightness.
    fn full(self) -> f64 {
        match self {
            Self::I8 => 127.0,
            Self::U8 => 255.0,
            Self::I16 => 32767.0,
            Self::U16 => 65535.0,
            Self::I32 | Self::U32 => 255.0,
            Self::F32 | Self::F64 => 1.0,
        }
    }
}

impl Source<'_> {
    fn next(&mut self, kind: Type) -> Option<f64> {
        if let Encoding::Text = self.encoding {
            self.data = self.data.trim_ascii_start();
            let (value, length) = f64_prefix(self.data)?;
            self.data = &self.data[length..];
            return self.data.first().is_none_or(u8::is_ascii_whitespace).then_some(value);
        }
        let is_big = matches!(self.encoding, Encoding::Big);
        macro_rules! take {
            ($type:ty) => {{
                let (bytes, rest) = self.data.split_first_chunk()?;
                self.data = rest;
                (if is_big { <$type>::from_be_bytes(*bytes) } else { <$type>::from_le_bytes(*bytes) }) as f64
            }};
        }
        Some(match kind {
            Type::I8 => take!(i8),
            Type::U8 => take!(u8),
            Type::I16 => take!(i16),
            Type::U16 => take!(u16),
            Type::I32 => take!(i32),
            Type::U32 => take!(u32),
            Type::F32 => take!(f32),
            Type::F64 => take!(f64),
        })
    }
}

fn header(data: &[u8]) -> Result<(Vec<Element<'_>>, Source<'_>)> {
    let mut rest = data;
    let mut elements: Vec<Element> = Vec::new();
    let mut encoding = None;
    let mut is_first = true;
    loop {
        let end = rest
            .iter()
            .position(|c| matches!(c, b'\n' | b'\r'))
            .ok_or_else(|| damaged("the header does not end"))?;
        let line = &rest[..end];
        let is_pair = rest[end..].starts_with(b"\r\n");
        rest = &rest[end + 1 + is_pair as usize..];
        let mut words = line.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty());
        let Some(first) = words.next() else { continue };
        if std::mem::take(&mut is_first) {
            if first != b"ply" {
                return Err(damaged("it does not start like a PLY file"));
            }
            continue;
        }
        let mut word = || words.next().ok_or_else(|| damaged("a line of the header is too short"));
        match first {
            b"format" => {
                encoding = Some(match word()? {
                    b"ascii" => Encoding::Text,
                    b"binary_little_endian" => Encoding::Little,
                    b"binary_big_endian" => Encoding::Big,
                    _ => return Err(damaged("the encoding is unknown")),
                });
            }
            b"element" => {
                let name = word()?;
                let count = std::str::from_utf8(word()?).ok().and_then(|n| n.parse().ok());
                let count = count.ok_or_else(|| damaged("the size of an element is not a number"))?;
                elements.push(Element { name, count, properties: Vec::new() });
            }
            b"property" => {
                let kind = word()?;
                let (count, kind) = match kind {
                    b"list" => (Some(Type::of(word()?)?), Type::of(word()?)?),
                    kind => (None, Type::of(kind)?),
                };
                let property = Property { name: word()?, count, kind };
                let element = elements.last_mut().ok_or_else(|| damaged("a property has no element"))?;
                element.properties.push(property);
            }
            b"end_header" => break,
            _ => {}
        }
    }
    let encoding = encoding.ok_or_else(|| damaged("the encoding is missing"))?;
    Ok((elements, Source { data: rest, encoding }))
}

pub(crate) fn read(data: &[u8], monitor: Monitor) -> Result<Solid> {
    let (elements, mut source) = header(data)?;
    let short = || damaged("the file is cut off");
    let mut vertices: Vec<Vec3> = Vec::new();
    let mut colors: Vec<Vec3> = Vec::new();
    let mut solid = Solid::default();
    let mut list: Vec<u32> = Vec::new();
    for element in &elements {
        if element.properties.is_empty() {
            continue;
        }
        let find = |names: [&str; 2]| {
            element
                .properties
                .iter()
                .position(|p| p.count.is_none() && names.iter().any(|n| n.as_bytes() == p.name))
        };
        let is_vertex = element.name == b"vertex";
        let is_face = element.name == b"face";
        let place = [["x", "x"], ["y", "y"], ["z", "z"]].map(find);
        let color = [["red", "r"], ["green", "g"], ["blue", "b"]].map(find);
        let has_color = color.iter().all(Option::is_some);
        if is_vertex && place.iter().any(Option::is_none) {
            return Err(damaged("vertices have no coordinates"));
        }
        let mut values = vec![0.0; element.properties.len()];
        for index in 0..element.count {
            if index % (1 << 16) == 0 {
                check(monitor)?;
            }
            list.clear();
            for (value, property) in values.iter_mut().zip(&element.properties) {
                let Some(count) = property.count else {
                    *value = source.next(property.kind).ok_or_else(short)?;
                    continue;
                };
                let is_polygon = is_face && matches!(property.name, b"vertex_indices" | b"vertex_index");
                for _ in 0..source.next(count).ok_or_else(short)? as u64 {
                    let item = source.next(property.kind).ok_or_else(short)?;
                    if is_polygon {
                        if !(item >= 0.0 && item < vertices.len() as f64) {
                            return Err(damaged("a face has a corner that does not exist"));
                        }
                        list.push(item as u32);
                    }
                }
            }
            let color = || {
                let channel =
                    |at: Option<usize>| at.map_or(1.0, |at| values[at] / element.properties[at].kind.full());
                Vec3::from(color.map(|at| channel(at) as f32)).clamp(Vec3::ZERO, Vec3::ONE)
            };
            if is_vertex {
                vertices.push(Vec3::from(place.map(|at| at.map_or(0.0, |at| values[at] as f32))));
                if has_color {
                    colors.push(color());
                }
            } else if is_face {
                polygon::triangles(
                    list.len(),
                    |i| vertices[list[i] as usize],
                    |triangle| {
                        let corners = triangle.map(|i| list[i] as usize);
                        solid.corners.push(corners.map(|i| vertices[i]));
                        if has_color {
                            solid.corner_colors.push([color(); 3]);
                        } else if !colors.is_empty() {
                            solid.corner_colors.push(corners.map(|i| colors[i]));
                        }
                    },
                );
            }
        }
    }
    if solid.corners.is_empty() && !vertices.is_empty() {
        return Err(FormatError::Unsupported("point clouds without faces".into()));
    }
    Ok(solid)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "element vertex 4\nproperty float x\nproperty float y\nproperty double z\nproperty uchar red\n\
        property uchar green\nproperty uchar blue\nelement edge 1\nproperty list uchar short x\n\
        element face 3\nproperty list uchar int vertex_indices\nproperty short flags\nend_header\n";
    const VERTICES: [[f64; 6]; 4] = [
        [0.0, 0.0, 0.0, 255.0, 0.0, 0.0],
        [10.0, 0.0, 0.0, 255.0, 0.0, 0.0],
        [0.0, 10.0, 0.0, 255.0, 0.0, 0.0],
        [0.0, 0.0, 10.0, 0.0, 0.0, 51.0],
    ];
    const FACES: [&[i32]; 3] = [&[0, 2, 1], &[0, 1, 3], &[1, 2, 3, 0]];

    fn text() -> Vec<u8> {
        let mut text = format!("ply\r\nformat ascii 1.0\r\ncomment x\r\n{HEADER}");
        for v in VERTICES {
            text += &(v.map(|n| n.to_string()).join(" ") + "\r\n");
        }
        text += "2 7 8\n";
        for face in FACES {
            let corners: Vec<_> = face.iter().map(|n| n.to_string()).collect();
            text += &format!("{} {} -5\n", face.len(), corners.join(" "));
        }
        text.into_bytes()
    }

    fn binary(is_big: bool) -> Vec<u8> {
        let name = if is_big { "big" } else { "little" };
        let mut data = format!("ply\nformat binary_{name}_endian 1.0\n{HEADER}").into_bytes();
        macro_rules! put {
            ($number:expr) => {
                data.extend(if is_big { $number.to_be_bytes() } else { $number.to_le_bytes() })
            };
        }
        for [x, y, z, r, g, b] in VERTICES {
            put!(x as f32);
            put!(y as f32);
            put!(z);
            data.extend([r as u8, g as u8, b as u8]);
        }
        data.push(2);
        put!(7i16);
        put!(8i16);
        for face in FACES {
            data.push(face.len() as u8);
            face.iter().for_each(|i| put!(*i));
            put!(-5i16);
        }
        data
    }

    #[test]
    fn all_encodings_give_the_same() {
        let first = read(&text(), Monitor::NONE).unwrap();
        assert_eq!(first.corners.len(), 4);
        assert_eq!(first.corners[0], [[0.0; 3], [0.0, 10.0, 0.0], [10.0, 0.0, 0.0]].map(Vec3::from));
        assert_eq!(
            first.corner_colors[1],
            [[1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 0.2]].map(Vec3::from)
        );
        for data in [binary(false), binary(true)] {
            let solid = read(&data, Monitor::NONE).unwrap();
            assert_eq!((&solid.corners, &solid.corner_colors), (&first.corners, &first.corner_colors));
        }
        assert!(first.build().is_ok());
    }

    #[test]
    fn files_that_are_cut_off_are_refused() {
        for data in [text(), binary(false)] {
            for end in (0..data.len() - 6).step_by(7) {
                assert!(read(&data[..end], Monitor::NONE).is_err());
            }
        }
        let endless = b"ply\nformat ascii 1.0\nelement vertex 99999999999999\nproperty float x\nend_header\n";
        assert!(read(endless, Monitor::NONE).is_err());
        let nothing = b"ply\nformat ascii 1.0\nelement vertex 99999999999999\nend_header\n";
        assert!(read(nothing, Monitor::NONE).is_ok_and(|solid| solid.corners.is_empty()));
    }
}
