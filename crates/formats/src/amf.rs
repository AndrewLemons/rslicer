//! AMF: XML with solids that share vertices, copies and simple colours. Can be in a ZIP archive.

use std::borrow::Cow;
use std::collections::BTreeMap;

use memchr::memmem;
use rslicer_config::names::clean_name;
use rslicer_geometry::glam::{DAffine3, DMat3, DVec3, Vec3};
use rslicer_mesh::{Mesh, Monitor};
use rslicer_model::{Color, Instance, Object, Part, Unit};

use crate::archive::Archive;
use crate::error::{FormatError, Result, check};
use crate::number::f64_prefix;
use crate::obj::color_of;
use crate::scene::{Looks, Material, Scene, Surface, origin};
use crate::xml::{Chunks, Token, Tokens, unescape};

/// How much text entities may add, unless it is in proportion to the file.
const MAX_ADDED: usize = 8 << 20;
/// Objects, volumes, materials and copies.
const MAX_ITEMS: usize = 200_000;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Other,
    Amf,
    Metadata,
    Material,
    Color,
    Object,
    Mesh,
    Vertices,
    Vertex,
    Coordinates,
    Volume,
    Triangle,
    Constellation,
    Instance,
    /// Has a value: a letter for a coordinate or colour, a digit for a corner, or an index into [`PLACE`].
    Value(u8),
}

/// What an instance can say about its place.
const PLACE: [&str; 14] = [
    "deltax",
    "deltay",
    "deltaz",
    "rx",
    "ry",
    "rz",
    "scalex",
    "scaley",
    "scalez",
    "mirrorx",
    "mirrory",
    "mirrorz",
    "scale",
    "printable",
];

#[derive(Default)]
struct Volume {
    name: String,
    material: Option<String>,
    color: Option<Vec3>,
    triangles: Vec<[u32; 3]>,
}

#[derive(Default)]
struct RawObject {
    id: String,
    name: String,
    color: Option<Vec3>,
    vertices: Vec<Vec3>,
    volumes: Vec<Volume>,
}

struct Reader {
    items: usize,
    unit: f64,
    path: Vec<Kind>,
    text: String,
    /// The type of the metadata that is being read.
    key: String,
    numbers: [f64; 3],
    corners: [Option<u32>; 3],
    material: String,
    materials: BTreeMap<String, Vec3>,
    objects: Vec<RawObject>,
    /// Objects and places in the order of the file.
    copies: Vec<(String, [Option<f64>; 14])>,
}

fn damaged(problem: &str) -> FormatError {
    FormatError::damaged("AMF", problem)
}

/// Resolves the entities that a file defines itself, which the XML reader does not know.
fn expand(data: &[u8]) -> Result<Cow<'_, [u8]>> {
    let Some(start) = memmem::find(data, b"<!DOCTYPE") else { return Ok(data.into()) };
    let head = &data[start..];
    let open = head
        .iter()
        .position(|c| matches!(c, b'[' | b'>'))
        .ok_or_else(|| damaged("the document type does not end"))?;
    let (declarations, end) = if head[open] == b'>' {
        (&head[..0], open + 1)
    } else {
        let close = memmem::find(&head[open..], b"]").map(|at| open + at);
        let close = close.ok_or_else(|| damaged("the document type does not end"))?;
        let end = head[close..].iter().position(|c| *c == b'>');
        (&head[open + 1..close], close + 1 + end.ok_or_else(|| damaged("the document type does not end"))?)
    };
    let mut entities: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    let mut limit = data.len().saturating_add(MAX_ADDED);
    let mut rest = declarations;
    while let Some(at) = memmem::find(rest, b"<!ENTITY") {
        rest = rest[at + 8..].trim_ascii_start();
        let end = rest.iter().position(u8::is_ascii_whitespace).unwrap_or(rest.len());
        let (name, after) = rest.split_at(end);
        rest = after.trim_ascii_start();
        let Some(quote) = rest.first().copied().filter(|c| matches!(c, b'"' | b'\'')) else {
            // Those in other files are never read.
            continue;
        };
        let length = memchr::memchr(quote, &rest[1..]).ok_or_else(|| damaged("an entity does not end"))?;
        // Resolved at once, so that references to later ones or to itself lead nowhere.
        let value = replaced(&rest[1..length + 1], &entities, limit)?;
        limit -= value.len();
        rest = &rest[length + 2..];
        // The first definition counts.
        entities.entry(name.to_vec()).or_insert(value);
    }
    let mut out = data[..start].to_vec();
    out.extend(replaced(&head[end..], &entities, limit)?);
    Ok(out.into())
}

