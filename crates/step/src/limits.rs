//! How much a file may ask for. Sizes are checked before anything is set aside for them, as a few bytes can describe a
//! surface of a billion triangles. Files of 100 MB from CAD programs stay well below all of these.

/// Instances in a file, at 12 bytes each.
pub const INSTANCES: usize = 40_000_000;
/// Curves in curves, surfaces in surfaces and assemblies in assemblies.
pub const NESTING: usize = 16;
pub const DEGREE: usize = 25;
/// Points of the net of one B-spline.
pub const CONTROL_POINTS: usize = 1 << 18;
/// Faces of one body, and uses of edges by its faces.
pub const FACES: usize = 1 << 19;
pub const EDGE_USES: usize = 1 << 23;
/// Points that a curve is divided into.
pub const CURVE_POINTS: usize = 1 << 16;
/// Points inside of a face, which has twice as many triangles.
pub const FACE_POINTS: usize = 1 << 19;
/// Triangles of all bodies together.
pub const TRIANGLES: usize = 16 << 20;
/// Bodies at all their places in assemblies.
pub const PLACES: usize = 100_000;
/// Coordinates in mm, after which 32 bits are no longer good for a tenth of a mm.
pub const SIZE: f64 = 1e6;
/// Assemblies in assemblies.
pub const LEVELS: usize = 40;
