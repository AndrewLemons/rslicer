//! Divides an object into regions, each with one set of settings: by parts, modifiers, height ranges and painting.

use std::collections::BTreeSet;
use std::sync::Arc;

use rslicer_config::enums::FuzzySkin;
use rslicer_config::keys::{
    BOTTOM_SURFACE_FILAMENT_ID, EXTRUDER, INNER_WALL_FILAMENT_ID, INTERNAL_SOLID_FILAMENT_ID,
    OUTER_WALL_FILAMENT_ID, SPARSE_INFILL_FILAMENT_ID, TOP_SURFACE_FILAMENT_ID,
};
use rslicer_config::{
    DynamicConfig, Groups, Lookup, ObjectConfig, OptionId, RegionConfig, Scope, Settings, Value, normalize,
    variants,
};
use rslicer_geometry::glam::{DAffine3, DVec3};
use rslicer_geometry::{Aabb, EPSILON_MM};
use rslicer_mesh::Mesh;
use rslicer_print::RegionId;

use crate::snapshot::{Object, Part, Range};
use rslicer_model::PartKind;

/// The settings of an object divided by region.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RegionPlan {
    pub regions: Vec<Arc<RegionConfig>>,
    /// From the bottom, without gaps. The last one has no end.
    pub ranges: Vec<RangeRegions>,
    /// The region that takes over where another one is painted with a filament, counted from one.
    painted: Vec<(RegionId, u8, RegionId)>,
    /// The region that takes over where another one is painted with fuzzy skin.
    fuzzy: Vec<(RegionId, RegionId)>,
}

/// Modifiers can modify what others modified, so each can double the number of members and of regions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("too many modifiers or height ranges overlap")]
pub struct TooManyRegions;

/// For a height range. More than a project may have parts.
const MAX_MEMBERS: usize = 1 << 15;
const MAX_ALL_MEMBERS: usize = 1 << 20;
const MAX_REGIONS: usize = 4096;

/// What an object consists of between two heights.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RangeRegions {
    /// In mm above the bottom of the object as it is printed.
    pub from: f64,
    pub to: f64,
    pub members: Vec<Member>,
}

/// A part within a height range. A modifier is a member once for each member it modifies.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Member {
    /// Index into the object's parts.
    pub part: usize,
    pub kind: PartKind,
    /// For modifiers, the index of the member it modifies.
    pub parent: Option<usize>,
    /// Negative volumes have none.
    pub region: Option<RegionId>,
}

impl RegionPlan {
    pub fn painted(&self, region: RegionId, color: u8) -> Option<RegionId> {
        self.painted.iter().find(|(r, c, _)| (*r, *c) == (region, color)).map(|(.., target)| *target)
    }

    pub fn fuzzy(&self, region: RegionId) -> Option<RegionId> {
        self.fuzzy.iter().find(|(r, _)| *r == region).map(|(_, target)| *target)
    }

    pub fn range_at(&self, z: f64) -> &RangeRegions {
        // Heights may add up to a little less than the end of a range where they should meet it.
        let i = self.ranges.partition_point(|r| r.to <= z + EPSILON_MM);
        &self.ranges[i.min(self.ranges.len() - 1)]
    }

    /// Whether both have the same regions in the same places, whatever their settings.
    pub fn same_structure(&self, other: &Self) -> bool {
        self.regions.len() == other.regions.len()
            && self.ranges == other.ranges
            && self.painted == other.painted
            && self.fuzzy == other.fuzzy
    }
}

const FEATURES: [OptionId; 6] = [
    SPARSE_INFILL_FILAMENT_ID.id,
    INTERNAL_SOLID_FILAMENT_ID.id,
    TOP_SURFACE_FILAMENT_ID.id,
    BOTTOM_SURFACE_FILAMENT_ID.id,
    OUTER_WALL_FILAMENT_ID.id,
    INNER_WALL_FILAMENT_ID.id,
];

/// The filaments of the six kinds of features, counted from one, in the order of [`FEATURES`].
pub(crate) fn feature_filaments(config: &mut RegionConfig) -> [&mut i32; 6] {
    let (shells, walls) = (&mut config.shells, &mut config.walls);
    [
        &mut config.infill.sparse_infill_filament_id,
        &mut shells.internal_solid_filament_id,
        &mut shells.top_surface_filament_id,
        &mut shells.bottom_surface_filament_id,
        &mut walls.outer_wall_filament_id,
        &mut walls.inner_wall_filament_id,
    ]
}

