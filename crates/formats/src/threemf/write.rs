//! Writing projects.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Cursor, Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;

use image::{ImageFormat, ImageReader, imageops::FilterType};
use md5::{Digest, Md5};
use rslicer_config::{ConfigFile, DynamicConfig, Lookup, Metadata, keys};
use rslicer_geometry::Aabb;
use rslicer_geometry::glam::{DAffine3, DVec2};
use rslicer_mesh::{Monitor, Paint};
use rslicer_model::{
    Document, EmbeddedPreset, Object, Painting, Part, Plate, PlateGrid, PresetKind, Thumbnails,
};
use rustc_hash::FxHashMap;

use super::settings::{put, transform_text, write_object, write_plate};
use super::slice_info::{self, SliceInfo};
use super::{extras, model, native};
use crate::error::{Result, check};
use crate::names::{is_plain, plain_name};
use crate::number::push_f32;
use crate::packer::Packer;
use crate::presets::Carried;
use crate::xml::{HEADER, escape};

const MODEL_TAG: &str = "<model unit=\"millimeter\" xml:lang=\"en-US\" \
    xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\" \
    xmlns:BambuStudio=\"http://schemas.bambulab.com/package/2021\" \
    xmlns:p=\"http://schemas.microsoft.com/3dmanufacturing/production/2015/06\" requiredextensions=\"p\">\n";

const CONTENT_TYPES: &str = "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">
 <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>
 <Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>
 <Default Extension=\"png\" ContentType=\"image/png\"/>
 <Default Extension=\"jpg\" ContentType=\"image/jpeg\"/>
 <Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>
 <Default Extension=\"json\" ContentType=\"application/json\"/>
 <Default Extension=\"gcode\" ContentType=\"text/x.gcode\"/>
</Types>";

/// Metadata that always has a place in a project, even if empty.
const STANDARD_METADATA: [&str; 10] = [
    "Copyright",
    "CreationDate",
    "Description",
    "Designer",
    "DesignerCover",
    "DesignerUserId",
    "License",
    "ModificationDate",
    "Origin",
    "Title",
];

/// Metadata that says more about the user than about the model.
const PRIVATE_METADATA: [&str; 3] = ["CreationDate", "DesignerUserId", "ModificationDate"];

/// Vertices or triangles that are written as one piece, of about a megabyte.
const PIECE: usize = 20_000;

/// A project to be written.
pub struct Export<'a> {
    pub document: &'a Document,
    /// All settings of the project in one config. Without them, the file is a model with plates.
    pub settings: Option<&'a DynamicConfig>,
    /// The presets of the project for ourselves. Files for printers never get them.
    pub presets: Option<&'a Carried>,
    /// What other programs want to know about the presets.
    pub foreign: Foreign,
    /// Plates with their G-code.
    pub sliced: Vec<SlicedPlate<'a>>,
    /// Leaves out the models and plates without G-code. Such files are for printers.
    pub is_only_gcode: bool,
    /// Size of the bed if the settings do not have it.
    pub bed: Option<DVec2>,
    pub monitor: Monitor<'a>,
}

/// The presets of a project in the words of OrcaSlicer. Whoever knows those fills it in; without it, OrcaSlicer opens the
/// project with the right values and presets without names.
#[derive(Clone, Debug, Default)]
pub struct Foreign {
    /// Options that are no settings, such as the names of the presets and what they inherit. Others are ignored: the settings
    /// are those of the project, and how to reach a printer is nobody's business.
    pub options: DynamicConfig,
    /// The presets that OrcaSlicer may not have. If the project has [`presets`](Export::presets) of ours, these take the place of
    /// those that came with it.
    pub presets: Vec<EmbeddedPreset>,
}

/// The result of slicing a plate, to go with a project.
pub struct SlicedPlate<'a> {
    /// `plate` tells which plate it is, and the objects have the ids of the copies on it.
    pub info: SliceInfo,
    pub gcode: Box<dyn Read + 'a>,
    /// Where things are on the plate, in the JSON form that printers of Bambu Lab read.
    pub layout: Option<String>,
}

