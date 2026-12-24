use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use rslicer_config::ObjectConfig;
use rslicer_config::enums::{
    InfillPattern, SupportInterfacePattern, SupportPattern, SupportStyle, SupportType,
};
use rslicer_geometry::mm_to_units_f64;
use rslicer_print::{Flow, FlowError, FlowRole, ObjectContext, region_filaments};

/// How an interface next to the object is built.
#[derive(Clone, Copy, Debug)]
pub struct Face {
    /// Number of dense layers, the contact layer included.
    pub layers: usize,
    /// How many of these are printed with the base's filament.
    pub base_layers: usize,
    pub density: f64,
    /// No gap to the object.
    pub touching: bool,
}

impl Face {
    /// Dense layers besides the contact layer, and how many of these are of the interface's filament.
    pub fn below_contact(&self) -> (usize, usize) {
        let layers = self.layers.saturating_sub(1);
        (layers, layers - self.base_layers.min(layers))
    }
}

/// Settings of support, worked out from the configs. Lengths are in mm and angles in radians.
// Orca: SupportParameters.hpp
#[derive(Clone, Debug)]
pub struct Params {
    pub style: SupportStyle,
    /// Overhangs are found, not just those that are enforced.
    pub auto: bool,
    pub top: Face,
    pub bottom: Face,

    pub first_flow: Flow,
    pub base_flow: Flow,
    pub interface_flow: Flow,
    pub bottom_flow: Flow,
    pub raft_flow: Flow,
    /// Width of the lines.
    pub line_width: f64,

    pub min_layer_height: f64,
    pub gap_xy: f64,
    pub first_gap_xy: f64,

    pub base_density: f64,
    pub raft_density: f64,
    pub base_pattern: InfillPattern,
    pub contact_pattern: InfillPattern,
    pub interface_pattern: SupportInterfacePattern,
    /// Base areas get a wall.
    pub walled: bool,
    pub base_angle: f64,
    pub interface_angle: f64,
    pub raft_first_angle: f64,
    pub raft_base_angle: f64,
    pub raft_interface_angle: f64,
    /// Base and interface use the same filament, so they can be printed as one.
    pub same_filament: bool,
    /// Branches with a larger area get two walls, in square units.
    pub double_wall_area: f64,

    pub ironing: Option<Ironing>,
}

#[derive(Clone, Copy, Debug)]
pub struct Ironing {
    pub flow: Flow,
    pub pattern: InfillPattern,
    pub spacing: f64,
}

/// Lines closer than this do not iron any better.
// Orca: libslic3r.h::IRONING_SPACING_MIN
const MIN_IRONING_SPACING: f64 = 0.05;

pub fn is_tree(kind: SupportType) -> bool {
    matches!(kind, SupportType::TreeAuto | SupportType::TreeManual)
}

/// The style that applies: one that does not fit the type of support means the default one.
fn style(config: &ObjectConfig) -> SupportStyle {
    use SupportStyle::{Default, Grid, Organic, Snug};
    let style = config.support.support_style;
    match (is_tree(config.support.support_type), style) {
        (true, Default | Grid | Snug) => Organic,
        (false, Grid | Snug) | (true, _) => style,
        (false, _) => Grid,
    }
}

