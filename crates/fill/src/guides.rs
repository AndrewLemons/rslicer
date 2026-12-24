//! What infill needs to know about the object as a whole.

use rayon::prelude::*;
use rslicer_config::enums::{AdaptiveInfillMode, InfillPattern, SurfaceCenter};
use rslicer_config::{FloatOrPercent, Step};
use rslicer_geometry::{
    ExPolygonRef, Mesh, MultiPolygon, Point, Rect, UNITS_PER_MM, glam::DVec3, mm_to_units_f64, triangulate,
};
use rslicer_print::{FlowRole, IslandLayer, Job, LayerId, Layered, ObjectContext, RegionId, SliceError};

use crate::bodies::Bodies;
use crate::depth::{Field, Slab};
use crate::lightning::{Growth, Lightning};
use crate::lines::Lines;
use crate::octree::Octree;
use crate::shells::Draft;

/// Found while shells are made, and needed again to fill them.
#[derive(Clone, Debug, Default)]
pub struct Guides {
    /// If the object has several that some setting asks to look at separately.
    bodies: Option<Bodies>,
    octrees: Vec<Octrees>,
    /// The octrees of each region.
    of_region: Vec<Option<usize>>,
    lightning: Option<Lightning>,
    /// How deep points are, for each way to look at it that some region uses.
    depths: Vec<Field>,
}

/// Those of one line spacing.
#[derive(Clone, Debug)]
struct Octrees {
    spacing: f64,
    overhangs_only: bool,
    /// Around the whole object. For its only body, or those without a part of the mesh.
    object: Option<Octree>,
    bodies: Vec<Option<Octree>>,
}

/// A bridge that is going to lie on infill.
pub(crate) struct Load<'a> {
    pub layer: LayerId,
    pub area: &'a MultiPolygon,
}

/// Whether the pattern follows the surface of the model.
// Orca: PrintConfig.cpp::is_octree_infill_pattern
pub(crate) fn follows_surface(pattern: InfillPattern) -> bool {
    matches!(pattern, InfillPattern::AdaptiveCubic | InfillPattern::SupportCubic)
}

impl Guides {
    // Orca: PrintObject.cpp::prepare_infill, prepare_adaptive_infill_data
    pub(crate) fn new(
        job: &Job,
        object: &ObjectContext,
        islands: &Layered<IslandLayer>,
        draft: &Draft,
        mesh: Option<Mesh<'_>>,
    ) -> Result<Self, SliceError> {
        let mut out = Self::default();
        let separates = |region: RegionId| {
            let config = object.region(region);
            config.shells.separated_infills
                || config.shells.center_of_surface_pattern == SurfaceCenter::EachModel
                || config.infill.sparse_infill_density.0 > 0.0
                    && follows_surface(config.infill.sparse_infill_pattern)
        };
        if object.region_ids().any(separates) {
            out.bodies = Bodies::new(job, islands)?;
        }
        out.of_region = object.region_ids().map(|region| out.octrees_of(object, region)).collect();
        if !out.octrees.is_empty() {
            let missing = || SliceError::Step {
                step: Step::Shells,
                layer: None,
                reason: "infill that follows the surface needs the model".into(),
            };
            out.plant(object, islands, &draft.loads(), mesh.ok_or_else(missing)?);
        }
        if let Some(region) = object.region_ids().find(|&region| {
            let infill = &object.region(region).infill;
            infill.sparse_infill_pattern == InfillPattern::Lightning && infill.sparse_infill_density.0 > 0.0
        }) {
            let outlines = job.par_layers(Step::Shells, islands.len(), |layer| {
                Ok(draft.held_by_lightning(object, layer))
            })?;
            out.lightning = Some(Lightning::new(job, &outlines, &growth(object, region))?);
        }
        out.depths = depths(job, object, islands)?;
        Ok(out)
    }

    /// Finds the place of a region's octrees.
    // Orca: FillAdaptive.cpp::adaptive_fill_line_spacing
    fn octrees_of(&mut self, object: &ObjectContext, region: RegionId) -> Option<usize> {
        let infill = &object.region(region).infill;
        let (pattern, density) = (infill.sparse_infill_pattern, infill.sparse_infill_density.fraction());
        if density <= 0.0 || !follows_surface(pattern) {
            return None;
        }
        let width = sparse_width(object, region, FloatOrPercent::Value(0.0));
        let spacing = 3.0 * width / density * f64::from(infill.fill_multiline);
        let overhangs_only = pattern == InfillPattern::SupportCubic;
        let same =
            self.octrees.iter().position(|o| o.spacing == spacing && o.overhangs_only == overhangs_only);
        Some(same.unwrap_or_else(|| {
            self.octrees.push(Octrees { spacing, overhangs_only, object: None, bodies: Vec::new() });
            self.octrees.len() - 1
        }))
    }

