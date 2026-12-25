//! Whether the toolhead has room beside finished objects, now that brims, rafts and support are known.

use rayon::prelude::*;
use rslicer_config::enums::PrintSequence;
use rslicer_config::{Lookup, keys, queries};
use rslicer_geometry::{MultiPolygon, Point, PointsExt, Polygon, convex_hull};
use rslicer_model::CopyOutline;
use rslicer_support::Adhesion;

use crate::plate::Plate;
use crate::print::Finished;
use crate::problem::Problem;
use crate::validate::in_turn;

/// What the toolhead would hit when the objects are printed one after another. The check before slicing cannot tell how
/// wide an automatic brim gets and where support stands.
pub(crate) fn check_room(plate: &Plate, finished: &[Finished], adhesion: &Adhesion) -> Vec<Problem> {
    let copies: usize = plate.objects.iter().map(|o| o.copies.len()).sum();
    if copies < 2 || plate.config.get_or_default(keys::PRINT_SEQUENCE) != PrintSequence::ByObject {
        return Vec::new();
    }
    let nozzle = plate.config.get_or_default(keys::NOZZLE_HEIGHT);
    let outlines = plate.objects.par_iter().zip(finished).enumerate().map(|(index, (object, finished))| {
        let (own, bounds) = object.hull_from_above();
        let (mut rises, mut lies) = (own.points, Vec::new());
        // Compensation may have made them wider than the model.
        let islands = finished.layers.islands.iter().flat_map(|l| l.iter());
        rises.extend(islands.flat_map(|(_, layer)| corners(layer.areas()).points));
        for (i, layer) in finished.layers.support.iter().flat_map(|l| l.iter()).enumerate() {
            let points = corners(&layer.islands).points;
            let is_low = (layer.raft || i == 0) && layer.print_z <= nozzle;
            if is_low { lies.extend(points) } else { rises.extend(points) }
        }
        let rises = convex_hull(rises);
        lies.extend(&rises.points);
        let lies = convex_hull(lies);
        let height = finished.context.plan.layers().last().map_or(bounds.max.z, |l| l.print_z);
        let copies = object.copies.iter().enumerate().map(|(copy, at)| {
            let (mut hull, mut base) = (rises.clone(), lies.clone());
            hull.translate(at.to_vector());
            base.translate(at.to_vector());
            let brims = adhesion.brims.iter().filter(|b| b.copies.contains(&(index, copy)));
            let brims = brims.flat_map(|b| b.loops.points().iter().copied());
            CopyOutline {
                id: object.source,
                hull,
                base: convex_hull(base.points.into_iter().chain(brims)),
                height,
            }
        });
        copies.collect::<Vec<_>>()
    });
    let outlines = outlines.flatten_iter().collect::<Vec<_>>();
    in_turn(outlines, &plate.config, skirt_reach(plate, adhesion))
}

/// How far skirts reach in mm. They have more loops than the settings say if that is needed for their least length.
fn skirt_reach(plate: &Plate, adhesion: &Adhesion) -> f64 {
    let config = &plate.print.skirt;
    let usual = queries::skirt_reach(&*plate.config);
    let width = (usual - config.skirt_distance) / f64::from(config.skirt_loops.max(1));
    let loops = adhesion.skirts.iter().map(|skirt| skirt.loops.chains().len() as f64).fold(0.0, f64::max);
    if loops > 0.0 { usual.max(config.skirt_distance + loops * width) } else { usual }
}

fn corners(area: &MultiPolygon) -> Polygon {
    convex_hull(area.iter().flat_map(|e| e.contour().iter().copied()).collect::<Vec<Point>>())
}
