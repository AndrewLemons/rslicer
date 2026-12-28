//! Objects, their parts and their printed copies.

use std::path::Path;
use std::sync::Arc;

use rslicer_config::{DynamicConfig, Lookup, keys};
use rslicer_geometry::Aabb;
use rslicer_geometry::glam::{DAffine3, DVec2, DVec3, Vec3};
use rslicer_mesh::{ConnectorKind, Mesh, Paint};

use crate::paint;
use crate::shared::Node;
use crate::{InstanceId, List, ObjectId, PartId, PlateId, Shared, SharedMesh};

/// Something to print, made of parts and placed any number of times.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Object {
    /// Assigned when the object is added to a document.
    pub id: ObjectId,
    pub name: String,
    /// The author's name for a group of objects in published projects.
    pub module: String,
    /// The file it was read from.
    pub file: Option<Arc<Path>>,
    /// Solids first; see [`Object::sort_parts`].
    pub parts: List<Part>,
    pub instances: List<Instance>,
    /// Overrides of process settings. `extruder` is the filament, see [`Object::filament`].
    pub settings: DynamicConfig,
    /// Overrides between two heights, sorted and not overlapping.
    pub height_ranges: Vec<HeightRange>,
    /// Variable layer heights, sorted by height. Empty for uniform layers.
    pub layer_heights: Shared<Vec<Knot>>,
    pub brim_ears: Vec<BrimEar>,
    /// Whether it falls onto the plate when it is moved.
    pub floats: bool,
    /// What it was cut from.
    pub cut: Option<CutGroup>,
}

/// A mesh in an object.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// Assigned when the object is added to a document.
    pub id: PartId,
    pub name: String,
    pub kind: PartKind,
    /// In the coordinates of the file it came from, so that identical parts can share it.
    pub mesh: SharedMesh,
    /// From the mesh to the object, whose origin is the middle of the footprint at the bottom.
    pub transform: DAffine3,
    /// Overrides of process settings. `extruder` is the filament, see [`Part::filament`].
    pub settings: DynamicConfig,
    pub paint: Painting,
    pub origin: Origin,
    /// How it was drawn, if it is a text or a drawing.
    pub emboss: Option<Shared<Emboss>>,
    pub cut: Option<CutRole>,
    /// Texture displacement, carried along for the engine and for files.
    pub texture: Option<Shared<TextureDisplacement>>,
}

/// What a part does. The order is that of the parts of an object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PartKind {
    #[default]
    Solid,
    /// Cut out of the solids.
    Negative,
    /// Other settings where it overlaps.
    Modifier,
    SupportBlocker,
    SupportEnforcer,
    /// Pulls the seam to a place where it overlaps the outer wall.
    Seam(SeamModifier),
}

/// Where in a seam modifier the seam goes. Those that decide the place come before those that only weigh it.
// Orca: Model.hpp::ModelVolumeType, PRECISE_SEAM_*
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SeamModifier {
    Center,
    Left,
    Right,
    Enforced,
    Blocked,
    Neutral,
}

/// A printed copy of an object. Copies share meshes, settings and slicing work.
#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    /// Assigned when the object is added to a document.
    pub id: InstanceId,
    /// `None` for a copy parked beside the plates; it is then relative to the first plate.
    pub plate: Option<PlateId>,
    /// From the object to its plate, whose origin is the front left corner.
    pub transform: DAffine3,
    /// Off keeps it on the plate without printing it.
    pub printable: bool,
    /// Where it is in the assembled product, if anywhere else.
    pub assembly: Option<DAffine3>,
}

/// Settings for a range of heights.
#[derive(Clone, Debug, PartialEq)]
pub struct HeightRange {
    pub from: f64,
    pub to: f64,
    pub settings: DynamicConfig,
}

/// The layer height at a height, interpolated in between.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Knot {
    pub z: f64,
    pub height: f64,
}

/// A disc under a corner that keeps it down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrimEar {
    /// In the coordinates of the object.
    pub position: DVec3,
    pub radius: f64,
}

/// What is painted on a part.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Painting {
    pub supports: Shared<Paint>,
    pub seam: Shared<Paint>,
    /// Filaments, counted from one.
    pub color: Shared<Paint>,
    pub fuzzy: Shared<Paint>,
}

