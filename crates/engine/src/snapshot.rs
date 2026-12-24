//! What is to be sliced: an immutable copy of everything that the result depends on.

use std::sync::Arc;

use rslicer_config::{CustomGcode, DynamicConfig};
use rslicer_geometry::glam::DAffine3;
use rslicer_mesh::{Mesh, Paint, State};
use rslicer_print::Knot;

/// A plate with objects, settings included. Cheap to clone: meshes and settings are shared.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The settings of printer, process and filaments with their lists as the presets have them. Options that are not
    /// set have their defaults.
    pub config: Arc<DynamicConfig>,
    /// The printer feeds its filaments to a few nozzles as `filament_map` has it, as those of Bambu Lab do.
    pub maps_filaments: bool,
    pub objects: Vec<Object>,
    /// Pauses, filament changes and other insertions at heights.
    pub custom_gcode: Arc<CustomGcode>,
}

#[derive(Clone, Debug, Default)]
pub struct Object {
    pub name: Arc<str>,
    /// In the order of the object list. Later parts take the room of earlier ones, and modifiers change parts before
    /// them.
    pub parts: Arc<[Part]>,
    /// Overrides of the plate's settings. `extruder` sets the filament of every feature without one of its own.
    pub config: Arc<DynamicConfig>,
    pub ranges: Arc<[Range]>,
    /// Edited layer heights. Empty for those that the settings and `ranges` give. Ignored if it does not fit the object.
    pub heights: Arc<[Knot]>,
    /// Where copies stand: from the object to the plate, whose origin is that of the printer's coordinates, in mm. Leave
    /// out those that are not to be printed.
    pub instances: Vec<DAffine3>,
}

/// Settings for a part of an object's height, in mm above the bed. `layer_height` is one of them.
#[derive(Clone, Debug)]
pub struct Range {
    pub from: f64,
    pub to: f64,
    pub config: Arc<DynamicConfig>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PartKind {
    #[default]
    Solid,
    /// Takes its volume away from the parts before it.
    Negative,
    /// Changes the settings of the parts before it where it overlaps them.
    Modifier,
    SupportEnforcer,
    SupportBlocker,
}

/// The states of paint for supports and seams.
pub const ENFORCED: State = 1;
pub const BLOCKED: State = 2;

#[derive(Clone, Debug)]
pub struct Part {
    pub mesh: Arc<Mesh>,
    /// From the mesh to the object.
    pub transform: DAffine3,
    pub kind: PartKind,
    pub config: Arc<DynamicConfig>,
    /// Filaments, counted from one.
    pub colors: Arc<Paint>,
    /// [`ENFORCED`] and [`BLOCKED`].
    pub supports: Arc<Paint>,
    pub seams: Arc<Paint>,
    /// State 1 is fuzzy.
    pub fuzzy_skin: Arc<Paint>,
}

impl Part {
    pub fn new(mesh: impl Into<Arc<Mesh>>) -> Self {
        Self {
            mesh: mesh.into(),
            transform: DAffine3::IDENTITY,
            kind: PartKind::Solid,
            config: Arc::default(),
            colors: Arc::default(),
            supports: Arc::default(),
            seams: Arc::default(),
            fuzzy_skin: Arc::default(),
        }
    }
}

/// Whether two shared values are equal, without looking at them if they are the same one.
pub(crate) fn same<T: PartialEq + ?Sized>(a: &Arc<T>, b: &Arc<T>) -> bool {
    Arc::ptr_eq(a, b) || **a == **b
}

/// What differs between two versions of a part, settings aside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PartChanges {
    /// Shape, kind, colours or fuzzy skin: the slices.
    pub shape: bool,
    pub supports: bool,
    pub seams: bool,
}

impl PartChanges {
    pub fn between(old: &Part, new: &Part) -> Self {
        let affects_support =
            |p: &Part| matches!(p.kind, PartKind::SupportEnforcer | PartKind::SupportBlocker);
        let moved = old.kind != new.kind || old.transform != new.transform || !same(&old.mesh, &new.mesh);
        let only_support = affects_support(old) && affects_support(new);
        Self {
            shape: (moved && !only_support)
                || !same(&old.colors, &new.colors)
                || !same(&old.fuzzy_skin, &new.fuzzy_skin),
            supports: moved || !same(&old.supports, &new.supports),
            seams: moved || !same(&old.seams, &new.seams),
        }
    }
}
