//! Works out what follows from a snapshot before any slicing: typed settings, regions, copies and layer heights.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use rslicer_config::enums::{BrimType, SupportType};
use rslicer_config::exclusions::Exclusions;
use rslicer_config::mixed::MixedFilaments;
use rslicer_config::validate::{correct_misprints, numbers_out_of_range};
use rslicer_config::{
    Defaults, DynamicConfig, Layers, Lookup, ObjectConfig, PrintConfig, RegionConfig, Settings, keys,
    normalize, variants,
};
use rslicer_geometry::glam::{DAffine3, DMat3, DVec2, DVec3};
use rslicer_geometry::{Aabb, AreaOps, MultiPolygon, Point, Polygon, UNITS_PER_MM, Vector, convex_hull};
use rslicer_print::{
    FilamentId, HeightProfile, HeightRange, LayerPlan, ObjectId, PlanOptions, SlicingParams, Tools,
    region_filaments,
};

use crate::problem::{Problem, Reason};
use crate::regions::{Overrides, RegionInput, RegionPlan, painted_colors};
use crate::snapshot::{Object, Snapshot};
use rayon::prelude::*;
use rslicer_mesh::{Mesh, MeshError};
use rslicer_model::PartKind;

/// A plate ready for slicing.
#[derive(Clone, Debug)]
pub struct Plate {
    /// All settings, with the values of the mounted nozzles and what follows from others.
    pub config: Arc<DynamicConfig>,
    pub print: Arc<PrintConfig>,
    pub tools: Arc<Tools>,
    /// By [`ObjectId`].
    pub objects: Vec<PrintObject>,
    /// The printer is from Bambu Lab, whose machines need some things their own way.
    // Orca: Print.hpp::Print::is_BBL_printer
    pub is_bambu: bool,
    /// The filaments that the plate uses, mixed ones included, in ascending order.
    pub filaments: Vec<FilamentId>,
    /// What the user should know about how the settings were settled.
    pub(crate) notes: Vec<Problem>,
}

/// An object that is sliced once. Copies turned or scaled differently are objects of their own.
///
/// It is sliced in a frame whose origin is the center of the object, seen from above, at the height of the bed.
#[derive(Clone, Debug)]
pub struct PrintObject {
    pub id: ObjectId,
    /// Index into the snapshot.
    pub source: usize,
    pub object: Object,
    pub config: Arc<ObjectConfig>,
    /// From the object to the frame it is sliced in.
    pub transform: DAffine3,
    /// Where the origin of that frame is on the plate, for each copy.
    pub copies: Vec<Point>,
    /// The number of each copy in the project.
    pub numbers: Vec<u32>,
    pub slicing: SlicingParams,
    /// The layers before anything is known about what is in them.
    pub plan: LayerPlan,
    /// Those that may print something of it, mixed ones included, in ascending order.
    pub filaments: Vec<FilamentId>,
    pub(crate) regions: Arc<RegionPlan>,
    outline_from_above: OnceLock<(Polygon, Aabb<DVec3>)>,
}

impl PrintObject {
    pub fn region_configs(&self) -> &[Arc<RegionConfig>] {
        &self.regions.regions
    }

    /// From a part's mesh to the frame it is sliced in.
    pub(crate) fn part_transform(&self, part: usize) -> DAffine3 {
        self.transform * self.object.parts[part].transform
    }

    /// The hull of an object from above and its bounds, in the frame it is sliced in. What lies below the bed is not printed.
    /// Computed on first use and kept, since many checks ask for it.
    pub(crate) fn hull_from_above(&self) -> &(Polygon, Aabb<DVec3>) {
        self.outline_from_above.get_or_init(|| self.find_hull_from_above())
    }

    fn find_hull_from_above(&self) -> (Polygon, Aabb<DVec3>) {
        let mut bounds = Aabb::EMPTY;
        let mut points = Vec::new();
        for (i, part) in self.object.parts.iter().enumerate().filter(|(_, p)| p.kind == PartKind::Solid) {
            let transform = self.part_transform(i);
            let own = part.mesh.bounds_transformed(&transform);
            let flat = |p: DVec3| Point::from_mm(p.truncate());
            if own.min.z < 0.0 {
                bounds = bounds.union(part.mesh.bounds_above(&transform, 0.0));
                points.extend(part.mesh.points_above(&transform, 0.0).map(flat));
            } else {
                bounds = bounds.union(own);
                // Few points of a detailed mesh are on the hull.
                let chunks = part.mesh.vertices().par_chunks(1 << 14);
                let hulls = chunks.map(|chunk| {
                    convex_hull(chunk.iter().map(|v| flat(transform.transform_point3(v.as_dvec3()))))
                });
                points.extend(hulls.collect::<Vec<_>>().iter().flat_map(|h| h.points.iter().copied()));
            }
        }
        (convex_hull(points), bounds)
    }

