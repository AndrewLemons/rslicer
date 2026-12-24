//! Booleans on solids, evaluated by the `manifold-rust` crate.
//!
//! Its exact engine decides every contact by symbolic perturbation, so coplanar and touching faces are fine, but it needs
//! manifold input that does not intersect itself. Everything else that is closed goes through its robust engine, which
//! computes the arrangement of all faces in rational arithmetic and takes the winding number as the definition of inside.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use manifold_rust::cancel::CancelToken;
use manifold_rust::manifold::Manifold;
use manifold_rust::types::{BooleanEngine, Error as KernelError, MeshGLP, OpType};
use rslicer_geometry::glam::Vec3;

use crate::error::Operand;
use crate::{Mesh, MeshError, Monitor};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BooleanOp {
    Union,
    /// First minus second.
    Difference,
    Intersection,
}

/// Where a triangle of a result came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub operand: Operand,
    /// The triangle of that mesh which this one is a piece of.
    pub triangle: u32,
}

/// A closed mesh in the form the boolean kernel works on.
///
/// Chain operations on this type rather than on [`Mesh`] when there are several: conversions cost time, and the vertices of
/// intermediate results stay in `f64`.
#[derive(Clone)]
pub struct Solid(Manifold);

impl Solid {
    /// Accepts any mesh that is closed: every edge must be used equally often in both directions. It may consist of several
    /// bodies, intersect itself and have edges shared by more than two triangles. Regions with a winding number of zero or
    /// less count as outside.
    pub fn new(mesh: &Mesh) -> Result<Self, MeshError> {
        Self::import(mesh, false)
    }

    fn import(mesh: &Mesh, traced: bool) -> Result<Self, MeshError> {
        if mesh.is_empty() {
            return Ok(Self(Manifold::empty()));
        }
        let input = MeshGLP::<f32, u32> {
            num_prop: 3,
            vert_properties: mesh.vertices().iter().flat_map(|v| v.to_array()).collect(),
            tri_verts: mesh.triangles().as_flattened().to_vec(),
            // Naming every triangle keeps the kernel from merging faces across them.
            face_id: if traced { (0..mesh.triangles().len() as u32).collect() } else { Vec::new() },
            ..Default::default()
        };
        let solid = guarded(|| Manifold::from_mesh_glp_robust(&input))?;
        match solid.status() {
            KernelError::NoError => Ok(Self(solid)),
            KernelError::NotClosed | KernelError::NotManifold => {
                Err(MeshError::NotClosed { operand: Operand::First })
            }
            other => Err(MeshError::Boolean(other.to_str())),
        }
    }

