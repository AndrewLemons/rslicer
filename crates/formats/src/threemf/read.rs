//! Putting a document together from the files of a package.

use std::collections::BTreeSet;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use rayon::prelude::*;
use rslicer_config::{ConfigFile, DynamicConfig, LoadReport, Lookup, MAX_FILAMENTS, OptionId, keys};
use rslicer_geometry::glam::{DAffine3, DVec2};
use rslicer_mesh::{MAX_PIECES, MAX_STATE, Monitor, Paint, Painted, State, limit_pieces};
use rslicer_model::{
    Attachment, Color, Document, EmbeddedPreset, Info, Instance, InstanceId, Object, Origin, Painting, Part,
    Plate, PlateGrid, PlateId, PresetKind, Profile, Profiles, Shared, SharedMesh, TextureDisplacement,
    Thumbnails,
};
use rslicer_presets::Libraries;
use rustc_hash::FxHashMap;

use super::model::{Item, ModelFile, RawMesh, transform};
use super::settings::{TEXTURE, merge, metadata, read_object, read_part, read_plate};
use super::slice_info::{self, SliceInfo};
use super::{extras, model, native};
use crate::archive::{Archive, Unpacker};
use crate::error::{FormatError, Result, check};
use crate::files::read_file;
use crate::names::plain_name;
use crate::presets::{Carried, OpenError, Opened};
use crate::scene::{Notes, Problem, ProblemKind};
use crate::xml::{Element, parse};

/// References to follow for one object. A small file can refer to itself a billion times over.
const MAX_COMPONENTS: usize = 100_000;
/// Parts of a whole project.
const MAX_PARTS: usize = 20_000;
/// References that lead to them, or nowhere.
const MAX_REFERENCES: usize = 200_000;
/// No package is larger.
const MAX_SIZE: u64 = 16 << 30;
/// Memory for paint that many parts have in common, but each on its own.
const MAX_COPIED: usize = 256 << 20;

/// Files that are read, or that are written anew for every project.
const KNOWN: [&str; 14] = [
    super::MODEL_SETTINGS,
    super::PROJECT_SETTINGS,
    super::SLICE_INFO,
    super::SEQUENCES,
    super::LAYER_HEIGHTS,
    super::RANGES,
    super::BRIM_EARS,
    super::CUSTOM_GCODE,
    super::CUTS,
    "[Content_Types].xml",
    PRUSA_SETTINGS,
    PRUSA_MODEL_SETTINGS,
    // From older versions.
    "Metadata/print_profile.config",
    "Metadata/Slic3r_PE_sla_support_points.txt",
];

const PRUSA_SETTINGS: &str = "Metadata/Slic3r_PE.config";
const PRUSA_MODEL_SETTINGS: &str = "Metadata/Slic3r_PE_model.config";
const PRUSA_LAYER_HEIGHTS: &str = "Metadata/Slic3r_PE_layer_heights_profile.txt";
const PRUSA_RANGES: &str = "Metadata/Prusa_Slicer_layer_config_ranges.xml";
const PRUSA_CUSTOM_GCODE: &str = "Metadata/Prusa_Slicer_custom_gcode_per_print_z.xml";

const CAD: &str = "Metadata/orca_cad.bin";
const OLD_CAD: &str = "Metadata/SnapOrca_cad.bin";

/// An opened 3MF file.
#[derive(Clone)]
pub struct Package {
    archive: Archive,
    /// Name of the file without its extension.
    name: String,
    /// Where the main model is.
    model: String,
}

/// What wrote a file, with its version.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Program {
    Orca(String),
    Bambu(String),
    Prusa(String),
    #[default]
    Other,
}

/// How to read a project.
#[derive(Clone, Copy, Default)]
pub struct Options<'a> {
    /// Size of the bed for files that do not say. Matters only for those with several plates.
    pub bed: Option<DVec2>,
    pub monitor: Monitor<'a>,
}

/// The contents of a 3MF file.
#[derive(Clone, Debug, Default)]
pub struct Project {
    /// It has no [`setup`](Document::setup) until somebody finds out which presets the project is for.
    pub document: Document,
    /// All settings as one configuration, which is how OrcaSlicer keeps them. It names the presets it was made from. Empty if
    /// the file has none.
    pub config: DynamicConfig,
    /// The presets, if a program of ours saved the project. [`open_presets`](Self::open_presets) finds them here.
    pub presets: Option<Carried>,
    pub program: Program,
    /// What could not be taken over from the settings.
    pub report: LoadReport,
    /// What else of the file is not in the document. Users have to be told.
    pub problems: Vec<Problem>,
    /// For models of other programs: the colours that the filament numbers of parts and painting stand for.
    pub colors: Vec<Color>,
    /// The plates that the file has G-code of.
    pub sliced: Vec<SliceInfo>,
    /// The numbers of the copies in the G-code, and which copies these are now.
    pub numbers: Vec<(u32, InstanceId)>,
}

impl Project {
    /// Finds the presets of the project on this computer. `None` if it was not saved by us: then the settings are to be taken
    /// apart into presets. The document stays as it is until [`Opened::put_in`].
    pub fn open_presets(&self, libraries: &Libraries) -> Option<Result<Opened, OpenError>> {
        let saved = &self.config;
        Some(self.presets.as_ref()?.open(libraries, (!saved.is_empty()).then_some(saved)))
    }
}

impl Program {
    /// Whether the file is a project with plates, instead of just a model.
    pub fn has_plates(&self) -> bool {
        matches!(self, Self::Orca(_) | Self::Bambu(_))
    }

