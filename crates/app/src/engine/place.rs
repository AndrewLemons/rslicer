//! Arranging a plate and finding the best side to print on.

use std::collections::HashMap;

use glam::{DAffine3, DMat3, DQuat, DVec2};
use rslicer_arrange as arrange;
use rslicer_arrange::orient;
use rslicer_config::enums::{PrintSequence, SupportType};
use rslicer_config::{Lookup, keys, queries};
use rslicer_geometry::{AreaOps, MultiPolygon, Point, Polygon};
use rslicer_mesh::{Mesh, project};
use rslicer_model::{BuildVolume, Instance, InstanceId, Object, ObjectId, SequentialClearance};

use super::{Cancelled, EngineError, JobCtx, SliceRequest, with_monitor};

/// Of the widest nozzle tip, in mm.
// Orca: libslic3r.h::MAX_OUTER_NOZZLE_DIAMETER
const NOZZLE_RADIUS: f64 = 2.0;

/// New transforms for the copies on a plate; those that do not fit are left out.
pub fn arrange(job: &SliceRequest, ctx: &JobCtx) -> Result<Vec<(InstanceId, DAffine3)>, EngineError> {
    ctx.progress(0.0, "Arranging");
    let copies: Vec<_> = job.project.document.on_plate(job.plate).collect();
    // Copies that stand the same way have the same outline, which is the slow part.
    let mut outlines: HashMap<(ObjectId, [u64; 9]), MultiPolygon> = HashMap::new();
    let mut items = Vec::with_capacity(copies.len());
    for (object, copy) in &copies {
        ctx.check()?;
        let turned = DAffine3::from_mat3(copy.transform.matrix3);
        let key = (object.id, turned.matrix3.to_cols_array().map(f64::to_bits));
        let outline = outlines.entry(key).or_insert_with(|| silhouette(object, &turned, ctx));
        items.push(item(job, object, copy, outline.clone()));
    }
    let plate = plate(&job.volume);
    let options = options(job);
    let placed = with_monitor(ctx, |monitor| arrange::arrange(&[plate], None, 1, &items, &options, monitor));
    let placed = placed.map_err(|_| Cancelled)?;
    let places = copies.iter().zip(&placed.placements).filter_map(|((_, copy), place)| {
        let pose = place.as_ref().ok()?.pose;
        let to = (Point::ZERO + pose.offset).to_mm();
        let turn = DMat3::from_rotation_z(pose.rotation);
        let translation = to.extend(copy.transform.translation.z);
        Some((copy.id, DAffine3 { matrix3: turn * copy.transform.matrix3, translation }))
    });
    Ok(places.collect())
}

/// What the printed parts cover from above. The hull if the mesh cannot be projected.
fn silhouette(object: &Object, by: &DAffine3, ctx: &JobCtx) -> MultiPolygon {
    let mut outline = MultiPolygon::default();
    for part in object.solids() {
        let sides = with_monitor(ctx, |monitor| project(&part.mesh, &(*by * part.transform), monitor));
        if let Ok([up, down]) = sides {
            outline = outline.union(&up).union(&down);
        }
    }
    outline
}

fn item(job: &SliceRequest, object: &Object, copy: &Instance, outline: MultiPolygon) -> arrange::Item {
    // Orca: Arrange.cpp::update_arrange_params, get_instance_arrange_poly
    let tree = matches!(
        job.config.get_or_default(keys::SUPPORT_TYPE),
        SupportType::TreeAuto | SupportType::TreeManual
    );
    let support = match (job.is_on(Some(object), "enable_support"), tree) {
        (false, _) => 1.0,
        (true, true) => 12.0,
        (true, false) => 6.0,
    };
    let bounds = object.bounds(&copy.transform);
    arrange::Item {
        outline,
        height: bounds.size().z,
        bottom: bounds.min.z.max(0.0),
        reach: job.number(Some(object), "brim_width").max(support),
        filaments: vec![object.filament() as u16],
        ..arrange::Item::default()
    }
}

fn polygon(points: &[DVec2]) -> Polygon {
    points.iter().map(|p| Point::from_mm(*p)).collect()
}

fn plate(volume: &BuildVolume) -> arrange::Plate {
    let keep_out = |v: &rslicer_config::exclusions::ExcludedVolume| arrange::KeepOut {
        area: polygon(&v.outline).merged(),
        heights: Some((v.z_min, v.z_max)),
        ..arrange::KeepOut::default()
    };
    arrange::Plate {
        area: polygon(&volume.outline.points()),
        keep_outs: volume.excluded.iter().map(keep_out).collect(),
        ..arrange::Plate::default()
    }
}

fn options(job: &SliceRequest) -> arrange::Options {
    let config = &*job.config;
    let skirt = queries::skirt_reach(config);
    let by_object = (config.get_or_default(keys::PRINT_SEQUENCE) == PrintSequence::ByObject).then(|| {
        let room = SequentialClearance::of(config, skirt);
        arrange::Clearance {
            radius: room.radius + room.skirt,
            nozzle_radius: room.skirt.max(NOZZLE_RADIUS),
            nozzle_height: room.nozzle,
            rod_height: room.rod,
            rod_distance: 0.0,
            lid_height: room.lid,
        }
    });
    arrange::Options {
        skirt,
        by_object,
        center: config.get_or_default(keys::BEST_OBJECT_POS),
        max_height: if job.volume.height > 0.0 { job.volume.height } else { f64::INFINITY },
        ..arrange::Options::default()
    }
}

/// How to turn a copy as it stands so that it prints best.
pub fn orient(object: &Object, copy: &Instance, angle: f64, ctx: &JobCtx) -> Result<DQuat, EngineError> {
    ctx.progress(0.0, "Orienting");
    let linear = DAffine3::from_mat3(copy.transform.matrix3);
    let solids = object.solids().map(|part| part.mesh.transformed(&(linear * part.transform)));
    let unusable = |e: rslicer_mesh::MeshError| EngineError::Other(format!("“{}”: {e}", object.name));
    let solids = solids.collect::<Result<Vec<_>, _>>().map_err(unusable)?;
    let mesh = Mesh::merged(&solids).map_err(unusable)?;
    let options = orient::OrientOptions {
        support_angle: if angle > 0.0 { angle } else { 30.0 },
        ..orient::OrientOptions::default()
    };
    let best = with_monitor(ctx, |monitor| orient::orient(&mesh, None, &options, monitor));
    Ok(best.map_err(|_| Cancelled)?.rotation)
}