/// Applies the overrides of objects, parts and height ranges to the settings of the plate.
#[derive(Clone, Copy)]
pub(crate) struct Overrides<'a> {
    pub filaments: usize,
    /// See [`variants::expand_to_extruders`].
    pub process_slots: &'a [usize],
}

fn current(config: &impl Groups, id: OptionId) -> Option<Value> {
    config.groups().find_map(|g| g.ids().iter().position(|other| *other == id).map(|i| g.field(i).value()))
}

impl Overrides<'_> {
    fn apply(&self, config: &mut impl Settings, scope: Scope, over: &DynamicConfig) {
        let merged: DynamicConfig = over
            .iter()
            .filter(|(id, _)| id.def().scope == scope && !FEATURES.contains(id))
            .filter_map(|(id, value)| {
                let old = current(config, id)?;
                Some((id, variants::apply_override(id, &old, value, self.process_slots)))
            })
            .collect();
        config.apply(&merged);
    }

    fn clamp(&self, filament: &mut i32) {
        if *filament < 1 || *filament as usize > self.filaments {
            *filament = 1;
        }
    }

    // Orca: PrintObject.cpp::PrintObject::object_config_from_model_object
    pub fn object(&self, plate: &ObjectConfig, over: &DynamicConfig) -> ObjectConfig {
        let mut over = over.clone();
        normalize::normalize(&mut over);
        let mut config = plate.clone();
        self.apply(&mut config, Scope::Object, &over);
        // Zero stands for whichever filament is loaded.
        for filament in [&mut config.support.support_filament, &mut config.support.support_interface_filament]
        {
            if *filament < 0 || *filament as usize > self.filaments {
                *filament = 1;
            }
        }
        config
    }

    /// The settings of a region. `parent` are those of the plate for a part, else those of the region being modified.
    // Orca: PrintObject.cpp::region_config_from_model_volume, apply_to_print_region_config
    pub fn region(&self, parent: &RegionConfig, over: &[&DynamicConfig], is_part: bool) -> RegionConfig {
        let mut config = parent.clone();
        // Whether a feature has a filament of its own, which `extruder` does not change.
        let mut own = feature_filaments(&mut config).map(|f| is_part && *f > 0);
        for over in over {
            self.apply(&mut config, Scope::Region, over);
            let base = over.get(EXTRUDER).unwrap_or(0);
            for ((filament, own), id) in
                feature_filaments(&mut config).into_iter().zip(&mut own).zip(FEATURES)
            {
                if let Some(Value::Int(value)) = over.value(id) {
                    *own = *value > 0;
                    if *own {
                        *filament = *value;
                    }
                }
                if base > 0 && !*own {
                    *filament = base;
                }
            }
        }
        feature_filaments(&mut config).into_iter().for_each(|f| self.clamp(f));
        let density = &mut config.infill.sparse_infill_density.0;
        *density = if *density < 0.00011 { 0.0 } else { density.min(100.0) };
        let fuzzy = &mut config.fuzzy;
        if fuzzy.fuzzy_skin_point_distance < 0.01 || fuzzy.fuzzy_skin_thickness < 0.001 {
            fuzzy.fuzzy_skin = FuzzySkin::PaintedOnly;
        }
        config
    }
}

/// What the regions of an object are made from.
pub(crate) struct RegionInput<'a> {
    pub object: &'a Object,
    /// From the object to the frame it is sliced in.
    pub transform: DAffine3,
    pub z_scale: f64,
    pub plate: &'a RegionConfig,
    pub overrides: Overrides<'a>,
    /// By how much parts grow sideways, in mm. Modifiers that close reach them.
    pub growth: f64,
    /// Mixed filaments, by index, whose gradient runs over each part instead of the whole object.
    pub gradient_per_part: &'a [bool],
}

#[derive(Default)]
struct Regions {
    configs: Vec<Arc<RegionConfig>>,
    /// Parts with a gradient of their own do not share regions.
    owners: Vec<Option<usize>>,
}

impl Regions {
    fn find_or_add(&mut self, config: RegionConfig, owner: Option<usize>) -> RegionId {
        let found = self.configs.iter().zip(&self.owners).position(|(c, o)| *o == owner && **c == config);
        RegionId::from_index(found.unwrap_or_else(|| {
            self.configs.push(Arc::new(config));
            self.owners.push(owner);
            self.configs.len() - 1
        }))
    }
}