    fn of(metadata: &[(String, String)]) -> Self {
        let get = |name: &str| metadata.iter().find(|(key, _)| key == name).map(|(_, value)| value.trim());
        if let Some(version) = get("OrcaSlicer") {
            return Self::Orca(version.to_owned());
        }
        let program = get("Application").unwrap_or_default();
        let Some((name, version)) = program.split_once('-') else { return Self::Other };
        match name {
            "OrcaSlicer" => Self::Orca(version.to_owned()),
            "BambuStudio" => Self::Bambu(version.to_owned()),
            "PrusaSlicer" | "Slic3rPE" | "SuperSlicer" => Self::Prusa(version.to_owned()),
            _ => Self::Other,
        }
    }
}

impl Package {
    pub fn open(path: &Path) -> Result<Self> {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        // Sliced projects have two extensions.
        Self::new(read_file(path, MAX_SIZE)?, name.strip_suffix(".gcode").unwrap_or(&name))
    }

    /// As [`open`](Self::open), without keeping the file in memory. Nobody else may change it as long as this exists.
    pub fn open_on_disk(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        if file.metadata()?.len() > MAX_SIZE {
            return Err(FormatError::TooLarge(path.display().to_string()));
        }
        Self::of(Archive::on_disk(file)?, &path.file_stem().unwrap_or_default().to_string_lossy())
    }

    /// Takes the contents of a file, and its name for objects without one.
    pub fn new(data: Vec<u8>, name: &str) -> Result<Self> {
        Self::of(Archive::new(data)?, name)
    }

    fn of(archive: Archive, name: &str) -> Result<Self> {
        let related = match archive.read_text("_rels/.rels")? {
            Some(data) => {
                let root = parse(&data).map_err(|e| e.at("_rels/.rels"))?;
                let main = root.children.iter().find(|r| r.attribute("Type") == Some(super::MODEL_RELATION));
                main.and_then(|r| r.attribute("Target")).map(str::to_owned)
            }
            None => None,
        };
        let model =
            related.as_deref().into_iter().chain([super::MODEL]).find_map(|path| archive.name_of(path));
        let model = model.or_else(|| archive.names().find(|name| name.ends_with(".model")));
        let model = model.ok_or_else(|| FormatError::damaged("3MF", "there is no model in it"))?.to_owned();
        Ok(Self { archive, name: name.to_owned(), model })
    }

    /// The G-code of a plate, counted from one.
    pub fn gcode(&self, plate: usize) -> Option<Unpacker> {
        self.archive.stream(&format!("Metadata/plate_{plate}.gcode"))
    }

    /// The plates whose G-code is in the file.
    pub fn gcode_plates(&self) -> Vec<usize> {
        let number = |name: &str| {
            let name = name.to_ascii_lowercase();
            name.strip_prefix("metadata/plate_")?.strip_suffix(".gcode")?.parse().ok()
        };
        let mut plates: Vec<usize> = self.archive.names().filter_map(number).collect();
        plates.sort_unstable();
        plates.dedup();
        plates
    }

    /// What is known about the G-code in the file.
    pub fn sliced(&self) -> Result<Vec<SliceInfo>> {
        let Some(data) = self.archive.read_text(super::SLICE_INFO)? else { return Ok(Vec::new()) };
        let mut plates = slice_info::read(&data).map_err(|e| e.at(super::SLICE_INFO))?;
        if let Some(data) = self.archive.read_json(super::SEQUENCES)? {
            slice_info::read_sequences(&data, &mut plates);
        }
        Ok(plates)
    }

    /// Reads everything but the G-code.
    pub fn project(&self, options: Options) -> Result<Project> {
        Reader::new(self, options)?.read()
    }

    fn tree(&self, name: &str) -> Result<Option<Element>> {
        let Some(data) = self.archive.read_text(name)? else { return Ok(None) };
        parse(&data).map(Some).map_err(|e| e.at(name))
    }
}

/// A file with an object in it, and the number of the object.
type Key = (usize, u32);

/// A mesh that parts can share.
struct Geometry {
    mesh: SharedMesh,
    paint: Painting,
    masks: Vec<Paint>,
    colors: Vec<(u32, Option<u32>, u32)>,
}

struct Reader<'a> {
    package: &'a Package,
    options: Options<'a>,
    /// The main model comes first.
    files: Vec<ModelFile>,
    names: Vec<String>,
    /// Drawings and images that parts have now.
    of_parts: Vec<String>,
    geometry: FxHashMap<Key, Geometry>,
    program: Program,
    /// `model_settings.config` by the number of the object.
    objects: FxHashMap<u32, Element>,
    plates: Vec<Element>,
    assembly: Vec<Element>,
    report: LoadReport,
    notes: Notes,
    colors: Vec<Color>,
    parts: usize,
    references: usize,
    copied: usize,
    overrides: native::Overrides,
    /// Where each of `colors` is.
    color_slots: FxHashMap<[u8; 4], usize>,
}

impl<'a> Reader<'a> {
    fn new(package: &'a Package, options: Options<'a>) -> Result<Self> {
        let mut this = Self {
            package,
            options,
            files: Vec::new(),
            names: Vec::new(),
            of_parts: Vec::new(),
            geometry: FxHashMap::default(),
            program: Program::Other,
            objects: FxHashMap::default(),
            plates: Vec::new(),
            assembly: Vec::new(),
            report: LoadReport::default(),
            notes: Notes::default(),
            colors: Vec::new(),
            parts: 0,
            references: 0,
            copied: 0,
            overrides: native::Overrides::default(),
            color_slots: FxHashMap::default(),
        };
        this.read_models()?;
        let is_prusa = matches!(this.program, Program::Prusa(_));
        let settings = if is_prusa { PRUSA_MODEL_SETTINGS } else { super::MODEL_SETTINGS };
        for element in package.tree(settings)?.map(|root| root.children).unwrap_or_default() {
            match element.name.as_str() {
                "object" => {
                    if let Some(id) = element.number("id") {
                        this.objects.insert(id, element);
                    }
                }
                "plate" => this.plates.push(element),
                "assemble" => this.assembly = element.children,
                _ => {}
            }
        }
        Ok(this)
    }

