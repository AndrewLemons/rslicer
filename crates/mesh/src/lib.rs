//! Triangle meshes: storage, repair, slicing, booleans, simplification

mod boolean;
mod builder;
mod cut;
mod error;
mod hull;
mod mesh;
mod paint;
mod random;
mod repair;
pub mod shapes;
mod simplify;
mod slice;
mod topology;

pub use boolean::{BooleanOp, Solid, Source, boolean, boolean_traced, intersects_itself, self_union};
pub use builder::MeshBuilder;
pub use cut::{
    Connector, ConnectorKind, Cut, CutPart, Dovetail, HOLE_OVERLAP, Plane, cut, cut_dovetail, cut_open,
};
pub use error::{MeshError, Monitor, Operand};
pub use hull::convex_hull;
pub use mesh::{MassProperties, Mesh, Stats};
pub use paint::{BadPaint, Brush, Facets, Fill, MAX_STATE, Paint, Painter, Patch, Selection, State, Stroke};
pub use repair::{RepairReport, Repaired, repair};
pub use simplify::{Simplify, SurfaceSamples, collapse_short_edges, sample_surface, simplify};
pub use slice::{
    Slabs, SliceMode, SliceParams, SliceSegment, project, slice, slice_loops, slice_segments, slice_slabs,
};
pub use topology::{NONE, Topology};