impl RegionPlan {
    // Orca: PrintApply.cpp::generate_print_object_regions
    pub fn new(input: &RegionInput) -> Result<Self, TooManyRegions> {
        let parts = &input.object.parts;
        let overrides = &input.overrides;
        let spans = spans(&input.object.ranges, input.z_scale);
        let colors = painted_colors(parts, overrides.filaments);
        let growth = if colors.is_empty() { input.growth.max(0.0) } else { 0.0 };
        let part_config = |part: &Part, range: Option<&Range>| {
            let mut over = vec![&*input.object.config, &*part.config];
            over.extend(range.map(|r| &*r.config));
            overrides.region(input.plate, &over, true)
        };
        let shared_gradients = shared_gradients(input, |part| part_config(part, spans[0].2));

        let mut regions = Regions::default();
        let mut ranges: Vec<_> =
            spans.iter().map(|&(from, to, _)| RangeRegions { from, to, members: Vec::new() }).collect();
        let mut boxes: Vec<Vec<Aabb<DVec3>>> = vec![Vec::new(); spans.len()];
        let mut all_members = 0;
        // Regions print in the order in which they are found: that of the parts, and for each that of the heights.
        for (i, part) in parts.iter().enumerate() {
            if matches!(part.kind, PartKind::SupportEnforcer | PartKind::SupportBlocker | PartKind::Seam(_)) {
                continue;
            }
            for ((from, to, range), (RangeRegions { members, .. }, boxes)) in
                spans.iter().zip(ranges.iter_mut().zip(&mut boxes))
            {
                let bounds = bounds_between(&part.mesh, &(input.transform * part.transform), *from, *to);
                if bounds.is_empty() {
                    continue;
                }
                let grown = DVec3::new(growth, growth, 0.0);
                let bounds = Aabb { min: bounds.min - grown, max: bounds.max + grown };
                let before = members.len();
                let mut add = |parent, region| {
                    members.push(Member { part: i, kind: part.kind, parent, region });
                    boxes.push(bounds);
                };
                match part.kind {
                    PartKind::Solid => {
                        let mut config = part_config(part, *range);
                        let owner = feature_filaments(&mut config)
                            .into_iter()
                            .any(|f| shared_gradients.get(*f as usize - 1) == Some(&true))
                            .then_some(i);
                        add(None, Some(regions.find_or_add(config, owner)));
                    }
                    PartKind::Negative => add(None, None),
                    _ => {
                        let modify = |config: &_| overrides.region(config, &[&part.config], false);
                        for (parent, config) in modified(members, boxes, &bounds, &regions.configs, modify) {
                            let region = Some(regions.find_or_add(config, None));
                            members.push(Member { part: i, kind: part.kind, parent: Some(parent), region });
                            boxes.push(bounds);
                        }
                    }
                }
                all_members += members.len() - before;
                if members.len() > MAX_MEMBERS
                    || all_members > MAX_ALL_MEMBERS
                    || regions.configs.len() > MAX_REGIONS
                {
                    return Err(TooManyRegions);
                }
            }
        }

        let mut painted: Vec<(RegionId, u8, RegionId)> = Vec::new();
        let mut seen = BTreeSet::new();
        for range in &ranges {
            let of_members = range.members.iter().filter_map(|m| m.region);
            let new: Vec<RegionId> = of_members.filter(|region| seen.insert(*region)).collect();
            for &color in &colors {
                for &region in &new {
                    let mut config = RegionConfig::clone(&regions.configs[region.index()]);
                    feature_filaments(&mut config).into_iter().for_each(|f| *f = color.into());
                    painted.push((region, color, regions.find_or_add(config, None)));
                    if regions.configs.len() > MAX_REGIONS {
                        return Err(TooManyRegions);
                    }
                }
            }
        }
        let mut fuzzy = Vec::new();
        let is_solid = |p: &&Part| p.kind == PartKind::Solid;
        if parts.iter().filter(is_solid).any(|p| !p.fuzzy_skin.is_empty()) {
            for i in 0..regions.configs.len() {
                let mut config = RegionConfig::clone(&regions.configs[i]);
                if config.fuzzy.fuzzy_skin != FuzzySkin::Disabled {
                    config.fuzzy.fuzzy_skin = FuzzySkin::All;
                }
                fuzzy.push((RegionId::from_index(i), regions.find_or_add(config, None)));
            }
        }
        Ok(Self { regions: regions.configs, ranges, painted, fuzzy })
    }
}

