//! Works out how each surface is filled, and puts those that are filled alike together.

use rslicer_config::RegionConfig;
use rslicer_config::enums::{AdaptiveInfillMode, InfillPattern, SurfaceFillOrder};
use rslicer_config::region::Infill;
use rslicer_geometry::{AreaOps, MultiPolygon, UNITS_PER_MM};
use rslicer_print::{
    FilamentId, Flow, FlowError, FlowRole, LayerId, ObjectContext, RegionId, Role, Surface, SurfaceKind,
    Surfaces, WallAreas,
};

use crate::angles::Angles;
use crate::guides::is_gradable;
use crate::narrow;

/// What is the same on all layers of a region.
#[derive(Debug)]
pub(crate) struct RegionPlan {
    sparse_angles: Angles,
    pub(crate) solid_angles: Angles,
    /// Between sparse lines, in mm, whatever the height of a layer.
    sparse_spacing: f64,
}

impl RegionPlan {
    pub fn new(object: &ObjectContext, region: RegionId) -> Result<Self, FlowError> {
        let RegionConfig { infill, shells, .. } = object.region(region);
        let height = object.config.slicing.layer_height;
        // The second layer stands for all but the first one, which has a line width of its own.
        let flow = object.flow_with_height(region, FlowRole::SparseInfill, LayerId(1), height)?;
        Ok(Self {
            sparse_angles: Angles::new(
                object,
                shells,
                infill.infill_direction,
                &infill.sparse_infill_rotate_template,
            ),
            solid_angles: Angles::new(
                object,
                shells,
                shells.solid_infill_direction,
                &shells.solid_infill_rotate_template,
            ),
            sparse_spacing: flow.spacing(),
        })
    }

    pub fn sparse_angle(&self, layer: LayerId) -> f64 {
        self.sparse_angles.at(layer.index())
    }
}

/// How an area is filled. Areas with the same recipe are filled as one, even across regions.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Recipe<'a> {
    pub role: Role,
    pub pattern: InfillPattern,
    /// Up to 1, or a bit more for bridges.
    pub density: f64,
    /// Between lines that touch, in units.
    pub spacing: f64,
    /// Do not widen solid lines to fill the area evenly.
    pub keep_spacing: bool,
    pub flow: Flow,
    pub multiline: u32,
    pub anchor: f64,
    pub anchor_max: f64,
    /// In radians.
    pub angle: f64,
    pub fixed_angle: bool,
    pub bridge_angle: Option<f64>,
    /// Layers that lines fill in height.
    pub thickness: u32,
    pub order: SurfaceFillOrder,
    /// Too narrow for the pattern: fill with lines of varying width along the outline instead.
    pub narrow: bool,
    /// Center the pattern on each separate part of the object.
    pub separated: bool,
    pub adaptive: AdaptiveInfillMode,
    /// From 0 to 1.
    pub smoothing: f64,
    /// All that sparse patterns depend on.
    pub sparse: Option<&'a Infill>,
    // What the G-code makes of the role depends on the region.
    filament: FilamentId,
    speed: f64,
    flow_ratio: f64,
}

impl Recipe<'_> {
    pub fn is_sparse(&self) -> bool {
        self.role == Role::SparseInfill
    }
}

/// Areas filled alike.
#[derive(Clone, Debug)]
pub(crate) struct Group<'a> {
    /// The first region that has such areas.
    pub region: RegionId,
    pub recipe: Recipe<'a>,
    pub area: MultiPolygon,
    /// What the walls of these regions leave free, without the overlap of infill and walls.
    pub without_overlap: MultiPolygon,
}

/// Makes areas next to each other one, so that lines cross the border, and leaves out what is taken.
fn joined_without(areas: &MultiPolygon, taken: &MultiPolygon) -> MultiPolygon {
    let joined = if areas.len() > 1 { areas.snug() } else { areas.clone() };
    if taken.is_empty() { joined } else { joined.difference(&taken.snug()) }
}

