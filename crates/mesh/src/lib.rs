//! Triangle meshes and what the slicer does with them.
//!
//! A [`Mesh`] never changes. Share it through an `Arc`: bounds, volume and the like are computed once, when first needed,
//! and every operation returns a new mesh. Vertices are in mm.
//!
//! | To | Use |
//! | --- | --- |
//! | make meshes | [`MeshBuilder`], [`Mesh::new`], [`Mesh::from_soup`], [`shapes`], [`convex_hull`] |
//! | ask what joins what | [`Topology`], [`Mesh::stats`], [`Mesh::split`] |
//! | close and orient damaged meshes | [`repair`] |
//! | slice into areas | [`slice()`]; for loops or single segments [`slice_loops`], [`slice_segments`] |
//! | find the surfaces facing up and down in each layer | [`slice_slabs`], [`project`] |
//! | combine solids | [`boolean`], or [`Solid`] for several steps in a row |
//! | cut in two and join again | [`cut`], [`cut_dovetail`], [`Connector`] |
//! | reduce triangles | [`simplify`], [`collapse_short_edges`], [`coarsened`] |
//! | paint supports, seams and colours | [`Painter`] to edit, [`Paint`] to store, [`Facets`] to show |
//! | measure | [`Features`], [`measure`] |
//! | lay an object flat | [`resting_faces`], [`lay_flat`] |
//!
//! Operations that can take long accept a [`Monitor`] for progress and cancellation. Results do not depend on the number of
//! threads. Where new triangles come from old ones, `sources` tells which, so that paint and selections can follow.

mod boolean;
mod builder;
mod cut;
mod ears;
mod error;
mod faces;
mod hull;
mod measure;
mod mesh;
mod paint;
mod random;
mod repair;
mod rest;
pub mod shapes;
mod simplify;
mod slice;
mod topology;

pub use boolean::{BooleanOp, Solid, Source, boolean, boolean_traced, intersects_itself, self_union};
pub use builder::MeshBuilder;
pub use cut::{
    Connector, ConnectorKind, Cut, CutPart, Dovetail, HOLE_OVERLAP, Plane, cut, cut_dovetail, cut_open,
    triangulate_loops,
};
pub use error::{MeshError, Monitor, Operand};
pub use hull::convex_hull;
pub use measure::{Angle, Feature, Features, Mating, Measurement, Span, mate, measure};
pub use mesh::{MassProperties, Mesh, Stats};
pub use paint::{
    BadPaint, Brush, Facets, Fill, MAX_PIECES, MAX_STATE, Paint, Painted, Painter, Patch, Selection, State,
    Stroke, limit_pieces,
};
pub use repair::{RepairReport, Repaired, repair};
pub use rest::{
    RestingFace, largest_resting_face, lay_flat, resting_face_at, resting_face_towards, resting_faces,
};
pub use simplify::{Simplify, SurfaceSamples, coarsened, collapse_short_edges, sample_surface, simplify};
pub use slice::{
    MAX_CROSSINGS, Slabs, SliceMode, SliceParams, SliceSegment, project, slice, slice_loops, slice_segments,
    slice_slabs,
};
pub use topology::{NONE, Topology};
