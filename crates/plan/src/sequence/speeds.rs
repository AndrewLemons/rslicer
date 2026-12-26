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
        let mut ratio = self.region.flow_ratio.overall * self.print.flow.ratio.at(self.filament);
        ratio *= match role {
            Role::TopSurface => self.region.flow_ratio.top_surface.at(self.tool),
            Role::BottomSurface => self.region.flow_ratio.bottom_surface,
            Role::InternalBridge => self.region.flow_ratio.internal_bridge,
            Role::Brim => self.object.flow_ratio.brim,
            _ if scarf => self.region.seam.scarf.flow_ratio,
            _ => 1.0,
        };
        if self.object.flow_ratio.per_feature {
            ratio *= match role {
                Role::OuterWall => self.region.flow_ratio.outer_wall,
                Role::InnerWall => self.region.flow_ratio.inner_wall,
                Role::OverhangWall => self.region.flow_ratio.overhang,
                Role::SparseInfill => self.region.flow_ratio.sparse_infill,
                Role::SolidInfill => self.region.flow_ratio.internal_solid_infill,
                Role::GapFill => self.region.flow_ratio.gap_fill,
                Role::Support => self.object.flow_ratio.support,
                Role::SupportInterface => self.object.flow_ratio.support_interface,
                _ => 1.0,
            };
            if self.first_layer && !matches!(role, Role::Brim | Role::Skirt) {
                ratio *= self.region.flow_ratio.first_layer;
            }
        }
        ratio
    }

    fn max_flow(&self) -> f64 {
        self.print.flow.max_volumetric_speed.at(self.filament)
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
            true => speed.min(r.seam.scarf.speed.over(speed)),
            false => speed,
        };
        let bridge = r.speed.bridge.at(n);
        match role {
            Role::InnerWall => wall(r.speed.inner_wall.at(n)),
            Role::OuterWall => wall(r.speed.outer_wall.at(n)),
            Role::InternalBridge => r.speed.internal_bridge.at(n).over(bridge),
            Role::OverhangWall | Role::SupportTransition | Role::Bridge => bridge,
            Role::SparseInfill => r.speed.sparse_infill.at(n),
            Role::SolidInfill => r.speed.internal_solid_infill.at(n),
            Role::TopSurface => r.speed.top_surface.at(n),
            Role::Ironing => {
                let own = r.filament.ironing.speed.at(self.filament);
                own.unwrap_or(r.ironing.speed)
            }
            Role::BottomSurface => self.print.speed.first_layer_infill.at(n),
            Role::GapFill => r.speed.gap_fill.at(n),
            Role::SupportInterface => self.object.speed.support_interface.at(n),
            Role::Support | Role::Skirt | Role::Brim | Role::PrimeTower | Role::Custom => {
                self.object.speed.support.at(n)
            }
        }
    }

    fn speed(&self, style: &PathStyle, scarf: bool, speed: Option<f64>, flow: f64) -> f64 {
        let role = style.role;
        let mut speed = speed.unwrap_or_else(|| self.wanted_speed(role, scarf));
        if speed == 0.0 && flow > 0.0 {
            // As fast as the filament melts.
            let mut max = self.max_flow();
            if self.print.flow.adaptive_volumetric_speed.at(self.filament) {
                let coefficients = self.print.flow.volumetric_speed_coefficients.get(self.filament);
                let fitted =
                    |c: &std::sync::Arc<str>| fitted_flow(f64::from(style.height), f64::from(style.width), c);
                max = max.min(coefficients.map_or(f64::MAX, fitted));
            }
            speed = max / flow;
        }
        let on_bed = |walls: bool| match walls {
            true => self.print.speed.first_layer.at(self.tool),
            false => self.print.speed.first_layer_infill.at(self.tool),
        };
        if self.first_layer || self.over_raft {
            if role != Role::BottomSurface {
                speed = on_bed(role.is_wall() || role == Role::Brim);
            }
        } else if self.layer > 0 && i64::from(self.layer) < i64::from(self.print.speed.slow_layers) {
            let slowest = on_bed(role.is_wall());
            if slowest < speed {
                let t = f64::from(self.layer) / f64::from(self.print.speed.slow_layers);
                speed = speed.min(lerp(slowest, speed, t));
            }
        }
        if role == Role::Skirt && self.print.speed.skirt > 0.0 {
            speed = self.print.speed.skirt;
        }
        let resonance_avoidance = &self.print.resonance_avoidance;
        let wanted = speed;
        speed = self.capped(speed, flow);
        if is_outer(role) && role == Role::OuterWall && resonance_avoidance.enabled {
            // Stay out of a range of speeds at which the machine rings. Faster walls are not touched.
            let (min, max) = (resonance_avoidance.min_speed, resonance_avoidance.max_speed);
            if wanted <= max && speed < max {
                speed = if speed < (min + max) / 2.0 { speed.min(min) } else { max };
            }
        }
        speed
    }

    pub fn acceleration(&self, role: Role) -> f64 {
        let (acceleration, n) = (&self.object.acceleration, self.tool);
        let default = acceleration.default.at(n);
        if default <= 0.0 {
            return 0.0;
        }
        let over = |v: FloatOrPercent, base: f64| v.over(base);
        let outer = acceleration.outer_wall.at(n);
        first_positive(
            [
                (self.first_layer, acceleration.first_layer.at(n)),
                (role.is_bridge(), over(acceleration.bridge.at(n), outer)),
                (role == Role::SparseInfill, over(acceleration.sparse_infill.at(n), default)),
                (role == Role::SolidInfill, over(acceleration.internal_solid_infill.at(n), default)),
                (is_outer(role), outer),
                (role == Role::InnerWall, acceleration.inner_wall.at(n)),
                (role == Role::TopSurface, acceleration.top_surface.at(n)),
            ],
            default,
        )
    }

    pub fn jerk(&self, role: Role) -> f64 {
        let (jerk, n) = (&self.object.jerk, self.tool);
        let default = jerk.default.at(n);
        if default <= 0.0 {
            return 0.0;
        }
        first_positive(
            [
                (self.first_layer, jerk.first_layer.at(n)),
                (is_outer(role), jerk.outer_wall.at(n)),
                (role == Role::InnerWall, jerk.inner_wall.at(n)),
                (role == Role::TopSurface, jerk.top_surface.at(n)),
                (role.is_infill(), jerk.infill.at(n)),
            ],
            default,
        )
    }

    /// Acceleration and jerk of a travel. Short ones to a wall go as gently as the wall itself, as they leave the
    /// machine ringing where it shows.
    // Orca: GCode.cpp::GCode::travel_to
    pub fn travel_dynamics(&self, to: Role, short: bool) -> (f64, f64) {
        let (accelerations, jerks, n) = (&self.object.acceleration, &self.object.jerk, self.tool);
        let (acceleration, jerk) = (accelerations.travel.at(n), jerks.travel.at(n));
        let (has_acceleration, has_jerk) = (accelerations.default.at(n) > 0.0, jerks.default.at(n) > 0.0);
        let outer = accelerations.outer_wall.at(n);
        let (acceleration, jerk) = if self.first_layer {
            (
                self.print.acceleration.first_layer_travel.at(n).over(acceleration),
                self.print.jerk.first_layer_travel.at(n).over(jerk),
            )
        } else if short && is_outer(to) {
            let acceleration = match to {
                Role::OverhangWall => accelerations.bridge.at(n).over(outer),
                _ => outer,
            };
            (acceleration, jerks.outer_wall.at(n))
        } else {
            (acceleration, jerk)
        };
        (if has_acceleration { acceleration } else { 0.0 }, if has_jerk { jerk } else { 0.0 })
    }

    /// How parts of a line that hang over are slowed down, or `None` if they are printed like the rest.
    pub fn slowdown(&self, style: &PathStyle, scarf: bool, pace: &Pace) -> Option<Slowdown> {
        let (role, n, s) = (style.role, self.tool, &self.region.speed);
        let slows = s.overhang.enabled.at(n);
        let cools = self.print.fan.overhang.enabled.at(self.filament);
        let affected = role.is_bridge() || role.is_wall();
        let on_bed = self.first_layer || self.over_raft;
        if !(slows || cools) || !affected || on_bed || style.dry {
            return None;
        }
        let flow = f64::from(style.flow) * pace.flow_ratio;
        let mut wall = if is_outer(role) { s.outer_wall.at(n) } else { s.inner_wall.at(n) };
        if wall == 0.0 {
            wall = self.max_flow() / flow;
        }
        wall = self.capped(wall, flow);
        if scarf {
            wall = wall.min(self.region.seam.scarf.speed.over(wall));
        }
        let level = |speed: FloatOrPercent| match speed.over(wall) {
            v if v < 0.5 => wall,
            v => v,
        };
        let curled = s.overhang.slow_curled_walls.at(n);
        let steepest = level(s.overhang.from_75_percent.at(n));
        let bridge = s.bridge.at(n);
        let unsupported = if curled && role != Role::Bridge { steepest } else { bridge };
        let speeds = [
            wall,
            level(s.overhang.from_10_percent.at(n)),
            level(s.overhang.from_25_percent.at(n)),
            level(s.overhang.from_50_percent.at(n)),
            steepest,
            unsupported,
        ];
        let by_overlap = cools && !matches!(role, Role::Bridge | Role::OverhangWall);
        let threshold = self.print.fan.overhang.threshold.at(self.filament);
        let fan = if by_overlap { fan_overlap(threshold) } else { None };
        Some(Slowdown::new(style, pace.speed, slows.then_some(speeds), fan, curled))
    }

    /// Whether the overhang fan cools a whole path, however much of it overlaps with the layer below.
    pub fn always_cooled(&self, role: Role) -> bool {
        let fan = &self.print.fan;
        fan.overhang.enabled.at(self.filament)
            && role == Role::OuterWall
            && fan.overhang.threshold.at(self.filament) == OverhangThreshold::P0
    }

    /// Whether short lines of a role get less flow.
    // Orca: GCode.cpp::GCode::_needSAFC
    pub fn eases_short(&self, role: Role) -> bool {
        use InfillPattern as P;
        let straight =
            |p| matches!(p, P::Rectilinear | P::AlignedRectilinear | P::Monotonic | P::MonotonicLine);
        self.region.small_area_flow.enabled
            && (self.first_layer && straight(self.region.bottom_surface.pattern)
                || role == Role::SolidInfill && straight(self.region.solid_infill.pattern)
                || role == Role::TopSurface && straight(self.region.top_surface.pattern))
    }
}
