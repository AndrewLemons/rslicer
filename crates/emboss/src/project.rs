//! Shapes that follow a surface.

use rayon::prelude::*;
use rslicer_geometry::glam::{DAffine3, DVec2, DVec3};
use rslicer_geometry::{AreaOps, MultiPolygon, Point, Polygon, Rect, UNITS_PER_MM};
use rslicer_mesh::{MeshError, Monitor, NONE};

use crate::clip::{Clipped, Facing, clip};
use crate::solid::{Body, thicken};

/// Layers of surface above each other that a shape may be spread over. Real models need two or three.
const MAX_PASSES: usize = 32;

/// Gaps up to twice this wide, in units, come from rounding.
const ROUNDING: f64 = 5.0;

/// The part of a surface above a shape, thickened from `back` to `front` along Z.
///
/// `to_shape` maps the vertices to the frame of the shape. Where the surface has several layers, the one nearest to the
/// shape counts, or the one that goes on from a neighbouring part of the shape. Whatever that layer leaves uncovered takes
/// the next one.
// Orca: CutSurface.cpp::cut_surface
pub(crate) fn project(
    vertices: &[rslicer_geometry::glam::Vec3],
    triangles: &[[u32; 3]],
    to_shape: &DAffine3,
    area: &MultiPolygon,
    [back, front]: [f64; 2],
    monitor: Monitor,
) -> Result<Body, MeshError> {
    let points: Vec<DVec3> =
        vertices.par_iter().with_min_len(8192).map(|v| to_shape.transform_point3(v.as_dvec3())).collect();
    monitor.check()?;
    let flip = to_shape.matrix3.determinant() < 0.0;
    let surface = Facing::new(points, triangles, flip, area.bounds());
    monitor.check()?;

    let mut body = Body::default();
    let mut chosen: Vec<DVec3> = Vec::new();
    let mut rest = area.clone();
    for _ in 0..MAX_PASSES {
        let clipped = clip(&surface, &rest, monitor)?;
        if clipped.triangles.is_empty() {
            break;
        }
        rest = choose(&clipped, &rest, &mut chosen, [back, front], &mut body);
        if rest.is_empty() {
            break;
        }
    }
    Ok(body)
}

/// A connected part of the clipped surface.
struct Patch {
    triangles: Vec<u32>,
    island: u32,
    /// Seen along Z, in mm².
    area: f64,
}

