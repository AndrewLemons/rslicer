use glam::{Quat, Vec2, Vec3};

use crate::engine::{EngineError, JobCtx, SliceRequest, settings};
use crate::state::document::{Id, Object, PartRole, Transform};

/// Space between arranged objects, mm.
const GAP: f32 = 6.0;

/// Packs the plate in rows, deepest objects first, and centres the result.
pub fn arrange(job: &SliceRequest, ctx: &JobCtx) -> Result<Vec<(Id, Transform)>, EngineError> {
    let Some(model) = job.library.printer(&job.document.printer.model) else { return Ok(Vec::new()) };
    let bed = Vec2::new(model.bed[0], model.bed[1]);
    // A square that fits inside a round bed.
    let usable = if model.round { bed * 0.7 } else { bed - 8.0 };
    let mut items = Vec::new();
    for (object, copy) in job.document.on_plate(job.plate) {
        ctx.check()?;
        let bounds = object.bounds(&copy.transform.matrix());
        items.push((copy, bounds));
    }
    items.sort_by(|a, b| b.1.size().y.total_cmp(&a.1.size().y));
    let mut rows: Vec<(f32, f32, Vec<(usize, f32)>)> = Vec::new();
    for (i, (_, bounds)) in items.iter().enumerate() {
        let size = bounds.size();
        let row = rows.iter_mut().find(|row| row.0 + size.x <= usable.x);
        match row {
            Some(row) => {
                row.2.push((i, row.0));
                row.0 += size.x + GAP;
            }
            None if size.x <= usable.x => rows.push((size.x + GAP, size.y, vec![(i, 0.0)])),
            None => {}
        }
    }
    let mut height = -GAP;
    rows.retain(|row| {
        let fits = height + GAP + row.1 <= usable.y;
        if fits {
            height += GAP + row.1;
        }
        fits
    });
    let mut y = (bed.y - height) / 2.0;
    let mut result = Vec::new();
    for (width, depth, row) in rows {
        let left = (bed.x - (width - GAP)) / 2.0;
        for (i, x) in row {
            let (copy, bounds) = &items[i];
            let size = bounds.size();
            let target = Vec2::new(left + x, y + (depth - size.y) / 2.0);
            let mut transform = copy.transform;
            transform.position += (target - bounds.min.truncate()).extend(0.0);
            result.push((copy.id, transform));
        }
        y += depth + GAP;
    }
    Ok(result)
}

/// Tries the largest flat faces as the bottom; scores contact with the plate against overhangs.
pub fn orient(object: &Object, ctx: &JobCtx) -> Result<Quat, EngineError> {
    let mut faces: Vec<(Vec3, f32, f32)> = Vec::new();
    let mut directions: std::collections::HashMap<[i32; 3], f32> = Default::default();
    for part in object.parts.iter().filter(|p| p.role == PartRole::Solid) {
        for i in 0..part.mesh.triangles().len() {
            let [a, b, c] = part.mesh.corners(i).map(|v| part.matrix.transform_point3(v));
            let cross = (b - a).cross(c - a);
            let area = cross.length() / 2.0;
            if area > 0.0 {
                let normal = cross / (2.0 * area);
                *directions.entry((normal * 20.0).round().as_ivec3().to_array()).or_default() += area;
                faces.push((normal, area, a.dot(normal)));
            }
        }
    }
    let mut candidates: Vec<_> = directions.into_iter().collect();
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    candidates.truncate(24);
    let score = |down: Vec3| -> f32 {
        let lowest = faces
            .iter()
            .filter(|(n, _, _)| n.dot(down) > 0.999)
            .map(|(_, _, d)| *d)
            .fold(f32::NEG_INFINITY, f32::max);
        faces
            .iter()
            .map(|&(normal, area, distance)| match normal.dot(down) {
                d if d > 0.999 && distance > lowest - 0.05 => 0.6 * area,
                d if d > 0.71 => -area,
                _ => 0.0,
            })
            .sum()
    };
    let mut best = (score(Vec3::NEG_Z), Vec3::NEG_Z);
    for (direction, _) in candidates {
        ctx.check()?;
        let down = Vec3::from(direction.map(|d| d as f32)).normalize_or_zero();
        let value = score(down);
        if value > best.0 * 1.02 + 1.0 {
            best = (value, down);
        }
    }
    Ok(Quat::from_rotation_arc(best.1, Vec3::NEG_Z))
}

pub fn threshold_angle(job: &SliceRequest, object: &Object) -> f32 {
    let value = object.changes.get("support_threshold_angle").and_then(settings::number);
    let angle = value.unwrap_or_else(|| job.number(crate::engine::Scope::Print, "support_threshold_angle"));
    if angle <= 0.0 { 30.0 } else { angle as f32 }
}