/// The mesh of a part, and where it goes in the file.
struct Shape<'a> {
    part: &'a Part,
    masks: &'a [Paint],
    id: u32,
}

/// An object, and how it is numbered in the file.
struct Entry<'a> {
    object: &'a Object,
    id: u32,
    /// For each part the number of its shape.
    parts: Vec<usize>,
    /// The shapes that no object before it has.
    own: std::ops::Range<usize>,
    /// Names of the files with textures.
    textures: Vec<Option<String>>,
}

impl<'a> Export<'a> {
    pub fn new(document: &'a Document, settings: Option<&'a DynamicConfig>) -> Self {
        Self {
            document,
            settings,
            presets: None,
            foreign: Foreign::default(),
            sliced: Vec::new(),
            is_only_gcode: false,
            bed: None,
            monitor: Monitor::NONE,
        }
    }

    /// Writes a file. If that fails or is cancelled, what was there before stays.
    pub fn save(self, path: &Path) -> Result<()> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let temporary = path.with_file_name(format!(".{name}.{}.part", std::process::id()));
        let result = (|| {
            let out = self.write(BufWriter::with_capacity(1 << 20, File::create(&temporary)?))?;
            out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
            Ok(std::fs::rename(&temporary, path)?)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }

    /// Writes to memory or anything else, and returns it.
    pub fn write<W: Write + Seek>(self, out: W) -> Result<W> {
        let Self { document, settings, presets, ref foreign, mut sliced, is_only_gcode, monitor, .. } = self;
        let progress = |done: f32| {
            if let Some(progress) = monitor.progress {
                progress(done);
            }
            check(monitor)
        };
        let empty = DynamicConfig::new();
        let config = settings.unwrap_or(&empty);
        let mut out = Packer::new(out)?;
        out.add("[Content_Types].xml", format!("{HEADER}{CONTENT_TYPES}").as_bytes())?;

        let objects = own_files(document);
        let objects = if is_only_gcode { Vec::new() } else { objects };
        let (entries, shapes) = number(&objects);
        let grid = PlateGrid::for_count(
            bed(config).or(self.bed).unwrap_or(DVec2::splat(200.0)),
            document.plates.len(),
        );
        for (index, entry) in entries.iter().enumerate().filter(|(_, e)| !e.own.is_empty()) {
            progress(0.6 * index as f32 / entries.len() as f32)?;
            add_meshes(&mut out, &sub_model(index), &shapes[entry.own.clone()])?;
        }
        out.add(super::MODEL, main_model(document, &entries, &shapes, &grid).as_bytes())?;
        if !entries.is_empty() {
            let own = entries.iter().enumerate().filter(|(_, e)| !e.own.is_empty());
            let targets = own.map(|(index, _)| (sub_model(index), super::MODEL_RELATION));
            out.add("3D/_rels/3dmodel.model.rels", relations(targets).as_bytes())?;
        }
        add_files(&mut out, &entries)?;

        let written: Vec<&Object> = entries.iter().map(|entry| entry.object).collect();
        for (name, text) in [
            (super::LAYER_HEIGHTS, extras::write_layer_heights(&written)),
            (super::RANGES, extras::write_ranges(&written)),
            (super::BRIM_EARS, extras::write_brim_ears(&written)),
            (super::CUTS, extras::write_cuts(&written)),
            (super::CUSTOM_GCODE, extras::write_custom_gcode(document.plates.iter().map(|p| &**p), config)),
        ] {
            if !text.is_empty() {
                out.add(name, text.as_bytes())?;
            }
        }
        if settings.is_some() {
            let text = project_settings(document, config, &foreign.options);
            out.add(super::PROJECT_SETTINGS, text.as_bytes())?;
        }
        // What came with a project of others stays in projects. Printers only get what was made here.
        if !is_only_gcode {
            let came_along = if presets.is_some() { &[][..] } else { &document.info.presets };
            add_presets(&mut out, came_along.iter().chain(&foreign.presets))?;
            if let Some(presets) = presets {
                native::add_presets(&mut out, presets)?;
                native::add_overrides(&mut out, document, &written)?;
            }
        }
        if !is_only_gcode && sliced.is_empty() {
            add_attachments(&mut out, document)?;
        }

        sliced.sort_by_key(|plate| plate.info.plate);
        let gcode: Vec<String> =
            sliced.iter().map(|p| format!("Metadata/plate_{}.gcode", p.info.plate)).collect();
        for (index, (plate, name)) in sliced.iter_mut().zip(&gcode).enumerate() {
            progress(0.7 + 0.3 * index as f32 / gcode.len() as f32)?;
            let mut gcode = Hashed { source: &mut plate.gcode, monitor, hash: Md5::new() };
            out.add_stream(name, &mut gcode)?;
            let hash: String = gcode.hash.finalize().iter().map(|byte| format!("{byte:02X}")).collect();
            out.add(&format!("{name}.md5"), hash.as_bytes())?;
            if let Some(layout) = &plate.layout {
                out.add(&format!("Metadata/plate_{}.json", plate.info.plate), layout.as_bytes())?;
            }
        }
        if !gcode.is_empty() {
            let targets =
                gcode.into_iter().map(|name| (name, "http://schemas.bambulab.com/package/2021/gcode"));
            out.add("Metadata/_rels/model_settings.config.rels", relations(targets).as_bytes())?;
        }
        let infos = || sliced.iter().map(|plate| &plate.info);
        out.add(super::SLICE_INFO, slice_info::write(infos()).as_bytes())?;
        if !sliced.is_empty() {
            out.add(super::SEQUENCES, slice_info::write_sequences(infos()).as_bytes())?;
        }

        let is_written = |index: usize| !is_only_gcode || infos().any(|info| info.plate == index + 1);
        let plates = document.plates.iter().enumerate().filter(|(index, _)| is_written(*index));
        let plates: Vec<(usize, &Plate)> = plates.map(|(index, plate)| (index, &**plate)).collect();
        let mut cover = None;
        for (index, plate) in &plates {
            if let Some(thumbnails) = &plate.thumbnails {
                let has_small = add_pictures(&mut out, *index, thumbnails)?;
                if thumbnails.plate.is_some() {
                    cover.get_or_insert((*index, has_small));
                }
            }
        }
        let has_gcode: Vec<usize> = infos().map(|info| info.plate).collect();
        out.add(super::MODEL_SETTINGS, model_settings(&entries, &shapes, &plates, &has_gcode).as_bytes())?;
        out.add("_rels/.rels", main_relations(cover).as_bytes())?;
        progress(1.0)?;
        out.finish()
    }
}

/// Reads G-code and computes the checksum that printers want of it.
struct Hashed<'a, R> {
    source: R,
    monitor: Monitor<'a>,
    hash: Md5,
}

