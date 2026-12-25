//! Keeps the number of pieces that paint divides triangles into within what fits into memory.

use rslicer_geometry::glam::Vec3;

use super::{Division, MAX_STATE, Paint, Reader, State, Step, midpoint};
use crate::Mesh;

/// Pieces of divided triangles that all paint of a project may have. While slicing, each can need as much memory as a small
/// island of the model, some 1000 bytes, but it takes less than one in a file. Following a border at the finest detail of the
/// brushes, 0.05 mm, takes about four pieces, so this is enough for 13 m of borders before anything gets coarser.
pub const MAX_PIECES: usize = 1 << 20;

/// Detail to start with if there are too many pieces, in mm. Nothing finer can be printed.
const FINEST: f64 = 0.01;
/// Larger detail than this does not help: all triangles become whole.
const COARSEST: f64 = 1e6;

/// Paint of a mesh among all that [`limit_pieces`] looks at.
pub struct Painted<'a> {
    pub mesh: &'a Mesh,
    pub paint: Paint,
    /// How much larger the mesh is in the project.
    pub scale: f64,
    /// How often the project has it.
    pub copies: usize,
}

/// Leaves out the finest divisions, everywhere to the same size in the project, until all paint together has at most `most`
/// pieces. Returns that size in mm, or `None` if nothing had to change.
pub fn limit_pieces(all: &mut [Painted], most: usize) -> Option<f64> {
    let count = |all: &[Painted]| {
        all.iter().fold(0usize, |sum, p| sum.saturating_add(p.paint.pieces().saturating_mul(p.copies)))
    };
    let mut detail = None;
    while count(all) > most {
        let next = match detail {
            None => FINEST,
            Some(detail) if detail < COARSEST => detail * 1.5,
            Some(_) => f64::INFINITY,
        };
        for painted in all.iter_mut() {
            let scale = if painted.scale > 0.0 { painted.scale } else { 1.0 };
            painted.paint = painted.paint.coarser(painted.mesh, (next / scale) as f32);
        }
        detail = Some(next);
    }
    detail
}

impl Paint {
    /// The number of pieces of all divided triangles.
    pub fn pieces(&self) -> usize {
        let of_tree = |&(_, start): &(u32, u32)| {
            let mut count = 0;
            Reader { paint: self, at: start }.leaves(|_| count += 1);
            if count > 1 { count } else { 0 }
        };
        self.triangles.iter().map(of_tree).sum()
    }

    /// The same paint without dividing pieces whose sides are at most `detail` long. They get the state that covers most of
    /// them. Drops paint for triangles that the mesh does not have.
    fn coarser(&self, mesh: &Mesh, detail: f32) -> Self {
        let mut out = Self::default();
        for &(t, start) in self.triangles.iter().filter(|t| (t.0 as usize) < mesh.triangles().len()) {
            let begin = out.digit_count;
            copy(&mut Reader { paint: self, at: start }, mesh.corners(t as usize), detail, &mut out);
            // As sound as the original.
            let _ = out.enter(t, begin);
        }
        out
    }
}

fn copy(reader: &mut Reader, corners: [Vec3; 3], detail: f32, out: &mut Paint) {
    let [a, b, c] = corners;
    // Not the other way round, so that sides that are not numbers count as small.
    let is_large = [a.distance(b), b.distance(c), c.distance(a)].iter().any(|side| *side > detail);
    if !is_large {
        let mut shares = [0.0; MAX_STATE as usize + 1];
        weigh(reader, 1.0, &mut shares);
        let most = (0..shares.len()).max_by(|a, b| shares[*a].total_cmp(&shares[*b])).unwrap_or(0);
        return out.push_step(Step::Leaf(most as State));
    }
    let Some(step) = reader.step() else { return };
    out.push_step(step);
    if let Step::Divided(division) = step {
        let parts = division.split(corners, midpoint);
        for part in parts[..division.children()].iter().rev() {
            copy(reader, *part, detail, out);
        }
    }
}

/// Adds up the share of each state in the area of a piece.
fn weigh(reader: &mut Reader, share: f64, shares: &mut [f64]) {
    match reader.step() {
        Some(Step::Leaf(state)) => shares[state as usize] += share,
        Some(Step::Divided(division)) => {
            for child in (0..division.children()).rev() {
                weigh(reader, share * division.share(child), shares);
            }
        }
        None => {}
    }
}

impl Division {
    /// The share of a child in the area.
    fn share(self, child: usize) -> f64 {
        match (self.sides, child) {
            (1, _) | (2, 2) => 0.5,
            _ => 0.25,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes;

    /// A tree of the given depth whose leaves all differ from those next to them.
    fn tree(depth: usize) -> String {
        fn write(depth: usize, out: &mut String) {
            if depth == 0 {
                return out.push_str("4884");
            }
            (0..4).for_each(|_| write(depth - 1, out));
            out.push('3');
        }
        let mut out = String::new();
        write(depth, &mut out);
        // Four leaves need a division of their own.
        out.replace("4884", "48843")
    }

    fn painted(mesh: &Mesh, depth: usize) -> Paint {
        let (mut paint, tree) = (Paint::default(), tree(depth));
        (0..mesh.triangles().len() as u32).for_each(|t| paint.set_hex(t, &tree).unwrap());
        paint
    }

    #[test]
    fn pieces_are_counted() {
        let mut paint = Paint::default();
        paint.set(0, 3);
        assert_eq!(paint.pieces(), 0);
        paint.set_hex(1, &tree(0)).unwrap();
        paint.set_hex(2, &tree(2)).unwrap();
        assert_eq!(paint.pieces(), 4 + 64);
    }

    #[test]
    fn paint_within_the_limit_stays_as_it_is() {
        let mesh = shapes::cuboid(20.0, 20.0, 20.0);
        let paint = painted(&mesh, 3);
        let mut all = [Painted { mesh: &mesh, paint: paint.clone(), scale: 1.0, copies: 2 }];
        assert_eq!(limit_pieces(&mut all, 12 * 256 * 2), None);
        assert_eq!(all[0].paint, paint);
    }

    #[test]
    fn too_many_pieces_are_joined_to_the_most_common_paint() {
        let mesh = shapes::cuboid(20.0, 20.0, 20.0);
        let mut whole = Paint::default();
        whole.set(0, 5);
        // Three quarters are painted with 2.
        whole.set_hex(1, "88843").unwrap();
        let of = |paint, scale, copies| Painted { mesh: &mesh, paint, scale, copies };
        let mut all = [of(painted(&mesh, 4), 1.0, 1), of(whole, 0.001, 3)];
        let detail = limit_pieces(&mut all, 12 * 300).unwrap();
        assert!((0.8..3.0).contains(&detail), "{detail}");
        assert_eq!(all[0].paint.pieces(), 12 * 256);
        assert_eq!((all[1].paint.hex(0).as_deref(), all[1].paint.hex(1).as_deref()), (Some("2C"), Some("8")));
    }

    #[test]
    fn copies_count() {
        let mesh = shapes::cuboid(20.0, 20.0, 20.0);
        let mut all =
            [Painted { mesh: &mesh, paint: painted(&mesh, 4), scale: f64::NAN, copies: usize::MAX }];
        assert!(limit_pieces(&mut all, 1000).is_some());
        assert_eq!(all[0].paint.pieces(), 0);
    }
}