    /// Reads the main model and all that it refers to.
    fn read_models(&mut self) -> Result<()> {
        let archive = &self.package.archive;
        let mut wanted = vec![self.package.model.clone()];
        while !wanted.is_empty() {
            let files = wanted.par_iter().map(|name| {
                check(self.options.monitor)?;
                let Some(source) = archive.open(name) else {
                    return Err(FormatError::damaged(name, "it is not in the archive"));
                };
                model::read(source, self.options.monitor).map_err(|e| e.at(name))
            });
            self.files.extend(files.collect::<Result<Vec<_>>>()?);
            self.names.append(&mut wanted);
            if self.names.len() == 1 {
                self.program = Program::of(&self.files[0].metadata);
            }
            let missing: BTreeSet<_> = self.files.iter().flat_map(ModelFile::paths).collect();
            for path in missing {
                let name = archive.name_of(path).unwrap_or(path);
                if !self.names.iter().chain(&wanted).any(|known| known == name) {
                    wanted.push(name.to_owned());
                }
            }
        }
        if let Some(progress) = self.options.monitor.progress {
            progress(0.7);
        }
        let files = self.files.iter_mut().enumerate();
        let mut meshes: Vec<(Key, RawMesh)> = files
            .flat_map(|(file, model)| {
                model
                    .objects
                    .iter_mut()
                    .filter_map(move |(id, object)| Some(((file, *id), object.mesh.take()?)))
            })
            .collect();
        meshes.sort_by_key(|(key, _)| *key);
        for ((file, id), mesh) in meshes.iter().filter(|(_, mesh)| mesh.damaged > 0) {
            let detail = format!("{} triangles of object {id} in {}", mesh.damaged, self.names[*file]);
            self.notes.missing("Some of the painting is damaged and left out", detail);
        }
        self.geometry = meshes.into_par_iter().map(|(key, mesh)| (key, Geometry::of(mesh))).collect();
        Ok(())
    }

    fn file(&self, path: Option<&str>, otherwise: usize) -> Result<usize> {
        let Some(path) = path else { return Ok(otherwise) };
        let name = self.package.archive.name_of(path).unwrap_or(path);
        self.names
            .iter()
            .position(|n| n == name)
            .ok_or_else(|| FormatError::damaged(path, "it is not in the archive"))
    }

    /// The meshes that an object consists of, with their place in it.
    // Orca: bbs_3mf.cpp::_generate_current_object_list
    fn leaves(&mut self, key: Key) -> Result<(Vec<(Key, DAffine3)>, usize)> {
        let mut leaves = Vec::new();
        let mut open = vec![(key, DAffine3::IDENTITY)];
        let mut count = 0;
        while let Some((key, transform)) = open.pop() {
            let (file, id) = key;
            let Some(object) = self.files[file].objects.get(&id) else {
                let detail = format!("object {id} of {}", self.names[file]);
                self.notes.missing("An object refers to parts that are not in the file", detail);
                continue;
            };
            if self.geometry.contains_key(&key) {
                leaves.push((key, transform));
            }
            count += object.components.len();
            if count > MAX_COMPONENTS {
                return Err(FormatError::damaged(
                    &self.names[file],
                    "an object contains itself or too many others",
                ));
            }
            for component in object.components.iter().rev() {
                let file = self.file(component.path.as_deref(), file)?;
                open.push(((file, component.object), transform * component.transform));
            }
        }
        Ok((leaves, count))
    }

    fn read(mut self) -> Result<Project> {
        let settings = self.settings()?;
        let mut document = self.setup(settings.clone());
        let mut presets = None;
        if self.program.has_plates() {
            let archive = &self.package.archive;
            presets = native::read_presets(archive, &mut self.report, &mut self.notes)?;
            self.overrides = native::Overrides::read(archive, &mut self.notes)?;
        }
        let filaments = document.profiles.filaments.len();
        let has_filaments = self.program.has_plates() && !document.profiles.project.is_empty();

        // Every copy is an object of its own in files of programs that do not know settings of objects.
        let has_copies = self.program.has_plates();
        let items = std::mem::take(&mut self.files[0].items);
        let mut objects: Vec<Object> = Vec::new();
        let mut index_of: FxHashMap<Key, usize> = FxHashMap::default();
        // Newer versions say with the object whether it falls onto the bed, older ones with the copies.
        let mut decided = Vec::new();
        for item in &items {
            check(self.options.monitor)?;
            let key = (self.file(item.path.as_deref(), 0)?, item.object);
            let instance = |_: &Item| Instance {
                id: InstanceId::default(),
                plate: None,
                transform: item.transform,
                printable: item.is_printable,
                assembly: None,
            };
            if let Some(index) = index_of.get(&key).filter(|_| has_copies) {
                objects[*index].instances.push(instance(item));
                continue;
            }
            let kind = &self.files[key.0].objects.get(&key.1).map(|o| o.kind.as_str()).unwrap_or("model");
            if matches!(*kind, "support" | "solidsupport" | "other") {
                tracing::info!(object = key.1, kind, "leaving out an object that is not to be printed");
                continue;
            }
            let says = self.objects.get(&key.1).is_some_and(|info| info.attribute("auto_drop").is_some());
            decided.push(key.0 == 0 && says);
            let mut object = self.object(key, objects.len())?;
            object.instances.push(instance(item));
            index_of.insert(key, objects.len());
            objects.push(object);
        }
        // An object must not fall if any of its copies was not to.
        for item in items.iter().filter(|item| item.auto_drop == Some(false)) {
            let key = (self.file(item.path.as_deref(), 0)?, item.object);
            if let Some(index) = index_of.get(&key).filter(|index| !decided[**index]) {
                objects[*index].floats = true;
            }
        }
        self.read_extras(&mut objects)?;
        for (index, object) in objects.iter_mut().enumerate() {
            self.name_parts(object, index, items.len());
            if has_filaments {
                fix_filaments(object, filaments);
            }
        }

        self.limit_paint(&mut objects);
        self.read_plates(&mut document)?;
        let numbers = self.place(&mut document, objects, &index_of);
        document.info = self.info()?.into();
        document.repair();
        if let Some(progress) = self.options.monitor.progress {
            progress(1.0);
        }
        Ok(Project {
            document,
            config: settings,
            presets,
            sliced: self.package.sliced()?,
            program: self.program,
            report: self.report,
            problems: self.notes.0,
            colors: self.colors,
            numbers,
        })
    }

