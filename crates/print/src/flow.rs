use std::f64::consts::{FRAC_PI_4, PI};

use rslicer_config::FloatOrPercent;
use rslicer_geometry::EPSILON_MM;

/// Extra gap between bridging threads, mm: they hang free, so they must not touch.
pub(crate) const BRIDGE_GAP: f64 = 0.05;

/// The part of a line's height that its two rounded sides take off its width.
pub(crate) const ROUNDING: f64 = 1.0 - FRAC_PI_4;

#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum FlowError {
    #[error("a line {width:.3} mm wide is too narrow for a layer {height:.3} mm high")]
    TooNarrow { width: f64, height: f64 },
    #[error(
        "line width, layer height and nozzle diameter have to be positive (got {width}, {height} and {nozzle} mm)"
    )]
    NotPositive { width: f64, height: f64, nozzle: f64 },
}

/// The purposes that have a line width of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FlowRole {
    OuterWall,
    InnerWall,
    SparseInfill,
    /// Solid infill and bottom surfaces.
    SolidInfill,
    TopSurface,
    Support,
    SupportInterface,
    SupportTransition,
}

impl FlowRole {
    /// Line width used when the settings leave it to us.
    // Orca: Flow.cpp::Flow::auto_extrusion_width
    pub fn auto_width(self, nozzle: f64) -> f64 {
        match self {
            Self::Support | Self::SupportInterface | Self::SupportTransition | Self::TopSurface => nozzle,
            Self::OuterWall | Self::InnerWall | Self::SparseInfill | Self::SolidInfill => 1.125 * nozzle,
        }
    }

    /// The width in mm that a setting stands for. Zero defers to `line_width.default`, and if that is zero too, to
    /// [`auto_width`](Self::auto_width). Percentages are of the nozzle diameter.
    ///
    /// Also what the settings page and G-code placeholders show for a width of zero.
    // Orca: Flow.cpp::Flow::extrusion_width, Flow::new_from_config_width
    pub fn resolve_width(self, setting: FloatOrPercent, line_width: FloatOrPercent, nozzle: f64) -> f64 {
        [setting, line_width]
            .into_iter()
            .find(|w| w.number() != 0.0)
            .map(|w| w.over(nozzle))
            .filter(|&w| w > 0.0)
            .unwrap_or_else(|| self.auto_width(nozzle))
    }
}

/// The cross-section of an extruded line, and the distance to its neighbours that leaves no void between them.
///
/// Normal lines are rectangles with half-circle sides. Bridging lines are round threads. All lengths are in mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flow {
    width: f64,
    height: f64,
    spacing: f64,
    nozzle: f64,
    bridging: bool,
}

impl Flow {
    pub fn new(width: f64, height: f64, nozzle: f64) -> Result<Self, FlowError> {
        // Written so that NaN fails too.
        if !(width > 0.0 && height > 0.0 && nozzle > 0.0) {
            return Err(FlowError::NotPositive { width, height, nozzle });
        }
        let spacing = width - height * ROUNDING;
        if spacing <= 0.0 {
            return Err(FlowError::TooNarrow { width, height });
        }
        Ok(Self { width, height, spacing, nozzle, bridging: false })
    }

    /// A round thread hanging in the air.
    pub fn bridging(diameter: f64, nozzle: f64) -> Result<Self, FlowError> {
        if !(diameter > 0.0 && nozzle > 0.0) {
            return Err(FlowError::NotPositive { width: diameter, height: diameter, nozzle });
        }
        Ok(Self { width: diameter, height: diameter, spacing: diameter + BRIDGE_GAP, nozzle, bridging: true })
    }

    /// The width of a normal line whose neighbours are `spacing` away.
    pub fn width_for_spacing(spacing: f64, height: f64) -> f64 {
        spacing + height * ROUNDING
    }

    pub fn width(&self) -> f64 {
        self.width
    }

    pub fn height(&self) -> f64 {
        self.height
    }

    /// Distance between the centers of neighbouring lines.
    pub fn spacing(&self) -> f64 {
        self.spacing
    }

    pub fn nozzle(&self) -> f64 {
        self.nozzle
    }

    pub fn is_bridging(&self) -> bool {
        self.bridging
    }

    /// Cross-section in mm², which is the volume per mm of line.
    pub fn area(&self) -> f64 {
        cross_section(self.width, self.height, self.bridging)
    }

    /// Distance between the center of this line and that of a neighbour with another flow, such as an inner wall next
    /// to the outer one.
    pub fn spacing_to(&self, other: &Self) -> f64 {
        0.5 * (self.spacing + other.spacing)
    }

    /// Spacing for elephant foot compensation, which lets the first layer's walls overlap to stay printable.
    // Orca: Flow.hpp::Flow::scaled_elephant_foot_spacing
    pub fn elephant_foot_spacing(&self) -> f64 {
        0.5 * (self.width + 0.6 * self.spacing)
    }

    pub fn with_width(&self, width: f64) -> Result<Self, FlowError> {
        Self::new(width, self.height, self.nozzle)
    }

    pub fn with_height(&self, height: f64) -> Result<Self, FlowError> {
        Self::new(self.width, height, self.nozzle)
    }

    /// Adjusts the width so that lines `spacing` apart touch the way they do now.
    // Orca: Flow.cpp::Flow::with_spacing
    pub fn with_spacing(&self, spacing: f64) -> Result<Self, FlowError> {
        if self.bridging {
            let gap = self.spacing - self.width;
            return Ok(Self { spacing, ..Self::bridging(spacing - gap, self.nozzle)? });
        }
        let width = self.width + spacing - self.spacing;
        if width < self.height {
            return Err(FlowError::TooNarrow { width, height: self.height });
        }
        Ok(Self { width, spacing, ..*self })
    }

