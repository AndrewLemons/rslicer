use std::sync::Arc;

use rslicer_config::{FloatOrPercent, ObjectConfig, PrintConfig, RegionConfig};
use rslicer_geometry::Rect;

use crate::{
    FilamentId, Flow, FlowError, FlowRole, LayerId, LayerPlan, ObjectId, RegionId, Role, Roles,
    SlicingParams, ToolId,
};

/// The thinnest layer that any nozzle may have as its limit, in mm.
pub(crate) const MIN_LAYER_HEIGHT: f64 = 0.01;
/// The limit of a nozzle that has none set, in mm.
const DEFAULT_MIN_LAYER_HEIGHT: f64 = 0.07;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Nozzle {
    pub diameter: f64,
    /// Limits for variable layer height, in mm.
    pub min_layer_height: f64,
    pub max_layer_height: f64,
}

/// The nozzles of the printer, and which filament goes to which.
#[derive(Clone, Debug, PartialEq)]
pub struct Tools {
    nozzles: Vec<Nozzle>,
    /// For each filament.
    tools: Vec<ToolId>,
}

impl Tools {
    /// `mapped` says that the printer feeds many filaments to few nozzles as `filament_map` has it (Bambu Lab printers).
    /// Otherwise each filament has the nozzle with its own number.
    // Orca: Slicing.cpp::min_layer_height_from_nozzle, max_layer_height_from_nozzle and
    // Print.cpp::Print::get_extruder_id
    pub fn new(config: &PrintConfig, mapped: bool) -> Self {
        let extruders = &config.extruders;
        let count = extruders.nozzle_diameter.as_slice().len().max(1);
        let nozzles = (0..count)
            .map(|i| {
                let diameter = extruders.nozzle_diameter.at(i);
                let min_layer_height = match extruders.min_layer_height.at(i) {
                    0.0 => DEFAULT_MIN_LAYER_HEIGHT,
                    min => min.max(MIN_LAYER_HEIGHT),
                };
                let max_layer_height = match extruders.max_layer_height.at(i) {
                    0.0 => 0.75 * diameter,
                    max => max,
                };
                Nozzle {
                    diameter,
                    min_layer_height,
                    max_layer_height: max_layer_height.max(min_layer_height),
                }
            })
            .collect();
        let filaments = config.filament.filament_diameter.as_slice().len().max(1);
        let tools = (0..filaments)
            .map(|filament| {
                let tool = if mapped && count > 1 {
                    usize::try_from(config.sequence.filament_map.at(filament) - 1).unwrap_or(0)
                } else {
                    filament
                };
                ToolId::from_index(if tool < count { tool } else { 0 })
            })
            .collect();
        Self { nozzles, tools }
    }

    pub fn nozzles(&self) -> &[Nozzle] {
        &self.nozzles
    }

    pub fn filament_count(&self) -> usize {
        self.tools.len()
    }

    /// The nozzle that prints a filament. Filaments that are not loaded get that of the first one.
    pub fn tool(&self, filament: FilamentId) -> ToolId {
        self.tools.get(filament.index()).copied().unwrap_or(self.tools[0])
    }

    pub fn nozzle(&self, filament: FilamentId) -> &Nozzle {
        &self.nozzles[self.tool(filament).index()]
    }

    /// Reads a filament setting. "Whichever is loaded" and filaments that do not exist become the first one.
    pub fn filament(&self, setting: i32) -> FilamentId {
        FilamentId::from_config(setting).filter(|f| f.index() < self.tools.len()).unwrap_or_default()
    }
}

/// A region of an object: its settings.
#[derive(Clone, Debug)]
pub struct RegionContext {
    pub config: Arc<RegionConfig>,
}

/// Everything about an object that steps read and none of them changes.
///
/// Results are not in here: a step gets those it needs as arguments. See the crate documentation.
#[derive(Clone, Debug)]
pub struct ObjectContext {
    pub id: ObjectId,
    pub print: Arc<PrintConfig>,
    pub config: Arc<ObjectConfig>,
    /// By [`RegionId`]. The configs name only filaments that exist.
    pub regions: Vec<RegionContext>,
    pub tools: Arc<Tools>,
    pub slicing: SlicingParams,
    pub plan: Arc<LayerPlan>,
    /// Bounds of all layers.
    pub bounds: Rect,
}