    /// The config of the whole project.
    fn settings(&mut self) -> Result<DynamicConfig> {
        let Some(data) = self.package.archive.read_json(super::PROJECT_SETTINGS)? else {
            return Ok(DynamicConfig::new());
        };
        let text = String::from_utf8_lossy(&data);
        let (file, report) = ConfigFile::from_json(&text)
            .map_err(|error| FormatError::damaged(super::PROJECT_SETTINGS, error.to_string()))?;
        merge(&mut self.report, report);
        Ok(file.config)
    }

    fn setup(&self, settings: DynamicConfig) -> Document {
        let name = |id: OptionId| settings.text(id).unwrap_or_default();
        let profile = |name: &str| Profile::new(name, DynamicConfig::new());
        let filaments = settings.get(keys::FILAMENT_SETTINGS_ID).unwrap_or_default();
        let colors = settings.get(keys::FILAMENT_COLOUR).map_or(0, |colors| colors.len());
        let filaments = (0..filaments.len().max(colors).clamp(1, MAX_FILAMENTS))
            .map(|slot| profile(filaments.get(slot).map_or("", |name| name)))
            .collect();
        Document::new(Profiles {
            printer: profile(&name(keys::PRINTER_SETTINGS_ID.id)),
            process: profile(&name(keys::PRINT_SETTINGS_ID.id)),
            filaments,
            project: settings,
        })
    }

    /// Keeps paint from taking more memory than there is: a few digits in a file can divide triangles into any number of
    /// pieces, and many parts can have them in common.
    fn limit_paint(&mut self, objects: &mut [Object]) {
        // Each paint once, with the largest scale of the parts that have it.
        let mut found: FxHashMap<(u64, u64), (SharedMesh, Shared<Paint>, f64, usize)> = FxHashMap::default();
        for part in objects.iter().flat_map(|object| &object.parts) {
            let scale = part.transform.matrix3.determinant().abs().cbrt();
            for paint in part.paint.all().into_iter().filter(|paint| !paint.is_empty()) {
                let known = found
                    .entry((part.mesh.version(), paint.version()))
                    .or_insert_with(|| (part.mesh.clone(), paint.clone(), scale, 0));
                (known.2, known.3) = (known.2.max(scale), known.3 + 1);
            }
        }
        let counts = found.values().map(|(_, paint, _, copies)| paint.pieces().saturating_mul(*copies));
        if counts.fold(0usize, usize::saturating_add) <= MAX_PIECES {
            return;
        }
        let mut keys = Vec::with_capacity(found.len());
        let mut all = Vec::with_capacity(found.len());
        for (key, (mesh, paint, scale, copies)) in &found {
            keys.push(*key);
            all.push(Painted {
                mesh: mesh.mesh(),
                paint: Paint::clone(paint),
                scale: *scale,
                copies: *copies,
            });
        }
        let Some(detail) = limit_pieces(&mut all, MAX_PIECES) else { return };
        self.notes.missing(
            "The painting is finer than fits into memory and was made coarser",
            format!("details up to {detail:.2} mm are left out"),
        );
        let coarse: FxHashMap<(u64, u64), Shared<Paint>> =
            keys.into_iter().zip(all.into_iter().map(|painted| painted.paint.into())).collect();
        let find =
            |part: &Part, paint: &Shared<Paint>| coarse.get(&(part.mesh.version(), paint.version())).cloned();
        for object in objects {
            object.parts.edit_where(
                |part| part.paint.all().into_iter().any(|paint| find(part, paint).is_some()),
                |part| {
                    let [supports, seam, color, fuzzy] =
                        part.paint.all().map(|paint| find(part, paint).unwrap_or_else(|| paint.clone()));
                    part.paint = Painting { supports, seam, color, fuzzy };
                },
            );
        }
    }

