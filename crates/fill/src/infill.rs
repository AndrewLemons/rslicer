//! Fills the areas of a layer with lines.

use rslicer_config::FloatOrPercent;
use rslicer_config::enums::{GapFillTarget, InfillPattern, SurfaceCenter, SurfaceFillOrder};
use rslicer_geometry::{
    AreaOps, Cap, ExPolygonRef, MultiPolygon, Path, Point, Polyline, ThickPolyline, UNITS_PER_MM,
    mm_to_units_f64,
};
use rslicer_print::{
    ChainInfo, Flow, FlowError, FlowRole, GroupInfo, GroupWriter, IslandId, IslandLayer, LayerId, Layered,
    ObjectContext, Order, PathStyle, RegionId, Role, SliceError, Stroke, Surfaces, Toolpaths, WallAreas,
    coverage,
};

use crate::gaps::{self, Item};
use crate::groups::{Group, Recipe, RegionPlan, group};
use crate::guides::{Guides, follows_surface};
use crate::join::join_close_ends;
use crate::patterns::{self, Filled, Request, Scratch};
use crate::smooth::Smoothing;

/// Fills layers of an object.
pub(crate) struct Filler<'a> {
    pub(crate) object: &'a ObjectContext,
    pub(crate) islands: &'a Layered<IslandLayer>,
    guides: &'a Guides,
    pub(crate) regions: Vec<RegionPlan>,
    /// Of the model around the z axis, in radians.
    rotation: f64,
    /// Diameter of the smallest nozzle in units.
    pub(crate) nozzle: f64,
}

impl<'a> Filler<'a> {
    pub fn new(
        object: &'a ObjectContext,
        islands: &'a Layered<IslandLayer>,
        guides: &'a Guides,
        rotation: f64,
    ) -> Result<Self, FlowError> {
        let nozzles = object.tools.nozzles().iter();
        Ok(Self {
            object,
            islands,
            guides,
            regions: object.region_ids().map(|r| RegionPlan::new(object, r)).collect::<Result<_, _>>()?,
            rotation,
            nozzle: nozzles.map(|n| n.diameter).fold(f64::INFINITY, f64::min) * UNITS_PER_MM,
        })
    }