    /// Scales the volume and keeps the spacing where that is possible.
    pub fn with_flow_ratio(&self, ratio: f64) -> Result<Self, FlowError> {
        self.with_area(self.area() * ratio)
    }

    /// The line that carries `area` mm² and stays closest to this one.
    ///
    /// More plastic than the spacing has room for makes the line higher. Less makes it narrower, until it is a round
    /// strand that shrinks.
    // Orca: Flow.cpp::Flow::with_cross_section. Growing a line within a wide spacing passes the old area on there, which
    // leaves the line as it was.
    pub fn with_area(&self, area: f64) -> Result<Self, FlowError> {
        if area.is_nan() || area <= 0.0 {
            return Err(FlowError::NotPositive { width: 0.0, height: self.height, nozzle: self.nozzle });
        }
        if self.bridging {
            let diameter = 2.0 * (area / PI).sqrt();
            return Ok(Self { width: diameter, height: diameter, ..*self });
        }
        let old = self.area();
        if area > old + EPSILON_MM {
            let full_spacing = area / self.height;
            if full_spacing > self.spacing {
                let height = area / self.spacing;
                return Ok(Self { width: Self::width_for_spacing(self.spacing, height), height, ..*self });
            }
            return Ok(Self { width: Self::width_for_spacing(full_spacing, self.height), ..*self });
        }
        if area < old - EPSILON_MM {
            let width = self.width - (old - area) / self.height;
            if width > self.height {
                return self.with_width(width);
            }
            let diameter = 2.0 * (area / PI).sqrt();
            return Ok(Self { width: diameter, height: diameter, ..*self });
        }
        Ok(*self)
    }
}

/// Area in mm² of a line. A line narrower than its rounded sides has none.
// Orca: Flow.cpp::Flow::mm3_per_mm
pub(crate) fn cross_section(width: f64, height: f64, round: bool) -> f64 {
    if round { FRAC_PI_4 * width * width } else { (height * (width - height * ROUNDING)).max(0.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn close(a: f64, b: f64, tolerance: f64) {
        assert!((a - b).abs() <= tolerance, "{a} != {b}");
    }

    const AUTO: FloatOrPercent = FloatOrPercent::Value(0.0);

    // Orca: test_flow.cpp
    #[test]
    fn auto_widths_and_spacing() {
        for (nozzle, height) in [(0.4, 0.4), (0.25, 0.15), (0.25, 0.25)] {
            let width = FlowRole::InnerWall.resolve_width(AUTO, AUTO, nozzle);
            close(width, 1.125 * nozzle, 1e-9);
            let flow = Flow::new(width, height, nozzle).unwrap();
            close(flow.spacing(), width - height * (1.0 - PI / 4.0), 1e-9);
            close(flow.area(), flow.spacing() * height, 1e-9);
        }
        close(FlowRole::Support.resolve_width(AUTO, AUTO, 0.4), 0.4, 1e-9);
        let role = FlowRole::OuterWall;
        close(role.resolve_width(FloatOrPercent::Percent(110.0), AUTO, 0.4), 0.44, 1e-9);
        close(role.resolve_width(AUTO, FloatOrPercent::Value(0.5), 0.4), 0.5, 1e-9);
    }

    #[test]
    fn bridges_are_round() {
        let flow = Flow::bridging(0.5, 0.4).unwrap();
        close(flow.area(), PI * 0.0625, 1e-9);
        close(flow.spacing(), 0.55, 1e-9);
        // Oracle.
        let closer = Flow::bridging(0.4, 0.4).unwrap().with_spacing(0.5).unwrap();
        close(closer.width(), 0.45, 1e-9);
        close(closer.spacing(), 0.5, 1e-9);
    }

    #[test]
    fn flow_ratio_scales_the_cross_section() {
        for (width, ratio) in [(0.2, 0.95), (0.2, 0.5), (0.3, 0.95), (0.2, 1.2)] {
            let flow = Flow::new(width, 0.2, 0.2).unwrap();
            close(flow.with_flow_ratio(ratio).unwrap().area() / (ratio * flow.area()), 1.0, 1e-4);
        }
    }

    /// Generated with the reference's `Flow::with_flow_ratio`: ratio, width, height, spacing.
    #[test]
    fn flow_ratio_matches_the_reference() {
        let flow = Flow::new(0.45, 0.2, 0.4).unwrap();
        for (ratio, width, height, spacing) in [
            (0.3, 0.1763479, 0.1763479, 0.4070796),
            (0.6, 0.2871681, 0.2, 0.2442478),
            (0.95, 0.429646, 0.2, 0.3867257),
            (1.0, 0.45, 0.2, 0.4070796),
            (1.2, 0.4585841, 0.24, 0.4070796),
            (1.6, 0.4757522, 0.32, 0.4070796),
        ] {
            let f = flow.with_flow_ratio(ratio).unwrap();
            close(f.width(), width, 1e-6);
            close(f.height(), height, 1e-6);
            close(f.spacing(), spacing, 1e-6);
        }
        close(flow.with_spacing(0.5).unwrap().width(), 0.5429204, 1e-6);
    }

    #[test]
    fn refuses_impossible_lines() {
        assert!(matches!(Flow::new(0.04, 0.2, 0.4), Err(FlowError::TooNarrow { .. })));
        assert!(matches!(Flow::new(f64::NAN, 0.2, 0.4), Err(FlowError::NotPositive { .. })));
        assert!(Flow::new(0.45, 0.2, 0.4).unwrap().with_spacing(0.1).is_err());
        assert!(Flow::new(0.45, 0.2, 0.4).unwrap().with_flow_ratio(0.0).is_err());
    }
}
