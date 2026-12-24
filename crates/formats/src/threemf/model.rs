//! Reading the `.model` files of a 3MF package: meshes, how they are put together, and what is to be printed.

use std::io::Read;

use rslicer_config::names::clean_name;
use rslicer_geometry::glam::{DAffine3, DMat3, DVec3, Vec3};
use rslicer_mesh::{Mesh, Monitor, Paint};
use rslicer_model::Color;
use rustc_hash::FxHashMap;

use crate::error::{FormatError, Result, check};
use crate::number;
use crate::xml::{Attributes, Chunks, Tag, Token, Tokens, in_order, local, unescape};

/// Supports, seam, colour, fuzzy skin.
pub(super) const PAINTS: usize = 4;
/// Paint of texture displacement: a file has at most this many layers of it.
pub(super) const MASKS: usize = 8;

const MAX_DEPTH: usize = 64;
/// Elements of a file other than vertices, triangles and colours.
const MAX_ELEMENTS: usize = 1 << 20;

/// What a `.model` file says, not yet put together.
#[derive(Default)]
pub(super) struct ModelFile {
    pub metadata: Vec<(String, String)>,
    pub objects: FxHashMap<u32, RawObject>,
    pub items: Vec<Item>,
    /// Colours by the id of their group.
    pub colors: FxHashMap<u32, Vec<Color>>,
}

#[derive(Default)]
pub(super) struct RawObject {
    pub name: String,
    /// `model`, or something that is not printed.
    pub kind: String,
    /// Group and index of the colour of triangles without one.
    pub color: Option<(u32, u32)>,
    pub mesh: Option<RawMesh>,
    pub components: Vec<Component>,
}

pub(super) struct RawMesh {
    pub mesh: Mesh,
    pub paint: [Paint; PAINTS],
    pub masks: Vec<Paint>,
    /// Triangles that have a colour of their own: triangle, group and index.
    pub colors: Vec<(u32, Option<u32>, u32)>,
    /// How many triangles had paint that makes no sense.
    pub damaged: usize,
}

pub(super) struct Component {
    /// The file of the object, if it is another one.
    pub path: Option<String>,
    pub object: u32,
    pub transform: DAffine3,
}

pub(super) struct Item {
    pub path: Option<String>,
    pub object: u32,
    pub transform: DAffine3,
    pub is_printable: bool,
    /// What files of older versions say here about whether an object falls onto the bed.
    pub auto_drop: Option<bool>,
}

/// What a chunk of a file contains.
enum Piece {
    Vertices(Vec<Vec3>),
    Triangles(Triangles),
    Start { name: String, attributes: Vec<(String, String)>, is_empty: bool },
    End(String),
    Text(String),
}

#[derive(Default)]
struct Triangles {
    corners: Vec<[u32; 3]>,
    /// Which triangle has which paint, with the end of its text; it starts where that of the last one ended.
    marks: Vec<(u32, u8, u32)>,
    text: String,
    colors: Vec<(u32, Option<u32>, u32)>,
}

/// Reads a number between `before` and a quote.
fn quoted<T>(text: &mut &[u8], before: &[u8], read: impl Fn(&[u8]) -> Option<(T, usize)>) -> Option<T> {
    let rest = text.strip_prefix(before)?;
    let (value, length) = read(rest)?;
    *text = rest[length..].strip_prefix(b"\"")?;
    Some(value)
}

fn index_prefix(text: &[u8]) -> Option<(u32, usize)> {
    let length = text.iter().take(10).take_while(|c| c.is_ascii_digit()).count();
    number::u32(&text[..length]).map(|value| (value, length))
}

/// Reads a vertex as almost every program writes it.
fn plain_vertex(mut text: &[u8]) -> Option<(Vec3, &[u8])> {
    let x = quoted(&mut text, b"<vertex x=\"", number::f32_prefix)?;
    let y = quoted(&mut text, b" y=\"", number::f32_prefix)?;
    let z = quoted(&mut text, b" z=\"", number::f32_prefix)?;
    let text = text.strip_prefix(b" ").unwrap_or(text).strip_prefix(b"/>")?;
    Some((Vec3::new(x, y, z), text))
}

