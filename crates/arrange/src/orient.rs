//! Finding the side to print a mesh on.
//!
//! Large flat areas of the mesh and its convex hull, and a set of plain directions, each get a turn at facing down. Every
//! orientation is rated by the area that needs support, set against the area that holds the part to the plate.

use rayon::prelude::*;
use rslicer_geometry::glam::{DAffine3, DQuat, DVec2, DVec3, Vec3};
use rslicer_mesh::{Mesh, Monitor, lay_flat};
use rustc_hash::FxHashMap;

use crate::Cancelled;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Prefer {
    /// The least surface touched by support.
    LeastArea,
    /// The least support material.
    LeastVolume,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OrientOptions {
    /// Surfaces need support when they are flatter than this, in degrees from horizontal.
    pub support_angle: f64,
    pub prefer: Prefer,
    /// Where on the plate the part cooling air comes from. Overhangs are turned towards it.
    pub cooling: Option<DVec2>,
}

impl Default for OrientOptions {
    fn default() -> Self {
        Self { support_angle: 30.0, prefer: Prefer::LeastArea, cooling: None }
    }
}

/// What an orientation is judged by, in mm².
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rating {
    /// Surface that needs support. Counts more for surfaces that should look good.
    pub overhang: f64,
    /// Overhang weighted with its height above the plate and its flatness, in mm³.
    pub support: f64,
    /// Surface on the plate.
    pub contact: f64,
    /// The same for the convex hull, which tells how steady the part stands.
    pub base: f64,
    /// Nearly level surfaces, which show layers the most.
    pub terraces: f64,
    /// All of the above in one number. Lower is better.
    pub cost: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Oriented {
    /// Turns the mesh into the orientation, about its origin.
    pub rotation: DQuat,
    pub rating: Rating,
    /// Rating of the mesh as it was.
    pub before: Rating,
}

/// The surfaces and directions of a mesh, ready to be rated from any side.
struct Rater<'a> {
    mesh: &'a Mesh,
    normals: Vec<Vec3>,
    areas: Vec<f32>,
    important: Option<&'a [bool]>,
    hull: Mesh,
    hull_normals: Vec<Vec3>,
    hull_areas: Vec<f32>,
    options: &'a OrientOptions,
}

/// Finds the orientation that prints best. The mesh is taken as it lies on the plate at the moment, and it stays that way when
/// nothing else is better. `important` marks triangles that should not touch support.
// Orca: Orient.cpp::AutoOrienter::process
pub fn orient(
    mesh: &Mesh,
    important: Option<&[bool]>,
    options: &OrientOptions,
    monitor: Monitor<'_>,
) -> Result<Oriented, Cancelled> {
    let check = || if monitor.cancelled.is_some_and(|c| c()) { Err(Cancelled) } else { Ok(()) };
    let rater = Rater::new(mesh, important, options);
    let directions = rater.directions();
    check()?;
    let done = std::sync::atomic::AtomicUsize::new(0);
    let ratings: Vec<Rating> = directions
        .par_iter()
        .map(|&down| {
            check()?;
            let rating = rater.rate(-down);
            let done = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if done == directions.len()
                && let Some(progress) = monitor.progress
            {
                progress(1.0);
            }
            Ok(rating)
        })
        .collect::<Result<_, _>>()?;
    // The present orientation is the first. Later ones have to be better by more than noise.
    const NOISE: f64 = 1e-3;
    let best = (1..ratings.len())
        .fold(0, |best, i| if ratings[i].cost < ratings[best].cost * (1.0 - NOISE) { i } else { best });
    let mut rotation = if best == 0 {
        DQuat::IDENTITY
    } else {
        DQuat::from_mat3(&lay_flat(directions[best].as_dvec3(), &DAffine3::IDENTITY))
    };
    if let Some(air) = options.cooling {
        rotation = rater.face_cooling(rotation, air) * rotation;
    }
    Ok(Oriented { rotation, rating: ratings[best], before: ratings[0] })
}

impl<'a> Rater<'a> {
    fn new(mesh: &'a Mesh, important: Option<&'a [bool]>, options: &'a OrientOptions) -> Self {
        let measure = |mesh: &Mesh| -> (Vec<Vec3>, Vec<f32>) {
            let one = |t| {
                let v = mesh.area_vector(t);
                (v.normalize_or_zero().as_vec3(), (v.length() * 0.5) as f32)
            };
            (0..mesh.triangles().len()).into_par_iter().with_min_len(4096).map(one).unzip()
        };
        let hull = mesh.convex_hull();
        let ((normals, areas), (hull_normals, hull_areas)) = (measure(mesh), measure(&hull));
        Self { mesh, normals, areas, important, hull, hull_normals, hull_areas, options }
    }

    /// Directions to turn down. The first is how the mesh lies now.
    fn directions(&self) -> Vec<Vec3> {
        const FROM_HULL: usize = 20;
        const FROM_MESH: usize = 12;
        let mut all = vec![Vec3::NEG_Z];
        let mut add = |v: Vec3| {
            // About a quarter of a degree.
            if v != Vec3::ZERO && all.iter().all(|a: &Vec3| a.distance_squared(v) > 2e-5) {
                all.push(v);
            }
        };
        main_normals(&self.hull_normals, &self.hull_areas).into_iter().take(FROM_HULL).for_each(&mut add);
        main_normals(&self.normals, &self.areas).into_iter().take(FROM_MESH).for_each(&mut add);
        for z in [-1.0, 0.0, 1.0] {
            for (x, y) in [(0, 0), (1, 0), (0, 1), (-1, 0), (0, -1), (1, 1), (-1, 1), (-1, -1), (1, -1)] {
                // Leaning towards a corner of the plate is not a plain direction.
                if z == 0.0 || x * y == 0 {
                    add(Vec3::new(x as f32, y as f32, z).normalize_or_zero());
                }
            }
        }
        all
    }

    // Orca: Orient.cpp::get_features, target_function
    fn rate(&self, up: Vec3) -> Rating {
        const FIRST_LAYER: f32 = 0.2;
        /// Between 1.4 and 14 degrees from level.
        const TERRACE: std::ops::Range<f32> = 0.9703..0.999;
        const IMPORTANT: f32 = 4.0;
        let project = |mesh: &Mesh| -> Vec<f32> { mesh.vertices().iter().map(|v| v.dot(up)).collect() };
        let heights = project(self.mesh);
        let floor = heights.iter().copied().fold(f32::INFINITY, f32::min);
        let steepest = -(self.options.support_angle.clamp(0.0, 90.0).to_radians().cos() as f32);

        let mut r = Rating::default();
        for (t, triangle) in self.mesh.triangles().iter().enumerate() {
            let [a, b, c] = triangle.map(|v| heights[v as usize] - floor);
            let (top, area, facing) = (a.max(b).max(c), self.areas[t], self.normals[t].dot(up));
            // The first layer is cut at half its height, so that is where being on the plate begins to count fully.
            let on_plate = top < FIRST_LAYER / 2.0;
            if top < FIRST_LAYER {
                r.contact += f64::from(if on_plate { area * 1.5 } else { area * 0.5 });
            } else if TERRACE.contains(&facing.abs()) {
                r.terraces += f64::from(area);
            }
            if facing < steepest && !on_plate {
                let area = if self.important.is_some_and(|i| i.get(t) == Some(&true)) {
                    area * IMPORTANT
                } else {
                    area
                };
                r.overhang += f64::from(area);
                r.support += f64::from(area * (steepest - facing) * ((a + b + c) / 3.0));
            }
        }
        let heights = project(&self.hull);
        for (triangle, &area) in self.hull.triangles().iter().zip(&self.hull_areas) {
            if triangle.iter().all(|&v| heights[v as usize] - floor < FIRST_LAYER) {
                r.base += f64::from(area);
            }
        }

        let outline = 4.0 * r.contact.sqrt();
        r.cost = match self.options.prefer {
            Prefer::LeastArea => {
                20.0 * (0.1 * r.overhang + 1.0 + 0.001 * r.terraces)
                    / (1.0 + 0.5 * outline + 2.5 * r.contact + 0.1 * r.base)
            }
            Prefer::LeastVolume => {
                let support = r.support / 25.0;
                0.01 * (support + 0.177)
                    + 6.6106 * (0.24308 * support + 0.62845 + 0.01 * r.terraces)
                        / (0.62845 + 0.23229 * outline + 1.16715 * r.contact + 0.1 * r.base)
            }
        };
        if r.contact < 0.1 {
            // Hardly anything to stand on.
            r.cost += 100.0;
        }
        r
    }

    /// The turn about the vertical that makes the overhangs look at the air as much as possible.
    // Orca: Orient.cpp::find_cooling_direction2
    fn face_cooling(&self, rotation: DQuat, air: DVec2) -> DQuat {
        const STEPS: usize = 180;
        let Some(air) = air.try_normalize() else { return DQuat::IDENTITY };
        // Overhangs between 40 and 76 degrees; flatter ones get support.
        let hanging: Vec<DVec2> = self
            .normals
            .iter()
            .zip(&self.areas)
            .filter_map(|(n, &area)| {
                let n = rotation * n.as_dvec3();
                (-0.97 < n.z && n.z < -0.6427).then(|| n.truncate() * f64::from(area) * (1.0 - n.z))
            })
            .collect();
        let exposed = |towards: DVec2| hanging.iter().map(|h| h.dot(towards).max(0.0)).sum::<f64>();
        let best = (0..STEPS)
            .into_par_iter()
            .map(|i| DVec2::from_angle(i as f64 * std::f64::consts::TAU / STEPS as f64))
            .map(|d| (exposed(d), d))
            .collect::<Vec<_>>()
            .into_iter()
            .reduce(|a, b| if b.0 > a.0 { b } else { a });
        match best {
            // Parts that look the same from all sides stay as they are.
            Some((most, direction)) if most - exposed(air) >= 1.0 => {
                DQuat::from_rotation_z(direction.angle_to(air))
            }
            _ => DQuat::IDENTITY,
        }
    }
}

/// Normals by the area that shares them, largest first.
// Orca: Orient.cpp::area_cumulation_accurate
fn main_normals(normals: &[Vec3], areas: &[f32]) -> Vec<Vec3> {
    // Cells of about a third of a degree, with the sum of what falls in and the first triangle to settle ties.
    let mut sums: FxHashMap<[i32; 3], (DVec3, usize)> = FxHashMap::default();
    for (t, (n, &area)) in normals.iter().zip(areas).enumerate() {
        let cell = (*n * 200.0).round().as_ivec3().to_array();
        sums.entry(cell).or_insert((DVec3::ZERO, t)).0 += n.as_dvec3() * f64::from(area);
    }
    let mut sums: Vec<_> = sums.into_values().collect();
    sums.sort_by(|a, b| b.0.length_squared().total_cmp(&a.0.length_squared()).then(a.1.cmp(&b.1)));
    sums.into_iter().map(|(v, _)| v.normalize_or_zero().as_vec3()).collect()
}