    /// Where the branches of support are above the bed for all copies, in the frame the object is sliced in. `None` if
    /// they cannot get to the edge of the bed or an excluded area, so that moving the object does not change its support.
    pub(crate) fn room_for_branches(&self, print: &PrintConfig) -> Option<MultiPolygon> {
        let support = &self.config.support;
        let is_tree = matches!(support.r#type, SupportType::TreeAuto | SupportType::TreeManual);
        let bed: Polygon = print.bed.printable_area.iter().map(|p| Point::from_mm(*p)).collect();
        if !support.enabled || !is_tree || bed.len() < 3 {
            return None;
        }
        let mut bed = bed.merged();
        let volumes = Exclusions::from(print).by_extruder();
        for volume in volumes.iter().flatten().filter(|v| v.touches_bed()) {
            let outline: Polygon = volume.outline.iter().map(|p| Point::from_mm(*p)).collect();
            bed = bed.difference(&outline.merged());
        }
        let (hull, bounds) = self.hull_from_above();
        // Branches lean by 45° at most over a long way.
        let reach = hull.offset(bounds.max.z * UNITS_PER_MM);
        let place = |copy: &Point| {
            let mut own = bed.clone();
            own.translate(-copy.to_vector());
            own
        };
        let beds: Vec<MultiPolygon> = self.copies.iter().map(place).collect();
        let mut near = beds.iter().filter(|bed| !reach.difference(*bed).is_empty());
        let first = near.next()?.clone();
        Some(near.fold(first, |room, bed| room.intersection(bed)))
    }

    /// How far the object is turned around the z axis, in radians.
    pub(crate) fn rotation(&self) -> f64 {
        let x = self.transform.matrix3.x_axis;
        x.y.atan2(x.x)
    }

    /// All solid parts, in the frame they are sliced in.
    pub(crate) fn solid_mesh(&self) -> Result<Mesh, MeshError> {
        let solid = self.object.parts.iter().enumerate().filter(|(_, p)| p.kind == PartKind::Solid);
        let meshes: Vec<Mesh> =
            solid.map(|(i, p)| p.mesh.transformed(&self.part_transform(i))).collect::<Result<_, _>>()?;
        Mesh::merged(&meshes)
    }
}

/// Copies that are turned and scaled alike.
struct Copies {
    /// Without the position on the plate.
    transform: DAffine3,
    offsets: Vec<DVec2>,
    numbers: Vec<u32>,
}

// Orca: PrintApply.cpp::print_objects_from_model_object
fn group_copies(instances: &[DAffine3], numbers: &[u32]) -> Vec<Copies> {
    /// Differences that come from computing the same transform in different ways.
    const TOLERANCE: f64 = 1e-9;
    let mut groups: Vec<Copies> = Vec::new();
    for (instance, number) in instances.iter().zip(numbers) {
        let offset = instance.translation.truncate();
        let mut transform = *instance;
        transform.translation = DVec3::new(0.0, 0.0, instance.translation.z);
        match groups.iter_mut().find(|g| g.transform.abs_diff_eq(transform, TOLERANCE)) {
            Some(group) => {
                group.offsets.push(offset);
                group.numbers.push(*number);
            }
            None => groups.push(Copies { transform, offsets: vec![offset], numbers: vec![*number] }),
        }
    }
    groups
}

/// The number of every copy of every object. Those without one, or with one that is taken, get the next that is free.
fn numbers(objects: &[Object]) -> Vec<Vec<u32>> {
    let mut taken = BTreeSet::new();
    let mut numbers: Vec<Vec<Option<u32>>> = Vec::with_capacity(objects.len());
    for object in objects {
        let own =
            (0..object.instances.len()).map(|i| object.numbers.get(i).copied().filter(|n| taken.insert(*n)));
        numbers.push(own.collect());
    }
    let mut free = (0..).filter(|n| !taken.contains(n));
    let mut number = |own: Option<u32>| own.or_else(|| free.next()).unwrap_or_default();
    numbers.into_iter().map(|own| own.into_iter().map(&mut number).collect()).collect()
}

/// Bounds of what is printed.
pub(crate) fn solid_bounds(object: &Object, transform: &DAffine3) -> Aabb<DVec3> {
    let solid = object.parts.iter().filter(|p| p.kind == PartKind::Solid);
    solid.map(|p| p.mesh.bounds_transformed(&(*transform * p.transform))).fold(Aabb::EMPTY, Aabb::union)
}

/// Settings of the plate, its objects, their parts and ranges that are outside of what the options take.
fn senseless_numbers(snapshot: &Snapshot) -> Vec<Problem> {
    let check = |config: &DynamicConfig| {
        let invalid = numbers_out_of_range(config).into_iter();
        invalid.map(|i| Problem::error(Reason::Setting(i.reason)).with_setting(i.id))
    };
    let mut problems: Vec<Problem> = check(&snapshot.config).collect();
    for (i, object) in snapshot.objects.iter().enumerate() {
        let parts = object.parts.iter().map(|part| &part.config);
        let ranges = object.ranges.iter().map(|range| &range.config);
        let configs = std::iter::once(&object.config).chain(parts).chain(ranges);
        problems.extend(configs.flat_map(|config| check(config)).map(|problem| problem.of_object(i)));
    }
    problems
}

/// An object on its way to a [`PrintObject`].
struct Draft {
    source: usize,
    copies: Copies,
    config: ObjectConfig,
    regions: RegionPlan,
    transform: DAffine3,
    center: DVec2,
    height: f64,
}

impl Plate {
    /// The same plate once the filaments are at other extruders, which they may be after planning: some settings depend on
    /// the extruder. `None` if nothing changes.
    // Orca: Print.cpp::Print::update_filament_maps_to_config
    pub(crate) fn remapped(&self, snapshot: &Snapshot, filament_map: Vec<i32>) -> Option<Self> {
        let extruder = |(f, _): (usize, &i32)| i32::from(self.tools.tool(FilamentId::from_index(f)).0) + 1;
        let is_same = filament_map.iter().enumerate().map(extruder).eq(filament_map.iter().copied());
        if !self.is_bambu || is_same {
            return None;
        }
        let mut snapshot = snapshot.clone();
        Arc::make_mut(&mut snapshot.config)
            .set(keys::PROJECT_FILAMENT_TO_EXTRUDER, filament_map.into_iter().collect());
        Self::new(&snapshot).ok()
    }