    /// Makes an object with its parts.
    fn object(&mut self, key: Key, index: usize) -> Result<Object> {
        let (leaves, count) = self.leaves(key)?;
        self.parts += leaves.len();
        self.references += leaves.len() + count;
        if self.parts > MAX_PARTS || self.references > MAX_REFERENCES {
            return Err(FormatError::TooLarge("the number of parts".into()));
        }
        let raw = self.files[key.0].objects.get(&key.1);
        let raw = raw.ok_or_else(|| {
            FormatError::damaged(&self.names[key.0], format!("there is no object {}", key.1))
        })?;
        let mut object = Object { name: raw.name.clone(), ..Object::default() };
        let color = raw.color;
        let info = if key.0 == 0 { self.objects.remove(&key.1) } else { None };
        let infos: Vec<&Element> = info.iter().flat_map(|info| &info.children).collect();
        let infos: Vec<&Element> =
            infos.into_iter().filter(|e| matches!(e.name.as_str(), "part" | "volume")).collect();

        if let Some(info) = &info {
            read_object(info, &mut object, &mut self.report);
        }
        let is_split = infos.first().is_some_and(|part| part.attribute("firstid").is_some());
        if let (true, [(leaf, transform)]) = (is_split, leaves.as_slice()) {
            // All parts are in one mesh, one after the other.
            let mut left = self.geometry[leaf].mesh.triangles().len();
            for info in &infos {
                let bound = |name| info.number::<u32>(name);
                let (Some(first), Some(last)) = (bound("firstid"), bound("lastid")) else { continue };
                let geometry = &self.geometry[leaf];
                if first > last || last as usize >= geometry.mesh.triangles().len() {
                    return Err(FormatError::damaged(
                        &self.names[0],
                        "a part has triangles that do not exist",
                    ));
                }
                // Each triangle belongs to one part.
                let count = (last - first) as usize + 1;
                left = left
                    .checked_sub(count)
                    .ok_or_else(|| FormatError::damaged(&self.names[0], "parts have triangles in common"))?;
                let mut part = geometry.piece(first, last).part(*transform);
                read_part(info, &mut part, &mut self.report, &mut self.notes);
                self.read_files(info, &mut part, &[])?;
                object.parts.push(part);
            }
        } else {
            for (index, (leaf, transform)) in leaves.iter().enumerate() {
                let geometry = &self.geometry[leaf];
                if geometry.mesh.is_empty() {
                    let detail = format!("object {} of {}", leaf.1, self.names[leaf.0]);
                    self.notes.missing("Parts without triangles are left out", detail);
                    continue;
                }
                let has_id = |info: &&&Element| info.number::<u32>("id") == Some(leaf.1);
                let info = infos.get(index).filter(has_id).or_else(|| infos.iter().find(has_id)).copied();
                let mut part = geometry.part(*transform);
                part.name = self.files[leaf.0].objects[&leaf.1].name.clone();
                if let Some(info) = info {
                    read_part(info, &mut part, &mut self.report, &mut self.notes);
                    let masks = geometry.masks.clone();
                    self.copied += masks.iter().map(Paint::memory).sum::<usize>();
                    if self.copied > MAX_COPIED {
                        return Err(FormatError::TooLarge("the paint of textures".into()));
                    }
                    self.read_files(info, &mut part, &masks)?;
                } else {
                    self.copied += geometry.colors.len() * size_of::<(u32, usize)>();
                    if self.copied > MAX_COPIED {
                        return Err(FormatError::TooLarge("the number of colors".into()));
                    }
                    self.color(&mut part, *leaf, color);
                }
                object.parts.push(part);
            }
        }
        if object.name.is_empty() && self.program == Program::Other {
            object.name = format!("Object_{}", index + 1);
        }
        Ok(object)
    }

    /// Adds drawings and images that a part refers to. Only files in the package count: a project must not be able to have
    /// others of the computer read, and stored when it is saved.
    fn read_files(&mut self, info: &Element, part: &mut Part, masks: &[Paint]) -> Result<()> {
        let package = self.package;
        let archive = &package.archive;
        if let Some(emboss) = &mut part.emboss
            && let Some(entry) = emboss.shape.file.as_ref().map(|file| file.entry.clone())
            && let Some(data) = archive.read(&entry)?
            && let Some(file) = &mut emboss.edit().shape.file
        {
            file.data = Some(data.into());
            self.of_parts.extend(archive.name_of(&entry).map(str::to_owned));
        }
        let mut texture = TextureDisplacement { masks: masks.to_vec(), ..TextureDisplacement::default() };
        let name = metadata(info).find(|(key, _)| *key == TEXTURE).map(|(_, name)| name);
        let settings = name.map(|name| archive.read_json(name)).transpose()?.flatten();
        let layers = settings.and_then(|data| {
            let text = String::from_utf8(data).ok()?;
            let root: serde_json::Value = serde_json::from_str(&text).ok()?;
            let is_layer = |layer: &serde_json::Value| {
                layer.is_object() && layer["slot"].as_u64().is_none_or(|slot| slot < model::MASKS as u64)
            };
            root["layers"].as_array()?.iter().all(is_layer).then_some((text, root))
        });
        let Some((settings, root)) = layers else {
            if let Some(name) = name {
                self.notes.missing("The settings of a displacement by textures are damaged", name);
            }
            // What is painted is worth keeping even without the textures.
            part.texture = (!texture.masks.is_empty()).then(|| texture.into());
            return Ok(());
        };
        texture.settings = settings;
        let images = &mut texture.images;
        for layer in root["layers"].as_array().into_iter().flatten() {
            let Some(entry) = layer["path_in_3mf"].as_str().filter(|e| !e.is_empty()) else { continue };
            if images.iter().any(|(name, _)| name == entry) {
                continue;
            }
            match archive.read(entry)? {
                Some(data) => {
                    images.push((entry.to_owned(), data.into()));
                    self.of_parts.extend(archive.name_of(entry).map(str::to_owned));
                }
                None => self.notes.missing("Images of textures are missing", entry),
            }
        }
        part.texture = Some(texture.into());
        Ok(())
    }

