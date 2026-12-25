//! Passes over finished surfaces with next to no filament, to smooth them.

use rslicer_config::enums::{InfillPattern, IroningType, SurfaceCenter, SurfaceFillOrder};
use rslicer_geometry::{AreaOps, ExPolygonRef, MultiPolygon, UNITS_PER_MM, mm_to_units_f64};
use rslicer_print::{
    ChainInfo, FilamentId, Flow, GroupInfo, IslandFinder, IslandId, LayerId, Order, PathStyle, RegionId,
    Role, SurfaceKind, Surfaces, Toolpaths,
};

use crate::infill::Filler;
use crate::patterns::{self, Filled, Request, Scratch};
use crate::smooth::Smoothing;

/// Closer lines would only take time, in mm.
const MIN_SPACING: f64 = 0.05;
/// From this density on, sparse infill counts as solid, in percent.
const SOLID: f64 = 95.0;

/// How a surface is ironed. Surfaces that are ironed alike are ironed as one, even across regions.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Recipe {
    filament: FilamentId,
    pattern: InfillPattern,
    /// Between lines, in mm.
    spacing: f64,
    /// Height that the filament would have if the lines did not overlap, in mm.
    height: f64,
    speed: f64,
    /// In radians.
    angle: f64,
    fixed_angle: bool,
    /// Distance to the edge, in mm.
    inset: f64,
}