fn replaced(text: &[u8], entities: &BTreeMap<Vec<u8>, Vec<u8>>, limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let mut from = 0;
    for at in memchr::memchr_iter(b'&', text) {
        // Names are short, which spares a search through the whole file for each `&`.
        let window = &text[at + 1..text.len().min(at + 256)];
        let Some(length) = memchr::memchr(b';', window) else { continue };
        let Some(value) = entities.get(&window[..length]) else { continue };
        out.extend_from_slice(&text[from..at]);
        out.extend_from_slice(value);
        from = at + length + 2;
        if out.len() > limit {
            return Err(FormatError::TooLarge("what the entities stand for".into()));
        }
    }
    out.extend_from_slice(&text[from..]);
    if out.len() > limit { Err(FormatError::TooLarge("what the entities stand for".into())) } else { Ok(out) }
}

impl Reader {
    fn start(&mut self, name: &[u8], attribute: impl Fn(&str) -> Option<String>) -> Result<()> {
        use Kind::*;
        let outer = self.path.last().copied();
        let kind = match (outer, name) {
            (None, b"amf") => {
                self.unit = match attribute("unit").as_deref().map(str::trim) {
                    Some("inch") => 25.4,
                    Some("meter") => 1000.0,
                    Some("feet" | "foot") => 304.8,
                    Some("micron" | "micrometer") => 0.001,
                    _ => 1.0,
                };
                Amf
            }
            (None, _) => return Err(damaged("it does not start like an AMF file")),
            (Some(Amf | Material | Object | Volume), b"metadata") => match attribute("type") {
                Some(key) => {
                    self.key = key;
                    Metadata
                }
                None if outer == Some(Amf) => Other,
                None => return Err(damaged("metadata has no type")),
            },
            (Some(Amf), b"material") => {
                self.material = attribute("id").unwrap_or_default();
                Material
            }
            (Some(Material | Object | Volume), b"color") => {
                self.numbers = [0.0; 3];
                Color
            }
            (Some(Amf), b"object") => {
                let id = attribute("id").ok_or_else(|| damaged("an object has no number"))?;
                self.objects.push(RawObject { id, ..RawObject::default() });
                Object
            }
            (Some(Object), b"mesh") => Mesh,
            (Some(Mesh), b"vertices") => Vertices,
            (Some(Vertices), b"vertex") => {
                self.numbers = [0.0; 3];
                Vertex
            }
            (Some(Vertex), b"coordinates") => Coordinates,
            (Some(Mesh), b"volume") => {
                let volume = self::Volume { material: attribute("materialid"), ..Default::default() };
                self.object()?.volumes.push(volume);
                Volume
            }
            (Some(Volume), b"triangle") => {
                self.corners = [None; 3];
                Triangle
            }
            (Some(Amf), b"constellation") => Constellation,
            (Some(Constellation), b"instance") => {
                let id = attribute("objectid").ok_or_else(|| damaged("an instance has no object"))?;
                self.copies.push((id, [None; 14]));
                Instance
            }
            (Some(Instance), name) => {
                PLACE.iter().position(|p| p.as_bytes() == name).map_or(Other, |index| Value(index as u8))
            }
            (Some(Coordinates), [letter @ b'x'..=b'z']) => Value(letter - b'x'),
            (Some(Color), b"r") => Value(0),
            (Some(Color), b"g") => Value(1),
            (Some(Color), b"b") => Value(2),
            (Some(Triangle), [b'v', digit @ b'1'..=b'3']) => Value(digit - b'1'),
            _ => Other,
        };
        if matches!(kind, Object | Volume | Material | Instance) {
            self.items += 1;
            if self.items > MAX_ITEMS {
                return Err(FormatError::TooLarge("the number of objects".into()));
            }
        }
        self.path.push(kind);
        self.text.clear();
        Ok(())
    }

    fn object(&mut self) -> Result<&mut RawObject> {
        self.objects.last_mut().ok_or_else(|| damaged("the tags do not match"))
    }

