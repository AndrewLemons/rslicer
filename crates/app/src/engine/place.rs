//! Arranging a plate and finding the best side to print on.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{DAffine3, DMat3, DQuat, DVec2};
use rslicer_arrange as arrange;
use rslicer_arrange::orient;
use rslicer_config::enums::{FanDirection, PrintSequence};
use rslicer_config::{DynamicConfig, Layers, Lookup, keys, queries};
use rslicer_geometry::{AreaOps, MultiPolygon, Point, Polygon};
use rslicer_mesh::{Mesh, project};
use rslicer_model::{BuildVolume, Instance, InstanceId, Object, ObjectId, Reach, SequentialClearance};

use super::{Cancelled, EngineError, JobCtx, SliceRequest, with_monitor};
use crate::state::workspace::Spread;

/// New transforms for the copies on a plate; those that do not fit are left out.
pub fn arrange(
    job: &SliceRequest,
    spread: &Spread,
    ctx: &JobCtx,
) -> Result<Vec<(InstanceId, DAffine3)>, EngineError> {
    ctx.progress(0.0, "Arranging");
    let copies: Vec<_> = job.document.on_plate(job.plate).collect();
    let items = items(job, &copies, ctx)?;
    let plate = plate(&job.volume);
    let options = options(job, spread);
    let result = with_monitor(ctx, |monitor| arrange::arrange(&[plate], None, 1, &items, &options, monitor));
    let result = result.map_err(|_| Cancelled)?;
    ctx.check()?;
    let places = copies.iter().zip(&result.placements).filter_map(|((_, copy), place)| {
        let pose = place.as_ref().ok()?.pose;
        Some((copy.id, placed(&pose, &copy.transform)))
    });
    Ok(places.collect())
}

/// Places for as many more copies of one as fit on its plate with everything that is there, `most` at the most.
pub fn fill(
    job: &SliceRequest,
    like: InstanceId,
    most: usize,
    spread: &Spread,
    ctx: &JobCtx,
) -> Result<Vec<DAffine3>, EngineError> {
    ctx.progress(0.0, "Filling the plate");
    let copies: Vec<_> = job.document.on_plate(job.plate).collect();
    let items = items(job, &copies, ctx)?;
    let Some(index) = copies.iter().position(|(_, copy)| copy.id == like) else { return Ok(Vec::new()) };
    let like = copies[index].1.transform;
    let mut plate = plate(&job.volume);
    plate.fixed = copies
        .iter()
        .zip(&items)
        .map(|((_, copy), item)| arrange::Fixed {
            part: item.clone(),
            offset: Point::from_mm(copy.transform.translation.truncate()) - Point::ZERO,
        })
        .collect();
    let options = options(job, spread);
    let poses =
        with_monitor(ctx, |monitor| arrange::fill_plate(&plate, &items[index], &options, most, monitor));
    let poses = poses.map_err(|_| Cancelled)?;
    // It may end with what it has.
    ctx.check()?;
    Ok(poses.iter().map(|pose| placed(pose, &like)).collect())
}

/// Where a copy stands with a pose.
fn placed(pose: &arrange::Pose, copy: &DAffine3) -> DAffine3 {
    let to = (Point::ZERO + pose.offset).to_mm();
    let turn = DMat3::from_rotation_z(pose.rotation);
    DAffine3 { matrix3: turn * copy.matrix3, translation: to.extend(copy.translation.z) }
}

fn items(
    job: &SliceRequest,
    copies: &[(&Arc<Object>, &Arc<Instance>)],
    ctx: &JobCtx,
) -> Result<Vec<arrange::Item>, EngineError> {
    // Copies that stand the same way have the same outline, which is the slow part.
    let mut outlines: HashMap<(ObjectId, [u64; 9]), MultiPolygon> = HashMap::new();
    let mut items = Vec::with_capacity(copies.len());
    for (object, copy) in copies {
        ctx.check()?;
        let turned = DAffine3::from_mat3(copy.transform.matrix3);
        let key = (object.id, turned.matrix3.to_cols_array().map(f64::to_bits));
        let outline = outlines.entry(key).or_insert_with(|| silhouette(object, &turned, ctx));
        items.push(item(job, object, copy, outline.clone()));
    }
    Ok(items)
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
    let bounds = object.bounds(&copy.transform);
    let reach = Reach::expected(&Layers(&[&object.settings, &*job.config]), bounds.size());
    arrange::Item {
        outline,
        height: bounds.size().z,
        bottom: bounds.min.z.max(0.0),
        reach: reach.base,
        high_reach: reach.tall,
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

fn options(job: &SliceRequest, spread: &Spread) -> arrange::Options {
    let config = &*job.config;
    let skirt = queries::skirt_reach(config);
    let by_object = (config.get_or_default(keys::SEQUENCE_MODE) == PrintSequence::ByObject).then(|| {
        let room = SequentialClearance::of(config, skirt);
        arrange::Clearance {
            radius: room.distance(false),
            nozzle_radius: room.distance(true),
            nozzle_height: room.nozzle,
            rod_height: room.rod,
            rod_distance: 0.5 * room.distance(false),
            lid_height: room.lid,
        }
    });
    arrange::Options {
        spacing: spread.spacing,
        rotate: spread.turns,
        align_to_y: spread.along_y,
        skirt,
        by_object,
        center: config.get_or_default(keys::BED_BEST_OBJECT_POSITION),
        max_height: if job.volume.height > 0.0 { job.volume.height } else { f64::INFINITY },
        ..arrange::Options::default()
    }
}

/// The side that the air of the auxiliary fan comes from. `None` if the printer has none, or does not say where it is.
// Orca: OrientJob.cpp::OrientJob::get_orient_mesh
pub fn cooling(config: &DynamicConfig) -> Option<DVec2> {
    if !config.get_or_default(keys::CAPABILITIES_AUXILIARY_FAN) {
        return None;
    }
    match config.get_or_default(keys::AUXILIARY_FAN_SIDE) {
        FanDirection::Undefined => None,
        FanDirection::Right => Some(DVec2::X),
        FanDirection::Left | FanDirection::Both => Some(DVec2::NEG_X),
    }
}

/// How to turn a copy as it stands so that it prints best.
pub fn orient(
    object: &Object,
    copy: &Instance,
    angle: f64,
    cooling: Option<DVec2>,
    prefer: orient::Prefer,
    ctx: &JobCtx,
) -> Result<DQuat, EngineError> {
    ctx.progress(0.0, "Orienting");
    let linear = DAffine3::from_mat3(copy.transform.matrix3);
    let solids = object.solids().map(|part| part.mesh.transformed(&(linear * part.transform)));
    let unusable = |e: rslicer_mesh::MeshError| EngineError::Other(format!("“{}”: {e}", object.name));
    let solids = solids.collect::<Result<Vec<_>, _>>().map_err(unusable)?;
    let mesh = Mesh::merged(&solids).map_err(unusable)?;
    let options =
        orient::OrientOptions { support_angle: if angle > 0.0 { angle } else { 30.0 }, cooling, prefer };
    let best = with_monitor(ctx, |monitor| orient::orient(&mesh, None, &options, monitor));
    Ok(best.map_err(|_| Cancelled)?.rotation)
}