    /// Settles everything that is known before slicing. Fails with the problems that leave nothing to slice.
    // Orca: PrintApply.cpp::Print::apply
    pub fn new(snapshot: &Snapshot) -> Result<Self, Vec<Problem>> {
        // Before anything is computed with them.
        let senseless = senseless_numbers(snapshot);
        if !senseless.is_empty() {
            return Err(senseless);
        }
        let mut full = DynamicConfig::defaults();
        full.apply(&snapshot.config);
        normalize::normalize(&mut full);
        let mut notes: Vec<Problem> = correct_misprints(&mut full)
            .into_iter()
            .map(|(id, written, meant)| {
                Problem::warning(Reason::Misprint { written, meant }).with_setting(id)
            })
            .collect();
        // Projects have an entry for each plate.
        for key in [keys::PROJECT_PRIME_TOWER_X, keys::PROJECT_PRIME_TOWER_Y] {
            let position =
                full.get_or_default(key).at(snapshot.about.plate_number.saturating_sub(1) as usize);
            full.set(key, [position].into_iter().collect());
        }
        let process_slots = variants::expand_to_extruders(&mut full);
        let printer_slots = variants::select_filament_variants(&mut full, &[]);
        let resolved = variants::resolve_filament_overrides(&full, &printer_slots);

        let typed = |full: &DynamicConfig| PrintConfig::from_lookup(&Layers(&[&resolved, full, &Defaults]));
        let print = typed(&full);
        let is_bambu = print.bookkeeping.printer_model.starts_with("Bambu Lab");
        let tools = Arc::new(Tools::new(&print, is_bambu));
        let count = tools.filament_count();
        let plate = RegionConfig::from_lookup(&full);
        let overrides = Overrides { filaments: count, process_slots: &process_slots };
        let mixed = MixedFilaments::of(&full);
        let gradient_per_part: Vec<bool> = (0..count)
            .map(|i| {
                let is = |list: &rslicer_config::List<bool>| list.get(i) == Some(&true);
                is(&print.mixed_filament.enabled)
                    && is(&print.mixed_filament.gradient.enabled)
                    && is(&print.mixed_filament.gradient.per_part)
                    && mixed.components(i).len() == 2
            })
            .collect();

        let mut problems = Vec::new();
        let plate_object = ObjectConfig::from_lookup(&full);
        let numbers = numbers(&snapshot.objects);
        let make_drafts = |shrinkage: DVec3, problems: &mut Vec<Problem>| {
            let mut drafts = Vec::new();
            for (source, object) in snapshot.objects.iter().enumerate() {
                let config = overrides.object(&plate_object, &object.config);
                for copies in group_copies(&object.instances, &numbers[source]) {
                    let bounds = solid_bounds(object, &copies.transform);
                    if bounds.is_empty() {
                        problems.push(Problem::error(Reason::NothingToPrint).of_object(source));
                        continue;
                    }
                    let center = bounds.center().truncate();
                    let scaled = DAffine3::from_mat3(DMat3::from_diagonal(shrinkage)) * copies.transform;
                    let transform = DAffine3::from_translation(-center.extend(0.0)) * scaled;
                    let regions = RegionPlan::new(&RegionInput {
                        object,
                        transform,
                        z_scale: shrinkage.z,
                        plate: &plate,
                        overrides,
                        growth: config.xy_compensation.contour,
                        gradient_per_part: &gradient_per_part,
                    });
                    let regions = match regions {
                        Ok(regions) => regions,
                        Err(error) => {
                            problems.push(Problem::error(Reason::Regions(error)).of_object(source));
                            break;
                        }
                    };
                    let config = config.clone();
                    let height = bounds.max.z;
                    drafts.push(Draft { source, copies, config, regions, transform, center, height });
                }
            }
            drafts
        };
        // The filaments decide about the shrinkage, which moves the bounds of regions, but never the filaments.
        let mut drafts = make_drafts(DVec3::ONE, &mut problems);
        let filaments = used_filaments(snapshot, &drafts, &print, &tools, &full);
        let shrinkage = shrinkage_compensation(&print, &filaments);
        if shrinkage != DVec3::ONE {
            problems.clear();
            drafts = make_drafts(shrinkage, &mut problems);
        }

        let real = mixed.expand(filaments.iter().map(|f| f.index()));
        let used = filaments.iter().map(|f| f.index()).chain(real).collect::<BTreeSet<_>>().len();
        let copies = drafts.iter().map(|d| d.copies.offsets.len()).sum();
        let mut is_settled = normalize::settle_prime_tower(&mut full, copies, used).is_empty();
        // A nozzle that all filaments share never waits. The reference refuses to slice.
        let is_on = |key| full.get_or_default(key);
        if is_on(keys::PRIME_TOWER_ENABLED)
            && is_on(keys::OOZE_PREVENTION_ENABLED)
            && is_on(keys::MULTI_MATERIAL_SINGLE_EXTRUDER)
        {
            full.set(keys::OOZE_PREVENTION_ENABLED, false);
            is_settled = false;
            let note = Problem::warning(Reason::OozePreventionWithTower);
            notes.push(note.with_setting(keys::OOZE_PREVENTION_ENABLED));
        }
        let print = if is_settled {
            print
        } else {
            let plate_object = ObjectConfig::from_lookup(&full);
            for draft in &mut drafts {
                draft.config = overrides.object(&plate_object, &snapshot.objects[draft.source].config);
            }
            typed(&full)
        };

        let mut objects = Vec::with_capacity(drafts.len());
        for draft in drafts {
            let (source, object) = (draft.source, snapshot.objects[draft.source].clone());
            match finish(draft, object, objects.len(), &print, &tools, shrinkage.z) {
                Ok(object) => objects.push(object),
                Err(error) => {
                    problems.push(Problem::error(Reason::Heights(error)).of_object(source));
                }
            }
        }
        if objects.is_empty() && problems.is_empty() {
            problems.push(Problem::error(Reason::EmptyPlate));
        }
        if problems.is_empty() {
            Ok(Self {
                config: Arc::new(full),
                print: Arc::new(print),
                tools,
                objects,
                is_bambu,
                filaments,
                notes,
            })
        } else {
            Err(problems)
        }
    }
}

fn finish(
    draft: Draft,
    object: Object,
    index: usize,
    print: &PrintConfig,
    tools: &Tools,
    z_scale: f64,
) -> Result<PrintObject, rslicer_print::HeightError> {
    let Draft { source, copies, config, regions, transform, center, height } = draft;
    let has_brim = has_brim(&config);
    let mut filaments = Vec::new();
    for region in &regions.regions {
        region_filaments(region, tools, has_brim, &mut filaments);
    }
    let slicing = SlicingParams::new(print, &config, tools, &filaments, height, z_scale)?;
    let ranges: Vec<HeightRange> = object
        .ranges
        .iter()
        .filter_map(|r| {
            Some(HeightRange { from: r.from, to: r.to, height: r.config.get(keys::LAYER_HEIGHT)? })
        })
        .collect();
    let edited = HeightProfile::from_knots(object.heights.to_vec(), &slicing);
    let profile = edited.unwrap_or_else(|| HeightProfile::from_ranges(&slicing, &ranges));
    // Orca: PrintObjectSlice.cpp::compute_slice_z
    let offsets =
        regions.regions.iter().filter(|r| r.z_contouring.enabled).map(|r| r.z_contouring.min_height);
    let options =
        PlanOptions { precise_height: config.layer.precise_z, slice_offset: offsets.reduce(f64::min) };
    let plan = LayerPlan::new(&slicing, &profile, options)?;
    let filaments = object_filaments(&object, &config, &regions.regions, tools);
    let Copies { offsets, numbers, .. } = copies;
    let copies = offsets.iter().map(|o| Point::from_mm(*o) + Vector::from_mm(center)).collect();
    Ok(PrintObject {
        id: ObjectId::from_index(index),
        source,
        object,
        config: Arc::new(config),
        transform,
        copies,
        numbers,
        slicing,
        plan,
        filaments,
        regions: Arc::new(regions),
        outline_from_above: OnceLock::new(),
    })
}

/// Whether the object can have a brim. Automatic ones do not go by the width that is set.
pub(crate) fn has_brim(config: &ObjectConfig) -> bool {
    match config.brim.r#type {
        BrimType::None => false,
        BrimType::Auto | BrimType::Painted => true,
        _ => config.brim.width > 0.0,
    }
}