    fn volume(&mut self) -> Result<&mut Volume> {
        self.object()?.volumes.last_mut().ok_or_else(|| damaged("the tags do not match"))
    }

    fn end(&mut self) -> Result<()> {
        let kind = self.path.pop().ok_or_else(|| damaged("the tags do not match"))?;
        let outer = self.path.last().copied().unwrap_or(Kind::Other);
        match kind {
            Kind::Value(index) => {
                let index = index as usize;
                let value = f64_prefix(self.text.trim().as_bytes()).map_or(0.0, |(value, _)| value);
                match outer {
                    Kind::Instance => {
                        if let Some((_, place)) = self.copies.last_mut() {
                            place[index] = Some(value).filter(|v| v.is_finite());
                        }
                    }
                    Kind::Triangle => self.corners[index] = self.text.trim().parse().ok(),
                    _ => self.numbers[index] = value,
                }
            }
            Kind::Vertex => {
                let vertex = Vec3::from(self.numbers.map(|n| n as f32));
                self.object()?.vertices.push(vertex);
            }
            Kind::Triangle => {
                let [Some(a), Some(b), Some(c)] = self.corners else {
                    return Err(damaged("a triangle lacks corners"));
                };
                self.volume()?.triangles.push([a, b, c]);
            }
            Kind::Color => {
                let color = Some(Vec3::from(self.numbers.map(|n| n as f32)));
                match outer {
                    Kind::Material => {
                        let id = self.material.clone();
                        self.materials.extend(color.map(|color| (id, color)));
                    }
                    Kind::Volume => self.volume()?.color = color,
                    _ => self.object()?.color = color,
                }
            }
            Kind::Metadata if self.key == "name" => {
                let name = self.text.trim().to_owned();
                match outer {
                    Kind::Object => self.object()?.name = name,
                    Kind::Volume => self.volume()?.name = name,
                    _ => {}
                }
            }
            _ => {}
        }
        self.text.clear();
        Ok(())
    }

    // Orca: AMF.cpp::AMFParserContext::endDocument
    fn finish(self, file: &str) -> Result<Scene> {
        let mut scene = Scene::default();
        let unit = match self.unit {
            25.4 => Unit::Inch,
            1000.0 => Unit::Meter,
            _ => Unit::Millimeter,
        };
        let scale = DAffine3::from_scale(DVec3::splat(self.unit));
        for raw in self.objects {
            let index = scene.objects.len();
            let name = &clean_name(if raw.name.is_empty() { file } else { &raw.name });
            let mut parts = Vec::with_capacity(raw.volumes.len());
            for volume in raw.volumes {
                let mesh = solid(&raw.vertices, &volume.triangles)?;
                let part_name = if volume.name.is_empty() { name } else { &volume.name };
                let mut part = Part::new(clean_name(part_name), mesh).with_transform(scale);
                part.origin = origin(index, parts.len());
                part.origin.unit = unit;
                let material = volume.material.and_then(|id| self.materials.get(&id));
                if let Some(color) = volume.color.as_ref().or(material).or(raw.color.as_ref()) {
                    let color = color_of(*color);
                    if color != Color::rgb(255, 255, 255) {
                        let material = Material { name: String::new(), color, image: None };
                        let looks = Looks { materials: vec![material], ..Looks::default() };
                        scene.surfaces.push(Surface {
                            object: index,
                            part: parts.len(),
                            looks: looks.into(),
                        });
                    }
                }
                parts.push(part);
            }
            if parts.is_empty() {
                continue;
            }
            let mut object =
                Object { name: name.to_owned(), parts: parts.into_iter().collect(), ..Object::default() };
            for (_, place) in self.copies.iter().filter(|(id, _)| *id == raw.id) {
                // One that says nothing is only there to say that the object is used.
                if place.iter().any(Option::is_some) {
                    object.instances.push(copy(place, self.unit));
                }
            }
            object.recenter_in_place();
            scene.objects.push(object);
        }
        if scene.objects.is_empty() { Err(FormatError::Empty) } else { Ok(scene) }
    }
}

