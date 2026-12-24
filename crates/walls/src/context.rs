//! What the generators need to know about a layer, and what they return.

use rslicer_config::enums::{ArcFitting, BrimType, WallGenerator, WallSequence};
use rslicer_config::{ObjectConfig, RegionConfig};
use rslicer_geometry::{AreaOps, MultiPolygon, Point, Rect, ThickPolyline, UNITS_PER_MM};
use rslicer_print::{Flow, FlowRole, LayerId, ObjectContext, RegionId, SliceError};

/// Walls may come this much closer than their spacing before one is left out.
pub const OVERLAP_TOLERANCE: f64 = 0.4;

/// 10 nm of slack in offsets whose results are compared.
pub const ROUNDING: f64 = 1.0;

/// A layer of the regions that share walls. Lengths are in units, unless noted.
pub struct Context<'a> {
    pub object: &'a ObjectContext,
    pub config: &'a RegionConfig,
    pub region: RegionId,
    pub layer: LayerId,
    /// The layer counted from the bed.
    pub number: u32,
    pub height: f64,
    pub outer: Flow,
    pub inner: Flow,
    pub overhang: Flow,
    pub outer_width: f64,
    pub outer_spacing: f64,
    pub inner_width: f64,
    pub inner_spacing: f64,
    pub solid_spacing: f64,
    /// Diameter of the nozzle for outer walls.
    pub nozzle: f64,
    pub gap_fill: bool,
    pub spiral: bool,
    /// How much detail outlines keep.
    pub resolution: f64,
    /// What was printed below. `None` for the lowest layer.
    pub below: Option<&'a MultiPolygon>,
    /// What will cover this layer. `None` for the topmost.
    pub above: Option<&'a MultiPolygon>,
}

/// The walls of an island in printing order, and what they leave.
#[derive(Default)]
pub struct Walls {
    pub walls: Vec<Wall>,
    pub gaps: Vec<ThickPolyline>,
    /// To be filled, with the overlap of infill and walls.
    pub fill: MultiPolygon,
    pub without_overlap: MultiPolygon,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wall {
    /// The first point is repeated at the end if it is closed.
    pub points: Vec<Point>,
    /// The spacing at each point, for walls of variable width.
    pub widths: Option<Vec<f32>>,
    /// The number of walls between this one and the surface.
    pub inset: u32,
    pub closed: bool,
    /// It goes around a hole.
    pub hole: bool,
    /// A slightly narrower outer wall, for parts too thin for the normal one.
    pub narrow: bool,
    pub ccw: bool,
}

impl<'a> Context<'a> {
    pub fn new(
        object: &'a ObjectContext,
        region: RegionId,
        layer: LayerId,
        below: Option<&'a MultiPolygon>,
        above: Option<&'a MultiPolygon>,
        fuzzy: bool,
    ) -> Result<Self, SliceError> {
        let config = object.region(region);
        let span = &object.plan[layer];
        let outer = object.flow(region, FlowRole::OuterWall, layer)?;
        let inner = object.flow(region, FlowRole::InnerWall, layer)?;
        let thick = object.config.surfaces.thick_bridges;
        let filament = object.filament(region, FlowRole::OuterWall);
        let output = &object.print.output;
        let detail = if output.enable_arc_fitting == ArcFitting::Enabled && !fuzzy { 0.2 } else { 1.0 };
        Ok(Self {
            object,
            config,
            region,
            layer,
            number: object.plan.number_from_bed(layer),
            height: span.height,
            overhang: object.bridging_flow(region, FlowRole::InnerWall, layer, thick)?,
            outer_width: outer.width() * UNITS_PER_MM,
            outer_spacing: outer.spacing() * UNITS_PER_MM,
            inner_width: inner.width() * UNITS_PER_MM,
            inner_spacing: inner.spacing() * UNITS_PER_MM,
            outer,
            inner,
            solid_spacing: object.flow(region, FlowRole::SolidInfill, layer)?.spacing() * UNITS_PER_MM,
            nozzle: object.tools.nozzle(filament).diameter * UNITS_PER_MM,
            gap_fill: config.speed.gap_infill_speed.at(object.tools.tool(filament).index()) > 0.0,
            spiral: is_spiral(object, config, layer),
            resolution: output.resolution * detail * UNITS_PER_MM,
            below,
            above,
        })
    }