fn plain_triangle(mut text: &[u8]) -> Option<([u32; 3], &[u8])> {
    let a = quoted(&mut text, b"<triangle v1=\"", index_prefix)?;
    let b = quoted(&mut text, b" v2=\"", index_prefix)?;
    let c = quoted(&mut text, b" v3=\"", index_prefix)?;
    let text = text.strip_prefix(b" ").unwrap_or(text).strip_prefix(b"/>")?;
    Some(([a, b, c], text))
}

fn vertex(mut attributes: Attributes) -> Result<Vec3> {
    let mut position = [None; 3];
    while let Some((name, value)) = attributes.next()? {
        let axis = match name {
            b"x" => 0,
            b"y" => 1,
            b"z" => 2,
            _ => continue,
        };
        position[axis] = number::f32(value);
    }
    match position {
        [Some(x), Some(y), Some(z)] => Ok(Vec3::new(x, y, z)),
        _ => Err(FormatError::damaged("", "a vertex has no valid position")),
    }
}

impl Triangles {
    fn add(&mut self, mut attributes: Attributes) -> Result<()> {
        let triangle = self.corners.len() as u32;
        let mut corners = [None; 3];
        let (mut group, mut color) = (None, None);
        while let Some((name, value)) = attributes.next()? {
            let slot = match local(name) {
                b"v1" => {
                    corners[0] = number::u32(value);
                    continue;
                }
                b"v2" => {
                    corners[1] = number::u32(value);
                    continue;
                }
                b"v3" => {
                    corners[2] = number::u32(value);
                    continue;
                }
                b"pid" => {
                    group = number::u32(value);
                    continue;
                }
                b"p1" => {
                    color = number::u32(value);
                    continue;
                }
                // Those with `custom` are from PrusaSlicer.
                b"paint_supports" | b"custom_supports" => 0,
                b"paint_seam" | b"custom_seam" => 1,
                b"paint_color" | b"mmu_segmentation" => 2,
                b"paint_fuzzy_skin" | b"fuzzy_skin" => 3,
                name => match name.strip_prefix(b"paint_texture_").and_then(number::u32) {
                    Some(layer) if (layer as usize) < MASKS => PAINTS as u8 + layer as u8,
                    _ => continue,
                },
            };
            if !value.is_empty() {
                self.text.push_str(&unescape(value));
                self.marks.push((triangle, slot, self.text.len() as u32));
            }
        }
        if let Some(color) = color {
            self.colors.push((triangle, group, color));
        }
        let [Some(a), Some(b), Some(c)] = corners else {
            return Err(FormatError::damaged("", "a triangle has no valid corners"));
        };
        self.corners.push([a, b, c]);
        Ok(())
    }
}

fn read_chunk(text: &[u8]) -> Result<Vec<Piece>> {
    let mut pieces = Vec::new();
    let mut tokens = Tokens::new(text);
    loop {
        tokens.skip_space();
        if let Some((position, rest)) = plain_vertex(tokens.rest()) {
            match pieces.last_mut() {
                Some(Piece::Vertices(vertices)) => vertices.push(position),
                _ => pieces.push(Piece::Vertices(vec![position])),
            }
            tokens = Tokens::new(rest);
            continue;
        }
        if let Some((corners, rest)) = plain_triangle(tokens.rest()) {
            match pieces.last_mut() {
                Some(Piece::Triangles(triangles)) => triangles.corners.push(corners),
                _ => {
                    pieces.push(Piece::Triangles(Triangles { corners: vec![corners], ..Default::default() }))
                }
            }
            tokens = Tokens::new(rest);
            continue;
        }
        let Some(token) = tokens.next()? else { return Ok(pieces) };
        let owned = |text: &[u8]| String::from_utf8_lossy(text).into_owned();
        match token {
            Token::Start(tag) if local(tag.name) == b"vertex" => {
                let position = vertex(tag.attributes)?;
                match pieces.last_mut() {
                    Some(Piece::Vertices(vertices)) => vertices.push(position),
                    _ => pieces.push(Piece::Vertices(vec![position])),
                }
                if !tag.is_empty {
                    pieces.push(Piece::Start {
                        name: owned(tag.name),
                        attributes: Vec::new(),
                        is_empty: false,
                    });
                }
            }
            Token::Start(tag) if local(tag.name) == b"triangle" => {
                if !matches!(pieces.last(), Some(Piece::Triangles(_))) {
                    pieces.push(Piece::Triangles(Triangles::default()));
                }
                if let Some(Piece::Triangles(triangles)) = pieces.last_mut() {
                    triangles.add(tag.attributes)?;
                }
                if !tag.is_empty {
                    pieces.push(Piece::Start {
                        name: owned(tag.name),
                        attributes: Vec::new(),
                        is_empty: false,
                    });
                }
            }
            Token::Start(Tag { name, mut attributes, is_empty }) => {
                let mut values = Vec::new();
                while let Some((name, value)) = attributes.next()? {
                    values.push((owned(local(name)), unescape(value).into_owned()));
                }
                pieces.push(Piece::Start { name: owned(name), attributes: values, is_empty });
            }
            Token::End(name) => pieces.push(Piece::End(owned(name))),
            Token::Text(text) => pieces.push(Piece::Text(unescape(text).into_owned())),
        }
    }
}