fn copy(place: &[Option<f64>; 14], unit: f64) -> Instance {
    let get = |index: usize, default: f64| place[index].unwrap_or(default);
    let three = |index: usize, default: f64| DVec3::from([0, 1, 2].map(|axis| get(index + axis, default)));
    let turn = three(3, 0.0);
    let matrix =
        DMat3::from_rotation_z(turn.z) * DMat3::from_rotation_y(turn.y) * DMat3::from_rotation_x(turn.x);
    let scale = three(6, get(12, 1.0)) * three(9, 1.0);
    // Flat copies are not possible.
    let scale = DVec3::from(scale.to_array().map(|s| if s == 0.0 { 1.0 } else { s }));
    let transform =
        DAffine3 { matrix3: matrix * DMat3::from_diagonal(scale), translation: three(0, 0.0) * unit };
    Instance { plate: None, printable: get(13, 1.0) != 0.0, ..Instance::new(Default::default(), transform) }
}

/// Takes the vertices that a volume needs from those of its object.
fn solid(vertices: &[Vec3], triangles: &[[u32; 3]]) -> Result<Mesh> {
    if triangles.is_empty() {
        return Err(damaged("a volume is empty"));
    }
    let mut numbers = vec![u32::MAX; vertices.len()];
    let mut own = Vec::new();
    let mut own_triangles = Vec::with_capacity(triangles.len());
    for triangle in triangles {
        let mut corners = [0; 3];
        for (corner, vertex) in corners.iter_mut().zip(triangle) {
            let number = numbers.get_mut(*vertex as usize);
            let number = number.ok_or_else(|| damaged("a triangle has a corner that does not exist"))?;
            if *number == u32::MAX {
                *number = own.len() as u32;
                own.push(vertices[*vertex as usize]);
            }
            *corner = *number;
        }
        if corners[0] != corners[1] && corners[1] != corners[2] && corners[2] != corners[0] {
            own_triangles.push(corners);
        }
    }
    let mesh = Mesh::new(own, own_triangles)?;
    Ok(if mesh.volume() < 0.0 { mesh.flipped() } else { mesh })
}

// Orca: AMF.cpp::load_amf
pub(crate) fn read(data: &[u8], file: &str, monitor: Monitor) -> Result<Scene> {
    if data.starts_with(b"PK\x03\x04") {
        let archive = Archive::new(data.to_vec())?;
        let name = archive.names().find(|name| name.to_ascii_lowercase().ends_with(".amf"));
        let name = name.ok_or_else(|| damaged("the archive has no model"))?;
        let data = archive.read(name)?.unwrap_or_default();
        return read_xml(&data, file, monitor);
    }
    read_xml(data, file, monitor)
}

fn read_xml(data: &[u8], file: &str, monitor: Monitor) -> Result<Scene> {
    let data = expand(data)?;
    let mut reader = Reader {
        items: 0,
        unit: 1.0,
        path: Vec::new(),
        text: String::new(),
        key: String::new(),
        numbers: [0.0; 3],
        corners: [None; 3],
        material: String::new(),
        materials: BTreeMap::new(),
        objects: Vec::new(),
        copies: Vec::new(),
    };
    let mut names: Vec<Vec<u8>> = Vec::new();
    let mut has_ended = false;
    let mut chunks = Chunks::of(&data[..]);
    while let Some(chunk) = chunks.next()? {
        check(monitor)?;
        let mut tokens = Tokens::new(&chunk);
        while let Some(token) = tokens.next()? {
            match token {
                Token::Text(text) => reader.text.push_str(&unescape(text)),
                Token::Start(tag) => {
                    if has_ended || names.len() == 64 {
                        return Err(damaged("the tags do not match"));
                    }
                    let attribute = |name: &str| {
                        let mut attributes = tag.attributes.clone();
                        while let Ok(Some((key, value))) = attributes.next() {
                            if key == name.as_bytes() {
                                return Some(unescape(value).into_owned());
                            }
                        }
                        None
                    };
                    reader.start(tag.name, attribute)?;
                    if tag.is_empty {
                        reader.end()?;
                        has_ended = names.is_empty();
                    } else {
                        names.push(tag.name.to_vec());
                    }
                }
                Token::End(name) => {
                    if names.pop().as_deref() != Some(name) {
                        return Err(damaged("the tags do not match"));
                    }
                    reader.end()?;
                    has_ended = names.is_empty();
                }
            }
        }
    }
    if !has_ended {
        return Err(damaged("the file is cut off"));
    }
    reader.finish(file)
}