pub(crate) fn has_support(config: &ObjectConfig) -> bool {
    let support = &config.support;
    support.enabled || config.raft.layers > 0 || support.enforced_layers > 0
}

// Orca: PrintObject.cpp::PrintObject::object_extruders, Print.cpp::Print::support_material_extruders
fn object_filaments(
    object: &Object,
    config: &ObjectConfig,
    regions: &[Arc<RegionConfig>],
    tools: &Tools,
) -> Vec<FilamentId> {
    let mut used = Vec::new();
    for region in regions {
        region_filaments(region, tools, has_brim(config), &mut used);
    }
    let colors = painted_colors(&object.parts, tools.filament_count());
    used.extend(colors.into_iter().map(|c| tools.filament(c.into())));
    if has_support(config) {
        used.extend(FilamentId::from_config(config.filament_for.support));
        used.extend(FilamentId::from_config(config.filament_for.support_interface));
    }
    used.sort_unstable();
    used.dedup();
    used
}

/// Every filament that something on the plate may print with.
// Orca: Print.cpp::Print::extruders
fn used_filaments(
    snapshot: &Snapshot,
    drafts: &[Draft],
    print: &PrintConfig,
    tools: &Tools,
    full: &DynamicConfig,
) -> Vec<FilamentId> {
    let mut used: Vec<_> = drafts
        .iter()
        .flat_map(|d| object_filaments(&snapshot.objects[d.source], &d.config, &d.regions.regions, tools))
        .collect();
    used.extend(
        snapshot.custom_gcode.tool_changes(tools.filament_count()).map(|(_, f)| FilamentId::from_index(f)),
    );
    let tower = print.filament_for.prime_tower;
    if full.get_or_default(keys::PRIME_TOWER_ENABLED) && tower > 0 && used.iter().any(|f| *f != used[0]) {
        used.push(tools.filament(tower));
    }
    used.sort_unstable();
    used.dedup();
    used
}

/// How much larger to print so that the object has the right size once it has cooled. Filaments that shrink differently
/// cannot share an object, so then nothing is made up for.
// Orca: PrintApply.cpp::Print::update_shrinkage_compensation
fn shrinkage_compensation(print: &PrintConfig, filaments: &[FilamentId]) -> DVec3 {
    let of = |f: FilamentId| {
        let material = &print.material;
        (material.shrinkage_xy.at(f.index()).0, material.shrinkage_z.at(f.index()).0)
    };
    let mut all = filaments.iter().map(|f| of(*f));
    match all.next() {
        Some((xy, z)) if xy > 0.0 && z > 0.0 && all.all(|other| other == (xy, z)) => {
            DVec3::new(100.0 / xy, 100.0 / xy, 100.0 / z)
        }
        _ => DVec3::ONE,
    }
}