impl<R: Read> Read for Hashed<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if check(self.monitor).is_err() {
            return Err(std::io::Error::other("cancelled"));
        }
        let count = self.source.read(out)?;
        self.hash.update(&out[..count]);
        Ok(count)
    }
}

pub(super) fn bed(config: &DynamicConfig) -> Option<DVec2> {
    let area = config.get(keys::BED_PRINTABLE_AREA).filter(|area| area.len() >= 3)?;
    let bounds: Aabb<_> = area.iter().map(|p| DVec2::new(p.x, p.y)).collect();
    // The reference counts whole millimetres.
    Some(bounds.size().floor()).filter(|size| size.min_element() > 0.0)
}

/// The objects to write. Files that parts carry get names that no other part uses for something else.
fn own_files(document: &Document) -> Vec<Arc<Object>> {
    let mut names: BTreeMap<String, (String, Arc<[u8]>)> = BTreeMap::new();
    // Returns another name if this one is taken.
    let mut claim = |name: &str, data: &Arc<[u8]>, folder: &str, extension: &str| {
        // The same in other letters is a second name for the same place.
        let is_free = |name: &str| {
            names.get(&name.to_lowercase()).is_none_or(|(known, other)| known == name && other == data)
        };
        let is_valid =
            name.starts_with(folder) && name.ends_with(extension) && is_plain(name) && is_free(name);
        let new =
            (!is_valid).then(|| (1..).map(|i| format!("{folder}{i}{extension}")).find(|name| is_free(name)));
        let new = new.flatten();
        let used = new.as_deref().unwrap_or(name);
        names.insert(used.to_lowercase(), (used.to_owned(), data.clone()));
        new
    };
    let printed = document.objects.iter().filter(|o| !o.instances.is_empty() && !o.parts.is_empty());
    let mut objects: Vec<Arc<Object>> = printed.cloned().collect();
    for object in &mut objects {
        for index in 0..object.parts.len() {
            let part = object.parts[index].clone();
            if let Some(file) = part.emboss.as_ref().and_then(|e| e.shape.file.as_ref())
                && let Some(data) = &file.data
                && let Some(name) = claim(&file.entry, data, "3D/", ".svg")
                && let Some(emboss) = &mut Arc::make_mut(object).parts.at_mut(index).emboss
                && let Some(file) = &mut emboss.edit().shape.file
            {
                file.entry = name;
            }
            for (i, (name, data)) in part.texture.iter().flat_map(|texture| &texture.images).enumerate() {
                if let Some(new) = claim(name, data, super::TEXTURES, ".png")
                    && let Some(texture) = &mut Arc::make_mut(object).parts.at_mut(index).texture
                {
                    let texture = texture.edit();
                    texture.settings = renamed(&texture.settings, name, &new);
                    texture.images[i].0 = new;
                }
            }
        }
    }
    objects
}

