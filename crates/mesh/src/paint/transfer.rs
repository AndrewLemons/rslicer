use std::hash::{Hash, Hasher};
use std::ops::{ControlFlow, RangeInclusive};
use std::sync::Arc;

use rslicer_geometry::TriangleTree;

use super::brush::{FlatTriangle, Tool};
use super::{Paint, Painter, Reader, Step};
use crate::Mesh;

impl Paint {
    /// Paints a triangle like a triangle of another mesh that has the same corners in the same order.
    pub fn copy(&mut self, triangle: u32, from: &Paint, source: u32) {
        let begin = self.digit_count;
        if let Ok(i) = from.find(source) {
            from.steps(i, |step| self.push_step(step));
        } else {
            self.push_step(Step::Leaf(0));
        }
        // What was copied is as sound as the original.
        let _ = self.enter(triangle, begin);
    }

    /// The paint of a row of triangles, counted from the first of them.
    pub fn piece(&self, triangles: RangeInclusive<u32>) -> Paint {
        let first = *triangles.start();
        let start = self.triangles.partition_point(|t| t.0 < first);
        let mut piece = Paint::default();
        for &(triangle, _) in self.triangles[start..].iter().take_while(|t| t.0 <= *triangles.end()) {
            piece.copy(triangle - first, self, triangle);
        }
        piece
    }

    /// Goes through the tree of the painted triangle at a place in the list.
    fn steps(&self, index: usize, mut visit: impl FnMut(Step)) {
        let mut reader = Reader { paint: self, at: self.triangles[index].1 };
        let mut missing = 1usize;
        while missing > 0
            && let Some(step) = reader.step()
        {
            missing -= 1;
            if let Step::Divided(division) = step {
                missing += division.children();
            }
            visit(step);
        }
    }

    /// Bytes in use.
    pub fn memory(&self) -> usize {
        size_of_val(&*self.triangles) + self.digits.len()
    }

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

/// Equal for equal paint, however it came about.
impl Hash for Paint {
    fn hash<H: Hasher>(&self, h: &mut H) {
        for (i, &(triangle, _)) in self.triangles.iter().enumerate() {
            h.write_u32(triangle);
            self.steps(i, |step| {
                h.write_u8(match step {
                    Step::Leaf(state) => state << 1,
                    Step::Divided(division) => division.sides << 4 | division.corner << 2 | 1,
                });
            });
        }
        h.write_usize(self.triangles.len());
    }
}

#[cfg(test)]
mod tests {
    use std::hash::DefaultHasher;

    use super::*;

    #[test]
    fn copied_paint_is_the_same() {
        let mut paint = Paint::default();
        paint.set_hex(3, "84443").unwrap();
        paint.set(7, 20);
        // In another order, and with leftovers.
        let mut copy = Paint::default();
        copy.set(3, 5);
        copy.copy(7, &paint, 7);
        copy.copy(3, &paint, 3);
        copy.set(8, 1);
        copy.copy(8, &paint, 1);
        assert_eq!(copy, paint);
        let hash = |paint: &Paint| {
            let mut h = DefaultHasher::new();
            paint.hash(&mut h);
            h.finish()
        };
        assert_eq!(hash(&copy), hash(&paint));
        copy.copy(4, &paint, 3);
        assert_ne!(hash(&copy), hash(&paint));
        assert_eq!(copy.hex(4).as_deref(), Some("84443"));
        let piece = copy.piece(4..=7);
        assert_eq!(piece.triangles().collect::<Vec<_>>(), [0, 3]);
        assert_eq!(piece.hex(0).as_deref(), Some("84443"));
    }
}