/// Where the mesh of a part came from, to find it again when the file changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Origin {
    pub file: Option<Arc<Path>>,
    /// Index of the object and of the part within the file.
    pub object: Option<u32>,
    pub part: Option<u32>,
    /// What was subtracted from the coordinates in the file.
    pub offset: DVec3,
    /// The factor by which a file without units, or in inches or meters, was enlarged; 0 is not used.
    pub unit: Unit,
}

/// The unit a file was read in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Unit {
    #[default]
    Millimeter,
    Inch,
    Meter,
}

impl Unit {
    pub fn in_mm(self) -> f64 {
        match self {
            Self::Millimeter => 1.0,
            Self::Inch => 25.4,
            Self::Meter => 1000.0,
        }
    }
}

/// The objects that came from one cut have the same group.
// Orca: ObjectID.hpp::CutObjectBase
#[derive(Clone, Debug, PartialEq)]
pub struct CutGroup {
    pub id: u64,
    /// How many objects belong together; an incomplete group can no longer be reassembled.
    pub pieces: u32,
    pub connectors: u32,
}

/// The part a mesh plays in a cut.
// Orca: Model.hpp::ModelVolume::CutInfo
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CutRole {
    pub from_upper: bool,
    pub connector: Option<PartConnector>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartConnector {
    pub kind: ConnectorKind,
    pub radius_tolerance: f64,
    pub depth_tolerance: f64,
}

/// A text or a drawing raised from or sunk into a surface.
// Orca: EmbossShape.hpp, TextConfiguration.hpp
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Emboss {
    pub shape: EmbossShape,
    /// Set for text.
    pub text: Option<TextStyle>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EmbossShape {
    /// Millimetres per unit of the drawing.
    pub scale: f64,
    pub depth: f64,
    /// Follows the surface below instead of being flat.
    pub on_surface: bool,
    /// Whether the outline had to be repaired and may differ from the drawing.
    pub is_healed: bool,
    pub file: Option<SvgFile>,
    /// How the mesh in a project file was moved against the drawing. `None` once the solid is made anew.
    pub correction: Option<DAffine3>,
}

impl Default for EmbossShape {
    fn default() -> Self {
        Self { scale: 1.0, depth: 1.0, on_surface: false, is_healed: true, file: None, correction: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SvgFile {
    /// Where it was read from.
    pub path: String,
    /// Its name in the project file.
    pub entry: String,
    pub data: Option<Arc<[u8]>>,
}

/// A text and its font.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextStyle {
    pub text: String,
    pub name: String,
    /// How to find the font, in the form that `font_kind` tells.
    pub font: String,
    pub font_kind: String,
    /// Height of a line in mm.
    pub size: f64,
    /// In font units.
    pub char_gap: Option<i32>,
    pub line_gap: Option<i32>,
    /// Outward offset in font units.
    pub boldness: Option<f64>,
    pub skew: Option<f64>,
    /// Each glyph is turned to the surface on its own.
    pub per_glyph: bool,
    /// 0 to 2 for left, center and right, and for top, center and bottom.
    pub align: [u8; 2],
    /// Index in a font collection.
    pub collection: Option<u32>,
    pub family: Option<String>,
    pub face: Option<String>,
    pub style: Option<String>,
    pub weight: Option<String>,
    /// How glyphs are chosen and placed: `full`, followed by `kern` and `liga` where these are on. `None` is the simple way
    /// of the reference, which knows neither this nor `variations`.
    pub shaping: Option<String>,
    /// The instance of a variable font, such as `wght=700,wdth=80`.
    pub variations: Option<String>,
}

/// Displacement of a surface by images.
// Orca: TextureDisplacement.hpp::TextureDisplacementLayer
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextureDisplacement {
    /// The layers and options in the reference's JSON form.
    pub settings: String,
    /// Where each of the up to eight layers applies.
    pub masks: Vec<Paint>,
    /// Name in the project file and content of the images.
    pub images: Vec<(String, Arc<[u8]>)>,
}

impl PartKind {
    /// Whether it can have settings of its own that take effect.
    pub fn has_settings(self) -> bool {
        matches!(self, Self::Solid | Self::Modifier)
    }
}

impl Painting {
    pub fn is_empty(&self) -> bool {
        self.all().iter().all(|p| p.is_empty())
    }

    pub fn all(&self) -> [&Shared<Paint>; 4] {
        [&self.supports, &self.seam, &self.color, &self.fuzzy]
    }

    /// Applies a function to each kind of painting that is not empty.
    pub fn map(&self, change: impl Fn(&Paint) -> Paint) -> Self {
        let [supports, seam, color, fuzzy] =
            self.all().map(|paint| if paint.is_empty() { paint.clone() } else { Shared::new(change(paint)) });
        Self { supports, seam, color, fuzzy }
    }

    /// As [`paint::gathered`], for each kind of painting.
    pub(crate) fn gathered(
        from: &[(&Mesh, &Self)],
        to: &Arc<Mesh>,
        source: impl Fn(usize) -> Option<(usize, u32)>,
    ) -> Self {
        let one = |of: fn(&Self) -> &Paint| {
            let from: Vec<_> = from.iter().map(|(mesh, painting)| (*mesh, of(painting))).collect();
            Shared::new(paint::gathered(&from, to, &source))
        };
        Self {
            supports: one(|p| &p.supports),
            seam: one(|p| &p.seam),
            color: one(|p| &p.color),
            fuzzy: one(|p| &p.fuzzy),
        }
    }
}

impl Node for Object {
    type Id = ObjectId;

    fn id(&self) -> ObjectId {
        self.id
    }
}

impl Node for Part {
    type Id = PartId;

    fn id(&self) -> PartId {
        self.id
    }
}

impl Node for Instance {
    type Id = InstanceId;

    fn id(&self) -> InstanceId {
        self.id
    }
}

impl Part {
    pub fn new(name: impl Into<String>, mesh: impl Into<SharedMesh>) -> Self {
        Self {
            id: PartId::default(),
            name: name.into(),
            kind: PartKind::Solid,
            mesh: mesh.into(),
            transform: DAffine3::IDENTITY,
            settings: DynamicConfig::new(),
            paint: Painting::default(),
            origin: Origin::default(),
            emboss: None,
            cut: None,
            texture: None,
        }
    }

    pub fn with_kind(self, kind: PartKind) -> Self {
        Self { kind, ..self }
    }

    pub fn with_transform(self, transform: DAffine3) -> Self {
        Self { transform, ..self }
    }

    pub fn is_solid(&self) -> bool {
        self.kind == PartKind::Solid
    }

    /// The filament slot, counted from zero, if it is not the object's.
    pub fn filament(&self) -> Option<usize> {
        filament_of(&self.settings)
    }

    pub fn set_filament(&mut self, slot: Option<usize>) {
        set_filament(&mut self.settings, slot);
    }
}

impl Instance {
    pub fn new(plate: PlateId, transform: DAffine3) -> Self {
        Self { id: InstanceId::default(), plate: Some(plate), transform, printable: true, assembly: None }
    }
}

pub(crate) fn filament_of(settings: &DynamicConfig) -> Option<usize> {
    let number = settings.get(keys::FILAMENT_FOR_OBJECT)?;
    usize::try_from(number).ok()?.checked_sub(1)
}

pub(crate) fn set_filament(settings: &mut DynamicConfig, slot: Option<usize>) {
    match slot {
        Some(slot) => settings.set(keys::FILAMENT_FOR_OBJECT, slot as i32 + 1),
        None => {
            settings.remove(keys::FILAMENT_FOR_OBJECT);
        }
    }
}

impl Object {
    /// An object without instances. The parts keep their places relative to each other, and the origin becomes the middle of
    /// their footprint, at the bottom.
    pub fn new(name: impl Into<String>, parts: impl IntoIterator<Item = Part>) -> Self {
        let mut object = Self { name: name.into(), parts: parts.into_iter().collect(), ..Self::default() };
        object.sort_parts();
        object.recenter();
        object
    }

    /// The filament slot of parts without one of their own, counted from zero.
    pub fn filament(&self) -> usize {
        filament_of(&self.settings).unwrap_or(0)
    }

    pub fn set_filament(&mut self, slot: usize) {
        set_filament(&mut self.settings, Some(slot));
    }

    /// The filament slot of a part.
    pub fn filament_of(&self, part: &Part) -> usize {
        part.filament().unwrap_or_else(|| self.filament())
    }

    pub fn solids(&self) -> impl Iterator<Item = &Arc<Part>> + Clone {
        self.parts.iter().filter(|p| p.is_solid())
    }

    pub fn has_kind(&self, kind: PartKind) -> bool {
        self.parts.iter().any(|p| p.kind == kind)
    }

    /// Number of triangles of all parts.
    pub fn triangles(&self) -> usize {
        self.parts.iter().map(|p| p.mesh.triangles().len()).sum()
    }

    /// Bounds of the printed parts after a transform.
    pub fn bounds(&self, by: &DAffine3) -> Aabb<DVec3> {
        self.solids().fold(Aabb::EMPTY, |all, p| all.union(p.mesh.extent(&(*by * p.transform))))
    }

    /// The points of the printed parts that decide how the object rests on something, after a transform.
    pub fn extreme_points(&self, by: DAffine3) -> impl Iterator<Item = DVec3> + '_ {
        self.solids().flat_map(move |p| {
            let by = by * p.transform;
            p.mesh.extreme_points().iter().map(move |v: &Vec3| by.transform_point3(v.as_dvec3()))
        })
    }

    /// Volume of the printed parts in mm³, counting overlaps twice.
    pub fn volume(&self) -> f64 {
        self.solids().map(|p| (p.mesh.volume() * p.transform.matrix3.determinant()).abs()).sum()
    }

    /// Moves the origin to the middle of the footprint, at the bottom, and returns where it was moved to.
    pub fn recenter(&mut self) -> DVec3 {
        // Exact, and without the hulls of the parts: making those takes longer than slicing, and nothing else may need them.
        let bounds = |only_solids: bool| {
            let parts = self.parts.iter().filter(|p| p.is_solid() || !only_solids);
            parts.fold(Aabb::EMPTY, |all, p| all.union(p.mesh.bounds_transformed(&p.transform)))
        };
        let solid = bounds(true);
        let bounds = if solid.is_empty() { bounds(false) } else { solid };
        if bounds.is_empty() {
            return DVec3::ZERO;
        }
        let center = bounds.center().with_z(bounds.min.z);
        if center != DVec3::ZERO {
            self.shift(-center);
        }
        center
    }

    /// As [`Object::recenter`], and moves the instances so that everything stays in place.
    pub fn recenter_in_place(&mut self) {
        let center = self.recenter();
        if center != DVec3::ZERO {
            self.instances.edit_where(|_| true, |i| i.transform *= DAffine3::from_translation(center));
        }
    }

    /// Moves the content without moving the instances.
    pub(crate) fn shift(&mut self, by: DVec3) {
        self.parts.edit_where(|_| true, |part| part.transform.translation += by);
        self.brim_ears.iter_mut().for_each(|ear| ear.position += by);
        for instance in 0..self.instances.len() {
            if self.instances[instance].assembly.is_some()
                && let Some(assembly) = &mut self.instances.at_mut(instance).assembly
            {
                *assembly *= DAffine3::from_translation(-by);
            }
        }
    }

    /// Brings the parts in the order of their kinds; parts of a kind keep theirs. Later parts of a kind win where they
    /// overlap.
    // Orca: Model.cpp::ModelObject::sort_volumes
    pub fn sort_parts(&mut self) {
        self.parts.sort_by_key(|p| p.kind);
    }

    /// Where the footprint of the object is on the plate, for a copy with this transform.
    pub fn footprint_center(&self, by: &DAffine3) -> DVec2 {
        self.bounds(by).center().truncate()
    }

    /// Lifts or lowers a transform until the object stands on the plate.
    pub fn rest(&self, transform: &mut DAffine3) {
        let bounds = self.bounds(transform);
        if !bounds.is_empty() {
            transform.translation.z -= bounds.min.z;
        }
    }

    /// After moving: stands the object on the plate, unless it floats on purpose or has been sunk into the plate.
    // Orca: Model.cpp::ModelObject::ensure_on_bed
    pub fn settle(&self, transform: &mut DAffine3) {
        let bounds = self.bounds(transform);
        if !bounds.is_empty() && !self.floats && bounds.min.z > 0.0 {
            transform.translation.z -= bounds.min.z;
        }
    }
}