    /// Builds the octrees.
    fn plant(
        &mut self,
        object: &ObjectContext,
        islands: &Layered<IslandLayer>,
        loads: &[Load<'_>],
        mesh: Mesh<'_>,
    ) {
        // Heights in the mesh begin at the object, not at the raft below.
        let raft = object.slicing.object_bottom();
        let overhangs: Vec<Vec<[DVec3; 3]>> = loads
            .par_iter()
            .map(|load| {
                let z = object.plan[load.layer].bottom_z() - raft;
                load.area.iter().flat_map(|area| triangles(area, z)).collect()
            })
            .collect();
        let count = self.bodies.as_ref().map_or(0, Bodies::len);
        let mut meshes: Vec<Vec<[u32; 3]>> = vec![Vec::new(); count];
        let mut body_overhangs = vec![Vec::new(); count];
        if let Some(bodies) = &self.bodies {
            meshes = split_mesh(object, bodies, islands, mesh);
            for (load, triangles) in loads.iter().zip(&overhangs) {
                let first = load.area.points().first();
                if let Some(body) = first.and_then(|&p| bodies.at(load.layer, &islands[load.layer], p)) {
                    body_overhangs[body].extend_from_slice(triangles);
                }
            }
        }
        let overhangs = overhangs.concat();
        for set in &mut self.octrees {
            let build = |triangles: &[[u32; 3]], overhangs: &[[DVec3; 3]]| {
                Octree::new(
                    Mesh { vertices: mesh.vertices, triangles },
                    overhangs,
                    set.spacing,
                    set.overhangs_only,
                )
            };
            set.bodies = meshes
                .par_iter()
                .zip(&body_overhangs)
                .map(|(triangles, overhangs)| (!triangles.is_empty()).then(|| build(triangles, overhangs)))
                .collect();
            if set.bodies.is_empty() || set.bodies.iter().any(Option::is_none) {
                set.object = Some(build(mesh.triangles, &overhangs));
            }
        }
    }

    /// The body that an area belongs to. Only patterns that need it should ask.
    pub(crate) fn body(
        &self,
        layer: LayerId,
        islands: &IslandLayer,
        area: &ExPolygonRef<'_>,
    ) -> Option<usize> {
        self.bodies.as_ref()?.under(layer, islands, area)
    }

    /// The branches of lightning infill on a layer.
    pub(crate) fn branches(&self, layer: LayerId) -> Option<&Lines> {
        self.lightning.as_ref().map(|lightning| lightning.branches(layer))
    }

    /// How deep points are, unless the object is too thin to tell.
    pub(crate) fn depth(&self, mode: AdaptiveInfillMode) -> Option<&Field> {
        self.depths.iter().find(|field| field.mode == mode)
    }

    pub(crate) fn body_bounds(&self, body: usize) -> Option<Rect> {
        self.bodies.as_ref().map(|bodies| bodies.bounds(body))
    }

    pub(crate) fn octree(&self, region: RegionId, body: Option<usize>) -> Option<&Octree> {
        let set = &self.octrees[(*self.of_region.get(region.index())?)?];
        let own = body.and_then(|body| set.bodies.get(body)?.as_ref());
        own.or(set.object.as_ref())
    }
}

// Orca: PrintObject.cpp::prepare_adaptive_infill_fields
fn depths(
    job: &Job,
    object: &ObjectContext,
    islands: &Layered<IslandLayer>,
) -> Result<Vec<Field>, SliceError> {
    let mut modes: Vec<AdaptiveInfillMode> = Vec::new();
    for region in object.region_ids() {
        let infill = &object.region(region).infill;
        let mode = infill.adaptive_infill_mode;
        if mode != AdaptiveInfillMode::Disabled
            && is_gradable(infill.sparse_infill_pattern)
            && (f64::EPSILON..1.0).contains(&infill.sparse_infill_density.fraction())
            && !modes.contains(&mode)
        {
            modes.push(mode);
        }
    }
    if modes.is_empty() {
        return Ok(Vec::new());
    }
    let slab = |(layer, islands)| {
        let span = &object.plan[layer];
        Slab { bottom: span.bottom_z(), top: span.print_z, area: IslandLayer::areas(islands) }
    };
    let slabs: Vec<Slab> = islands.iter().map(slab).collect();
    let bounds = slabs.iter().filter(|s| !s.area.is_empty()).map(|s| s.area.bounds());
    let Some(bounds) = bounds.reduce(|a, b| a.union(b)) else { return Ok(Vec::new()) };
    let fields = modes.into_iter().map(|mode| Field::new(job, &slabs, bounds, mode));
    fields.filter_map(Result::transpose).collect()
}

/// Whether the pattern can get sparser towards the middle of the object.
// Orca: PrintConfig.hpp::is_adaptive_infill_pattern
pub(crate) fn is_gradable(pattern: InfillPattern) -> bool {
    matches!(pattern, InfillPattern::Gyroid | InfillPattern::TpmsD | InfillPattern::TpmsFk)
}

// Orca: Lightning/Generator.cpp::Generator::Generator
fn growth(object: &ObjectContext, region: RegionId) -> Growth {
    let infill = &object.region(region).infill;
    let width = sparse_width(object, region, object.config.slicing.line_width);
    let height = mm_to_units_f64(object.config.slicing.layer_height);
    let step = |degrees: f64| height * degrees.to_radians().tan();
    Growth {
        reach: mm_to_units_f64(width) * f64::from(infill.fill_multiline)
            / infill.sparse_infill_density.fraction(),
        wall_reach: step(infill.lightning_overhang_angle),
        prune: step(infill.lightning_prune_angle),
        straighten: step(infill.lightning_straightening_angle),
    }
}

/// Width of a sparse line from the largest nozzle, in mm.
fn sparse_width(object: &ObjectContext, region: RegionId, default: FloatOrPercent) -> f64 {
    let nozzle = object.tools.nozzles().iter().map(|n| n.diameter).fold(0.0, f64::max);
    FlowRole::SparseInfill.resolve_width(
        object.region(region).infill.sparse_infill_line_width,
        default,
        nozzle,
    )
}

fn triangles(area: ExPolygonRef<'_>, z: f64) -> Vec<[DVec3; 3]> {
    let points = area.points();
    let place = |i: u32| (points[i as usize].as_f64() / UNITS_PER_MM).extend(z);
    triangulate(area).into_iter().map(|corners| corners.map(place)).collect()
}

/// Gives each connected part of the mesh to the body that most of some of its triangles lie on.
// Orca: PrintObject.cpp::split_mesh_by_body
fn split_mesh(
    object: &ObjectContext,
    bodies: &Bodies,
    islands: &Layered<IslandLayer>,
    mesh: Mesh<'_>,
) -> Vec<Vec<[u32; 3]>> {
    let mut sets: Vec<u32> = (0..mesh.vertices.len() as u32).collect();
    let find = |sets: &mut [u32], mut i: u32| {
        while sets[i as usize] != i {
            sets[i as usize] = sets[sets[i as usize] as usize];
            i = sets[i as usize];
        }
        i
    };
    for &[a, b, c] in mesh.triangles {
        for (a, b) in [(a, b), (b, c)] {
            let (a, b) = (find(&mut sets, a), find(&mut sets, b));
            sets[a.max(b) as usize] = a.min(b);
        }
    }
    let mut parts: Vec<(u32, u32)> =
        mesh.triangles.iter().zip(0..).map(|(t, i)| (find(&mut sets, t[0]), i)).collect();
    parts.sort_unstable();

    let layers = object.plan.layers();
    let inset = object.config.slicing.layer_height;
    let body_at = |triangle: usize| {
        let [a, b, c] = mesh.corners(triangle);
        // Slightly inside.
        let p = (a + b + c) / 3.0 - inset * (b - a).cross(c - a).normalize_or_zero();
        let above = layers.partition_point(|span| span.slice_z < p.z).min(layers.len() - 1);
        let below = above.saturating_sub(1);
        let nearest = if p.z - layers[below].slice_z < layers[above].slice_z - p.z { below } else { above };
        let layer = LayerId::from_index(nearest);
        bodies.at(layer, &islands[layer], Point::from_f64(p.truncate() * UNITS_PER_MM))
    };
    let mut out = vec![Vec::new(); bodies.len()];
    for part in parts.chunk_by(|a, b| a.0 == b.0) {
        let mut votes = vec![0_u32; bodies.len()];
        for &(_, triangle) in part.iter().step_by((part.len() / 8).max(1)) {
            if let Some(body) = body_at(triangle as usize) {
                votes[body] += 1;
            }
        }
        // The first of those with the most.
        let best = (0..votes.len()).rev().max_by_key(|&body| votes[body]);
        if let Some(best) = best.filter(|&body| votes[body] > 0) {
            out[best].extend(part.iter().map(|&(_, triangle)| mesh.triangles[triangle as usize]));
        }
    }
    out
}