/// Reads the twelve numbers of a transform, column by column.
pub(super) fn transform(text: &str, scale: f64) -> Option<DAffine3> {
    let mut values = [0.0; 12];
    let mut parts = text.split_ascii_whitespace();
    for value in &mut values {
        *value = number::f64(parts.next()?.as_bytes()).filter(|v| v.is_finite())?;
    }
    if parts.next().is_some() {
        return None;
    }
    let [linear @ .., x, y, z] = values;
    let linear: [f64; 9] = linear;
    Some(DAffine3 { matrix3: DMat3::from_cols_array(&linear), translation: DVec3::new(x, y, z) * scale })
}

/// Follows the elements of a file.
struct Reader {
    file: ModelFile,
    /// Millimetres in a unit of the file.
    scale: f64,
    open: Vec<String>,
    object: Option<(u32, RawObject)>,
    vertices: Vec<Vec3>,
    triangles: Triangles,
    metadata: Option<(String, String)>,
    group: Option<u32>,
    /// Objects, components, items and the like so far.
    count: usize,
}

/// Reads a file, on all processors.
pub(super) fn read(source: impl Read + Send, monitor: Monitor) -> Result<ModelFile> {
    let mut reader = Reader {
        file: ModelFile::default(),
        scale: 1.0,
        open: Vec::new(),
        object: None,
        vertices: Vec::new(),
        triangles: Triangles::default(),
        metadata: None,
        group: None,
        count: 0,
    };
    in_order(Chunks::of(source), read_chunk, |pieces| {
        check(monitor)?;
        pieces.into_iter().try_for_each(|piece| reader.take(piece))
    })?;
    if !reader.open.is_empty() {
        return Err(FormatError::damaged("", "the file ends too early"));
    }
    Ok(reader.file)
}

impl Reader {
    fn take(&mut self, piece: Piece) -> Result<()> {
        match piece {
            Piece::Vertices(vertices) if self.vertices.is_empty() => self.vertices = vertices,
            Piece::Vertices(vertices) => self.vertices.extend(vertices),
            Piece::Triangles(triangles) => self.triangles.append(triangles)?,
            Piece::Text(text) => {
                if let Some((_, value)) = &mut self.metadata {
                    value.push_str(&text);
                }
            }
            Piece::Start { name, attributes, is_empty } => {
                self.start(&name, &attributes)?;
                if is_empty {
                    self.end(&name)?;
                } else if self.open.len() == MAX_DEPTH {
                    return Err(FormatError::damaged("", "too many elements inside each other"));
                } else {
                    self.open.push(name);
                }
            }
            Piece::End(name) => {
                if self.open.pop().as_ref() != Some(&name) {
                    return Err(FormatError::damaged("", "the tags do not match"));
                }
                self.end(&name)?;
            }
        }
        Ok(())
    }

