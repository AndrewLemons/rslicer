//! Keeping the paint of meshes that are changed.

use std::sync::Arc;

use rslicer_mesh::{Mesh, Paint, Painter};

/// The paint of a mesh made from pieces of others. `source` tells for each triangle in which mesh and triangle it lies. The
/// meshes must have the same coordinates.
pub(crate) fn gathered(
    from: &[(&Mesh, &Paint)],
    to: &Arc<Mesh>,
    source: impl Fn(usize) -> Option<(usize, u32)>,
) -> Paint {
    let mut paint = Paint::default();
    if from.iter().all(|(_, paint)| paint.is_empty()) {
        return paint;
    }
    // Most triangles are as they were. Only what lay on the others has to be compared by position.
    let mut changed = vec![[const { Vec::new() }; 2]; from.len()];
    for triangle in 0..to.triangles().len() {
        let Some((index, source)) = source(triangle) else { continue };
        let (mesh, old) = from[index];
        if mesh.corners(source as usize) == to.corners(triangle) {
            paint.copy(triangle as u32, old, source);
        } else {
            // Repairs and differences turn some triangles inside out.
            let is_flipped = mesh.area_vector(source as usize).dot(to.area_vector(triangle)) < 0.0;
            changed[index][usize::from(is_flipped)].push(source);
        }
    }
    if changed.iter().flatten().all(Vec::is_empty) {
        return paint;
    }
    let mut painter = Painter::new(Arc::clone(to), &paint);
    for ((mesh, old), changed) in from.iter().zip(changed) {
        for (mut sources, is_flipped) in changed.into_iter().zip([false, true]) {
            sources.sort_unstable();
            sources.dedup();
            let mut paint = Paint::default();
            for (index, source) in sources.iter().enumerate() {
                paint.copy(index as u32, old, *source);
            }
            let piece = mesh.subset(sources);
            if is_flipped {
                transfer_flipped(&piece, &paint, &mut painter);
            } else {
                paint.transfer(&piece, &mut painter);
            }
        }
    }
    painter.paint()
}

/// The paint of a mesh whose surface coincides with that of others, in part at least.
pub(crate) fn transferred(from: &Mesh, paint: &Paint, to: &Arc<Mesh>) -> Paint {
    let mut painter = Painter::new(Arc::clone(to), &Paint::default());
    paint.transfer(from, &mut painter);
    painter.paint()
}

/// The paint of a mesh whose triangles are turned the other way, like those of a mirrored one.
pub(crate) fn flipped(from: &Mesh, paint: &Paint) -> Paint {
    let mut painter = Painter::new(Arc::new(from.flipped()), &Paint::default());
    transfer_flipped(from, paint, &mut painter);
    painter.paint()
}

/// Not every way to divide a triangle has a mirror image, so the pieces are painted again one by one.
fn transfer_flipped(from: &Mesh, paint: &Paint, painter: &mut Painter) {
    for patch in paint.patches(from) {
        let mut whole = Paint::default();
        (0..patch.mesh.triangles().len() as u32).for_each(|t| whole.set(t, patch.state));
        whole.transfer(&patch.mesh.flipped(), painter);
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::glam::DVec3;
    use rslicer_mesh::{NONE, Plane, cut, shapes};

    use super::*;

    fn surface(mesh: &Mesh) -> f64 {
        (0..mesh.triangles().len()).map(|t| 0.5 * mesh.area_vector(t).length()).sum()
    }

    fn area(mesh: &Mesh, paint: &Paint, state: u8) -> f64 {
        paint.patches(mesh).iter().filter(|p| p.state == state).map(|p| surface(&p.mesh)).sum()
    }

    /// A cube of which half of every other triangle is painted, and the others whole.
    fn painted_cube() -> (Mesh, Paint) {
        let cube = shapes::cuboid(20.0, 20.0, 20.0);
        let mut paint = Paint::default();
        for t in 0..cube.triangles().len() as u32 {
            paint.set_hex(t, if t % 2 == 0 { "481" } else { "4" }).unwrap();
        }
        (cube, paint)
    }

    #[test]
    fn cuts_keep_the_paint() {
        let (cube, paint) = painted_cube();
        let halves = cut(&cube, Plane::through(DVec3::splat(9.0), DVec3::new(0.3, 0.2, 1.0)));
        let halves = [halves.upper, halves.lower].map(|half| {
            let mesh = Arc::new(half.mesh);
            let source = |t: usize| (half.sources[t] != NONE).then_some((0, half.sources[t]));
            let paint = gathered(&[(&cube, &paint)], &mesh, source);
            (mesh, paint)
        });
        for state in [1, 2] {
            let before = area(&cube, &paint, state);
            let after: f64 = halves.iter().map(|(mesh, paint)| area(mesh, paint, state)).sum();
            assert!((before - after).abs() < 0.01 * before, "state {state}: {before} became {after}");
        }
    }

    #[test]
    fn flipping_keeps_the_paint() {
        let (cube, paint) = painted_cube();
        let flipped = flipped(&cube, &paint);
        for state in [1, 2] {
            let (before, after) = (area(&cube, &paint, state), area(&cube.flipped(), &flipped, state));
            assert!((before - after).abs() < 0.02 * before, "state {state}: {before} became {after}");
        }
    }
}