impl ObjectContext {
    pub fn region(&self, id: RegionId) -> &RegionConfig {
        &self.regions[id.index()].config
    }

    pub fn region_ids(&self) -> impl ExactSizeIterator<Item = RegionId> + use<> {
        (0..self.regions.len()).map(RegionId::from_index)
    }

    /// Whether an object layer lies on the bed. With a raft, none does.
    pub fn is_on_bed(&self, layer: LayerId) -> bool {
        layer == LayerId::FIRST && self.slicing.raft.is_none()
    }

    /// The flow for lines of a region on a layer.
    pub fn flow(&self, region: RegionId, role: FlowRole, layer: LayerId) -> Result<Flow, FlowError> {
        self.flow_with_height(region, role, layer, self.plan[layer].height)
    }

    /// The flow for lines of another height than the layer's, as in combined infill.
    // Orca: PrintRegion.cpp::PrintRegion::flow
    pub fn flow_with_height(
        &self,
        region: RegionId,
        role: FlowRole,
        layer: LayerId,
        height: f64,
    ) -> Result<Flow, FlowError> {
        let nozzle = self.tools.nozzle(self.filament(region, role)).diameter;
        let config = self.region(region);
        let first = self.print.first_layer.initial_layer_line_width;
        let setting = match role {
            _ if self.is_on_bed(layer) && first.number() > 0.0 => first,
            FlowRole::OuterWall => config.walls.outer_wall_line_width,
            FlowRole::InnerWall => config.walls.inner_wall_line_width,
            FlowRole::SparseInfill => config.infill.sparse_infill_line_width,
            FlowRole::SolidInfill => config.shells.internal_solid_infill_line_width,
            FlowRole::TopSurface => config.shells.top_surface_line_width,
            FlowRole::Support | FlowRole::SupportInterface | FlowRole::SupportTransition => {
                self.config.support.support_line_width
            }
        };
        Flow::new(role.resolve_width(setting, self.config.slicing.line_width, nozzle), height, nozzle)
    }

    /// The flow for lines over a void. `thick` bridges are round threads as wide as the nozzle, others are normal
    /// lines with a flow ratio.
    // Orca: LayerRegion.cpp::LayerRegion::bridging_flow
    pub fn bridging_flow(
        &self,
        region: RegionId,
        role: FlowRole,
        layer: LayerId,
        thick: bool,
    ) -> Result<Flow, FlowError> {
        let shells = &self.region(region).shells;
        let nozzle = self.tools.nozzle(self.filament(region, role)).diameter;
        let width = Some(shells.bridge_line_width.over(nozzle)).filter(|&w| w > 0.0);
        let ratio = if shells.bridge_flow > 0.0 { shells.bridge_flow } else { 1.0 };
        if thick {
            return Flow::bridging(width.unwrap_or(nozzle) * ratio.sqrt(), nozzle);
        }
        let flow = self.flow(region, role, layer)?;
        width.map_or(Ok(flow), |w| Flow::new(w, flow.height(), nozzle))?.with_flow_ratio(ratio)
    }

    /// The flow for support lines `height` mm high.
    // Orca: Flow.cpp::support_material_flow, support_material_interface_flow, support_transition_flow
    pub fn support_flow(&self, role: FlowRole, height: f64) -> Result<Flow, FlowError> {
        let nozzle = self.support_nozzle(role);
        if role == FlowRole::SupportTransition {
            return Flow::bridging(nozzle, nozzle);
        }
        let line_width = self.config.slicing.line_width;
        Flow::new(
            role.resolve_width(self.config.support.support_line_width, line_width, nozzle),
            height,
            nozzle,
        )
    }

    /// The flow for support and raft on the bed.
    // Orca: Flow.cpp::support_material_1st_layer_flow
    pub fn support_first_layer_flow(&self) -> Result<Flow, FlowError> {
        let nozzle = self.support_nozzle(FlowRole::Support);
        let positive = |w: FloatOrPercent| w.number() > 0.0;
        let setting = Some(self.print.first_layer.initial_layer_line_width)
            .filter(|&w| positive(w))
            .unwrap_or(self.config.support.support_line_width);
        let width = FlowRole::Support.resolve_width(setting, self.config.slicing.line_width, nozzle);
        Flow::new(width, self.slicing.first_layer_height, nozzle)
    }