    fn start(&mut self, name: &str, attributes: &[(String, String)]) -> Result<()> {
        let get =
            |name: &str| attributes.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
        let id = |name: &str| get(name).and_then(|text| number::u32(text.trim().as_bytes()));
        let placed = |scale| match get("transform") {
            None => Ok(DAffine3::IDENTITY),
            Some(text) => {
                transform(text, scale).ok_or_else(|| FormatError::damaged("", "a transform is not valid"))
            }
        };
        match local(name.as_bytes()) {
            b"model" => {
                self.scale = match get("unit").unwrap_or("millimeter") {
                    "micron" => 0.001,
                    "centimeter" => 10.0,
                    "inch" => 25.4,
                    "foot" => 304.8,
                    "meter" => 1000.0,
                    _ => 1.0,
                }
            }
            b"metadata" => self.metadata = get("name").map(|name| (name.to_owned(), String::new())),
            b"object" => {
                let id = id("id").ok_or_else(|| FormatError::damaged("", "an object has no id"))?;
                if self.object.is_some() || self.file.objects.contains_key(&id) {
                    return Err(FormatError::damaged("", format!("there is more than one object {id}")));
                }
                let object = RawObject {
                    name: clean_name(get("name").unwrap_or_default()),
                    kind: get("type").unwrap_or("model").to_owned(),
                    color: number_pair(get("pid"), get("pindex")),
                    ..Default::default()
                };
                self.object = Some((id, object));
            }
            b"component" => {
                let object =
                    id("objectid").ok_or_else(|| FormatError::damaged("", "a component has no object"))?;
                let component = Component {
                    path: get("path").map(str::to_owned),
                    object,
                    transform: placed(self.scale)?,
                };
                if let Some((_, object)) = &mut self.object {
                    object.components.push(component);
                }
            }
            b"item" => {
                let object =
                    id("objectid").ok_or_else(|| FormatError::damaged("", "a build item has no object"))?;
                self.file.items.push(Item {
                    path: get("path").map(str::to_owned),
                    object,
                    transform: placed(self.scale)?,
                    is_printable: get("printable").is_none_or(|value| value.trim() != "0"),
                    auto_drop: get("auto_drop").map(|value| value.trim() != "0"),
                });
            }
            b"colorgroup" | b"basematerials" => {
                self.group = id("id");
                if let Some(group) = self.group {
                    self.file.colors.entry(group).or_default();
                }
            }
            b"color" | b"base" => {
                let color = get("color").or(get("displaycolor")).and_then(Color::parse);
                if let Some(colors) = self.group.and_then(|group| self.file.colors.get_mut(&group)) {
                    colors.push(color.unwrap_or(Color::rgb(255, 255, 255)));
                }
            }
            _ => {}
        }
        self.count += !matches!(local(name.as_bytes()), b"color" | b"base") as usize;
        match self.count > MAX_ELEMENTS {
            true => Err(FormatError::TooLarge("the list of objects".into())),
            false => Ok(()),
        }
    }

