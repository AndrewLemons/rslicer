//! Holes that begin above a wider one hang in the air. They are bridged first, and the walls follow on the next layers.

use rslicer_config::enums::CounterboreBridging;
use rslicer_geometry::{
    AreaIndex, AreaOps, BridgeDetector, ExPolygon, ExPolygonRef, MITER, MultiPolygon, Ring, UNITS_PER_MM,
};

use crate::context::Context;

/// How far bridges reach over their support, in mm.
const MARGIN: f64 = 1.0;

/// Splits the areas of a layer into those that get walls and those that are filled right away. Bridges can be set to
/// turn along with the model, by `rotation` in radians.
// Orca: PerimeterGenerator.cpp::PerimeterGenerator::process_no_bridge
pub fn split(cx: &Context<'_>, areas: MultiPolygon, rotation: f64) -> (MultiPolygon, MultiPolygon) {
    let mode = cx.config.walls.counterbore_hole_bridging;
    let below = cx.below.map(AreaIndex::area);
    let Some(below) = below.filter(|below| mode != CounterboreBridging::None && !below.is_empty()) else {
        return (areas, MultiPolygon::new());
    };
    let margin = MARGIN * UNITS_PER_MM;
    let spacing = cx.inner_spacing;
    let anchor = margin.min(spacing).min(cx.outer_width);
    let snug_below = below.snug();
    let mut areas: Vec<ExPolygon> = areas.iter().map(|area| area.to_owned()).collect();
    let mut walls = MultiPolygon::new();
    let mut fill = MultiPolygon::new();
    let mut next = 0;
    while next < areas.len() {
        let area = areas[next].clone();
        next += 1;
        let hanging = area.difference(&snug_below);
        let wide = hanging.opened(spacing);
        if wide.is_empty() || area.holes().len() == 0 {
            walls.push(area.as_ref());
            continue;
        }
        let support = area.difference(&hanging.snug());
        let mut bridgeable = Vec::new();
        for part in wide.iter() {
            let detector = BridgeDetector::new(&part, &support, spacing / 4.0);
            let fixed = cx.config.shells.bridge_angle.to_radians();
            let turn = if cx.config.infill.align_infill_direction_to_model { rotation } else { 0.0 };
            let angle = if fixed > 0.0 && !cx.config.shells.relative_bridge_angle {
                Some(fixed + turn).filter(|&angle| detector.is_bridgeable(angle))
            } else {
                detector.best_angle()
            };
            if let Some(angle) = angle {
                bridgeable.extend(detector.coverage(angle).iter().map(|part| part.to_owned()));
            }
        }
        let bridgeable = bridgeable.merged();
        let mut rest = area.merged();
        let bridges = if bridgeable.is_empty() {
            MultiPolygon::new()
        } else if mode == CounterboreBridging::SacrificialLayer {
            closed_bridges(cx, &rest, &wide, &bridgeable, &snug_below, anchor)
        } else {
            let remaining = rest.difference(&wide.snug());
            let grown = bridgeable.simplify(spacing).opened(cx.outer_width);
            let grown = remaining.offset(spacing).union(&grown).offset(-spacing);
            let grown = grown.difference(&remaining.snug()).opened(cx.outer_width / 2.0).offset(spacing);
            let grown = grown.difference(&remaining.offset(-anchor));
            let held = remaining.intersection(&wide.offset(anchor));
            let bridges = grown.union(&held).opened(anchor);
            if !bridges.is_empty() {
                rest = remaining;
            }
            bridges
        };
        if bridges.is_empty() {
            walls.push(area.as_ref());
            continue;
        }
        let mut bridges = bridges;
        if mode == CounterboreBridging::SacrificialLayer {
            // What stands inside a closed hole keeps its distance from the bridge.
            let place = bridges.clone();
            let mut keep_off = |other: ExPolygonRef<'_>| {
                if !other.overlaps(&place) {
                    return vec![other.to_owned()];
                }
                let shrunk = other.offset_twice(-margin - spacing, spacing, MITER);
                bridges = bridges.difference(&shrunk);
                shrunk.iter().map(|part| part.to_owned()).collect()
            };
            walls = walls
                .iter()
                .flat_map(&mut keep_off)
                .collect::<Vec<_>>()
                .iter()
                .map(ExPolygon::as_ref)
                .collect();
            let later: Vec<_> = areas.drain(next..).collect();
            areas.extend(later.iter().flat_map(|other| keep_off(other.as_ref())));
        }
        for part in rest.difference(&bridges.snug()).iter() {
            if part.overlaps(&support) { walls.push(part) } else { fill.push(part) }
        }
        fill.extend(bridges.iter());
    }
    (walls, fill)
}

/// Bridges that cover the whole hole below, for a single layer that is drilled out later.
fn closed_bridges(
    cx: &Context<'_>,
    area: &MultiPolygon,
    wide: &MultiPolygon,
    bridgeable: &MultiPolygon,
    below: &MultiPolygon,
    anchor: f64,
) -> MultiPolygon {
    let margin = MARGIN * UNITS_PER_MM;
    let spacing = cx.inner_spacing;
    let reach = area.union(&bridgeable.offset(margin + spacing / 2.0)).snug();
    let fits = |part: &ExPolygon| {
        // Round holes, more or less.
        let contour = part.contour().simplified(spacing);
        let grown = part.contour().offset(margin);
        contour.is_convex()
            && grown.len() == 1
            && bridgeable.overlaps(part)
            && grown.difference(&holes_of(part)).difference(&reach).is_empty()
    };
    let parts: Vec<ExPolygon> =
        wide.offset(-spacing).iter().map(|part| part.to_owned()).filter(|part| fits(part)).collect();
    let bridges = area.intersection(&parts.offset(spacing + anchor));
    let mut out = MultiPolygon::new();
    for part in bridges.iter() {
        let mut closed = ExPolygon::new(part.contour().to_polygon());
        for hole in part.holes() {
            let mut inside = hole.to_polygon();
            inside.make_ccw();
            let rim = inside.offset(cx.outer_width / 2.0).difference(&inside).intersection(&part);
            if rim.is_empty() || rim.overlaps(below) {
                closed.push_hole(hole);
            }
        }
        out.push(closed.as_ref());
    }
    out
}

fn holes_of(part: &ExPolygon) -> Vec<rslicer_geometry::Polygon> {
    let ccw = |hole: &Ring| {
        let mut hole = hole.to_polygon();
        hole.make_ccw();
        hole
    };
    part.holes().map(ccw).collect()
}
