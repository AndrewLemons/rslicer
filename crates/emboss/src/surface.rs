use std::sync::{Arc, OnceLock};

use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_geometry::{Aabb, TriangleTree};
use rslicer_mesh::{BooleanOp, Mesh, MeshError, Monitor, Solid};

use crate::EmbossError;

/// The model that a shape is embossed on: the solid parts of an object without the text itself, in the coordinates of the
/// object.
///
/// Preparing one takes longer than embossing. Keep it while the user edits a text or drags it about.
#[derive(Clone, Debug)]
pub struct Surface {
    mesh: Arc<Mesh>,
    /// From the mesh to the object.
    placement: DAffine3,
    tree: OnceLock<TriangleTree>,
}

/// A point on a [`Surface`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfacePoint {
    pub point: DVec3,
    /// Points out of the solid and has unit length.
    pub normal: DVec3,
}

impl Surface {
    /// Joins the solid parts of an object, each with its placement.
    ///
    /// Overlapping parts are united, so that nothing is embossed on faces hidden inside others. That needs closed meshes;
    /// open ones stay as they are.
    // Orca: EmbossJob.cpp::cut_surface, TextLines.cpp::init
    pub fn new(
        parts: impl IntoIterator<Item = (Arc<Mesh>, DAffine3)>,
        monitor: Monitor,
    ) -> Result<Self, EmbossError> {
        let mut parts: Vec<(Arc<Mesh>, DAffine3)> =
            parts.into_iter().filter(|(mesh, _)| !mesh.is_empty()).collect();
        if parts.len() == 1
            && let Some((mesh, placement)) = parts.pop()
        {
            check(&placement)?;
            return Ok(Self { mesh, placement, tree: OnceLock::new() });
        }
        let mut groups: Vec<Group> = Vec::new();
        for (mesh, placement) in parts {
            monitor.check()?;
            check(&placement)?;
            let mut group = Group::new(mesh.transformed(&placement)?);
            // Joining may make it reach others.
            while let Some(i) = groups.iter().position(|g| g.bounds.intersects(&group.bounds)) {
                group = groups.swap_remove(i).join(group, monitor)?;
            }
            groups.push(group);
        }
        let meshes: Vec<Mesh> = groups.into_iter().flat_map(Group::finish).collect();
        Ok(Self {
            mesh: Arc::new(Mesh::merged(&meshes)?),
            placement: DAffine3::IDENTITY,
            tree: OnceLock::new(),
        })
    }

    pub(crate) fn mesh(&self) -> &Mesh {
        &self.mesh
    }

    pub(crate) fn placement(&self) -> &DAffine3 {
        &self.placement
    }

    fn tree(&self) -> &TriangleTree {
        self.tree.get_or_init(|| TriangleTree::new(self.mesh.view()))
    }

    /// Builds the index that [`Surface::hit`] and [`Surface::nearest`] need, which they otherwise do when first used. Worth
    /// doing in the background for big models before the user drags something.
    pub fn index(&self) {
        self.tree();
    }

    /// The first point that a ray meets, in the coordinates of the object. Use it to place a shape under the mouse.
    pub fn hit(&self, origin: DVec3, direction: DVec3) -> Option<SurfacePoint> {
        let inverse = self.placement.inverse();
        let direction = direction.try_normalize()?;
        let hit = self.tree().cast_ray(
            self.mesh.view(),
            inverse.transform_point3(origin),
            inverse.transform_vector3(direction),
        )?;
        Some(SurfacePoint { point: origin + direction * hit.t, normal: self.normal(hit.triangle)? })
    }

    pub fn nearest(&self, to: DVec3) -> Option<SurfacePoint> {
        // Distances in the mesh differ from those in the object when the part is stretched. The nearest point is then an
        // approximation, which suffices for finding the surface again.
        let nearest = self.tree().nearest(self.mesh.view(), self.placement.inverse().transform_point3(to))?;
        Some(SurfacePoint {
            point: self.placement.transform_point3(nearest.point),
            normal: self.normal(nearest.triangle)?,
        })
    }

    fn normal(&self, triangle: usize) -> Option<DVec3> {
        let normal = self.placement.matrix3.inverse().transpose() * self.mesh.area_vector(triangle);
        normal.try_normalize()
    }
}

fn check(placement: &DAffine3) -> Result<(), EmbossError> {
    if placement.is_finite() && placement.matrix3.determinant().abs() > 1e-12 {
        Ok(())
    } else {
        Err(EmbossError::Placement)
    }
}

/// Bodies that touch, united as far as possible.
struct Group {
    bounds: Aabb<Vec3>,
    solid: Shape,
    /// Those the boolean cannot work with.
    open: Vec<Mesh>,
}

/// Alone, a mesh need not be converted.
enum Shape {
    None,
    Mesh(Mesh),
    Solid(Box<Solid>),
}

impl Group {
    fn new(mesh: Mesh) -> Self {
        Self { bounds: mesh.bounds(), solid: Shape::Mesh(mesh), open: Vec::new() }
    }

    fn join(mut self, mut other: Self, monitor: Monitor) -> Result<Self, MeshError> {
        self.bounds = self.bounds.union(other.bounds);
        self.open.append(&mut other.open);
        let first = self.solid.into_solid(&mut self.open);
        let second = other.solid.into_solid(&mut self.open);
        self.solid = match (first, second) {
            (Some(a), Some(b)) => match a.boolean(BooleanOp::Union, &b, monitor) {
                Ok(both) => Shape::Solid(both.into()),
                Err(MeshError::Cancelled) => return Err(MeshError::Cancelled),
                Err(error) => {
                    tracing::warn!(%error, "cannot unite the parts under an embossed shape");
                    self.open.push(b.to_mesh());
                    Shape::Solid(a)
                }
            },
            (Some(one), None) | (None, Some(one)) => Shape::Solid(one),
            (None, None) => Shape::None,
        };
        Ok(self)
    }

    fn finish(self) -> Vec<Mesh> {
        let mut meshes = self.open;
        match self.solid {
            Shape::None => {}
            Shape::Mesh(mesh) => meshes.push(mesh),
            Shape::Solid(solid) => meshes.push(solid.to_mesh()),
        }
        meshes
    }
}

impl Shape {
    fn into_solid(self, open: &mut Vec<Mesh>) -> Option<Box<Solid>> {
        match self {
            Self::None => None,
            Self::Solid(solid) => Some(solid),
            Self::Mesh(mesh) => match Solid::new(&mesh) {
                Ok(solid) => Some(solid.into()),
                Err(error) => {
                    tracing::debug!(%error, "a part under an embossed shape is not united with the others");
                    open.push(mesh);
                    None
                }
            },
        }
    }
}