    fn end(&mut self, name: &str) -> Result<()> {
        match local(name.as_bytes()) {
            b"metadata" => self.file.metadata.extend(self.metadata.take()),
            b"colorgroup" | b"basematerials" => self.group = None,
            b"mesh" => {
                let mut vertices = std::mem::take(&mut self.vertices);
                let triangles = std::mem::take(&mut self.triangles);
                if self.scale != 1.0 {
                    vertices.iter_mut().for_each(|v| *v = (v.as_dvec3() * self.scale).as_vec3());
                }
                if let Some((_, object)) = &mut self.object {
                    object.mesh = Some(triangles.with_vertices(vertices)?);
                }
            }
            b"object" => {
                if let Some((id, object)) = self.object.take() {
                    self.file.objects.insert(id, object);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn number_pair(first: Option<&str>, second: Option<&str>) -> Option<(u32, u32)> {
    let read = |text: &str| number::u32(text.trim().as_bytes());
    Some((read(first?)?, second.and_then(read).unwrap_or(0)))
}

impl Triangles {
    fn append(&mut self, more: Self) -> Result<()> {
        if self.corners.is_empty() {
            *self = more;
            return Ok(());
        }
        let first = self.corners.len() as u32;
        let start = self.text.len() as u32;
        // Paint fills at most a few digits for most triangles; a file that needs 32 bits for them all is not sensible.
        if self.text.len() + more.text.len() > u32::MAX as usize || self.corners.len() > u32::MAX as usize / 2
        {
            return Err(FormatError::TooLarge("the mesh".into()));
        }
        self.corners.extend(more.corners);
        self.marks.extend(
            more.marks.into_iter().map(|(triangle, slot, end)| (first + triangle, slot, start + end)),
        );
        self.text.push_str(&more.text);
        self.colors
            .extend(more.colors.into_iter().map(|(triangle, group, color)| (first + triangle, group, color)));
        Ok(())
    }

    fn with_vertices(self, vertices: Vec<Vec3>) -> Result<RawMesh> {
        let mesh = Mesh::new(vertices, self.corners)?;
        let mut paint = vec![Paint::default(); PAINTS];
        let (mut start, mut damaged) = (0, 0);
        for (triangle, slot, end) in self.marks {
            let text = &self.text[start..end as usize];
            start = end as usize;
            let slot = slot as usize;
            if paint.len() <= slot {
                paint.resize(slot + 1, Paint::default());
            }
            damaged += paint[slot].set_hex(triangle, text).is_err() as usize;
        }
        let masks = paint.split_off(PAINTS);
        let paint = paint.try_into().unwrap_or_default();
        Ok(RawMesh { mesh, paint, masks, colors: self.colors, damaged })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<ModelFile> {
        super::read(text.as_bytes(), Monitor::NONE)
    }

    fn model(body: &str) -> String {
        format!("<?xml version=\"1.0\"?><model unit=\"inch\">{body}</model>")
    }

    #[test]
    fn meshes_have_paint_and_units() {
        let text = model(
            "<metadata name=\"T\">a &amp; b</metadata><resources><m:colorgroup id=\"9\"><m:color color=\"#FF0000\"/>\
            </m:colorgroup><object id=\"4\" pid=\"9\" pindex=\"0\"><mesh><vertices><vertex x=\"1\" y=\"0\" z=\"0\"/>\
            <vertex z='0' y='1' x='0' /><vertex x=\"0\" y=\"0\" z=\"-1e1\"></vertex></vertices><triangles>\
            <triangle v1=\"0\" v2=\"1\" v3=\"2\"/><triangle v1=\"0\" v2=\"2\" v3=\"1\" paint_color=\"8\" p1=\"0\"/>\
            <triangle v1=\"0\" v2=\"2\" v3=\"1\" slic3rpe:custom_supports=\"4\" paint_texture_1=\"4\" paint_seam=\"x\"/>\
            </triangles></mesh></object></resources><build><item objectid=\"4\" transform=\"1 0 0 0 1 0 0 0 1 1 2 3\"/>\
            </build>",
        );
        let file = read(&text).unwrap();
        assert_eq!(file.metadata, [("T".to_owned(), "a & b".to_owned())]);
        let object = &file.objects[&4];
        assert_eq!(object.color, Some((9, 0)));
        let mesh = object.mesh.as_ref().unwrap();
        assert_eq!(mesh.mesh.vertices(), [Vec3::X * 25.4, Vec3::Y * 25.4, Vec3::Z * -254.0]);
        assert_eq!(mesh.mesh.triangles().len(), 3);
        assert_eq!(mesh.paint[2].hex(1).as_deref(), Some("8"));
        assert_eq!(mesh.paint[0].hex(2).as_deref(), Some("4"));
        assert_eq!(mesh.masks[1].hex(2).as_deref(), Some("4"));
        assert!(mesh.paint[1].is_empty());
        assert_eq!(mesh.colors, [(1, None, 0)]);
        assert_eq!(file.items[0].transform.translation, DVec3::new(1.0, 2.0, 3.0) * 25.4);
        assert_eq!(file.colors[&9], [Color::rgb(255, 0, 0)]);
    }

    #[test]
    fn invalid_geometry_is_refused() {
        let mesh = |vertex: &str, triangle: &str| {
            let vertex = format!("<vertex x=\"0\" y=\"0\" z=\"0\"/>{vertex}");
            let mesh = format!("<vertices>{vertex}</vertices><triangles>{triangle}</triangles>");
            read(&model(&format!("<resources><object id=\"1\"><mesh>{mesh}</mesh></object></resources>")))
        };
        assert!(mesh("", "<triangle v1=\"0\" v2=\"0\" v3=\"0\"/>").is_ok());
        assert!(mesh("", "<triangle v1=\"0\" v2=\"0\" v3=\"1\"/>").is_err());
        assert!(mesh("", "<triangle v1=\"0\" v2=\"0\" v3=\"-1\"/>").is_err());
        assert!(mesh("", "<triangle v1=\"0\" v2=\"0\"/>").is_err());
        assert!(mesh("<vertex x=\"1\" y=\"nan\" z=\"0\"/>", "").is_err());
        assert!(mesh("<vertex x=\"1\" y=\"1e99\" z=\"0\"/>", "").is_err());
        assert!(mesh("<vertex x=\"1\" z=\"0\"/>", "").is_err());
        assert!(read(&model("<build><item objectid=\"1\" transform=\"1 2\"/></build>")).is_err());
        assert!(read("<model>").is_err());
    }
}