    fn groups(
        &self,
        layer: LayerId,
        surfaces: &Surfaces,
        areas: &WallAreas,
    ) -> Result<Vec<Group<'a>>, FlowError> {
        group(self.object, &self.regions, self.rotation, layer, surfaces, areas)
    }

    fn request<'r>(&'r self, layer: LayerId, group: &'r Group<'a>, area: ExPolygonRef<'r>) -> Request<'r> {
        let Group { region, recipe, .. } = group;
        let config = self.object.region(*region);
        let span = &self.object.plan[layer];
        let resolution = self.object.print.output.resolution * UNITS_PER_MM;
        let body = self.body(layer, group, area);
        Request {
            area,
            pattern: recipe.pattern,
            density: recipe.density,
            spacing: recipe.spacing,
            keep_spacing: recipe.keep_spacing,
            vary_width: !recipe.keep_spacing,
            multiline: recipe.multiline,
            anchor: recipe.anchor,
            anchor_max: recipe.anchor_max,
            angle: recipe.angle,
            fixed_angle: recipe.fixed_angle,
            keep_direction: self.keeps_direction(*region),
            bridge_angle: recipe.bridge_angle,
            bounds: body.and_then(|b| self.guides.body_bounds(b)).unwrap_or(self.object.bounds),
            layer: self.object.plan.number_from_bed(layer),
            thickness: recipe.thickness,
            z: span.print_z,
            layer_height: span.height,
            model_z: span.print_z - self.object.slicing.object_bottom(),
            branches: self.guides.branches(layer),
            depth: self.guides.depth(recipe.adaptive),
            octree: self.guides.octree(*region, body).filter(|_| follows_surface(recipe.pattern)),
            smoothing: Smoothing::new(recipe.smoothing, resolution),
            order: recipe.order,
            surface_center: match recipe.role {
                Role::SparseInfill => None,
                Role::TopSurface | Role::BottomSurface => Some(config.shells.center_of_surface_pattern),
                _ => Some(SurfaceCenter::EachSurface),
            },
            spiral_last: self.spiral_last(recipe),
            resolution,
            nozzle: self.nozzle,
            gap: config.seam.seam_gap.over(recipe.flow.nozzle()) * UNITS_PER_MM,
            config: recipe.sparse.unwrap_or(&config.infill),
        }
    }

    /// The body that the pattern is laid out for, if not the whole object.
    // Orca: Fill.cpp::infill_body
    fn body(&self, layer: LayerId, group: &Group<'a>, area: ExPolygonRef<'_>) -> Option<usize> {
        use InfillPattern::{ArchimedeanChords, OctagramSpiral};
        let shells = &self.object.region(group.region).shells;
        let Recipe { role, pattern, .. } = group.recipe;
        let alone = group.recipe.separated
            || follows_surface(pattern)
            || matches!(role, Role::TopSurface | Role::BottomSurface)
                && shells.center_of_surface_pattern == SurfaceCenter::EachModel
                && matches!(pattern, ArchimedeanChords | OctagramSpiral);
        alone.then(|| self.guides.body(layer, &self.islands[layer], &area)).flatten()
    }

    /// Whether this is the top of a flow calibration.
    fn spiral_last(&self, recipe: &Recipe<'_>) -> bool {
        recipe.role == Role::TopSurface && self.object.config.surfaces.calib_flowrate_topinfill_special_order
    }

    /// The direction of sparse lines, in radians.
    pub fn sparse_direction(&self, region: RegionId, layer: LayerId) -> f64 {
        self.regions[region.index()].sparse_angle(layer) + self.rotation_of(region)
    }

    pub(crate) fn keeps_direction(&self, region: RegionId) -> bool {
        let contouring = &self.object.region(region).contouring;
        contouring.zaa_enabled && contouring.zaa_dont_alternate_fill_direction
    }

    pub(crate) fn rotation_of(&self, region: RegionId) -> f64 {
        if self.object.region(region).infill.align_infill_direction_to_model { self.rotation } else { 0.0 }
    }

    /// The lines of sparse infill that bridges on the next layer can rest on.
    // Orca: Fill.cpp::Layer::generate_sparse_infill_polylines_for_anchoring
    pub fn sparse_lines(
        &self,
        layer: LayerId,
        surfaces: &Surfaces,
        areas: &WallAreas,
        scratch: &mut Scratch,
    ) -> Result<Vec<Polyline>, SliceError> {
        let mut out = Vec::new();
        let mut filled = Filled::default();
        for group in self.groups(layer, surfaces, areas)?.iter().filter(|g| g.recipe.is_sparse()) {
            for area in group.area.iter() {
                filled.clear();
                self.fill(layer, group, area, scratch, &mut filled);
                out.extend(filled.lines.to_polylines());
                out.extend(filled.thick.iter().map(|l| Polyline::new(l.points.clone())));
            }
        }
        Ok(out)
    }

    fn fill(
        &self,
        layer: LayerId,
        group: &Group<'a>,
        area: ExPolygonRef<'_>,
        scratch: &mut Scratch,
        filled: &mut Filled,
    ) -> f64 {
        let request = self.request(layer, group, area);
        patterns::fill(&request, scratch, filled)
    }

    // Orca: Fill.cpp::Layer::make_fills
    pub fn layer(
        &self,
        layer: LayerId,
        surfaces: &Surfaces,
        areas: &WallAreas,
        scratch: &mut Scratch,
        out: &mut Toolpaths,
    ) -> Result<(), SliceError> {
        let mut filled = Filled::default();
        let islands = &self.islands[layer];
        for group in &self.groups(layer, surfaces, areas)? {
            let recipe = &group.recipe;
            for area in group.area.iter() {
                filled.clear();
                if recipe.narrow {
                    let within = group.without_overlap.intersection(&area.snug());
                    for piece in within.iter() {
                        patterns::fill_narrow(&self.request(layer, group, piece), scratch, &mut filled);
                    }
                    let flow = recipe.flow.with_spacing(recipe.spacing / UNITS_PER_MM)?;
                    self.write(islands, group, &flow, area, &filled, out);
                } else if recipe.is_sparse() && recipe.pattern == InfillPattern::LockedZag {
                    self.locked_zag(layer, islands, group, area, scratch, out)?;
                } else {
                    let spacing = self.fill(layer, group, area, scratch, &mut filled);
                    // Sparse lines are as wide as they should be on this layer, however far apart.
                    let as_set = recipe.is_sparse()
                        && !matches!(recipe.pattern, InfillPattern::Concentric | InfillPattern::SpiralInset);
                    let flow = if as_set {
                        recipe.flow
                    } else {
                        recipe.flow.with_spacing(spacing / UNITS_PER_MM)?
                    };
                    self.write(islands, group, &flow, area, &filled, out);
                }
            }
        }
        Ok(())
    }

    /// Fills the skin and the core of an area, each with a line width and density of its own.
    fn locked_zag(
        &self,
        layer: LayerId,
        islands: &IslandLayer,
        group: &Group<'a>,
        area: ExPolygonRef<'_>,
        scratch: &mut Scratch,
        out: &mut Toolpaths,
    ) -> Result<(), SliceError> {
        let request = self.request(layer, group, area);
        let infill = request.config;
        let [skin, core] = patterns::skin_and_core(&request);
        let parts = [
            (core, infill.skeleton_infill_density, infill.skeleton_infill_line_width),
            (skin, infill.skin_infill_density, infill.skin_infill_line_width),
        ];
        for (i, (part, density, width)) in parts.into_iter().enumerate() {
            if density.0 <= 0.0 {
                continue;
            }
            let flow = &group.recipe.flow;
            let width =
                FlowRole::SparseInfill.resolve_width(width, FloatOrPercent::Value(0.0), flow.nozzle());
            let flow = Flow::new(width, flow.height(), flow.nozzle())?;
            for piece in part.iter() {
                let mut request = Request { area: piece, density: density.fraction(), ..request };
                if i == 0 {
                    request.pattern = InfillPattern::ZigZag;
                    request.angle += std::f64::consts::FRAC_PI_2;
                }
                let mut filled = Filled::default();
                patterns::fill(&request, scratch, &mut filled);
                self.write(islands, group, &flow, piece, &filled, out);
            }
        }
        Ok(())
    }

    /// Writes the lines of an area, and fills the gaps between them.
    // Orca: FillBase.cpp::Fill::fill_surface_extrusion
    fn write(
        &self,
        islands: &IslandLayer,
        group: &Group<'a>,
        flow: &Flow,
        area: ExPolygonRef<'_>,
        filled: &Filled,
        out: &mut Toolpaths,
    ) {
        if filled.is_empty() {
            return;
        }
        let (region, recipe) = (group.region, &group.recipe);
        let fixed = self.spiral_last(recipe)
            || recipe.narrow
            || recipe.order != SurfaceFillOrder::Default
            || matches!(
                recipe.pattern,
                InfillPattern::Monotonic
                    | InfillPattern::MonotonicLine
                    | InfillPattern::Concentric
                    | InfillPattern::SpiralInset
            );
        let mut joined;
        let mut lines = &filled.lines;
        if recipe.is_sparse() && !fixed && recipe.pattern != InfillPattern::LockedZag {
            joined = lines.clone();
            join_close_ends(&mut joined, 2.0 * recipe.spacing, recipe.pattern != InfillPattern::Grid);
            lines = &joined;
        }

        let style = PathStyle::new(recipe.role, flow);
        let gaps = if self.fills_gaps(group) { self.gaps(group, flow, area, filled) } else { Vec::new() };
        let gap_style = PathStyle::new(Role::GapFill, &recipe.flow);

        let first = lines.iter().next().map(|l| l[l.len() / 2]).or(filled.thick.first().map(|l| l.points[0]));
        let island = first.and_then(|p| nearest_island(islands, p)).unwrap_or(IslandId(0));
        let order = if fixed { Order::Fixed } else { Order::Any };
        let mut writer = out.group(GroupInfo::new(region, island, order));
        let info = ChainInfo { one_way: recipe.pattern == InfillPattern::Grid, ..ChainInfo::default() };
        if fixed && !gaps.is_empty() {
            let paths: Vec<&Path> = lines.iter().chain(filled.thick.iter().map(|l| l.path())).collect();
            for item in gaps::schedule(&paths, &gaps, recipe.spacing) {
                match item {
                    Item::Line(i) if i >= lines.len() => {
                        write_thick(&mut writer, &style, flow, &filled.thick[i - lines.len()]);
                    }
                    Item::Line(i) => {
                        writer.chain(info).path(&style, lines.get(i));
                    }
                    Item::Gap { index, turned } => {
                        let mut gap = gaps[index].clone();
                        if turned {
                            gap.reverse();
                        }
                        write_thick(&mut writer, &gap_style, &recipe.flow, &gap);
                    }
                }
            }
            return;
        }
        for line in lines.iter() {
            writer.chain(info).path(&style, line);
        }
        filled.thick.iter().for_each(|line| write_thick(&mut writer, &style, flow, line));
        gaps.iter().for_each(|gap| write_thick(&mut writer, &gap_style, &recipe.flow, gap));
    }

    fn fills_gaps(&self, group: &Group<'_>) -> bool {
        let wanted = match self.object.config.surfaces.gap_fill_target {
            GapFillTarget::Everywhere => true,
            GapFillTarget::TopBottom => group.recipe.role != Role::SolidInfill,
            GapFillTarget::Nowhere => false,
        };
        wanted && group.recipe.density >= 1.0 && !group.recipe.role.is_bridge() && !group.recipe.narrow
    }

    fn gaps(
        &self,
        group: &Group<'_>,
        flow: &Flow,
        area: ExPolygonRef<'_>,
        filled: &Filled,
    ) -> Vec<ThickPolyline> {
        let within = group.without_overlap.intersection(&area.snug());
        // A tenth of a micrometer more, so that lines side by side leave nothing between them.
        let mut covered = rslicer_geometry::stroke(
            filled.lines.iter(),
            0.5 * flow.spacing() * UNITS_PER_MM + 1.0,
            gaps::COVER,
            Cap::Butt,
        );
        if !filled.thick.is_empty() {
            let strokes = filled.thick.iter().flat_map(|line| {
                let widths = line.widths.windows(2).map(|w| 0.25 * (w[0] + w[1]) + 1.0);
                line.points.windows(2).zip(widths).map(|(points, radius)| Stroke { points, radius })
            });
            let thick: MultiPolygon = coverage(strokes);
            covered = if covered.is_empty() { thick } else { covered.union(&thick) };
        }
        let min_length = self.object.region(group.region).walls.filter_out_gap_fill;
        gaps::find(&within, &covered, &group.recipe.flow, mm_to_units_f64(min_length))
    }
}