/// The members that a modifier changes, last first, and their new settings. If it changes none, it still becomes a
/// member of the topmost part under it.
fn modified(
    members: &[Member],
    boxes: &[Aabb<DVec3>],
    bounds: &Aabb<DVec3>,
    configs: &[Arc<RegionConfig>],
    modify: impl Fn(&RegionConfig) -> RegionConfig,
) -> Vec<(usize, RegionConfig)> {
    let mut out = Vec::new();
    let mut unchanged = None;
    for (i, member) in members.iter().enumerate().rev() {
        let Some(region) = member.region else { continue };
        // A modifier of a modifier only matters where all of them meet.
        let mut chain = std::iter::successors(Some(i), |i| members[*i].parent);
        let first = chain.next().map_or(Aabb::EMPTY, |i| boxes[i]);
        let meeting =
            chain.fold(first, |b, i| Aabb { min: b.min.max(boxes[i].min), max: b.max.min(boxes[i].max) });
        if meeting.is_empty() || !meeting.intersects(bounds) {
            continue;
        }
        let old = &*configs[region.index()];
        let new = modify(old);
        if new != *old {
            out.push((i, new));
        } else if unchanged.is_none() && member.kind == PartKind::Solid {
            unchanged = Some((i, new));
        }
    }
    if out.is_empty() { unchanged.into_iter().collect() } else { out }
}

/// Divides all heights by the ranges. Where ranges overlap, the lower one goes first.
// Orca: PrintApply.cpp::LayerRanges::assign
fn spans(ranges: &[Range], z_scale: f64) -> Vec<(f64, f64, Option<&Range>)> {
    let mut sorted: Vec<&Range> = ranges.iter().collect();
    sorted.sort_by(|a, b| a.from.total_cmp(&b.from).then(a.to.total_cmp(&b.to)));
    let mut out = Vec::new();
    let mut end = 0.0;
    for range in sorted {
        let from = range.from.max(0.0);
        if range.to > end && from > end + EPSILON_MM {
            out.push((end * z_scale, from * z_scale, None));
            end = from;
        }
        if range.to > end + EPSILON_MM {
            out.push((end * z_scale, range.to * z_scale, Some(range)));
            end = range.to;
        }
    }
    out.push((end * z_scale, f64::INFINITY, None));
    out
}

/// The filaments painted on parts, counted from one, if there are several to choose from.
pub(crate) fn painted_colors(parts: &[Part], filaments: usize) -> Vec<u8> {
    if filaments < 2 {
        return Vec::new();
    }
    let solid = parts.iter().filter(|p| p.kind == PartKind::Solid);
    let mut colors: Vec<u8> =
        solid.flat_map(|p| p.colors.states()).filter(|c| *c as usize <= filaments).collect();
    colors.sort_unstable();
    colors.dedup();
    colors
}

/// Which of the filaments with a gradient per part are used by several parts.
fn shared_gradients(input: &RegionInput, config: impl Fn(&Part) -> RegionConfig) -> Vec<bool> {
    let mut users = vec![0; input.gradient_per_part.len()];
    if input.gradient_per_part.contains(&true) {
        for part in input.object.parts.iter().filter(|p| p.kind == PartKind::Solid) {
            let mut config = config(part);
            let used = feature_filaments(&mut config).map(|f| *f as usize - 1);
            for (filament, count) in users.iter_mut().enumerate() {
                *count += used.contains(&filament) as usize;
            }
        }
    }
    users.iter().zip(input.gradient_per_part).map(|(users, per_part)| *per_part && *users >= 2).collect()
}

/// Bounds of the surface of a mesh between two heights.
// Orca: PrintApply.cpp::transformed_its_bboxes_in_z_ranges
fn bounds_between(mesh: &Mesh, transform: &DAffine3, from: f64, to: f64) -> Aabb<DVec3> {
    let whole = mesh.bounds_transformed(transform);
    if whole.is_empty() || (whole.min.z >= from && whole.max.z <= to) {
        return whole;
    }
    if whole.max.z < from || whole.min.z > to {
        return Aabb::EMPTY;
    }
    let mut out = Aabb::EMPTY;
    for t in 0..mesh.triangles().len() {
        let corners = mesh.corners(t).map(|p| transform.transform_point3(p.as_dvec3()));
        for (i, a) in corners.into_iter().enumerate() {
            let b = corners[(i + 1) % 3];
            if (from..=to).contains(&a.z) {
                out = out.including(a);
            }
            for z in [from, to] {
                if (a.z < z) != (b.z < z) && z.is_finite() {
                    out = out.including(a.lerp(b, (z - a.z) / (b.z - a.z)));
                }
            }
        }
    }
    out
}