    pub fn boolean(&self, op: BooleanOp, other: &Self, monitor: Monitor) -> Result<Self, MeshError> {
        let kind = match op {
            BooleanOp::Union => OpType::Add,
            BooleanOp::Difference => OpType::Subtract,
            BooleanOp::Intersection => OpType::Intersect,
        };
        let result = with_token(monitor, |token| {
            guarded(|| self.0.boolean_with_engine_and_token(&other.0, kind, BooleanEngine::Auto, token))
        })?;
        match result.status() {
            KernelError::NoError => Ok(Self(result)),
            KernelError::Cancelled => Err(MeshError::Cancelled),
            other => Err(MeshError::Boolean(other.to_str())),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn volume(&self) -> f64 {
        self.0.volume()
    }

    pub fn to_mesh(&self) -> Mesh {
        from_kernel(&self.0)
    }
}

/// Combines two solids. See [`Solid::new`] for what is accepted; [`repair`](crate::repair()) first if in doubt.
///
/// The result may be empty.
pub fn boolean(op: BooleanOp, first: &Mesh, second: &Mesh, monitor: Monitor) -> Result<Mesh, MeshError> {
    let (first, second) = import_both(first, second, false)?;
    Ok(first.boolean(op, &second, monitor)?.to_mesh())
}

/// Like [`boolean`], and also tells which triangle each triangle of the result is a piece of, to carry over painting and
/// colours. The result has more triangles, since pieces of different triangles are not merged.
pub fn boolean_traced(
    op: BooleanOp,
    first: &Mesh,
    second: &Mesh,
    monitor: Monitor,
) -> Result<(Mesh, Vec<Source>), MeshError> {
    let (a, b) = import_both(first, second, true)?;
    // Identifiers are handed out in order of import.
    let second_id = b.0.get_mesh_glp::<f32, u32>(-1).run_original_id.first().copied();
    let result = a.boolean(op, &b, monitor)?;
    let mesh = result.0.get_mesh_glp::<f32, u32>(-1);
    let mut sources = Vec::with_capacity(mesh.face_id.len());
    for (run, range) in mesh.run_index.windows(2).enumerate() {
        let operand =
            if Some(mesh.run_original_id[run]) == second_id { Operand::Second } else { Operand::First };
        sources.extend(
            mesh.face_id[range[0] as usize / 3..range[1] as usize / 3]
                .iter()
                .map(|&triangle| Source { operand, triangle }),
        );
    }
    Ok((from_kernel(&result.0), sources))
}

/// Dissolves overlaps between the bodies of one mesh, and whatever else is inside it.
// Orca: MeshBoolean.cpp::self_union
pub fn self_union(mesh: &Mesh) -> Result<Mesh, MeshError> {
    let solid = Solid::new(mesh)?;
    if !guarded(|| solid.0.has_self_intersections())? && mesh.stats().bodies <= 1 {
        return Ok(mesh.clone());
    }
    let rebuilt = guarded(|| solid.0.rebuild_solid(manifold_rust::types::WindingRule::Positive))?;
    match rebuilt.status() {
        KernelError::NoError => Ok(from_kernel(&rebuilt)),
        other => Err(MeshError::Boolean(other.to_str())),
    }
}

/// Whether any two triangles of a closed mesh intersect other than along shared edges and vertices.
pub fn intersects_itself(mesh: &Mesh) -> Result<bool, MeshError> {
    let solid = Solid::new(mesh)?;
    guarded(|| solid.0.has_self_intersections())
}

fn import_both(first: &Mesh, second: &Mesh, traced: bool) -> Result<(Solid, Solid), MeshError> {
    let first = Solid::import(first, traced)?;
    let second = Solid::import(second, traced).map_err(|error| match error {
        MeshError::NotClosed { .. } => MeshError::NotClosed { operand: Operand::Second },
        other => other,
    })?;
    Ok((first, second))
}

pub(crate) fn from_kernel(solid: &Manifold) -> Mesh {
    let mesh = solid.get_mesh_glp::<f32, u32>(-1);
    let stride = mesh.num_prop as usize;
    let vertices =
        mesh.vert_properties.chunks_exact(stride.max(3)).map(|v| Vec3::new(v[0], v[1], v[2])).collect();
    Mesh::from_valid(vertices, mesh.tri_verts.as_chunks::<3>().0.to_vec())
}

/// The kernel asserts its own invariants. Whether they hold depends on user data, which must not take the program down.
fn guarded<T>(work: impl FnOnce() -> T) -> Result<T, MeshError> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|_| MeshError::Boolean("the kernel failed on this input"))
}

/// Runs `work` with a token that is cancelled when the monitor asks for it.
fn with_token<T>(
    monitor: Monitor,
    work: impl FnOnce(Option<&CancelToken>) -> Result<T, MeshError>,
) -> Result<T, MeshError> {
    let Some(cancelled) = monitor.cancelled else { return work(None) };
    monitor.check()?;
    let token = CancelToken::new();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            while !done.load(Ordering::Acquire) {
                if cancelled() {
                    token.cancel();
                    return;
                }
                std::thread::park_timeout(Duration::from_millis(10));
            }
        });
        let result = work(Some(&token));
        done.store(true, Ordering::Release);
        watcher.thread().unpark();
        result
    })
}