/// Groups the surfaces of a layer. Nothing overlaps afterwards; bridges come first.
// Orca: Fill.cpp::group_fills
pub(crate) fn group<'a>(
    object: &'a ObjectContext,
    regions: &[RegionPlan],
    rotation: f64,
    layer: LayerId,
    surfaces: &Surfaces,
    areas: &WallAreas,
) -> Result<Vec<Group<'a>>, FlowError> {
    let mut groups: Vec<(Group<'a>, Vec<RegionId>)> = Vec::new();
    for region in object.region_ids() {
        for (surface, area) in surfaces.region(region) {
            let Some(recipe) = recipe(object, &regions[region.index()], rotation, layer, region, surface)?
            else {
                continue;
            };
            let index = groups.iter().position(|(g, _)| g.recipe == recipe).unwrap_or_else(|| {
                let empty = MultiPolygon::new();
                groups.push((
                    Group { region, recipe, area: empty.clone(), without_overlap: empty },
                    Vec::new(),
                ));
                groups.len() - 1
            });
            let (group, members) = &mut groups[index];
            group.area.push(area);
            if members.last() != Some(&region) {
                members.push(region);
            }
        }
    }
    // Bridges have priority where areas overlap.
    let angle = |group: &Group| group.recipe.bridge_angle.unwrap_or(-1.0);
    groups.sort_by(|(a, _), (b, _)| angle(b).total_cmp(&angle(a)));

    let mut taken = MultiPolygon::new();
    let last = groups.len().saturating_sub(1);
    for (i, (group, members)) in groups.iter_mut().enumerate() {
        group.without_overlap = match &members[..] {
            [region] => areas.without_overlap.region(*region).to_multi_polygon(),
            all => all.iter().map(|&r| areas.without_overlap.region(r)).collect::<Vec<_>>().merged(),
        };
        let own = std::mem::take(&mut group.area);
        group.area = joined_without(&own, &taken);
        if i < last {
            own.iter().for_each(|a| taken.push(a));
        }
    }

    let mut out = Vec::with_capacity(groups.len());
    for (mut group, _) in groups {
        if group.area.is_empty() {
            continue;
        }
        let mut narrow = None;
        if object.config.surfaces.detect_narrow_internal_solid_infill
            && group.recipe.role == Role::SolidInfill
            && let Some((wide, rest)) =
                narrow::split(&group.recipe, object.plan.number_from_bed(layer), &group.area)
        {
            narrow = Some(Group { area: rest, ..group.clone() });
            group.area = wide;
        }
        if !group.area.is_empty() {
            out.push((group, false));
        }
        out.extend(narrow.map(|group| (group, true)));
    }
    // Narrow areas come last, and get lines of varying width along their outlines.
    out.sort_by_key(|&(_, is_narrow)| is_narrow);
    for (group, is_narrow) in &mut out {
        group.recipe.narrow = *is_narrow;
    }
    Ok(out.into_iter().map(|(group, _)| group).collect())
}

