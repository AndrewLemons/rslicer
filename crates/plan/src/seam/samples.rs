//! Means over what is near a place on a surface.

use rslicer_geometry::Aabb;
use rslicer_geometry::glam::{IVec3, Vec3};

/// Cells for each radius. Smaller ones fit the sphere around a place better, but there are more of them to look at.
const FINENESS: f32 = 2.0;
/// Cells that a query can reach on each side of its own.
const REACH: i32 = FINENESS as i32;
/// Cells for each sample at most, for samples that are far apart.
const MOST_CELLS: usize = 4;
/// Samples that are added up side by side. Fixed, so that sums are rounded alike on all processors.
const LANES: usize = 8;

/// Samples of a surface with a value each, in cells.
///
/// Those of a cell are next to each other, and those of cells that follow each other in X as well, so a query looks at a few
/// short runs of numbers.
#[derive(Debug)]
pub(super) struct Samples {
    /// Samples count up to this distance in mm.
    radius: f32,
    origin: Vec3,
    /// Width of a cell in mm.
    cell: f32,
    size: IVec3,
    /// Where the samples of each cell start, with their number at the end.
    starts: Vec<u32>,
    /// The three coordinates of all samples, then of the normals.
    positions: [Vec<f32>; 3],
    normals: [Vec<f32>; 3],
    values: Vec<f32>,
    /// Whether some sample that a query from the cell can reach has another value than 1.
    varies: Vec<bool>,
}

/// Weights and weighted values, added up side by side.
#[derive(Default)]
struct Sums {
    weights: [f32; LANES],
    values: [f32; LANES],
}

impl Samples {
    pub fn new(positions: &[Vec3], normals: &[Vec3], values: &[f32], radius: f32) -> Self {
        let bounds: Aabb<Vec3> = positions.iter().copied().collect();
        // Never 0, which could not be widened.
        let mut cell = (radius / FINENESS).max(f32::MIN_POSITIVE);
        let size = |cell: f32| (bounds.size() / cell).floor() + 1.0;
        let most = (MOST_CELLS * positions.len().max(64)) as f32;
        while size(cell).element_product() > most {
            cell *= 1.25;
        }
        let mut out = Self {
            radius,
            origin: bounds.min,
            cell,
            size: size(cell).as_ivec3(),
            starts: Vec::new(),
            positions: Default::default(),
            normals: Default::default(),
            values: Vec::with_capacity(values.len()),
            varies: Vec::new(),
        };
        let cells = out.size.element_product() as usize;
        let cell_of: Vec<usize> =
            positions.iter().map(|&p| out.index(out.cell_at(p).min(out.size - 1))).collect();
        let mut order: Vec<usize> = (0..positions.len()).collect();
        order.sort_by_key(|&i| cell_of[i]);
        out.starts = vec![0; cells + 1];
        out.varies = vec![false; cells];
        for (&cell, value) in cell_of.iter().zip(values) {
            out.starts[cell + 1] += 1;
            out.varies[cell] |= *value != 1.0;
        }
        for i in 0..cells {
            out.starts[i + 1] += out.starts[i];
        }
        for axis in 0..3 {
            out.positions[axis] = order.iter().map(|&i| positions[i][axis]).collect();
            out.normals[axis] = order.iter().map(|&i| normals[i][axis]).collect();
        }
        out.values.extend(order.iter().map(|&i| values[i]));
        out.spread_variation();
        out
    }

    /// Marks all cells within reach of those that are marked, along one axis after the other.
    fn spread_variation(&mut self) {
        let steps = [1, self.size.x, self.size.x * self.size.y];
        for axis in 0..3 {
            let before = self.varies.clone();
            for z in 0..self.size.z {
                for y in 0..self.size.y {
                    for x in 0..self.size.x {
                        let at = IVec3::new(x, y, z);
                        let index = self.index(at) as i32;
                        let (low, high) =
                            ((-REACH).max(-at[axis]), REACH.min(self.size[axis] - 1 - at[axis]));
                        self.varies[index as usize] =
                            (low..=high).any(|by| before[(index + by * steps[axis]) as usize]);
                    }
                }
            }
        }
    }

    fn cell_at(&self, p: Vec3) -> IVec3 {
        ((p - self.origin) / self.cell).floor().as_ivec3()
    }

    fn index(&self, IVec3 { x, y, z }: IVec3) -> usize {
        ((z * self.size.y + y) * self.size.x + x) as usize
    }

    /// The mean of the values around a place, or 1 if there are none. Samples count more if they are close, and if the place is
    /// in their plane.
    // Orca: SeamPlacer.cpp::GlobalModelInfo::calculate_point_visibility
    pub fn mean_at(&self, p: Vec3) -> f32 {
        if self.values.is_empty() {
            return 1.0;
        }
        let own = self.cell_at(p);
        let is_inside = own.cmpge(IVec3::ZERO).all() && own.cmplt(self.size).all();
        if is_inside && !self.varies[self.index(own)] {
            return 1.0;
        }
        let low = self.cell_at(p - self.radius).max(IVec3::ZERO);
        let high = self.cell_at(p + self.radius).min(self.size - 1);
        let mut sums = Sums::default();
        if low.cmple(high).all() {
            for z in low.z..=high.z {
                for y in low.y..=high.y {
                    let row = |x: i32| self.index(IVec3::new(x, y, z));
                    self.add_run(self.starts[row(low.x)], self.starts[row(high.x) + 1], p, &mut sums);
                }
            }
        }
        let weights: f32 = sums.weights.iter().sum();
        if weights > 0.0 { sums.values.iter().sum::<f32>() / weights } else { 1.0 }
    }

