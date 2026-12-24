use std::ops::ControlFlow;
use std::sync::Arc;

use rslicer_geometry::TriangleTree;

use super::brush::{FlatTriangle, Tool};
use super::{Paint, Painter};
use crate::Mesh;

impl Paint {
    /// Paints another mesh like this one where their surfaces coincide, on top of the paint in `painter`. For meshes that
    /// were cut, repaired or otherwise changed in part. Both must be in the same coordinates.
    // Orca: TriangleSelector.cpp::remap_painting
    pub fn transfer(&self, from: &Mesh, painter: &mut Painter) {
        if self.is_empty() {
            return;
        }
        let mesh = Arc::clone(painter.mesh());
        let tree = TriangleTree::new(mesh.view());
        for patch in self.patches(from) {
            for t in 0..patch.mesh.triangles().len() {
                let corners = patch.mesh.corners(t);
                let Some(tool) = Tool::on_triangle(corners) else { continue };
                let _ = tree.visit_in_box(mesh.view(), &FlatTriangle::bounds(corners), |target| {
                    if tool.reaches(mesh.area_vector(target).normalize_or_zero()) {
                        painter.cover_triangle(target as u32, &tool, patch.state);
                    }
                    ControlFlow::Continue(())
                });
            }
        }
    }
}