/// The settings of a texture displacement, with another name for an image.
fn renamed(settings: &str, from: &str, to: &str) -> String {
    let Ok(mut root) = serde_json::from_str::<serde_json::Value>(settings) else {
        return settings.to_owned();
    };
    for layer in root["layers"].as_array_mut().into_iter().flatten() {
        if layer["path_in_3mf"] == from {
            layer["path_in_3mf"] = to.into();
        }
    }
    root.to_string()
}

/// Numbers objects and finds out which parts have the same mesh.
fn number(objects: &[Arc<Object>]) -> (Vec<Entry<'_>>, Vec<Shape<'_>>) {
    let mut shapes: Vec<Shape> = Vec::new();
    let mut by_mesh: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
    let mut entries = Vec::with_capacity(objects.len());
    let mut ids = 1..;
    let mut next = || ids.next().unwrap_or_default();
    for object in objects {
        let first = shapes.len();
        let mut parts = Vec::with_capacity(object.parts.len());
        for part in &object.parts {
            let masks = part.texture.as_ref().map_or(&[][..], |texture| &texture.masks);
            let same = by_mesh.entry(part.mesh.version()).or_default();
            let known =
                same.iter().find(|i| shapes[**i].part.paint == part.paint && shapes[**i].masks == masks);
            parts.push(known.copied().unwrap_or_else(|| {
                same.push(shapes.len());
                shapes.push(Shape { part, masks, id: next() });
                shapes.len() - 1
            }));
        }
        let id = next();
        let texture = |(index, part): (usize, &Arc<Part>)| {
            let has_layers = part.texture.as_ref().is_some_and(|texture| !texture.settings.is_empty());
            has_layers.then(|| format!("{}{}_{index}.json", super::TEXTURES, id))
        };
        let textures = object.parts.iter().enumerate().map(texture).collect();
        entries.push(Entry { object, id, parts, own: first..shapes.len(), textures });
    }
    (entries, shapes)
}

