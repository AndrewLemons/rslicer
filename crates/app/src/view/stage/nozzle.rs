//! The nozzle where the moves on show end, standing on what it prints.

use std::sync::{Arc, LazyLock};

use egui::Ui;
use glam::{Mat4, Vec3};
use rslicer_mesh::{Mesh, shapes};
use rslicer_render::Instance;

use crate::state::layers::LayersOnShow;
use crate::view::Shell;

/// How high it is, in mm, and on the screen at least, in points: from far away it is larger than it is.
const HEIGHT: f32 = 12.0;
const LEAST: f32 = 30.0;
const BRASS: [u8; 3] = [0xD8, 0xA0, 0x3C];
const STEEL: [u8; 3] = [0x7C, 0x82, 0x8A];

/// The cone with its hexagon, the thread above it, and what it darkens around the tip.
static PARTS: LazyLock<[(Arc<Mesh>, [u8; 3], f32); 4]> = LazyLock::new(|| {
    let turned = |profile: &[(f64, f64)], sides| Arc::new(shapes::revolve(profile, sides, 0.0));
    let spot = |radius| turned(&[(0.0, 0.0), (radius, 0.0), (radius, 0.02), (0.0, 0.02)], 40);
    [
        (turned(&[(0.0, 0.0), (0.5, 0.0), (2.9, 3.4), (2.9, 3.8), (0.0, 3.8)], 48), BRASS, 1.0),
        (turned(&[(0.0, 3.8), (3.6, 3.8), (3.6, 7.0), (0.0, 7.0)], 6), BRASS, 1.0),
        (turned(&[(0.0, 7.0), (2.6, 7.0), (2.6, 12.0), (0.0, 12.0)], 32), STEEL, 1.0),
        (spot(2.2), [0; 3], 0.3),
    ]
});

impl Shell {
    pub(super) fn nozzle(&mut self, ui: &Ui, shown: &LayersOnShow) -> Vec<Instance> {
        let Some(at) = shown.nozzle else { return Vec::new() };
        let at = at + self.workspace.plate_origin(self.workspace.plate());
        let far = self.viewport.view.camera.mm_per_point(at, self.viewport.rect.height());
        let size = (LEAST * far / HEIGHT).max(1.0);
        let place = Mat4::from_translation(at + Vec3::Z * 0.02) * Mat4::from_scale(Vec3::splat(size));
        let device = self.viewport.render.device.clone();
        let meshes = &mut self.viewport.meshes;
        let parts = PARTS.iter().filter_map(|(mesh, color, opacity)| {
            let mesh = meshes.get(&device, ui.ctx(), mesh)?;
            // It belongs to no print, so it casts no shadow on the plate.
            Some(Instance { opacity: *opacity, skin: true, ..Instance::new(mesh, place, *color) })
        });
        parts.collect()
    }
}