pub(crate) fn write_thick(
    writer: &mut GroupWriter<'_>,
    style: &PathStyle,
    flow: &Flow,
    line: &ThickPolyline,
) {
    let width = |spacing: f64| Flow::width_for_spacing(spacing / UNITS_PER_MM, flow.height()) as f32;
    let info = ChainInfo { closed: line.is_loop(), ..ChainInfo::default() };
    if let Some(&first) = line.widths.first()
        && line.widths.iter().all(|&w| w == first)
        && let Ok(flow) = flow.with_width(width(first).into())
    {
        writer.chain(info).path(&PathStyle::new(style.role, &flow), &line.points);
        return;
    }
    let widths: Vec<f32> = line.widths.iter().map(|&w| width(w)).collect();
    writer.chain(info).variable(style, &line.points, &widths);
}

/// The island that a line belongs to. Lines can stick out a bit.
pub(crate) fn nearest_island(islands: &IslandLayer, p: Point) -> Option<IslandId> {
    islands.at(p).or_else(|| {
        let distance = |i: &usize| {
            let area = islands.areas().get(*i).and_then(|a| a.closest_point(p));
            area.map_or(f64::INFINITY, |q| q.distance(p))
        };
        let nearest = (0..islands.areas().len()).min_by(|a, b| distance(a).total_cmp(&distance(b)));
        nearest.map(IslandId::from_index)
    })
}
