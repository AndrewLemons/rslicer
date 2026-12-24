use rslicer_config::enums::{InfillPattern, OverhangThreshold};
use rslicer_config::{FloatOrPercent, ObjectConfig, PrintConfig, RegionConfig};
use rslicer_print::{PathStyle, Role};

use crate::overhang::Slowdown;

/// What the speed of a line depends on besides its role.
#[derive(Clone, Copy)]
pub(crate) struct Settings<'a> {
    pub print: &'a PrintConfig,
    pub object: &'a ObjectConfig,
    pub region: &'a RegionConfig,
    pub filament: usize,
    /// The nozzle, by which speeds and accelerations are listed.
    pub tool: usize,
    /// mm
    pub nozzle_diameter: f64,
    /// Lies on the bed.
    pub first_layer: bool,
    /// The first layer of an object that stands on a raft.
    pub over_raft: bool,
    /// Layers below, not counting the raft.
    pub layer: u32,
}

/// How a line is printed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pace {
    /// mm/s
    pub speed: f64,
    /// Factor on the flow of a path, which gives mm³ of filament per mm.
    pub flow_ratio: f64,
    /// mm/s², or 0 to leave it.
    pub acceleration: f64,
    /// mm/s, or 0 to leave it.
    pub jerk: f64,
}

/// Overlap with the layer below, up to which the overhang fan runs. `None` if it does not depend on overlap.
// Orca: GCode.cpp::overhang_fan_overlap_threshold
fn fan_overlap(threshold: OverhangThreshold) -> Option<f32> {
    match threshold {
        OverhangThreshold::P0 => None,
        OverhangThreshold::P10 => Some(0.9),
        OverhangThreshold::P25 => Some(0.75),
        OverhangThreshold::P50 => Some(0.5),
        OverhangThreshold::P75 => Some(0.25),
        OverhangThreshold::P95 => Some(0.05),
    }
}

/// Fits the flow that a filament can melt, by layer height and line width in mm.
// Orca: GCode.cpp::GCode::calc_max_volumetric_speed
fn fitted_flow(height: f64, width: f64, coefficients: &str) -> f64 {
    let mut c = [0.0; 6];
    let mut count = 0;
    for value in coefficients.split_whitespace().filter_map(|t| t.parse::<f64>().ok()) {
        if count < 6 {
            c[count] = value;
        }
        count += 1;
    }
    if count != 6 || c == [0.0; 6] {
        return f64::MAX;
    }
    c[0] * height * height
        + c[1] * width * width
        + c[2] * height * width
        + c[3] * height
        + c[4] * width
        + c[5]
}

