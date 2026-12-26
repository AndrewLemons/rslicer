//! Pictures of plates for files and for the screens of printers. Drawn off screen on workers.

use std::sync::Arc;

use egui_wgpu::RenderState;
use glam::UVec2;
use image::RgbaImage;
use rslicer_model::{Document, PlateId};
use rslicer_render::{Aabb, Camera, GpuMesh, Instance, Renderer, Scene, SceneLook, UploadError, View};

use super::matrix;
use crate::state::project::color;
use crate::state::workspace::Photographer;

pub(in crate::view) struct Studio {
    pub render: RenderState,
    pub renderer: Arc<Renderer>,
}

impl Studio {
    fn scene(&self, document: &Document, plate: PlateId) -> Result<(Scene, Aabb), UploadError> {
        let mut meshes: Vec<(*const rslicer_mesh::Mesh, Arc<GpuMesh>)> = Vec::new();
        let mut instances = Vec::new();
        let mut bounds = Aabb::EMPTY;
        for (object, copy) in document.on_plate(plate).filter(|(_, copy)| copy.printable) {
            for part in object.solids() {
                let source = part.mesh.mesh();
                let known = meshes.iter().find(|(of, _)| *of == Arc::as_ptr(source));
                let mesh = match known {
                    Some((_, mesh)) => mesh.clone(),
                    None => {
                        let device = &self.render.device;
                        let mesh = Arc::new(GpuMesh::new(device, source.vertices(), source.triangles())?);
                        meshes.push((Arc::as_ptr(source), mesh.clone()));
                        mesh
                    }
                };
                let matrix = matrix(&(copy.transform * part.transform));
                bounds = bounds.union(mesh.bounds().transformed(&matrix));
                instances.push(Instance::new(mesh, matrix, color(document, object.filament_of(part))));
                for patch in part.paint.color.patches(source) {
                    let skin =
                        GpuMesh::new(&self.render.device, patch.mesh.vertices(), patch.mesh.triangles())?;
                    let color = color(document, usize::from(patch.state) - 1);
                    instances.push(Instance { skin: true, ..Instance::new(skin.into(), matrix, color) });
                }
            }
        }
        Ok((Scene { instances, ..Scene::new(plain(0)) }, bounds))
    }
}

impl Photographer for Studio {
    fn shoot(&self, document: &Document, plate: PlateId, view: View, sizes: &[[u32; 2]]) -> Vec<RgbaImage> {
        // No picture is better than one with parts missing.
        let (mut scene, bounds) = match self.scene(document, plate) {
            Ok(scene) => scene,
            Err(error) => {
                tracing::warn!(%error, "no pictures");
                return Vec::new();
            }
        };
        if bounds.is_empty() {
            return Vec::new();
        }
        let mut shoot = |size: [u32; 2]| {
            let mut camera = Camera::default();
            camera.look(view);
            camera.fit(&bounds, size[0] as f32 / size[1] as f32, FILLED);
            let mut on = |shade: u8| {
                scene.look = plain(shade);
                let (device, queue) = (&self.render.device, &self.render.queue);
                self.renderer.snapshot(device, queue, &scene, &camera, UVec2::from(size))
            };
            // What black and white backgrounds do not agree on is transparent.
            let (black, white) = (on(0)?, on(255)?);
            let pixels = black.rgba.as_chunks::<4>().0.iter().zip(white.rgba.as_chunks::<4>().0);
            let rgba = pixels.flat_map(|(black, white)| {
                let through = (0..3).map(|i| white[i].saturating_sub(black[i])).max().unwrap_or(0);
                let alpha = 255 - through;
                let full = |c: u8| (u32::from(c) * 255 / u32::from(alpha.max(1))).min(255) as u8;
                [full(black[0]), full(black[1]), full(black[2]), alpha]
            });
            RgbaImage::from_raw(size[0], size[1], rgba.collect())
        };
        sizes.iter().filter_map(|size| shoot(*size)).collect()
    }
}

/// How much of a picture is filled.
pub(super) const FILLED: f32 = 0.93;

fn plain(shade: u8) -> SceneLook {
    let c = [shade; 3];
    SceneLook { top: c, bottom: c, plate: c, grid: c, text: c, outline: c, wrong: c, shadow: 0.0 }
}