    /// Turns the colours of other programs into filaments.
    fn color(&mut self, part: &mut Part, leaf: Key, of_object: Option<(u32, u32)>) {
        let geometry = &self.geometry[&leaf];
        let file = &self.files[leaf.0];
        let own = file.objects[&leaf.1].color.or(of_object);
        let find = |group: Option<u32>, index: u32| {
            let colors = file.colors.get(&group.or(own.map(|(group, _)| group))?)?;
            colors.get(index as usize).copied()
        };
        let (palette, slots) = (&mut self.colors, &mut self.color_slots);
        let mut slot = |color: Color| {
            *slots.entry(color.0).or_insert_with(|| {
                palette.push(color);
                palette.len() - 1
            })
        };
        let base = own.and_then(|(group, index)| find(Some(group), index)).map(&mut slot);
        let mut colored: Vec<(u32, usize)> = Vec::new();
        for &(triangle, group, index) in &geometry.colors {
            if let Some(color) = find(group, index) {
                colored.push((triangle, slot(color)));
            }
        }
        // The filament of the part is the one that most of it has; only the rest needs painting.
        let mut counts: Vec<usize> = Vec::new();
        for (slot, count) in colored
            .iter()
            .map(|(_, slot)| (*slot, 1))
            .chain(base.map(|b| (b, geometry.mesh.triangles().len() - colored.len())))
        {
            counts.resize(counts.len().max(slot + 1), 0);
            counts[slot] += count;
        }
        let Some(main) = (0..counts.len()).rev().max_by_key(|slot| counts[*slot]).filter(|s| counts[*s] > 0)
        else {
            return;
        };
        // Triangles without a colour stay as they are if any have one.
        let main =
            if base.is_none() && colored.len() < geometry.mesh.triangles().len() { None } else { Some(main) };
        part.set_filament(main);
        let mut paint = Paint::default();
        let state = |slot: usize| State::try_from(slot + 1).ok().filter(|state| *state <= MAX_STATE);
        let mut has_own =
            vec![false; if base.is_some() && base != main { geometry.mesh.triangles().len() } else { 0 }];
        let mut painted: Vec<(u32, usize)> =
            colored.iter().copied().filter(|(_, slot)| Some(*slot) != main).collect();
        if let Some(base) = base.filter(|_| !has_own.is_empty()) {
            colored.iter().for_each(|(triangle, _)| has_own[*triangle as usize] = true);
            painted.extend((0..has_own.len()).filter(|t| !has_own[*t]).map(|t| (t as u32, base)));
            painted.sort_unstable();
        }
        for (triangle, slot) in painted {
            if let Some(state) = state(slot) {
                paint.set(triangle, state);
            }
        }
        part.paint.color = Shared::new(paint);
    }

    fn name_parts(&self, object: &mut Object, index: usize, count: usize) {
        if object.name.is_empty() {
            object.name =
                if count == 1 { self.package.name.clone() } else { format!("Object_{}", index + 1) };
        }
        let name = object.name.clone();
        let mut unnamed = 0;
        for i in 0..object.parts.len() {
            let has_file = object.parts[i].origin.file.is_some();
            let part = object.parts.at_mut(i);
            if part.name.is_empty() {
                unnamed += 1;
                part.name = if unnamed == 1 { name.clone() } else { format!("{name}_{unnamed}") };
            }
            if !has_file && part.is_solid() {
                let file: Arc<Path> = Arc::from(Path::new(&format!("{}.3mf", self.package.name)));
                let origin = &mut part.origin;
                *origin = Origin {
                    file: Some(file),
                    object: origin.object.or(Some(index as u32)),
                    part: origin.part.or(Some(i as u32)),
                    ..origin.clone()
                };
            }
        }
    }

    /// Reads the files that number objects from one.
    fn read_extras(&mut self, objects: &mut [Object]) -> Result<()> {
        let archive = &self.package.archive;
        for name in [super::LAYER_HEIGHTS, PRUSA_LAYER_HEIGHTS] {
            if let Some(data) = archive.read_text(name)? {
                extras::read_layer_heights(&data, objects, &mut self.notes);
            }
        }
        for name in [super::RANGES, PRUSA_RANGES] {
            if let Some(data) = archive.read_text(name)? {
                extras::read_ranges(&data, objects, &mut self.report).map_err(|e| e.at(name))?;
            }
        }
        if let Some(data) = archive.read_text(super::BRIM_EARS)? {
            extras::read_brim_ears(&data, objects, &mut self.notes);
        }
        if let Some(data) = archive.read_text(super::CUTS)? {
            extras::read_cuts(&data, objects).map_err(|e| e.at(super::CUTS))?;
        }
        self.overrides.put_on_objects(objects, &mut self.report);
        Ok(())
    }