const fn is_outer(role: Role) -> bool {
    matches!(role, Role::OuterWall | Role::OverhangWall)
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn first_positive(options: impl IntoIterator<Item = (bool, f64)>, otherwise: f64) -> f64 {
    options.into_iter().find(|&(applies, v)| applies && v > 0.0).map_or(otherwise, |(_, v)| v)
}

impl Settings<'_> {
    /// `speed` replaces the one for the role, as for small loops.
    // Orca: GCode.cpp::GCode::_extrude_piece
    pub fn pace(&self, style: &PathStyle, scarf: bool, speed: Option<f64>) -> Pace {
        let flow_ratio = self.flow_ratio(style.role, scarf);
        let flow = f64::from(style.flow) * flow_ratio;
        Pace {
            speed: self.speed(style, scarf, speed, flow),
            flow_ratio,
            acceleration: self.acceleration(style.role),
            jerk: self.jerk(style.role),
        }
    }

    fn flow_ratio(&self, role: Role, scarf: bool) -> f64 {
        let f = &self.region.flow;
        let mut ratio = f.print_flow_ratio * self.print.filament.filament_flow_ratio.at(self.filament);
        ratio *= match role {
            Role::TopSurface => f.top_solid_infill_flow_ratio.at(self.tool),
            Role::BottomSurface => f.bottom_solid_infill_flow_ratio,
            Role::InternalBridge => self.region.shells.internal_bridge_flow,
            Role::Brim => self.object.brim.brim_flow_ratio,
            _ if scarf => self.region.seam.scarf_joint_flow_ratio,
            _ => 1.0,
        };
        if self.object.surfaces.set_other_flow_ratios {
            ratio *= match role {
                Role::OuterWall => f.outer_wall_flow_ratio,
                Role::InnerWall => f.inner_wall_flow_ratio,
                Role::OverhangWall => f.overhang_flow_ratio,
                Role::SparseInfill => f.sparse_infill_flow_ratio,
                Role::SolidInfill => f.internal_solid_infill_flow_ratio,
                Role::GapFill => f.gap_fill_flow_ratio,
                Role::Support => self.object.support.support_flow_ratio,
                Role::SupportInterface => self.object.support.support_interface_flow_ratio,
                _ => 1.0,
            };
            if self.first_layer && !matches!(role, Role::Brim | Role::Skirt) {
                ratio *= f.first_layer_flow_ratio;
            }
        }
        ratio
    }

    fn max_flow(&self) -> f64 {
        self.print.filament.filament_max_volumetric_speed.at(self.filament)
    }

    /// `flow` in mm³ per mm.
    fn capped(&self, speed: f64, flow: f64) -> f64 {
        let max = self.max_flow();
        if max > 0.0 && flow > 0.0 { speed.min(max / flow) } else { speed }
    }

    /// Speed of the settings, before limits.
    fn wanted_speed(&self, role: Role, scarf: bool) -> f64 {
        let (n, r) = (self.tool, self.region);
        let wall = |speed: f64| match scarf {
            true => speed.min(r.seam.scarf_joint_speed.over(speed)),
            false => speed,
        };
        let bridge = r.speed.bridge_speed.at(n);
        match role {
            Role::InnerWall => wall(r.speed.inner_wall_speed.at(n)),
            Role::OuterWall => wall(r.speed.outer_wall_speed.at(n)),
            Role::InternalBridge => r.speed.internal_bridge_speed.at(n).over(bridge),
            Role::OverhangWall | Role::SupportTransition | Role::Bridge => bridge,
            Role::SparseInfill => r.speed.sparse_infill_speed.at(n),
            Role::SolidInfill => r.speed.internal_solid_infill_speed.at(n),
            Role::TopSurface => r.speed.top_surface_speed.at(n),
            Role::Ironing => {
                let own = r.ironing.filament_ironing_speed.at(self.filament);
                own.unwrap_or(r.ironing.ironing_speed)
            }
            Role::BottomSurface => self.print.first_layer.initial_layer_infill_speed.at(n),
            Role::GapFill => r.speed.gap_infill_speed.at(n),
            Role::SupportInterface => self.object.support.support_interface_speed.at(n),
            Role::Support | Role::Skirt | Role::Brim | Role::PrimeTower | Role::Custom => {
                self.object.support.support_speed.at(n)
            }
        }
    }

    fn speed(&self, style: &PathStyle, scarf: bool, speed: Option<f64>, flow: f64) -> f64 {
        let role = style.role;
        let mut speed = speed.unwrap_or_else(|| self.wanted_speed(role, scarf));
        if speed == 0.0 && flow > 0.0 {
            // As fast as the filament melts.
            let filament = &self.print.filament;
            let mut max = self.max_flow();
            if filament.filament_adaptive_volumetric_speed.at(self.filament) {
                let coefficients = filament.volumetric_speed_coefficients.get(self.filament);
                let fitted =
                    |c: &std::sync::Arc<str>| fitted_flow(f64::from(style.height), f64::from(style.width), c);
                max = max.min(coefficients.map_or(f64::MAX, fitted));
            }
            speed = max / flow;
        }
        let first = &self.print.first_layer;
        let on_bed = |walls: bool| match walls {
            true => first.initial_layer_speed.at(self.tool),
            false => first.initial_layer_infill_speed.at(self.tool),
        };
        if self.first_layer || self.over_raft {
            if role != Role::BottomSurface {
                speed = on_bed(role.is_wall() || role == Role::Brim);
            }
        } else if self.layer > 0 && i64::from(self.layer) < i64::from(first.slow_down_layers) {
            let slowest = on_bed(role.is_wall());
            if slowest < speed {
                let t = f64::from(self.layer) / f64::from(first.slow_down_layers);
                speed = speed.min(lerp(slowest, speed, t));
            }
        }
        if role == Role::Skirt && self.print.skirt.skirt_speed > 0.0 {
            speed = self.print.skirt.skirt_speed;
        }
        let limits = &self.print.limits;
        let wanted = speed;
        speed = self.capped(speed, flow);
        if is_outer(role) && role == Role::OuterWall && limits.resonance_avoidance {
            // Stay out of a range of speeds at which the machine rings. Faster walls are not touched.
            let (min, max) = (limits.min_resonance_avoidance_speed, limits.max_resonance_avoidance_speed);
            if wanted <= max && speed < max {
                speed = if speed < (min + max) / 2.0 { speed.min(min) } else { max };
            }
        }
        speed
    }

    pub fn acceleration(&self, role: Role) -> f64 {
        let (m, n) = (&self.object.motion, self.tool);
        let default = m.default_acceleration.at(n);
        if default <= 0.0 {
            return 0.0;
        }
        let over = |v: FloatOrPercent, base: f64| v.over(base);
        let outer = m.outer_wall_acceleration.at(n);
        first_positive(
            [
                (self.first_layer, m.initial_layer_acceleration.at(n)),
                (role.is_bridge(), over(m.bridge_acceleration.at(n), outer)),
                (role == Role::SparseInfill, over(m.sparse_infill_acceleration.at(n), default)),
                (role == Role::SolidInfill, over(m.internal_solid_infill_acceleration.at(n), default)),
                (is_outer(role), outer),
                (role == Role::InnerWall, m.inner_wall_acceleration.at(n)),
                (role == Role::TopSurface, m.top_surface_acceleration.at(n)),
            ],
            default,
        )
    }

    pub fn jerk(&self, role: Role) -> f64 {
        let (m, n) = (&self.object.motion, self.tool);
        let default = m.default_jerk.at(n);
        if default <= 0.0 {
            return 0.0;
        }
        first_positive(
            [
                (self.first_layer, m.initial_layer_jerk.at(n)),
                (is_outer(role), m.outer_wall_jerk.at(n)),
                (role == Role::InnerWall, m.inner_wall_jerk.at(n)),
                (role == Role::TopSurface, m.top_surface_jerk.at(n)),
                (role.is_infill(), m.infill_jerk.at(n)),
            ],
            default,
        )
    }

    /// Acceleration and jerk of a travel. Short ones to a wall go as gently as the wall itself, as they leave the
    /// machine ringing where it shows.
    // Orca: GCode.cpp::GCode::travel_to
    pub fn travel_dynamics(&self, to: Role, short: bool) -> (f64, f64) {
        let (m, n, first) = (&self.object.motion, self.tool, &self.print.first_layer);
        let (acceleration, jerk) = (m.travel_acceleration.at(n), m.travel_jerk.at(n));
        let (has_acceleration, has_jerk) = (m.default_acceleration.at(n) > 0.0, m.default_jerk.at(n) > 0.0);
        let outer = m.outer_wall_acceleration.at(n);
        let (acceleration, jerk) = if self.first_layer {
            (
                first.initial_layer_travel_acceleration.at(n).over(acceleration),
                first.initial_layer_travel_jerk.at(n).over(jerk),
            )
        } else if short && is_outer(to) {
            let acceleration = match to {
                Role::OverhangWall => m.bridge_acceleration.at(n).over(outer),
                _ => outer,
            };
            (acceleration, m.outer_wall_jerk.at(n))
        } else {
            (acceleration, jerk)
        };
        (if has_acceleration { acceleration } else { 0.0 }, if has_jerk { jerk } else { 0.0 })
    }

    /// How parts of a line that hang over are slowed down, or `None` if they are printed like the rest.
    pub fn slowdown(&self, style: &PathStyle, scarf: bool, pace: &Pace) -> Option<Slowdown> {
        let (role, n, s) = (style.role, self.tool, &self.region.speed);
        let slows = s.enable_overhang_speed.at(n);
        let cools = self.print.cooling.enable_overhang_bridge_fan.at(self.filament);
        let affected = role.is_bridge() || role.is_wall();
        let on_bed = self.first_layer || self.over_raft;
        if !(slows || cools) || !affected || on_bed || style.dry {
            return None;
        }
        let flow = f64::from(style.flow) * pace.flow_ratio;
        let mut wall = if is_outer(role) { s.outer_wall_speed.at(n) } else { s.inner_wall_speed.at(n) };
        if wall == 0.0 {
            wall = self.max_flow() / flow;
        }
        wall = self.capped(wall, flow);
        if scarf {
            wall = wall.min(self.region.seam.scarf_joint_speed.over(wall));
        }
        let level = |speed: FloatOrPercent| match speed.over(wall) {
            v if v < 0.5 => wall,
            v => v,
        };
        let curled = s.slowdown_for_curled_perimeters.at(n);
        let steepest = level(s.overhang_4_4_speed.at(n));
        let bridge = s.bridge_speed.at(n);
        let unsupported = if curled && role != Role::Bridge { steepest } else { bridge };
        let speeds = [
            wall,
            level(s.overhang_1_4_speed.at(n)),
            level(s.overhang_2_4_speed.at(n)),
            level(s.overhang_3_4_speed.at(n)),
            steepest,
            unsupported,
        ];
        let by_overlap = cools && !matches!(role, Role::Bridge | Role::OverhangWall);
        let threshold = self.print.cooling.overhang_fan_threshold.at(self.filament);
        let fan = if by_overlap { fan_overlap(threshold) } else { None };
        Some(Slowdown::new(style, pace.speed, slows.then_some(speeds), fan, curled))
    }

    /// Whether the overhang fan cools a whole path, however much of it overlaps with the layer below.
    pub fn always_cooled(&self, role: Role) -> bool {
        let cooling = &self.print.cooling;
        cooling.enable_overhang_bridge_fan.at(self.filament)
            && role == Role::OuterWall
            && cooling.overhang_fan_threshold.at(self.filament) == OverhangThreshold::P0
    }

    /// Whether short lines of a role get less flow.
    // Orca: GCode.cpp::GCode::_needSAFC
    pub fn eases_short(&self, role: Role) -> bool {
        use InfillPattern as P;
        let s = &self.region.shells;
        let straight =
            |p| matches!(p, P::Rectilinear | P::AlignedRectilinear | P::Monotonic | P::MonotonicLine);
        self.region.flow.small_area_infill_flow_compensation
            && (self.first_layer && straight(s.bottom_surface_pattern)
                || role == Role::SolidInfill && straight(s.internal_solid_infill_pattern)
                || role == Role::TopSurface && straight(s.top_surface_pattern))
    }
}