impl Params {
    pub fn new(object: &ObjectContext) -> Result<Self, FlowError> {
        let (print, config, slicing) = (&object.print, &object.config, &object.slicing);
        let support = &config.support;
        let style = style(config);

        let top_layers = support.support_interface_top_layers.max(0);
        let bottom_layers = match support.support_interface_bottom_layers {
            same if same < 0 => top_layers,
            layers => layers,
        };
        let (base_filament, interface_filament) =
            (support.support_filament, support.support_interface_filament);
        let soluble = |f: i32| f > 0 && print.filament.filament_soluble.at((f - 1) as usize);
        let soluble_interface = soluble(interface_filament) && !soluble(base_filament);
        let other_filament = interface_filament != 0 && interface_filament != base_filament;
        // Filaments that do not stick to each other need more than one layer of dense lines to hold on.
        let base_layers = |layers: i32, touching: bool| match layers {
            n if touching && soluble_interface => (n / 2).min(2),
            n if other_filament && n > 1 => 1,
            _ => 0,
        } as usize;

        let layer_height = slicing.layer_height;
        let base_flow = object.support_flow(FlowRole::Support, layer_height)?;
        let raft_flow = object.support_flow(FlowRole::SupportInterface, layer_height)?;
        let interface_flow = if top_layers == 0 && bottom_layers == 0 { base_flow } else { raft_flow };
        let bridge_flow = object.regions.iter().map(|r| r.config.shells.bridge_flow).sum::<f64>()
            / object.regions.len().max(1) as f64;
        let bridge_flow = if bridge_flow > 0.0 { bridge_flow } else { 1.0 };
        let bottom_touches = slicing.support_bottom.touching;
        let bottom_flow = if bottom_touches || !config.surfaces.thick_bridges {
            interface_flow.with_flow_ratio(bridge_flow)?
        } else {
            Flow::bridging(bridge_flow * interface_flow.nozzle(), interface_flow.nozzle())?
        };

        // Ironing needs a closed surface.
        let gap = if support.support_ironing { 0.0 } else { support.support_interface_spacing };
        let density = |flow: &Flow, gap: f64| (flow.spacing() / (gap + flow.spacing())).min(1.0);
        let base_density = density(&base_flow, support.support_base_pattern_spacing);
        let interface_density = density(&interface_flow, gap);
        let top = Face {
            layers: top_layers as usize,
            base_layers: base_layers(top_layers, slicing.support_top.touching),
            density: if top_layers == 0 { base_density } else { interface_density },
            touching: slicing.support_top.touching,
        };
        let bottom = Face {
            layers: bottom_layers.max(0) as usize,
            base_layers: base_layers(bottom_layers, bottom_touches),
            density: density(&interface_flow, support.support_bottom_interface_spacing),
            touching: bottom_touches,
        };

        let walled = support.tree_support_wall_count > 0;
        let base_pattern = match support.support_base_pattern {
            SupportPattern::Honeycomb => InfillPattern::Honeycomb,
            _ => InfillPattern::Rectilinear,
        };
        let contact_touches = if top.layers > 0 { top.touching } else { bottom.touching };
        let contact_pattern = match support.support_interface_pattern {
            SupportInterfacePattern::Grid => InfillPattern::Grid,
            SupportInterfacePattern::SpiralInset => InfillPattern::SpiralInset,
            SupportInterfacePattern::Concentric => InfillPattern::Concentric,
            SupportInterfacePattern::Auto if contact_touches => InfillPattern::Concentric,
            _ => InfillPattern::Rectilinear,
        };

        let base_angle = support.support_angle.to_radians();
        let interface_angle = base_angle + FRAC_PI_2;
        let (raft_first_angle, raft_base_angle, raft_interface_angle) = match slicing.raft {
            // Each layer crosses the one below, and the object's first layer crosses the contact layer.
            Some(raft) if raft.base_layers > 1 => {
                let turn = if raft.interface_layers % 2 == 0 { FRAC_PI_2 } else { 0.0 };
                (interface_angle, base_angle, interface_angle + turn)
            }
            Some(raft) if raft.base_layers == 1 || raft.interface_layers > 1 => {
                (base_angle, 0.0, interface_angle + FRAC_PI_2)
            }
            Some(_) => (FRAC_PI_2, 0.0, FRAC_PI_2),
            None => (0.0, 0.0, 0.0),
        };

        let min_layer_height = print
            .extruders
            .min_layer_height
            .as_slice()
            .iter()
            .copied()
            .chain(object.plan.layers().iter().map(|l| l.height))
            .fold(f64::INFINITY, |min, h| min.min(h.max(0.01)));

        let ironing = support.support_ironing.then(|| -> Result<_, FlowError> {
            let height = interface_flow.height() * support.support_ironing_flow.0 / 100.0;
            Ok(Ironing {
                flow: interface_flow.with_height(height)?,
                pattern: support.support_ironing_pattern,
                spacing: support.support_ironing_spacing.max(MIN_IRONING_SPACING),
            })
        });

        Ok(Self {
            style,
            auto: matches!(support.support_type, SupportType::NormalAuto | SupportType::TreeAuto),
            top,
            bottom,
            first_flow: object.support_first_layer_flow()?,
            base_flow,
            interface_flow,
            bottom_flow,
            raft_flow,
            line_width: base_flow.width(),
            min_layer_height,
            gap_xy: support.support_object_xy_distance,
            first_gap_xy: support.support_object_first_layer_gap,
            base_density,
            raft_density: density(&raft_flow, gap),
            base_pattern,
            contact_pattern,
            interface_pattern: support.support_interface_pattern,
            walled,
            base_angle,
            interface_angle,
            raft_first_angle,
            raft_base_angle,
            raft_interface_angle,
            same_filament: base_filament == interface_filament || {
                // "Whichever is loaded" is the other one if the object prints with nothing else.
                let mut used = Vec::new();
                for region in &object.regions {
                    region_filaments(&region.config, &object.tools, false, &mut used);
                }
                base_filament.min(interface_filament) == 0
                    && used.len() == 1
                    && used[0] == object.tools.filament(base_filament.max(interface_filament))
            },
            double_wall_area: match support.tree_support_wall_count {
                0 => PI * mm_to_units_f64(2.5).powi(2),
                1 => f64::INFINITY,
                _ => 0.1,
            },
            ironing: ironing.transpose()?,
        })
    }

    pub fn has_interfaces(&self) -> bool {
        self.top.layers + self.bottom.layers > 0
    }

    /// Direction of interface lines, given how many interface layers are below.
    pub fn interface_angle_at(&self, layer: usize) -> f64 {
        match self.interface_pattern {
            SupportInterfacePattern::Rectilinear if self.style == SupportStyle::Snug => {
                self.interface_angle - FRAC_PI_4
            }
            SupportInterfacePattern::RectilinearInterlaced if layer.is_multiple_of(2) => {
                self.interface_angle - FRAC_PI_4
            }
            SupportInterfacePattern::RectilinearInterlaced => self.interface_angle + FRAC_PI_4,
            SupportInterfacePattern::Grid => self.base_angle,
            _ => self.interface_angle,
        }
    }

    pub fn raft_interface_angle_at(&self, layer: usize) -> f64 {
        self.raft_interface_angle + if layer.is_multiple_of(2) { FRAC_PI_4 } else { -FRAC_PI_4 }
    }
}