/// How to fill a surface, or `None` to leave it empty.
fn recipe<'a>(
    object: &'a ObjectContext,
    plan: &RegionPlan,
    rotation: f64,
    layer: LayerId,
    region: RegionId,
    surface: Surface,
) -> Result<Option<Recipe<'a>>, FlowError> {
    use InfillPattern as P;
    let config = object.region(region);
    let RegionConfig { infill, shells, speed, flow: ratios, .. } = config;
    let options = &object.config.surfaces;
    let number = object.plan.number_from_bed(layer);

    let kind = surface.kind;
    let is_bridge = number > 0 && kind.is_bridge();
    let (role, flow_role, pattern, density) = match kind {
        SurfaceKind::Void => return Ok(None),
        SurfaceKind::Internal => (
            Role::SparseInfill,
            FlowRole::SparseInfill,
            infill.sparse_infill_pattern,
            infill.sparse_infill_density.fraction(),
        ),
        SurfaceKind::Top => (
            Role::TopSurface,
            FlowRole::TopSurface,
            shells.top_surface_pattern,
            shells.top_surface_density.fraction(),
        ),
        _ if is_bridge => {
            let monotonic = matches!(shells.top_surface_pattern, P::Monotonic | P::MonotonicLine);
            let (role, density) = match kind {
                SurfaceKind::InternalBridge => (Role::InternalBridge, options.internal_bridge_density),
                _ => (Role::Bridge, shells.bridge_density),
            };
            (
                role,
                FlowRole::SolidInfill,
                if monotonic { P::Monotonic } else { P::Rectilinear },
                density.fraction(),
            )
        }
        SurfaceKind::Bottom | SurfaceKind::BottomBridge => (
            Role::BottomSurface,
            FlowRole::SolidInfill,
            shells.bottom_surface_pattern,
            shells.bottom_surface_density.fraction(),
        ),
        SurfaceKind::InternalSolid | SurfaceKind::InternalBridge => (
            Role::SolidInfill,
            FlowRole::SolidInfill,
            shells.internal_solid_infill_pattern,
            solid_density(object, number),
        ),
    };
    if density <= 0.0 {
        return Ok(None);
    }
    let is_sparse = role == Role::SparseInfill;
    let is_surface = matches!(role, Role::TopSurface | Role::BottomSurface);

    let flow = if is_bridge {
        let thick = match kind {
            SurfaceKind::InternalBridge => options.thick_internal_bridges,
            _ => options.thick_bridges,
        };
        object.bridging_flow(region, flow_role, layer, thick)?
    } else {
        object.flow_with_height(region, flow_role, layer, f64::from(surface.thickness))?
    };

    let has_center =
        matches!(pattern, P::Concentric | P::SpiralInset | P::ArchimedeanChords | P::OctagramSpiral);
    let order = match role {
        Role::TopSurface if has_center => shells.top_surface_fill_order,
        Role::BottomSurface if has_center => shells.bottom_surface_fill_order,
        _ => SurfaceFillOrder::Default,
    };

    let own_direction = match role {
        Role::TopSurface => shells.top_layer_direction,
        _ if kind.is_bottom() => shells.bottom_layer_direction,
        _ => -1.0,
    };
    let (angle, fixed_angle) = if is_sparse {
        (plan.sparse_angles.at(layer.index()), plan.sparse_angles.is_fixed())
    } else if own_direction >= 0.0 {
        (own_direction.to_radians(), true)
    } else {
        (plan.solid_angles.at(layer.index()), plan.solid_angles.is_fixed())
    };

    let multiline = if is_sparse { infill.fill_multiline.max(1) as u32 } else { 1 };
    let spacing = if is_sparse { plan.sparse_spacing } else { flow.spacing() };
    let (anchor, anchor_max) = if is_sparse {
        let max = infill.infill_anchor_max.over(spacing);
        (infill.infill_anchor.over(spacing).min(max), max)
    } else {
        // As long as it takes.
        (1000.0, 1000.0)
    };

    let filament = object.tools.filament(match role {
        Role::TopSurface => shells.top_surface_filament_id,
        Role::BottomSurface => shells.bottom_surface_filament_id,
        Role::SparseInfill => infill.sparse_infill_filament_id,
        _ => shells.internal_solid_filament_id,
    });
    let tool = object.tools.tool(filament).index();
    let speed = match role {
        Role::Bridge => speed.bridge_speed.at(tool),
        Role::InternalBridge => speed.internal_bridge_speed.at(tool).over(speed.bridge_speed.at(tool)),
        Role::SparseInfill => speed.sparse_infill_speed.at(tool),
        Role::TopSurface => speed.top_surface_speed.at(tool),
        Role::SolidInfill => speed.internal_solid_infill_speed.at(tool),
        _ => 0.0,
    };

    Ok(Some(Recipe {
        role,
        pattern,
        density,
        spacing: spacing * UNITS_PER_MM,
        keep_spacing: is_bridge,
        flow,
        multiline,
        anchor: anchor * UNITS_PER_MM,
        anchor_max: anchor_max * UNITS_PER_MM,
        angle: angle + if infill.align_infill_direction_to_model { rotation } else { 0.0 },
        fixed_angle,
        bridge_angle: surface.bridge_angle.map(f64::from),
        thickness: u32::from(surface.layers.max(1)),
        order,
        narrow: false,
        separated: shells.separated_infills && is_separable(pattern) && !is_surface,
        adaptive: if is_sparse && is_gradable(pattern) {
            infill.adaptive_infill_mode
        } else {
            AdaptiveInfillMode::Disabled
        },
        smoothing: if is_sparse && can_smooth(pattern, multiline) {
            infill.sparse_infill_smooth_factor.fraction()
        } else {
            0.0
        },
        sparse: is_sparse.then_some(infill),
        filament,
        speed,
        flow_ratio: if is_sparse && options.set_other_flow_ratios {
            ratios.sparse_infill_flow_ratio
        } else {
            1.0
        },
    }))
}

/// Solid layers right above the first one can be a bit sparser, so that they do not add to the elephant foot.
fn solid_density(object: &ObjectContext, number: u32) -> f64 {
    let slicing = &object.config.slicing;
    let layers = slicing.elefant_foot_compensation_layers.max(0) as u32;
    let first = slicing.elefant_foot_layers_density.fraction();
    if (1..=layers).contains(&number) {
        1.0 - (1.0 - first) * f64::from(layers - (number - 1)) / f64::from(layers)
    } else {
        1.0
    }
}

// Orca: PrintConfig.hpp::is_separable_infill_pattern
fn is_separable(pattern: InfillPattern) -> bool {
    use InfillPattern as P;
    !matches!(pattern, P::Concentric | P::SpiralInset | P::Lightning | P::AdaptiveCubic | P::SupportCubic)
}

/// Patterns with corners. Crossing lines have some only if they are made of strands.
// Orca: PrintConfig.hpp::is_smoothable_infill_pattern
fn can_smooth(pattern: InfillPattern, multiline: u32) -> bool {
    use InfillPattern as P;
    match pattern {
        P::HilbertCurve
        | P::OctagramSpiral
        | P::Lightning
        | P::Honeycomb
        | P::Honeycomb3d
        | P::Concentric
        | P::CrossHatch => true,
        P::Grid | P::Triangles | P::TriHexagon | P::Cubic => multiline > 1,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Point, Polygon, Rect};

    use super::*;

    #[test]
    fn areas_side_by_side_become_one() {
        let square = |x: i32| Polygon::from(Rect::new(Point::new(x, 0), Point::new(x + 1000, 1000)));
        // Rounding left a gap of one unit.
        let areas = square(0).union(&square(1001));
        assert_eq!(areas.len(), 2);
        for taken in [MultiPolygon::new(), square(5000).merged()] {
            assert_eq!(joined_without(&areas, &taken).len(), 1);
        }
    }
}
