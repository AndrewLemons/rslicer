use std::sync::Arc;

use rslicer_config::{FloatOrPercent, ObjectConfig, PrintConfig, RegionConfig};
use rslicer_geometry::Rect;

use crate::{
    FilamentId, Flow, FlowError, FlowRole, LayerId, LayerPlan, ObjectId, RegionId, Role, Roles,
    SlicingParams, ToolId,
};

/// Smallest and default layer heights in mm.
const MIN_LAYER_HEIGHT: f64 = 0.01;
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
    // Orca: ToolOrdering.cpp::LayerTools::extruder
    pub fn group_filament(&self, region: RegionId, roles: Roles) -> Option<FilamentId> {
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
        } else if roles.within(Roles::of(&[Role::InnerWall]))
            || (!roles.intersects(Roles::WALLS) && walls.wall_loops > 1)
        {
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