    /// The number of walls around an island.
    pub fn wall_count(&self) -> u32 {
        let (walls, shells) = (&self.config.walls, &self.config.shells);
        let mut count = u32::try_from(walls.wall_loops).unwrap_or(0);
        if walls.alternate_extra_wall
            && self.number % 2 == 1
            && !self.spiral
            && self.config.infill.sparse_infill_density.0 > 0.0
        {
            count += 1;
        }
        if self.layer == LayerId::FIRST && walls.only_one_wall_first_layer && shells.bottom_shell_layers > 0 {
            count = 1;
        }
        if self.above.is_none() && self.one_wall_on_top() { count.min(1) } else { count }
    }

    pub fn one_wall_on_top(&self) -> bool {
        self.config.walls.only_one_wall_top && self.config.shells.top_shell_layers > 0
    }

    /// Whether top surfaces are solid and reach under the walls, so that these need not go all around them.
    // Orca: PerimeterGenerator.cpp::top_fill_replaces_inner_walls
    pub fn top_replaces_walls(&self) -> bool {
        let shells = &self.config.shells;
        shells.top_shell_layers > 0
            && shells.top_surface_density.0 > 0.0
            && shells.top_surface_expansion > 0.0
    }

    /// Whether outer walls keep their distance to the next ones, instead of overlapping them.
    pub fn precise(&self) -> bool {
        let walls = &self.config.walls;
        walls.precise_outer_wall && walls.wall_sequence == WallSequence::InnerOuter
    }

    /// Whether a brim is attached to the outer walls, which are then printed first.
    // Orca: PerimeterGenerator.cpp::brim_puts_outer_walls_first
    pub fn outer_first_for_brim(&self) -> bool {
        let brim = &self.object.config.brim;
        let outside =
            matches!(brim.brim_type, BrimType::Outer | BrimType::OuterAndInner | BrimType::LeadingEdge);
        self.number == 0 && brim.brim_width > 0.0 && outside
    }

    /// Overlap of infill and walls: sparse infill or the lowest layer's, and that of top surfaces.
    pub fn overlaps(&self, base: f64) -> (f64, f64) {
        let shell = self.config.shells.top_bottom_infill_wall_overlap.of(base);
        let sparse = self.config.infill.infill_wall_overlap.of(base);
        (if self.above.is_none() || self.layer == LayerId::FIRST { shell } else { sparse }, shell)
    }
}

/// Whether the walls of a layer are one line that rises steadily.
// Orca: LayerRegion.cpp::LayerRegion::make_perimeters
pub fn is_spiral(object: &ObjectContext, config: &RegionConfig, layer: LayerId) -> bool {
    let shells = &config.shells;
    object.print.spiral.spiral_mode
        && i64::from(layer.0) >= i64::from(shells.bottom_shell_layers)
        && object.plan[layer].print_z >= shells.bottom_shell_thickness - 1e-4
}

/// The variable-width generator is chosen and usable.
pub fn is_variable(config: &ObjectConfig, spiral: bool) -> bool {
    config.beads.wall_generator == WallGenerator::Arachne && !spiral
}

/// The parts of an area near a place.
pub fn near(area: &MultiPolygon, place: Rect, margin: f64) -> MultiPolygon {
    let place = place.inflated(margin);
    area.iter().filter(|part| part.bounds().intersects(place)).collect()
}

/// What of a layer is wide enough to be printed.
// Orca: PerimeterGenerator.cpp::PerimeterGenerator::printable_slices
pub fn printable(object: &ObjectContext, islands: &MultiPolygon) -> MultiPolygon {
    let nozzle = object.tools.nozzles().iter().map(|n| n.diameter).fold(f64::INFINITY, f64::min);
    let mut min_width = nozzle / 3.0;
    if object.config.beads.wall_generator == WallGenerator::Arachne {
        let feature = object.config.beads.min_feature_size.of(nozzle);
        min_width = if object.print.spiral.spiral_mode { min_width.min(feature) } else { feature };
    }
    islands.opened(min_width / 2.0 * UNITS_PER_MM)
}