    fn support_nozzle(&self, role: FlowRole) -> f64 {
        let support = &self.config.support;
        let filament = match role {
            FlowRole::SupportInterface => support.support_interface_filament,
            _ => support.support_filament,
        };
        self.tools.nozzle(self.tools.filament(filament)).diameter
    }

    /// The filament for lines of a region.
    pub fn filament(&self, region: RegionId, role: FlowRole) -> FilamentId {
        let config = self.region(region);
        self.tools.filament(match role {
            FlowRole::OuterWall => config.walls.outer_wall_filament_id,
            FlowRole::InnerWall => config.walls.inner_wall_filament_id,
            FlowRole::SparseInfill => config.infill.sparse_infill_filament_id,
            FlowRole::SolidInfill => config.shells.internal_solid_filament_id,
            FlowRole::TopSurface => config.shells.top_surface_filament_id,
            FlowRole::Support | FlowRole::SupportTransition => self.config.support.support_filament,
            FlowRole::SupportInterface => self.config.support.support_interface_filament,
        })
    }

    /// The filament for a group of toolpaths, which is always printed with a single one. `None` for support that takes
    /// whichever is loaded.
    ///
    /// `inner_walls` says whether all lines are [inner walls](crate::ChainRef::is_inner_wall). The roles cannot tell:
    /// where a wall hangs over, it has the same role at any depth.
    // Orca: ToolOrdering.cpp::LayerTools::extruder
    pub fn group_filament(&self, region: RegionId, roles: Roles, inner_walls: bool) -> Option<FilamentId> {
        let config = self.region(region);
        let (walls, shells) = (&config.walls, &config.shells);
        let has = |role| roles.contains(role);
        let setting = if roles.intersects(Roles::SUPPORT) {
            let support = &self.config.support;
            let interface = !has(Role::Support) && !has(Role::SupportTransition);
            let own = if interface { support.support_interface_filament } else { support.support_filament };
            return FilamentId::from_config(own);
        } else if roles.intersects(Roles::INFILL) {
            // Gap fill goes along with the lines next to it.
            let mut filled = roles.iter().filter(|&r| r != Role::GapFill);
            match (filled.next(), filled.next()) {
                (Some(Role::SparseInfill), None) => config.infill.sparse_infill_filament_id,
                (Some(Role::TopSurface | Role::Ironing), None) => shells.top_surface_filament_id,
                (Some(Role::BottomSurface), None) => shells.bottom_surface_filament_id,
                _ => shells.internal_solid_filament_id,
            }
        } else if inner_walls || (!roles.intersects(Roles::WALLS) && walls.wall_loops > 1) {
            walls.inner_wall_filament_id
        } else {
            walls.outer_wall_filament_id
        };
        Some(self.tools.filament(setting))
    }
}

/// Adds the filaments that a region prints with to `out`. Slicing parameters depend on them.
// Orca: PrintRegion.cpp::PrintRegion::collect_object_printing_extruders
pub fn region_filaments(config: &RegionConfig, tools: &Tools, has_brim: bool, out: &mut Vec<FilamentId>) {
    let (walls, infill, shells) = (&config.walls, &config.infill, &config.shells);
    let sparse = infill.sparse_infill_density.0 > 0.0;
    let (top, bottom) = (shells.top_shell_layers > 0, shells.bottom_shell_layers > 0);
    for (used, filament) in [
        (walls.wall_loops > 0 || has_brim, walls.outer_wall_filament_id),
        (walls.wall_loops > 1, walls.inner_wall_filament_id),
        (sparse, infill.sparse_infill_filament_id),
        (sparse || top || bottom, shells.internal_solid_filament_id),
        (top, shells.top_surface_filament_id),
        (bottom, shells.bottom_surface_filament_id),
    ] {
        let filament = tools.filament(filament);
        if used && !out.contains(&filament) {
            out.push(filament);
        }
    }
}

#[cfg(test)]
mod tests {
    use rslicer_config::{List, Percent};
    use rslicer_geometry::Point;

    use super::*;

    use crate::{
        ChainInfo, GroupInfo, HeightProfile, IslandId, Order, PathStyle, PlanOptions, Role, Toolpaths,
    };

