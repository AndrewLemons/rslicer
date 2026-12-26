//! wgpu 3D viewport: camera, meshes, bed, toolpaths, picking and gizmos.
//!
//! [`Renderer`] draws a [`Scene`] into a [`Target`] texture; [`Viewport`] shows that texture in egui and redraws it only
//! when something in the scene changed. Nothing here knows about documents or engines.
//!
//! A viewport that fills the window, with panels on top of it, takes these calls on each frame, in this order:
//!
//! 1. [`Viewport::make_room`] with the part of the window that no panel covers, so that the plate stays in its middle;
//! 2. [`Viewport::frame`], when something should come into view;
//! 3. [`Viewport::camera`] for turning and moving the view, and clicks and drags by [`Viewport::ray`];
//! 4. [`Viewport::paint`] with a [`Scene`] made by [`Scene::new`] from the theme's [`SceneLook`];
//! 5. gizmos and the [`navigator`], all with the rectangle of the whole viewport;
//! 6. the panels, each with [`Viewport::frosted`] below its own translucent color.

mod blur;
mod bvh;
mod camera;
mod gizmo;
mod look;
mod navigator;
mod palette;
mod renderer;
mod scene;
mod shadow;
mod toolpath;
mod upload;
mod viewport;

pub use bvh::{Bvh, Hit, Ray};
pub use camera::{Aabb, Camera, CameraMotion, FreeSpace, View};
pub use gizmo::{Axis, Gizmo, GizmoDrag, GizmoMode, GizmoResponse, GizmoStyle, Typed};
pub use look::SceneLook;
pub use navigator::{Navigation, navigator};
pub use palette::{FeaturePalette, Ramp};
pub use renderer::{Image, Renderer, Target};
pub use scene::{Bed, BedPrint, GpuMesh, Hatch, Instance, Scene, SectionPlane, ToolpathView};
pub use toolpath::{
    ColorMode, Feature, GpuToolpath, Kind, Layer, Move, ToolState, Toolpath, ToolpathBuilder, ValueRange,
    Visibility,
};
pub use upload::UploadError;
pub use viewport::{Pose, Room, Viewport};