fn sub_model(index: usize) -> String {
    format!("3D/Objects/object_{}.model", index + 1)
}

/// Writes the meshes of an object.
fn add_meshes<W: Write + Seek>(out: &mut Packer<W>, name: &str, shapes: &[Shape]) -> Result<()> {
    /// A piece of the file: some vertices or triangles, or what is around them.
    enum Piece {
        Start(usize),
        Vertices(usize, usize),
        Middle,
        Triangles(usize, usize),
        End,
        Close,
    }
    let mut pieces = Vec::new();
    for (index, shape) in shapes.iter().enumerate() {
        pieces.push(Piece::Start(index));
        pieces
            .extend((0..shape.part.mesh.vertices().len()).step_by(PIECE).map(|i| Piece::Vertices(index, i)));
        pieces.push(Piece::Middle);
        pieces.extend(
            (0..shape.part.mesh.triangles().len()).step_by(PIECE).map(|i| Piece::Triangles(index, i)),
        );
        pieces.push(Piece::End);
    }
    pieces.push(Piece::Close);

    let names = ["paint_supports", "paint_seam", "paint_color", "paint_fuzzy_skin"];
    let paints: Vec<Vec<(String, &Paint, Vec<u32>)>> = shapes
        .iter()
        .map(|shape| {
            let Painting { supports, seam, color, fuzzy } = &shape.part.paint;
            let paints =
                names.into_iter().map(str::to_owned).zip([supports, seam, color, fuzzy].map(|p| &**p));
            let masks = shape.masks.iter().enumerate().take(model::MASKS);
            let paints = paints.chain(masks.map(|(i, mask)| (format!("paint_texture_{i}"), mask)));
            let used = paints.filter(|(_, paint)| !paint.is_empty());
            used.map(|(name, paint)| (name, paint, paint.triangles().collect())).collect()
        })
        .collect();

    out.add_pieces(name, pieces.len(), |index| {
        let mut text = String::new();
        match pieces[index] {
            Piece::Start(shape) => {
                if shape == 0 {
                    let _ = write!(
                        text,
                        "{HEADER}{MODEL_TAG} <metadata name=\"BambuStudio:3mfVersion\">1</metadata>\n <resources>\n"
                    );
                }
                let id = shapes[shape].id;
                let _ = writeln!(
                    text,
                    "  <object id=\"{id}\" p:UUID=\"{id:08x}-81cb-4c03-9d28-80fed5dfa1dc\" type=\"model\">\n   <mesh>\n    \
                     <vertices>"
                );
            }
            Piece::Vertices(shape, first) => {
                let vertices = shapes[shape].part.mesh.vertices();
                text.reserve(PIECE * 64);
                for v in &vertices[first..vertices.len().min(first + PIECE)] {
                    text.push_str("     <vertex x=\"");
                    push_f32(&mut text, v.x);
                    text.push_str("\" y=\"");
                    push_f32(&mut text, v.y);
                    text.push_str("\" z=\"");
                    push_f32(&mut text, v.z);
                    text.push_str("\"/>\n");
                }
            }
            Piece::Middle => text.push_str("    </vertices>\n    <triangles>\n"),
            Piece::Triangles(shape, first) => {
                let triangles = shapes[shape].part.mesh.triangles();
                text.reserve(PIECE * 64);
                let mut paints: Vec<_> = paints[shape]
                    .iter()
                    .map(|(name, paint, painted)| {
                        let next = painted.partition_point(|t| (*t as usize) < first);
                        (name, paint, painted[next..].iter().copied().peekable())
                    })
                    .collect();
                let last = triangles.len().min(first + PIECE);
                for (index, [a, b, c]) in (first as u32..).zip(&triangles[first..last]) {
                    let _ = write!(text, "     <triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"");
                    for (name, paint, painted) in &mut paints {
                        if painted.next_if_eq(&index).is_some()
                            && let Some(hex) = paint.hex(index)
                        {
                            let _ = write!(text, " {name}=\"{hex}\"");
                        }
                    }
                    text.push_str("/>\n");
                }
            }
            Piece::End => text.push_str("    </triangles>\n   </mesh>\n  </object>\n"),
            Piece::Close => text.push_str(" </resources>\n <build/>\n</model>\n"),
        }
        text.into_bytes()
    })
}

/// Writes how objects are put together, and where their copies are.
fn main_model(document: &Document, entries: &[Entry], shapes: &[Shape], grid: &PlateGrid) -> String {
    let mut out = format!("{HEADER}{MODEL_TAG}");
    let mut metadata: BTreeMap<&str, &str> = STANDARD_METADATA.into_iter().map(|name| (name, "")).collect();
    let info = document.info.metadata.iter().map(|(name, value)| (name.as_str(), value.as_str()));
    metadata.extend(info.filter(|(name, _)| !PRIVATE_METADATA.contains(name)));
    let studio = format!("BambuStudio-{}", super::STUDIO_VERSION);
    metadata.extend([("Application", studio.as_str()), ("BambuStudio:3mfVersion", "1")]);
    metadata.remove("OrcaSlicer");
    for (name, value) in metadata {
        // Readers undo the escapes twice, but the second time the reference knows only these.
        let value = value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let _ = writeln!(out, " <metadata name=\"{}\">{}</metadata>", escape(name), escape(&value));
        if name == "Application" {
            let _ = writeln!(out, " <metadata name=\"OrcaSlicer\">{}</metadata>", super::ORCA_VERSION);
        }
    }
    out.push_str(" <resources>\n");
    let file_of = |shape: usize| entries.partition_point(|entry| entry.own.end <= shape);
    for (index, entry) in entries.iter().enumerate() {
        let shares = entry.parts.iter().any(|shape| !entry.own.contains(shape));
        let kind = if shares { "71cb" } else { "61cb" };
        let _ = writeln!(
            out,
            "  <object id=\"{}\" p:UUID=\"{:08x}-{kind}-4c03-9d28-80fed5dfa1dc\" type=\"model\">\n   <components>",
            entry.id,
            index + 1
        );
        for (number, (part, shape)) in entry.object.parts.iter().zip(&entry.parts).enumerate() {
            let _ = writeln!(
                out,
                "    <component p:path=\"/{}\" objectid=\"{}\" p:UUID=\"{:08x}-b206-40ff-9872-83e8017abed1\" \
                 transform=\"{}\"/>",
                sub_model(file_of(*shape)),
                shapes[*shape].id,
                (index as u64 + 1) << 16 | (number as u64 & 0xffff),
                transform_text(&part.transform)
            );
        }
        out.push_str("   </components>\n  </object>\n");
    }
    out.push_str(" </resources>\n <build p:UUID=\"2c7c17d8-22b5-4d84-8835-1976022ea369\">\n");
    for entry in entries {
        for instance in &entry.object.instances {
            let plate = instance.plate.and_then(|id| document.plates.index_of(id)).unwrap_or(0);
            let transform = DAffine3::from_translation(grid.origin(plate)) * instance.transform;
            let _ = writeln!(
                out,
                "  <item objectid=\"{}\" p:UUID=\"{:08x}-b1ec-4553-aec9-835e5b724bb4\" transform=\"{}\" printable=\"{}\"/>",
                entry.id,
                entry.id,
                transform_text(&transform),
                instance.printable as u8
            );
        }
    }
    out.push_str(" </build>\n</model>\n");
    out
}

/// Adds the drawings and textures of parts.
fn add_files<W: Write + Seek>(out: &mut Packer<W>, entries: &[Entry]) -> Result<()> {
    let mut files: BTreeMap<&str, &[u8]> = BTreeMap::new();
    for entry in entries {
        for (part, texture) in entry.object.parts.iter().zip(&entry.textures) {
            let svg = part.emboss.as_ref().and_then(|emboss| emboss.shape.file.as_ref());
            files.extend(svg.and_then(|file| Some((file.entry.as_str(), &**file.data.as_ref()?))));
            if let (Some(name), Some(texture)) = (texture, &part.texture) {
                files.insert(name, texture.settings.as_bytes());
                files.extend(texture.images.iter().map(|(name, data)| (name.as_str(), &**data)));
            }
        }
    }
    files.into_iter().try_for_each(|(name, data)| out.add(name, data))
}

/// Adds presets for OrcaSlicer.
fn add_presets<'a, W: Write + Seek>(
    out: &mut Packer<W>,
    presets: impl Iterator<Item = &'a EmbeddedPreset> + Clone,
) -> Result<()> {
    for (kind, name) in [
        (PresetKind::Printer, "machine"),
        (PresetKind::Process, "process"),
        (PresetKind::Filament, "filament"),
    ] {
        let presets = presets.clone().filter(|preset| preset.kind == kind);
        for (index, preset) in presets.enumerate() {
            let Some(json) = super::without_connections(&preset.json) else { continue };
            out.add(&format!("Metadata/{name}_settings_{}.config", index + 1), json.as_bytes())?;
        }
    }
    Ok(())
}

