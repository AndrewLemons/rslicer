//! Triangle meshes: storage, repair, slicing, booleans, simplification

mod boolean;
mod builder;
mod error;
mod hull;
mod mesh;
pub mod shapes;
mod topology;

pub use boolean::{BooleanOp, Solid, Source, boolean, boolean_traced, intersects_itself, self_union};
pub use builder::MeshBuilder;
pub use error::{MeshError, Monitor, Operand};
pub use hull::convex_hull;
pub use mesh::{MassProperties, Mesh, Stats};
pub use topology::{NONE, Topology};