impl Filler<'_> {
    /// Adds the ironing of a layer to `out`.
    // Orca: Fill.cpp::Layer::make_ironing
    pub fn iron(
        &self,
        layer: LayerId,
        exposed: &Surfaces,
        surfaces: &Surfaces,
        scratch: &mut Scratch,
        out: &mut Toolpaths,
    ) {
        let mut jobs: Vec<(Recipe, RegionId, MultiPolygon)> = Vec::new();
        for region in self.object.region_ids() {
            let Some(recipe) = self.ironing(layer, region) else { continue };
            let area = self.to_iron(region, exposed, surfaces);
            match jobs.iter_mut().find(|(r, ..)| *r == recipe) {
                Some((.., all)) => area.iter().for_each(|a| all.push(a)),
                None => jobs.push((recipe, region, area)),
            }
        }
        let islands = self.islands[layer].finder();
        for (recipe, region, area) in jobs {
            if area.is_empty() {
                continue;
            }
            let room = self.islands[layer].areas().offset(-mm_to_units_f64(recipe.inset));
            for piece in area.snug().intersection(&room).iter() {
                self.iron_piece(layer, &islands, region, &recipe, piece, scratch, out);
            }
        }
    }

    /// How a region is ironed, if it is.
    // Orca: Fill.cpp::Layer::choose_ironing_extruder
    fn ironing(&self, layer: LayerId, region: RegionId) -> Option<Recipe> {
        let config = self.object.region(region);
        let (ironing, shells) = (&config.ironing, &config.shells);
        let spiral = self.object.print.spiral.spiral_mode;
        let has_top = shells.top_shell_layers > 0 || spiral && shells.bottom_shell_layers > 1;
        let wanted = match ironing.ironing_type {
            IroningType::None => false,
            IroningType::AllTop => has_top,
            IroningType::Topmost => has_top && layer.index() + 1 == self.object.plan.len(),
            IroningType::AllSolid => true,
        };
        if !wanted {
            return None;
        }
        let filament = self.object.tools.filament(shells.top_surface_filament_id);
        let own = filament.index();
        let flow = ironing.filament_ironing_flow.at(own).unwrap_or(ironing.ironing_flow);
        let spacing = ironing.filament_ironing_spacing.at(own).unwrap_or(ironing.ironing_spacing);
        let inset = ironing.filament_ironing_inset.at(own).unwrap_or(ironing.ironing_inset);
        let has_direction = shells.top_layer_direction >= 0.0;
        let angles = &self.regions[region.index()].solid_angles;
        let base = if ironing.ironing_angle_fixed {
            0.0
        } else if has_direction {
            shells.top_layer_direction.to_radians()
        } else {
            angles.at(layer.index())
        };
        Some(Recipe {
            filament,
            pattern: ironing.ironing_pattern,
            spacing: spacing.max(MIN_SPACING),
            height: self.object.config.slicing.layer_height * flow.fraction(),
            speed: ironing.filament_ironing_speed.at(own).unwrap_or(ironing.ironing_speed),
            angle: base + ironing.ironing_angle.to_radians() + self.rotation_of(region),
            fixed_angle: ironing.ironing_angle_fixed || has_direction || angles.is_fixed(),
            inset: if inset == 0.0 { 0.5 * self.object.tools.nozzle(filament).diameter } else { inset },
        })
    }

    /// The surfaces of a region to iron, walls included. Bridges are left alone, they would tear.
    fn to_iron(&self, region: RegionId, exposed: &Surfaces, surfaces: &Surfaces) -> MultiPolygon {
        use SurfaceKind::{Bottom, Internal, InternalBridge, InternalSolid, Top, Void};
        let config = self.object.region(region);
        let shells = &config.shells;
        let everything = config.ironing.ironing_type == IroningType::AllSolid;
        let is_solid = config.infill.sparse_infill_density.0 > SOLID;
        let completely = everything
            && !surfaces.region(region).any(|(surface, _)| match surface.kind {
                Internal => !is_solid,
                InternalBridge | Void => true,
                _ => false,
            });
        if completely {
            return exposed.region(region).map(|(_, area)| area).collect();
        }
        let has_top = shells.top_shell_layers > 0 || self.object.print.spiral.spiral_mode;
        let outer = exposed.region(region).filter(|(surface, _)| match surface.kind {
            Top => has_top,
            Bottom => everything && shells.bottom_shell_layers > 0,
            _ => false,
        });
        let inner = surfaces.region(region).filter(|(s, _)| everything && s.kind == InternalSolid);
        outer.chain(inner).map(|(_, area)| area).collect()
    }

    fn iron_piece(
        &self,
        layer: LayerId,
        islands: &IslandFinder<'_>,
        region: RegionId,
        recipe: &Recipe,
        area: ExPolygonRef<'_>,
        scratch: &mut Scratch,
        out: &mut Toolpaths,
    ) {
        let nozzle = self.object.tools.nozzle(recipe.filament).diameter;
        // As wide as the nozzle, and only as high as the filament that is left once lines overlap.
        let height = recipe.height * recipe.spacing / nozzle;
        let style = PathStyle {
            role: Role::Ironing,
            width: Flow::width_for_spacing(nozzle, height) as f32,
            height: height as f32,
            flow: (nozzle * height) as f32,
            bridging: false,
            dry: false,
        };
        let config = self.object.region(region);
        let span = &self.object.plan[layer];
        let spacing = recipe.spacing * UNITS_PER_MM;
        let resolution = self.object.print.output.resolution * UNITS_PER_MM;
        let request = Request {
            area,
            pattern: match recipe.pattern {
                InfillPattern::Rectilinear => InfillPattern::Monotonic,
                other => other,
            },
            density: 1.0,
            spacing,
            keep_spacing: true,
            vary_width: false,
            multiline: 1,
            anchor: 1000.0 * UNITS_PER_MM,
            anchor_max: 1000.0 * UNITS_PER_MM,
            angle: recipe.angle,
            fixed_angle: recipe.fixed_angle,
            keep_direction: self.keeps_direction(region),
            bridge_angle: None,
            bounds: self.object.bounds,
            layer: self.object.plan.number_from_bed(layer),
            thickness: 1,
            z: span.print_z,
            layer_height: span.height,
            model_z: span.print_z - self.object.slicing.object_bottom(),
            octree: None,
            branches: None,
            depth: None,
            smoothing: Smoothing::new(0.0, resolution),
            order: SurfaceFillOrder::Default,
            surface_center: Some(SurfaceCenter::EachSurface),
            spiral_last: false,
            resolution,
            nozzle: self.nozzle,
            gap: 0.0,
            config: &config.infill,
        };
        let mut filled = Filled::default();
        patterns::fill(&request, scratch, &mut filled);
        let Some(first) = filled.lines.iter().next().map(|l| l[0]) else { return };
        let island = islands.nearest(first).unwrap_or(IslandId(0));
        let mut writer = out.group(GroupInfo::new(region, island, Order::Fixed));
        for line in filled.lines.iter() {
            writer.chain(ChainInfo::default()).path(&style, line);
        }
    }
}
