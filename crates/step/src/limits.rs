//! How much a file may ask for. Sizes are checked before anything is set aside for them, as a few bytes can describe a
//! surface of a billion triangles. Files of 100 MB from CAD programs stay well below all of these.

/// Instances in a file, at 12 bytes each.
pub const INSTANCES: usize = 40_000_000;
/// Curves in curves, surfaces in surfaces and assemblies in assemblies.
pub const NESTING: usize = 16;
pub const DEGREE: usize = 25;
/// Points of the net of one B-spline.
pub const CONTROL_POINTS: usize = 1 << 18;
/// Points of all splines that are in memory at the same time, at 32 bytes each.
pub const LIVE_CONTROL_POINTS: usize = 8 << 20;
/// Curves on surfaces, offsets of offsets and the like take many points of others for one of their own.
pub const COST: usize = 500;
/// Faces of one body, and uses of edges by its faces.
pub const FACES: usize = 1 << 19;
pub const EDGE_USES: usize = 1 << 23;
/// Points that a curve is divided into.
pub const CURVE_POINTS: usize = 1 << 16;
/// Points of all edges together.
pub const EDGE_POINTS: usize = 8 << 20;
/// Points inside of a face, which has twice as many triangles.
pub const FACE_POINTS: usize = 1 << 18;
/// Triangles of all bodies together.
pub const TRIANGLES: usize = 8 << 20;
/// Points of faces that are filled at the same moment, each of which takes about 400 bytes until the face is done.
pub const LIVE_FACE_POINTS: usize = 3 * FACE_POINTS;
/// Points found on surfaces and the like, all together. Real files need less than a tenth.
pub const WORK: usize = 1 << 28;
/// Items of representations that are looked at, all together.
pub const ITEMS: usize = 8 << 20;
/// Bytes of a name, of which few are longer than a line.
pub const NAME: usize = 1000;
/// Bodies at all their places in assemblies.
pub const PLACES: usize = 100_000;
/// Coordinates in mm, after which 32 bits are no longer good for a tenth of a mm.
pub const SIZE: f64 = 1e6;
/// How far edges may be from their surface, in mm, before anyone is told.
pub const OFF: f64 = 0.01;
/// Assemblies in assemblies.
pub const LEVELS: usize = 40;
