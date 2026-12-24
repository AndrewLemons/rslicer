//! What a ray through the pointer hits. The search trees are kept beside the meshes, which know nothing of the screen.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};

use rslicer_mesh::Mesh;
use rslicer_model::SharedMesh;
use rslicer_render::{Bvh, Hit, Ray};

type Trees = HashMap<u64, (Weak<Mesh>, Arc<Bvh>)>;

static TREES: LazyLock<Mutex<Trees>> = LazyLock::new(Mutex::default);

/// Builds the tree of a mesh. Import does it on a worker so that the first click does not.
pub fn warm(mesh: &SharedMesh) {
    tree(mesh);
}

fn tree(mesh: &SharedMesh) -> Arc<Bvh> {
    let known = |trees: &Trees| trees.get(&mesh.version()).map(|(_, tree)| tree.clone());
    if let Some(tree) = known(&TREES.lock().unwrap_or_else(PoisonError::into_inner)) {
        return tree;
    }
    // Without the lock, since it takes a while for large meshes.
    let tree = Arc::new(Bvh::build(mesh.vertices(), mesh.triangles()));
    let mut trees = TREES.lock().unwrap_or_else(PoisonError::into_inner);
    // Trees go when their mesh has gone, undo history included.
    trees.retain(|_, (mesh, _)| mesh.strong_count() > 0);
    trees.insert(mesh.version(), (Arc::downgrade(mesh.mesh()), tree.clone()));
    tree
}

/// First triangle under `ray`, which is in the mesh's own space.
pub fn cast(mesh: &SharedMesh, ray: &Ray) -> Option<Hit> {
    tree(mesh).cast(mesh.vertices(), mesh.triangles(), ray)
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;

    #[test]
    fn finds_the_near_side() {
        let mesh = SharedMesh::new(rslicer_mesh::shapes::cuboid(10.0, 10.0, 10.0));
        let ray = Ray { origin: Vec3::new(5.0, 4.0, 30.0), direction: Vec3::NEG_Z };
        assert!((cast(&mesh, &ray).unwrap().t - 20.0).abs() < 1e-4);
        let beside = Ray { origin: Vec3::new(50.0, 4.0, 30.0), direction: Vec3::NEG_Z };
        assert!(cast(&mesh, &beside).is_none());
    }
}