/// Adds the files that came with the project, unless they could be taken for one of ours.
fn add_attachments<W: Write + Seek>(out: &mut Packer<W>, document: &Document) -> Result<()> {
    for file in &document.info.files {
        match plain_name(&file.path).filter(|name| !super::read::is_own_name(name) && !out.contains(name)) {
            Some(name) => out.add(&name, &file.data)?,
            None => tracing::warn!(name = ?file.path, "leaving out a file with a dubious name"),
        }
    }
    Ok(())
}

/// The settings of the project, with the place of the prime tower on each plate.
fn project_settings(document: &Document, config: &DynamicConfig, foreign: &DynamicConfig) -> String {
    let mut config = config.clone();
    let foreign = foreign.iter().filter(|(id, _)| !id.is_setting() && !id.is_connection());
    config.apply(&foreign.map(|(id, value)| (id, value.clone())).collect());
    if document.plates.iter().any(|plate| plate.tower.is_some()) {
        let axes = [(keys::PROJECT_PRIME_TOWER_X, 0), (keys::PROJECT_PRIME_TOWER_Y, 1)];
        for (key, axis) in axes {
            let old = config.get_or_default(key);
            let place = |(index, plate): (usize, &Arc<Plate>)| {
                let usual = old.get(index).or(old.first()).copied().unwrap_or(0.0);
                plate.tower.map_or(usual, |tower| tower[axis])
            };
            let places = document.plates.iter().enumerate().map(place).collect();
            config.set(key, places);
        }
    }
    let meta = Metadata {
        name: "project_settings".into(),
        version: super::STUDIO_VERSION.into(),
        from: "project".into(),
        ..Metadata::default()
    };
    ConfigFile { meta, config }.to_json()
}