/// Adds the best patch for each outline to the body. Returns what they do not cover, without the outlines that had none.
fn choose(
    clipped: &Clipped,
    area: &MultiPolygon,
    chosen: &mut Vec<DVec3>,
    span: [f64; 2],
    body: &mut Body,
) -> MultiPolygon {
    let mut patches: Vec<Vec<Patch>> = Vec::new();
    patches.resize_with(area.len(), Vec::new);
    for patch in split(clipped, area) {
        patches[patch.island as usize].push(patch);
    }
    // From the middle of the drawing outwards, so that every outline can go on from one next to it.
    let mut order: Vec<(f64, usize, Point)> = area
        .iter()
        .enumerate()
        .map(|(i, outline)| {
            let bounds = outline.bounds();
            let near = Point::new(0.clamp(bounds.min.x, bounds.max.x), 0.clamp(bounds.min.y, bounds.max.y));
            (near.as_f64().length(), i, near)
        })
        .collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut rest = MultiPolygon::default();
    for (_, island, near) in order {
        let outline = area.get(island).expect("an outline of the area");
        let near = near.to_mm();
        let depth_at = |points: &mut dyn Iterator<Item = DVec3>, at: DVec2| {
            points
                .min_by(|a, b| {
                    a.truncate().distance_squared(at).total_cmp(&b.truncate().distance_squared(at))
                })
                .map(|p| p.z)
        };
        let corners = |patch: &Patch| -> Vec<u32> {
            patch.triangles.iter().flat_map(|&t| clipped.triangles[t as usize]).collect()
        };
        let best = match &patches[island][..] {
            [] => continue,
            [only] => only,
            several => {
                let target = depth_at(&mut chosen.iter().copied(), near).unwrap_or(0.0);
                several
                    .iter()
                    .min_by(|a, b| {
                        let off = |patch: &Patch| {
                            let mut points = corners(patch)
                                .into_iter()
                                .map(|v| clipped.points[v as usize])
                                .collect::<Vec<_>>()
                                .into_iter();
                            depth_at(&mut points, near).map_or(f64::INFINITY, |z| (z - target).abs())
                        };
                        off(a).total_cmp(&off(b))
                    })
                    .expect("several patches")
            }
        };
        let triangles: Vec<[u32; 3]> =
            best.triangles.iter().map(|&t| clipped.triangles[t as usize]).collect();
        // One point in a while tells the depth well enough.
        chosen.extend(corners(best).iter().step_by(7).map(|&v| clipped.points[v as usize]));
        thicken(&clipped.points, &triangles, span, body);

        let whole = outline.area() / (UNITS_PER_MM * UNITS_PER_MM);
        let around: f64 = outline.rings().map(|r| r.length()).sum::<f64>() / UNITS_PER_MM;
        if whole - best.area > around * 2.0 * ROUNDING / UNITS_PER_MM {
            let covered: Vec<Polygon> = triangles
                .iter()
                .map(|t| {
                    Polygon::new(t.map(|v| Point::from_mm(clipped.points[v as usize].truncate())).to_vec())
                })
                .collect();
            for left in outline.difference(&covered.merged()).opened(ROUNDING).iter() {
                rest.push(left);
            }
        }
    }
    rest
}

/// Finds the connected parts, and for each the outline it belongs to.
fn split(clipped: &Clipped, area: &MultiPolygon) -> Vec<Patch> {
    let mut parents: Vec<u32> = (0..clipped.points.len() as u32).collect();
    fn root(parents: &mut [u32], mut v: u32) -> u32 {
        while parents[v as usize] != v {
            parents[v as usize] = parents[parents[v as usize] as usize];
            v = parents[v as usize];
        }
        v
    }
    for t in &clipped.triangles {
        let a = root(&mut parents, t[0]);
        for &v in &t[1..] {
            let b = root(&mut parents, v);
            parents[b as usize] = a;
        }
    }
    let mut numbers = vec![NONE; clipped.points.len()];
    let mut patches: Vec<Patch> = Vec::new();
    for (i, t) in clipped.triangles.iter().enumerate() {
        let number = &mut numbers[root(&mut parents, t[0]) as usize];
        if *number == NONE {
            *number = patches.len() as u32;
            patches.push(Patch { triangles: Vec::new(), island: NONE, area: 0.0 });
        }
        let patch = &mut patches[*number as usize];
        patch.triangles.push(i as u32);
        if patch.island == NONE {
            patch.island = clipped.islands[i];
        }
        let [a, b, c] = t.map(|v| clipped.points[v as usize].truncate());
        patch.area += (b - a).perp_dot(c - a) / 2.0;
    }
    patches.retain_mut(|patch| {
        let points = || {
            patch
                .triangles
                .iter()
                .flat_map(|&t| clipped.triangles[t as usize])
                .map(|v| Point::from_mm(clipped.points[v as usize].truncate()))
        };
        if patch.island == NONE {
            // A piece of surface wholly inside the shape.
            let inside = points().find_map(|p| area.iter().position(|outline| outline.contains(p)));
            patch.island = inside.map_or(NONE, |i| i as u32);
        }
        // Rounding leaves slivers at the edges of layers covered before.
        let size = Rect::from_points(points()).size();
        let length = size.x.max(size.y) as f64;
        patch.island != NONE && patch.area * UNITS_PER_MM * UNITS_PER_MM > length * ROUNDING
    });
    patches
}