    /// Two nozzles of 0.4 and 0.6 mm, four filaments, layers of 0.2 mm on a first one of 0.3 mm.
    fn context(
        edit: impl FnOnce(&mut PrintConfig, &mut ObjectConfig, &mut RegionConfig),
        mapped: bool,
    ) -> ObjectContext {
        let (mut print, mut config, mut region) =
            (PrintConfig::default(), ObjectConfig::default(), RegionConfig::default());
        print.extruders.nozzle_diameter = List::from(vec![0.4, 0.6]);
        print.filament.filament_diameter = List::from(vec![1.75; 4]);
        print.sequence.filament_map = List::from(vec![2, 2, 1, 1]);
        print.first_layer.initial_layer_print_height = 0.3;
        print.first_layer.initial_layer_line_width = FloatOrPercent::Value(0.0);
        config.slicing.layer_height = 0.2;
        config.slicing.line_width = FloatOrPercent::Value(0.0);
        region.walls.outer_wall_filament_id = 1;
        region.walls.inner_wall_filament_id = 2;
        region.infill.sparse_infill_filament_id = 3;
        region.shells.internal_solid_filament_id = 4;
        region.shells.top_surface_filament_id = 9;
        edit(&mut print, &mut config, &mut region);
        let tools = Tools::new(&print, mapped);
        let slicing = SlicingParams::new(&print, &config, &tools, &[], 2.0, 1.0).unwrap();
        let profile = HeightProfile::from_ranges(&slicing, &[]);
        ObjectContext {
            id: ObjectId(0),
            print: Arc::new(print),
            config: Arc::new(config),
            regions: vec![RegionContext { config: Arc::new(region) }],
            tools: Arc::new(tools),
            slicing,
            plan: Arc::new(LayerPlan::new(&slicing, &profile, PlanOptions::default()).unwrap()),
            bounds: Rect::EMPTY,
        }
    }

    const REGION: RegionId = RegionId(0);

    #[track_caller]
    fn assert_close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn filaments_find_their_nozzles() {
        let tools = |mapped| {
            (0..5).map(|f| context(|_, _, _| (), mapped).tools.tool(FilamentId(f)).0).collect::<Vec<_>>()
        };
        assert_eq!(
            tools(false),
            [0, 1, 0, 0, 0],
            "filaments without a nozzle or that do not exist take the first"
        );
        assert_eq!(tools(true), [1, 1, 0, 0, 1]);
        let c = context(|_, _, _| (), false);
        assert_eq!(
            (c.tools.filament(0), c.tools.filament(3), c.tools.filament(9)),
            (FilamentId(0), FilamentId(2), FilamentId(0))
        );
        assert_eq!(FilamentId::from_config(0), None);
        assert_eq!(FilamentId::from_config(i32::MIN), None);
    }

    #[test]
    fn nozzles_limit_layer_heights() {
        let c = context(
            |p, _, _| {
                p.extruders.min_layer_height = List::from(vec![0.0, 0.001]);
                p.extruders.max_layer_height = List::from(vec![0.0, 0.5]);
            },
            false,
        );
        let limits: Vec<_> =
            c.tools.nozzles().iter().map(|n| (n.min_layer_height, n.max_layer_height)).collect();
        assert_eq!(limits, [(0.07, 0.75 * 0.4), (0.01, 0.5)]);
    }

    #[test]
    fn widths_come_from_the_settings() {
        let c = context(
            |p, o, r| {
                p.first_layer.initial_layer_line_width = FloatOrPercent::Value(0.55);
                o.slicing.line_width = FloatOrPercent::Percent(100.0);
                r.walls.outer_wall_line_width = FloatOrPercent::Value(0.42);
                r.walls.inner_wall_line_width = FloatOrPercent::Value(0.0);
            },
            false,
        );
        let flow = |role, layer| c.flow(REGION, role, LayerId(layer)).unwrap();
        let first = flow(FlowRole::OuterWall, 0);
        assert_close(first.width(), 0.55);
        assert_close(first.height(), 0.3);
        assert_close(flow(FlowRole::OuterWall, 1).width(), 0.42);
        assert_close(flow(FlowRole::OuterWall, 1).height(), 0.2);
        assert_close(flow(FlowRole::InnerWall, 1).width(), 0.6);
        // On a raft, no object layer is the first layer.
        let c = context(
            |p, o, r| {
                p.first_layer.initial_layer_line_width = FloatOrPercent::Value(0.55);
                o.support.raft_layers = 2;
                r.walls.outer_wall_line_width = FloatOrPercent::Value(0.42);
            },
            false,
        );
        assert_close(c.flow(REGION, FlowRole::OuterWall, LayerId(0)).unwrap().width(), 0.42);
        assert_close(c.support_first_layer_flow().unwrap().width(), 0.55);
    }