/// Adds the pictures of a plate. Returns whether there is a small one.
fn add_pictures<W: Write + Seek>(out: &mut Packer<W>, index: usize, thumbnails: &Thumbnails) -> Result<bool> {
    let pictures = pictures(thumbnails);
    for (name, data) in super::PICTURES.into_iter().zip(pictures) {
        if let Some(data) = data {
            out.add(&format!("Metadata/{name}{}.png", index + 1), data)?;
        }
    }
    // For the displays of printers.
    let Some(small) = thumbnails.plate.as_deref().and_then(shrink) else { return Ok(false) };
    out.add(&format!("Metadata/plate_{}_small.png", index + 1), &small)?;
    Ok(true)
}

fn pictures(thumbnails: &Thumbnails) -> [Option<&Arc<[u8]>>; 4] {
    let Thumbnails { plate, no_light, top, pick } = thumbnails;
    [plate.as_ref(), no_light.as_ref(), top.as_ref(), pick.as_ref()]
}

fn shrink(png: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::with_format(Cursor::new(png), ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    reader.limits(limits);
    let small = reader.decode().ok()?.resize_exact(128, 128, FilterType::Triangle);
    let mut out = Cursor::new(Vec::new());
    small.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Writes `model_settings.config`.
fn model_settings(
    entries: &[Entry],
    shapes: &[Shape],
    plates: &[(usize, &Plate)],
    sliced: &[usize],
) -> String {
    let mut out = format!("{HEADER}<config>\n");
    for entry in entries {
        let parts = entry.parts.iter().zip(&entry.textures);
        let parts: Vec<_> = parts.map(|(shape, texture)| (shapes[*shape].id, texture.clone())).collect();
        write_object(&mut out, entry.object, entry.id, &parts);
    }
    for (index, plate) in plates {
        let number = index + 1;
        out.push_str("  <plate>\n");
        write_plate(&mut out, plate, number);
        if !sliced.is_empty() {
            let gcode = sliced.contains(&number).then(|| format!("Metadata/plate_{number}.gcode"));
            put(&mut out, 4, "gcode_file", &gcode.unwrap_or_default());
        }
        if let Some(thumbnails) = &plate.thumbnails {
            let names = super::read::PICTURE_KEYS.into_iter().zip(super::PICTURES);
            for ((key, name), _) in names.zip(pictures(thumbnails)).filter(|(_, data)| data.is_some()) {
                put(&mut out, 4, key, &format!("Metadata/{name}{number}.png"));
            }
        }
        for entry in entries {
            for (copy, instance) in entry.object.instances.iter().enumerate() {
                if instance.plate != Some(plate.id) {
                    continue;
                }
                out.push_str("    <model_instance>\n");
                put(&mut out, 6, "object_id", &entry.id.to_string());
                put(&mut out, 6, "instance_id", &copy.to_string());
                put(&mut out, 6, "identify_id", &instance.id.0.to_string());
                out.push_str("    </model_instance>\n");
            }
        }
        out.push_str("  </plate>\n");
    }
    if entries.is_empty() {
        out.push_str("</config>\n");
        return out;
    }
    out.push_str("  <assemble>\n");
    for entry in entries {
        for (copy, instance) in entry.object.instances.iter().enumerate() {
            if let Some(transform) = &instance.assembly {
                let transform = transform_text(transform);
                let id = entry.id;
                let _ = writeln!(
                    out,
                    "   <assemble_item object_id=\"{id}\" instance_id=\"{copy}\" transform=\"{transform}\" offset=\"0 0 0\" />"
                );
            }
        }
    }
    out.push_str("  </assemble>\n</config>\n");
    out
}

fn relations(targets: impl Iterator<Item = (String, &'static str)>) -> String {
    let mut out = format!(
        "{HEADER}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n"
    );
    for (index, (target, kind)) in targets.enumerate() {
        let target = escape(&target).to_string();
        let _ =
            writeln!(out, " <Relationship Target=\"/{target}\" Id=\"rel-{}\" Type=\"{kind}\"/>", index + 1);
    }
    out.push_str("</Relationships>");
    out
}

fn main_relations(cover: Option<(usize, bool)>) -> String {
    let mut targets = vec![(super::MODEL.to_owned(), super::MODEL_RELATION)];
    if let Some((index, has_small)) = cover {
        let picture = format!("Metadata/plate_{}.png", index + 1);
        targets.push((
            picture.clone(),
            "http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail",
        ));
        targets.push((picture, "http://schemas.bambulab.com/package/2021/cover-thumbnail-middle"));
        if has_small {
            let small = format!("Metadata/plate_{}_small.png", index + 1);
            targets.push((small, "http://schemas.bambulab.com/package/2021/cover-thumbnail-small"));
        }
    }
    relations(targets.into_iter())
}
