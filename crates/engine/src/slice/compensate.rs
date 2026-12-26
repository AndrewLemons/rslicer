//! Corrects outlines for what a printer does to them: holes too narrow, walls too thick, first layers squeezed outwards.

use rslicer_geometry::{AreaOps, EPSILON, MultiPolygon, compensate_elephant_foot, mm_to_units_f64};
use rslicer_print::{FlowRole, LayerId, ObjectContext, RegionId, SliceError};

use super::{Phases, Regions, append, merged, ordered};

/// How far contours and holes grow, in units. A larger hole takes material away.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Growth {
    contour: f64,
    hole: f64,
}

impl Growth {
    fn is_none(self) -> bool {
        self == Self::default()
    }

    fn outwards(self) -> Self {
        Self { contour: self.contour.max(0.0), hole: self.hole.max(0.0) }
    }

    fn inwards(self) -> Self {
        Self { contour: self.contour.min(0.0), hole: self.hole.min(0.0) }
    }

    /// Moves contours and holes, each by its own distance.
    // Orca: PrintObjectSlice.cpp::PrintObject::_shrink_contour_holes
    fn apply(self, areas: MultiPolygon) -> MultiPolygon {
        if self.is_none() || areas.is_empty() {
            return areas;
        }
        let mut out = MultiPolygon::new();
        for area in areas.iter() {
            let mut holes = MultiPolygon::new();
            for hole in area.holes() {
                let mut hole = hole.to_polygon();
                hole.make_ccw();
                append(&mut holes, if self.hole == 0.0 { hole.merged() } else { hole.offset(self.hole) });
            }
            let contour = area.contour();
            let contour = if self.contour == 0.0 { contour.merged() } else { contour.offset(self.contour) };
            append(&mut out, if holes.is_empty() { contour } else { contour.difference(&holes) });
        }
        if out.len() > 1 { out.merged() } else { out }
    }
}

/// A layer with its islands. These are what is above the squeezed part of the first layers, so that nothing takes the
/// part that was cut off for an overhang.
pub type Compensated = (MultiPolygon, Regions);

/// Applies all compensations and finds the islands.
// Orca: PrintObjectSlice.cpp::PrintObject::slice_volumes
pub fn compensate(
    phases: &Phases,
    context: &ObjectContext,
    layers: Vec<Regions>,
    ignore_growth: bool,
) -> Result<Vec<Compensated>, SliceError> {
    let (xy_compensation, elephant_foot) = (&context.config.xy_compensation, &context.config.elephant_foot);
    let growth = if ignore_growth {
        Growth::default()
    } else {
        Growth {
            contour: mm_to_units_f64(xy_compensation.contour),
            hole: mm_to_units_f64(xy_compensation.hole),
        }
    };
    let foot = if context.slicing.raft.is_none() { elephant_foot.compensation.max(0.0) } else { 0.0 };
    let foot_layers = elephant_foot.layers;
    phases.layers(85..95, layers, |layer, regions| {
        let part = 1.0 - f64::from(layer.0) / f64::from(foot_layers.max(1));
        let foot = if foot_layers > 0 { mm_to_units_f64(foot * part.max(0.0)) } else { 0.0 };
        if let [_] = &regions[..] {
            single(context, layer, regions, growth, foot)
        } else {
            several(context, layer, regions, growth, foot)
        }
    })
}

/// Areas narrower than two outer walls keep their size.
fn foot_width(context: &ObjectContext, layer: LayerId) -> Result<f64, SliceError> {
    let flow = context.flow(RegionId(0), FlowRole::OuterWall, layer)?;
    Ok(mm_to_units_f64(flow.width() + flow.spacing()))
}

fn single(
    context: &ObjectContext,
    layer: LayerId,
    mut regions: Regions,
    growth: Growth,
    foot: f64,
) -> Result<Compensated, SliceError> {
    let area = growth.inwards().apply(growth.outwards().apply(std::mem::take(&mut regions[0])));
    let islands = ordered(&area);
    regions[0] = if foot > 0.0 {
        compensate_elephant_foot(&area, foot_width(context, layer)?, foot).merged()
    } else {
        area
    };
    Ok((islands, regions))
}

/// Regions side by side must not grow into each other, so the object is compensated as a whole.
fn several(
    context: &ObjectContext,
    layer: LayerId,
    mut regions: Regions,
    growth: Growth,
    foot: f64,
) -> Result<Compensated, SliceError> {
    let gap = f64::from(EPSILON);
    let largest = growth.contour.max(growth.hole);
    if largest > 0.0 {
        let outline = growth.outwards().apply(merged(context, &regions, gap));
        let mut taken = MultiPolygon::new();
        for region in regions.iter_mut().filter(|r| !r.is_empty()) {
            let grown = region.offset(largest).intersection(&outline);
            // Regions that come first take the new room.
            *region = if taken.is_empty() { grown } else { grown.difference(&taken) };
            taken.extend(region.iter());
        }
    }
    let mut islands = None;
    if foot > 0.0 || !growth.inwards().is_none() {
        let outline = if foot > 0.0 {
            let gap = mm_to_units_f64(1.5 * context.config.slicing.gap_closing_radius);
            let whole = merged(context, &regions, gap).offset(-gap);
            islands = Some(ordered(&whole));
            compensate_elephant_foot(&whole, foot_width(context, layer)?, foot)
        } else {
            merged(context, &regions, gap)
        };
        let outline = growth.inwards().apply(outline);
        for region in regions.iter_mut().filter(|r| !r.is_empty()) {
            *region = region.intersection(&outline);
        }
    }
    let islands = islands.unwrap_or_else(|| {
        let mut used = regions.iter().filter(|r| !r.is_empty());
        match (used.next(), used.next()) {
            (Some(only), None) => ordered(only),
            _ => ordered(&regions.snug()),
        }
    });
    Ok((islands, regions))
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{ExPolygon, Polygon, Rect, UNITS_PER_MM, Vector};

    use super::*;

    fn square(size: f64) -> Polygon {
        let half = (size / 2.0 * UNITS_PER_MM) as i32;
        Rect::new((-half, -half).into(), (half, half).into()).into()
    }

    /// A square of 20 mm with a hole of 10 mm.
    fn frame() -> MultiPolygon {
        let mut hole = square(10.0);
        hole.make_cw();
        let mut area = ExPolygon::new(square(20.0));
        area.push_hole(&hole);
        area.into()
    }

    fn mm2(area: &MultiPolygon) -> f64 {
        area.area() / (UNITS_PER_MM * UNITS_PER_MM)
    }

    #[test]
    fn contours_and_holes_move_apart() {
        let move_by = |contour: f64, hole: f64| {
            let growth = Growth { contour: contour * UNITS_PER_MM, hole: hole * UNITS_PER_MM };
            mm2(&growth.inwards().apply(growth.outwards().apply(frame())))
        };
        assert!((move_by(0.5, 0.0) - (21.0 * 21.0 - 100.0)).abs() < 1e-6);
        assert!((move_by(0.0, 0.5) - (400.0 - 121.0)).abs() < 1e-6);
        assert!((move_by(-0.5, -0.5) - (361.0 - 81.0)).abs() < 1e-6);
    }

    #[test]
    fn vanishing_islands_leave_nothing() {
        let growth = Growth { contour: -11.0 * UNITS_PER_MM, hole: 0.0 };
        assert!(growth.apply(frame()).is_empty());
        let mut two = frame();
        two.translate(Vector::new(5_000_000, 0));
        two.extend(frame().iter());
        assert_eq!(Growth { contour: 100.0, hole: 0.0 }.apply(two).len(), 2);
    }
}