    fn add_run(&self, start: u32, end: u32, p: Vec3, sums: &mut Sums) {
        let run = start as usize..end as usize;
        let [x, y, z] = self.positions.each_ref().map(|all| all[run.clone()].as_chunks::<LANES>());
        let [nx, ny, nz] = self.normals.each_ref().map(|all| all[run.clone()].as_chunks::<LANES>());
        let values = self.values[run].as_chunks::<LANES>();
        for i in 0..x.0.len() {
            let positions = [&x.0[i][..], &y.0[i], &z.0[i]];
            sums.add(self.radius, p, positions, [&nx.0[i], &ny.0[i], &nz.0[i]], &values.0[i]);
        }
        sums.add(self.radius, p, [x.1, y.1, z.1], [nx.1, ny.1, nz.1], values.1);
    }
}

impl Sums {
    /// Adds up to [`LANES`] samples.
    #[inline(always)]
    fn add(&mut self, radius: f32, p: Vec3, at: [&[f32]; 3], normals: [&[f32]; 3], values: &[f32]) {
        for lane in 0..values.len().min(LANES) {
            let way = p - Vec3::new(at[0][lane], at[1][lane], at[2][lane]);
            let normal = Vec3::new(normals[0][lane], normals[1][lane], normals[2][lane]);
            let distance_sq = way.length_squared();
            let weight = 2.0 * radius - way.dot(normal).abs() - distance_sq.sqrt();
            let weight = if distance_sq <= radius * radius { weight } else { 0.0 };
            self.weights[lane] += weight;
            self.values[lane] += weight * values[lane];
        }
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::KdTree;

    use super::*;

    /// The same with a look at all samples in a tree.
    fn expected(positions: &[Vec3], normals: &[Vec3], values: &[f32], radius: f32, p: Vec3) -> f32 {
        let (mut sum, mut weights) = (0.0, 0.0);
        KdTree::new(positions.iter().copied()).within(p, radius.into(), |i, distance_sq| {
            let above = f64::from((p - positions[i]).dot(normals[i]).abs());
            let weight = 2.0 * f64::from(radius) - above - distance_sq.sqrt();
            sum += weight * f64::from(values[i]);
            weights += weight;
        });
        if weights > 0.0 { (sum / weights) as f32 } else { 1.0 }
    }

    #[test]
    fn the_cells_hold_what_a_tree_finds() {
        let mut seed = 1u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32
        };
        let clouds = [
            (400, Vec3::new(30.0, 20.0, 10.0), 4.0),
            // All in a plane, and in a line.
            (300, Vec3::new(30.0, 20.0, 0.0), 3.0),
            (50, Vec3::new(0.0, 0.0, 90.0), 5.0),
            // So far apart that cells have to be wider than asked for.
            (20, Vec3::splat(1e4), 2.0),
            (1, Vec3::ZERO, 1.0),
            // Nothing in reach but the sample itself.
            (20, Vec3::splat(10.0), 0.0),
            (0, Vec3::ZERO, f32::NAN),
        ];
        for (count, size, radius) in clouds {
            let mut place = || Vec3::new(random(), random(), random());
            let positions: Vec<Vec3> = (0..count).map(|_| place() * size - 7.0).collect();
            let normals: Vec<Vec3> = (0..count).map(|_| (place() - 0.5).normalize()).collect();
            let queries: Vec<Vec3> = (0..500).map(|_| (place() * 1.6 - 0.3) * size - 7.0).collect();
            // Only one end has other values than 1.
            let values: Vec<f32> =
                positions.iter().map(|p| if p.x + p.z < 3.0 { random() } else { 1.0 }).collect();
            let samples = Samples::new(&positions, &normals, &values, radius);
            for p in queries.into_iter().chain(positions.iter().copied()) {
                let (found, expected) =
                    (samples.mean_at(p), expected(&positions, &normals, &values, radius, p));
                assert!((found - expected).abs() < 1e-4, "{p}: {found} is not {expected}");
            }
        }
    }

    #[test]
    fn nothing_but_ones_is_exactly_one() {
        let positions: Vec<Vec3> = (0..1000).map(|i| Vec3::new(i as f32 * 0.1, 0.3, 0.7)).collect();
        let samples = Samples::new(&positions, &vec![Vec3::Z; 1000], &vec![1.0; 1000], 0.77);
        assert!(samples.varies.iter().all(|v| !v));
        assert!((0..1100).all(|i| samples.mean_at(Vec3::new(i as f32 * 0.1, 0.0, 0.9)) == 1.0));
    }
}