    fn read_plates(&mut self, document: &mut Document) -> Result<()> {
        let archive = &self.package.archive;
        let mut plates: Vec<(usize, &Element)> = Vec::new();
        for element in &self.plates {
            let number = metadata(element)
                .find(|(key, _)| *key == "plater_id")
                .and_then(|(_, id)| id.trim().parse().ok());
            let number = number.filter(|n| (1..=1000).contains(n));
            let number = number
                .ok_or_else(|| FormatError::damaged(super::MODEL_SETTINGS, "a plate has no valid number"))?;
            plates.push((number, element));
        }
        plates.sort_by_key(|(number, _)| *number);
        plates.dedup_by_key(|(number, _)| *number);

        let mut custom = None;
        for name in [super::CUSTOM_GCODE, PRUSA_CUSTOM_GCODE] {
            if let Some(data) = archive.read_text(name)? {
                custom = Some(extras::read_custom_gcode(&data, &mut self.notes).map_err(|e| e.at(name))?);
            }
        }
        let mut custom = custom.unwrap_or_default();
        let settings = document.profiles.project.clone();
        let towers = settings.get(keys::WIPE_TOWER_X).zip(settings.get(keys::WIPE_TOWER_Y));

        let nozzles = settings.get_or_default(keys::NOZZLE_DIAMETER);
        let nozzle = nozzles.iter().copied().fold(f64::INFINITY, f64::min);

        document.plates = (0..plates.len().max(1)).map(|_| Plate::default()).collect();
        for index in 0..document.plates.len() {
            let number = plates.get(index).map_or(index + 1, |(number, _)| *number);
            let plate = document.plates.at_mut(index);
            if let Some((_, element)) = plates.get(index) {
                read_plate(element, plate, &mut self.report);
                self.overrides.put_on_plate(number, plate, &mut self.report);
                // Tests bring heights of their own, for the nozzle of the project.
                for key in [keys::LAYER_HEIGHT, keys::INITIAL_LAYER_PRINT_HEIGHT] {
                    if let Some(height) = plate.settings.get(key).filter(|height| *height > nozzle) {
                        plate.settings.remove(key);
                        self.report
                            .invalid
                            .push(rslicer_config::Problem { id: key.id, text: height.to_string() });
                    }
                }
            }
            plate.custom_gcode = custom.remove(&number).unwrap_or_default();
            plate.tower =
                towers.as_ref().and_then(|(x, y)| Some(DVec2::new(*x.get(number - 1)?, *y.get(number - 1)?)));
            let picture = |slot: usize| -> Result<Option<Arc<[u8]>>> {
                let entries = plates.get(index).into_iter().flat_map(|(_, element)| metadata(element));
                let named = entries.filter(|(key, _)| *key == PICTURE_KEYS[slot]).map(|(_, name)| name);
                let usual = format!("Metadata/{}{number}.png", super::PICTURES[slot]);
                let name = named.chain([usual.as_str()]).find(|name| archive.contains(name));
                Ok(archive.read(name.unwrap_or_default())?.map(Arc::from))
            };
            let thumbnails =
                Thumbnails { plate: picture(0)?, no_light: picture(1)?, top: picture(2)?, pick: picture(3)? };
            plate.thumbnails = (thumbnails != Thumbnails::default()).then(|| thumbnails.into());
        }
        document.repair();
        Ok(())
    }

    /// Moves copies from the world, in which plates lie side by side, to their plates.
    fn place(
        &self,
        document: &mut Document,
        mut objects: Vec<Object>,
        index_of: &FxHashMap<Key, usize>,
    ) -> Vec<(u32, InstanceId)> {
        let bed =
            super::write::bed(&document.profiles.project).or(self.options.bed).unwrap_or(DVec2::splat(200.0));
        let count = document.plates.len();
        let grid = PlateGrid::for_count(bed, count);
        let ids: Vec<PlateId> = document.plates.iter().map(|plate| plate.id).collect();

        // The file tells which copy is on which plate, but only for plates with a list of them.
        let mut listed: FxHashMap<(usize, usize), (usize, u32)> = FxHashMap::default();
        for (plate, element) in self.plates.iter().enumerate() {
            for entry in element.all("model_instance") {
                let get = |name| {
                    metadata(entry).find(|(key, _)| *key == name).and_then(|(_, v)| v.trim().parse().ok())
                };
                let object = get("object_id").and_then(|id: u32| index_of.get(&(0, id)));
                if let (Some(object), Some(instance)) = (object, get("instance_id")) {
                    listed.insert((*object, instance as usize), (plate, get("identify_id").unwrap_or(0)));
                }
            }
        }
        for item in &self.assembly {
            let object = item.number::<u32>("object_id").and_then(|id| index_of.get(&(0, id)));
            let transform = item.attribute("transform").and_then(|text| transform(text, 1.0));
            if let (Some(object), Some(instance), Some(transform)) =
                (object, item.number("instance_id"), transform)
                && instance < objects[*object].instances.len()
            {
                objects[*object].instances.at_mut(instance).assembly = Some(transform);
            }
        }

        let mut numbers: Vec<(u32, InstanceId)> = Vec::new();
        for (index, mut object) in objects.into_iter().enumerate() {
            if !self.program.has_plates() {
                object.sort_parts();
                object.recenter_in_place();
            }
            for copy in 0..object.instances.len() {
                let mut transform = object.instances[copy].transform;
                let known =
                    listed.get(&(index, copy)).map(|(plate, _)| *plate).filter(|plate| *plate < count);
                // Other programs have other beds; what matters is that objects stay together.
                let plate = match self.program.has_plates() {
                    true => known.or_else(|| grid.plate_at(object.footprint_center(&transform), count)),
                    false => Some(0),
                };
                if let Some(plate) = plate {
                    transform.translation -= grid.origin(plate);
                }
                if !self.program.has_plates() && !object.floats {
                    object.rest(&mut transform);
                }
                let instance = object.instances.at_mut(copy);
                instance.transform = transform;
                instance.plate = plate.map(|plate| ids[plate]);
            }
            let id = document.append(object);
            if let Some(object) = document.object(id) {
                for (copy, instance) in object.instances.iter().enumerate() {
                    if let Some((_, number)) = listed.get(&(index, copy)).filter(|(_, number)| *number > 0) {
                        numbers.push((*number, instance.id));
                    }
                }
            }
        }
        // The G-code in the file, printers and other programs know the copies by these numbers.
        document.number_instances(&mut numbers);
        numbers.sort_unstable();
        numbers
    }