    #[test]
    fn bridges_are_thick_or_thin() {
        let c = context(
            |_, _, r| {
                r.shells.bridge_flow = 0.81;
                r.shells.bridge_line_width = FloatOrPercent::Value(0.0);
                r.walls.outer_wall_line_width = FloatOrPercent::Value(0.45);
            },
            false,
        );
        let flow = |thick| c.bridging_flow(REGION, FlowRole::OuterWall, LayerId(1), thick).unwrap();
        assert!(flow(true).is_bridging() && !flow(false).is_bridging());
        assert_close(flow(true).width(), 0.36);
        assert_close(flow(false).area(), 0.81 * Flow::new(0.45, 0.2, 0.4).unwrap().area());
    }

    #[test]
    fn support_widths() {
        let c = context(|_, o, _| o.support.support_line_width = FloatOrPercent::Value(0.0), false);
        assert_close(c.support_flow(FlowRole::Support, 0.2).unwrap().width(), 0.4);
        assert!(c.support_flow(FlowRole::SupportTransition, 0.2).unwrap().is_bridging());
    }

    #[test]
    fn groups_have_one_filament() {
        let c = context(|_, o, _| o.support.support_interface_filament = 2, false);
        let filament = |roles: &[Role]| c.group_filament(REGION, Roles::of(roles), false).map(|f| f.0);
        let walls = |roles: &[(Role, u8)]| {
            let mut toolpaths = Toolpaths::new();
            let mut group = toolpaths.group(GroupInfo::new(REGION, IslandId(0), Order::Fixed));
            for &(role, inset) in roles {
                let style = PathStyle::new(role, &Flow::new(0.4, 0.2, 0.4).unwrap());
                group
                    .chain(ChainInfo::default().with_inset(inset))
                    .path(&style, &[Point::new(0, 0), Point::new(1000, 0)]);
            }
            drop(group);
            let group = toolpaths.group_at(0);
            c.group_filament(REGION, group.roles(), group.is_inner_wall()).map(|f| f.0)
        };
        assert_eq!(walls(&[(Role::InnerWall, 1)]), Some(1));
        assert_eq!(walls(&[(Role::InnerWall, 1), (Role::OverhangWall, 1)]), Some(1));
        assert_eq!(walls(&[(Role::OverhangWall, 2)]), Some(1));
        assert_eq!(walls(&[(Role::OverhangWall, 0)]), Some(0));
        assert_eq!(walls(&[(Role::OuterWall, 0), (Role::OverhangWall, 0)]), Some(0));
        assert_eq!(walls(&[(Role::OverhangWall, 0), (Role::InnerWall, 1)]), Some(0));
        assert_eq!(filament(&[Role::SparseInfill]), Some(2));
        assert_eq!(filament(&[Role::SparseInfill, Role::SolidInfill]), Some(3));
        assert_eq!(filament(&[Role::TopSurface, Role::GapFill]), Some(0), "filament 9 does not exist");
        assert_eq!(filament(&[Role::Bridge]), Some(3));
        assert_eq!(filament(&[Role::Support]), None);
        assert_eq!(filament(&[Role::SupportInterface]), Some(1));
    }

    #[test]
    fn regions_list_their_filaments() {
        let used = |edit: fn(&mut RegionConfig)| {
            let c = context(|_, _, r| edit(r), false);
            let mut out = Vec::new();
            region_filaments(c.region(REGION), &c.tools, false, &mut out);
            out.iter().map(|f| f.0).collect::<Vec<_>>()
        };
        assert_eq!(used(|r| r.walls.wall_loops = 2), [0, 1, 2, 3]);
        let hollow = |r: &mut RegionConfig| {
            r.walls.wall_loops = 1;
            r.infill.sparse_infill_density = Percent(0.0);
            (r.shells.top_shell_layers, r.shells.bottom_shell_layers) = (0, 0);
        };
        assert_eq!(used(hollow), [0]);
    }
}
