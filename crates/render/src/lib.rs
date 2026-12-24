//! wgpu 3D viewport: camera, meshes, bed, toolpaths, picking and gizmos.
//!
//! [`Renderer`] draws a [`Scene`] into a [`Target`] texture; [`Viewport`] shows that texture in egui and redraws it only
//! when something in the scene changed. Nothing here knows about documents or engines.

mod bvh;
mod camera;
mod gizmo;
mod navigator;
mod palette;
mod renderer;
mod scene;
mod toolpath;
mod upload;
mod viewport;

pub use bvh::{Bvh, Hit, Ray};
pub use camera::{Aabb, Camera, CameraMotion, View};
pub use gizmo::{Axis, Gizmo, GizmoDrag, GizmoMode, GizmoResponse, GizmoStyle};
pub use navigator::navigator;
pub use palette::{FeaturePalette, Ramp};
pub use renderer::{Image, Renderer, Target};
pub use scene::{Backdrop, Bed, BedPrint, GpuMesh, Instance, Scene, SectionPlane, ToolpathView};
pub use toolpath::{
    ColorMode, Feature, GpuToolpath, Kind, Layer, Move, ToolState, Toolpath, ToolpathBuilder, ValueRange,
    Visibility,
};
pub use upload::UploadError;
pub use viewport::{Navigation, Viewport};