    /// What the project carries along.
    fn info(&mut self) -> Result<Info> {
        let mut info = Info::default();
        let entries = self.files[0].metadata.iter();
        for (name, value) in
            entries.filter(|(name, value)| !value.is_empty() && !super::OWN_METADATA.contains(&name.as_str()))
        {
            // Descriptions are web pages, which some programs escape twice.
            info.metadata.push((name.clone(), crate::xml::unescape(value.as_bytes()).into_owned()));
        }
        if !self.program.has_plates() {
            return Ok(info);
        }
        let archive = &self.package.archive;
        let mut used: BTreeSet<&str> = self.names.iter().chain(&self.of_parts).map(String::as_str).collect();
        let mut taken = BTreeSet::new();
        for plate in &self.plates {
            used.extend(metadata(plate).filter(|(key, _)| key.ends_with("_file")).map(|(_, name)| name));
        }
        for name in archive.names() {
            let lower = name.to_ascii_lowercase();
            let is_preset = preset_kind(&lower).is_some();
            let is_known = used.iter().any(|known| known.eq_ignore_ascii_case(name))
                || (name == OLD_CAD && archive.contains(CAD))
                || is_own_name(name) && !is_preset;
            if is_known {
                continue;
            }
            // The writer has the same rules. Names that differ only in capitals are one name on many computers.
            if plain_name(name).is_none() || !taken.insert(lower.clone()) {
                let text =
                    "Attached G-code and files with unusual names are not kept when you save the project";
                self.notes.add(ProblemKind::NotKept, text, name.escape_debug().to_string());
                continue;
            }
            let Some(data) = archive.read(name)? else { continue };
            if let Some(kind) = preset_kind(&lower) {
                let json = std::str::from_utf8(&data).ok().and_then(super::without_connections);
                match json {
                    Some(json) => info.presets.push(EmbeddedPreset { kind, json: json.into() }),
                    None => self.notes.missing("A preset in the project is damaged and left out", name),
                }
                continue;
            }
            let path = if name == OLD_CAD { CAD } else { name };
            info.files.push(Attachment { path: path.to_owned(), data: data.into() });
        }
        Ok(info)
    }
}

/// Entries of a plate that name its pictures, in the order of [`PICTURES`](super::PICTURES).
pub(super) const PICTURE_KEYS: [&str; 4] =
    ["thumbnail_file", "thumbnail_no_light_file", "top_file", "pick_file"];

/// Whether files with this name have a meaning in a project, so that nothing else can have it.
pub(super) fn is_own_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    KNOWN.iter().any(|known| known.eq_ignore_ascii_case(name))
        || lower.starts_with("_rels/")
        || lower.starts_with("3d/")
        || lower.contains("/_rels/")
        || lower.starts_with(&native::FOLDER.to_ascii_lowercase())
        || lower.starts_with(&super::TEXTURES.to_ascii_lowercase())
        || is_of_plate(&lower)
        || preset_kind(&lower).is_some()
}

/// Whether a file is one of those that each plate has.
fn is_of_plate(name: &str) -> bool {
    let Some(name) = name.strip_prefix("metadata/") else { return false };
    let number = super::PICTURES.iter().rev().find_map(|prefix| {
        name.strip_prefix(prefix).filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    });
    number.is_some_and(|rest| {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        matches!(rest, ".png" | "_small.png" | ".json" | ".gcode" | ".gcode.md5")
    })
}

fn preset_kind(name: &str) -> Option<PresetKind> {
    let name = name.strip_prefix("metadata/")?.strip_suffix(".config")?;
    let (kind, number) = name.rsplit_once('_')?;
    number.parse::<u32>().ok()?;
    match kind {
        "machine_settings" => Some(PresetKind::Printer),
        "process_settings" | "print_setting" => Some(PresetKind::Process),
        "filament_settings" => Some(PresetKind::Filament),
        _ => None,
    }
}

/// Makes sure that all filaments exist.
// Orca: bbs_3mf.cpp::_load_model_from_file
fn fix_filaments(object: &mut Object, count: usize) {
    let is_valid = |number: Option<i32>| number.is_some_and(|n| n >= 1 && n as usize <= count);
    if !is_valid(object.settings.get(keys::EXTRUDER)) {
        object.settings.set(keys::EXTRUDER, 1);
    }
    let is_single = object.parts.len() == 1;
    for index in 0..object.parts.len() {
        let Some(number) = object.parts[index].settings.get(keys::EXTRUDER) else { continue };
        if is_single || !is_valid(Some(number)) {
            let settings = &mut object.parts.at_mut(index).settings;
            match is_single || number <= 0 {
                true => drop(settings.remove(keys::EXTRUDER)),
                false => settings.set(keys::EXTRUDER, 1),
            }
        }
    }
}

impl ModelFile {
    /// Other files that this one refers to.
    fn paths(&self) -> impl Iterator<Item = &str> {
        let components = self.objects.values().flat_map(|o| &o.components).filter_map(|c| c.path.as_deref());
        components.chain(self.items.iter().filter_map(|i| i.path.as_deref()))
    }
}

impl Geometry {
    fn of(raw: RawMesh) -> Self {
        let RawMesh { mesh, paint: [supports, seam, color, fuzzy], masks, colors, .. } = raw;
        let mesh = if mesh.volume() < 0.0 { mesh.flipped() } else { mesh };
        let paint = Painting {
            supports: supports.into(),
            seam: seam.into(),
            color: color.into(),
            fuzzy: fuzzy.into(),
        };
        Self { mesh: mesh.into(), paint, masks, colors }
    }

    /// The triangles from `first` to `last` on their own.
    fn piece(&self, first: u32, last: u32) -> Self {
        let mesh = self.mesh.subset(first..=last);
        let mesh = if mesh.volume() < 0.0 { mesh.flipped() } else { mesh };
        let paint = self.paint.map(|paint| paint.piece(first..=last));
        Self { mesh: mesh.into(), paint, masks: Vec::new(), colors: Vec::new() }
    }

    fn part(&self, transform: DAffine3) -> Part {
        Part { paint: self.paint.clone(), ..Part::new("", self.mesh.clone()).with_transform(transform) }
    }
}
