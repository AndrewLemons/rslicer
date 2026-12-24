use rayon::prelude::*;
use rslicer_geometry::glam::{DAffine3, DVec3};
use rslicer_geometry::{MultiPolygon, Vector};
use rslicer_mesh::{Mesh, MeshError, Monitor, triangulate_loops};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::line::along_surface;
use crate::project::project;
use crate::{Drawing, EmbossError, Surface};

/// How a drawing becomes a solid.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Emboss {
    /// In mm.
    pub depth: f64,
    pub relief: Relief,
    /// Lay the shape on the surface like a sticker, instead of extruding it flat.
    pub on_surface: bool,
    /// Turn and move the pieces one by one along the outline of the model.
    pub per_glyph: bool,
    /// How far pieces placed one by one are above the surface, in mm. To raise a whole shape, move its placement with
    /// [`crate::place::raised`]. It has no effect with `on_surface`.
    pub distance: f64,
}

/// Which side of the surface the solid is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relief {
    /// Outside, for solid parts.
    #[default]
    Raised,
    /// Inside, for negative parts that engrave and for modifiers.
    Sunk,
}

impl Default for Emboss {
    fn default() -> Self {
        // Orca: GLGizmoEmboss.cpp::StyleManager default styles
        Self { depth: 1.0, relief: Relief::Raised, on_surface: false, per_glyph: false, distance: 0.0 }
    }
}

/// How far solids reach over the surface to the other side, in mm, so that nothing coincides with it.
// Orca: EmbossJob.hpp, SAFE_SURFACE_OFFSET
pub const SURFACE_OVERLAP: f64 = 0.015;

/// Makes the solid of a drawing, in the frame of the drawing: X to the right, Y up and Z out of the surface.
///
/// `target` is the surface with the placement of the drawing in its object. It matters for `on_surface` and `per_glyph`
/// only; without it these make a flat solid too. The solid is closed. A placement that mirrors needs no care: apply it to
/// the solid like any other.
// Orca: EmbossJob.cpp::create_mesh, cut_surface
pub fn emboss(
    drawing: &Drawing,
    how: &Emboss,
    target: Option<(&Surface, &DAffine3)>,
    monitor: Monitor,
) -> Result<Mesh, EmbossError> {
    if !(how.depth.is_finite() && how.depth > 0.0) {
        return Err(EmbossError::Depth);
    }
    if drawing.is_empty() {
        return Err(EmbossError::Empty);
    }
    let raised = how.relief == Relief::Raised;
    let flat = if raised {
        [-SURFACE_OVERLAP, how.depth - SURFACE_OVERLAP]
    } else {
        [-how.depth + SURFACE_OVERLAP, SURFACE_OVERLAP]
    };
    let target = target.filter(|_| how.on_surface || how.per_glyph);
    let Some((surface, placement)) = target else {
        return Ok(prism(&drawing.merged(), flat).into_mesh()?);
    };
    if !placement.is_finite() || placement.matrix3.determinant().abs() < 1e-12 {
        return Err(EmbossError::Placement);
    }
    let along = if raised { [-SURFACE_OVERLAP, how.depth] } else { [-how.depth, SURFACE_OVERLAP] };
    let follow = |area: &MultiPolygon, frame: &DAffine3| {
        let to_shape = (*placement * *frame).inverse() * *surface.placement();
        project(surface.mesh().vertices(), surface.mesh().triangles(), &to_shape, area, along, monitor)
    };
    let mut whole = Body::default();
    if how.per_glyph {
        let frames = along_surface(drawing, surface, placement, monitor)?;
        let flat = flat.map(|z| z + how.distance);
        let bodies: Vec<Body> = drawing
            .pieces
            .par_iter()
            .zip(&frames)
            .map(|(piece, frame)| {
                monitor.check()?;
                let mut area = piece.area.clone();
                area.translate(Vector::new(-i64::from(area.bounds().center().x), 0));
                let mut body = if how.on_surface { follow(&area, frame)? } else { prism(&area, flat) };
                body.points.iter_mut().for_each(|p| *p = frame.transform_point3(*p));
                Ok(body)
            })
            .collect::<Result<_, MeshError>>()?;
        bodies.into_iter().for_each(|body| whole.append(body));
    } else {
        whole = follow(&drawing.merged(), &DAffine3::IDENTITY)?;
    }
    if whole.triangles.is_empty() {
        return Err(EmbossError::BesideSurface);
    }
    Ok(whole.into_mesh()?)
}

/// A solid in the making.
#[derive(Default)]
pub(crate) struct Body {
    pub points: Vec<DVec3>,
    pub triangles: Vec<[u32; 3]>,
}

impl Body {
    fn append(&mut self, other: Self) {
        let offset = self.points.len() as u32;
        self.points.extend(other.points);
        self.triangles.extend(other.triangles.into_iter().map(|t| t.map(|v| v + offset)));
    }

    fn into_mesh(self) -> Result<Mesh, MeshError> {
        Mesh::new(self.points.iter().map(|p| p.as_vec3()).collect(), self.triangles)
    }
}

/// Extrudes an area along Z.
// Orca: Emboss.cpp::polygons2model
fn prism(area: &MultiPolygon, span: [f64; 2]) -> Body {
    let mut body = Body::default();
    for outline in area.iter() {
        let points: Vec<DVec3> = outline.points().iter().map(|p| p.to_mm().extend(0.0)).collect();
        let mut first = 0;
        let loops: Vec<Vec<u32>> = outline
            .rings()
            .map(|ring| {
                let range = first..first + ring.len() as u32;
                first = range.end;
                range.collect()
            })
            .collect();
        let triangles = triangulate_loops(&loops, |v| outline.points()[v as usize]);
        thicken(&points, &triangles, span, &mut body);
    }
    body
}

/// Adds the solid between two copies of a piece of surface, moved along Z, with walls around its rim.
pub(crate) fn thicken(points: &[DVec3], triangles: &[[u32; 3]], [back, front]: [f64; 2], body: &mut Body) {
    let mut ids: FxHashMap<u32, u32> = FxHashMap::default();
    let mut open: FxHashMap<[u32; 2], i32> = FxHashMap::default();
    for t in triangles {
        // Back and front copies take turns.
        let [a, b, c] = t.map(|v| {
            *ids.entry(v).or_insert_with(|| {
                let p = points[v as usize];
                body.points.extend([p + DVec3::Z * back, p + DVec3::Z * front]);
                body.points.len() as u32 - 2
            })
        });
        body.triangles.push([a + 1, b + 1, c + 1]);
        body.triangles.push([a, c, b]);
        for [a, b] in [[a, b], [b, c], [c, a]] {
            // Edges with a triangle on both sides cancel out.
            if a < b { *open.entry([a, b]).or_default() += 1 } else { *open.entry([b, a]).or_default() -= 1 }
        }
    }
    let mut rim: Vec<([u32; 2], i32)> = open.into_iter().filter(|e| e.1 != 0).collect();
    rim.sort_unstable();
    for ([a, b], count) in rim {
        let [a, b] = if count > 0 { [a, b] } else { [b, a] };
        for _ in 0..count.abs() {
            body.triangles.push([a, b, b + 1]);
            body.triangles.push([a, b + 1, a + 1]);
        }
    }
}
