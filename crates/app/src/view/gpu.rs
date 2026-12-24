//! Geometry on its way to the GPU. Uploads run on workers, so that a large model never stalls a frame.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Weak};

use rslicer_render::{ColorMode, GpuMesh, GpuToolpath, Toolpath};

use crate::engine::Mesh;

/// A value being made by a worker.
enum Slot<T> {
    Pending(Receiver<T>),
    Ready(T),
}

impl<T: Send + 'static> Slot<T> {
    fn start(ctx: &egui::Context, make: impl FnOnce() -> T + Send + 'static) -> Self {
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        rayon::spawn(move || {
            _ = sender.send(make());
            ctx.request_repaint();
        });
        Self::Pending(receiver)
    }

    fn get(&mut self) -> Option<&T> {
        if let Self::Pending(receiver) = self
            && let Ok(value) = receiver.try_recv()
        {
            *self = Self::Ready(value);
        }
        if let Self::Ready(value) = self { Some(value) } else { None }
    }
}

/// GPU copies of the document's meshes. Each goes when the last user of its mesh does, undo history included.
#[derive(Default)]
pub struct MeshCache {
    meshes: HashMap<usize, (Weak<Mesh>, Slot<Arc<GpuMesh>>)>,
}

impl MeshCache {
    pub fn get(
        &mut self,
        device: &wgpu::Device,
        ctx: &egui::Context,
        mesh: &Arc<Mesh>,
    ) -> Option<Arc<GpuMesh>> {
        let entry = self.meshes.entry(Arc::as_ptr(mesh) as usize).or_insert_with(|| {
            let (device, source) = (device.clone(), mesh.clone());
            let make = move || Arc::new(GpuMesh::new(&device, source.vertices(), source.triangles()));
            (Arc::downgrade(mesh), Slot::start(ctx, make))
        });
        entry.1.get().cloned()
    }

    /// Frees meshes that are gone. The weak reference keeps their address from being reused until then.
    pub fn sweep(&mut self) {
        self.meshes.retain(|_, (mesh, _)| mesh.strong_count() > 0);
    }

    pub fn is_settled(&mut self) -> bool {
        self.meshes.values_mut().all(|(_, slot)| slot.get().is_some())
    }

    pub fn memory(&mut self) -> u64 {
        self.meshes.values_mut().filter_map(|(_, slot)| slot.get().map(|m| m.memory())).sum()
    }
}

/// The toolpath on show. While a new one or another colouring is prepared, the old one stays.
#[derive(Default)]
pub struct PathCache {
    shown: Option<Arc<GpuToolpath>>,
    coming: Option<(usize, ColorMode, Slot<Arc<GpuToolpath>>)>,
}

impl PathCache {
    pub fn get(
        &mut self,
        device: &wgpu::Device,
        ctx: &egui::Context,
        path: &Arc<Toolpath>,
        mode: ColorMode,
    ) -> Option<Arc<GpuToolpath>> {
        let key = Arc::as_ptr(path) as usize;
        if let Some((_, _, slot)) = &mut self.coming
            && let Some(ready) = slot.get()
        {
            self.shown = Some(ready.clone());
            self.coming = None;
        }
        let same = |shown: &Arc<GpuToolpath>| Arc::ptr_eq(shown.source(), path);
        let current = self.shown.as_ref().is_some_and(|s| same(s) && s.mode() == mode);
        let expected = self.coming.as_ref().is_some_and(|(k, m, _)| *k == key && *m == mode);
        if !current && !expected {
            let (device, path) = (device.clone(), path.clone());
            let base = self.shown.clone().filter(same);
            let make = move || {
                Arc::new(match base {
                    Some(base) => base.recolored(&device, mode),
                    None => GpuToolpath::new(&device, path, mode),
                })
            };
            self.coming = Some((key, mode, Slot::start(ctx, make)));
        }
        self.shown.clone().filter(same)
    }

    pub fn shown(&self) -> Option<&Arc<GpuToolpath>> {
        self.shown.as_ref()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_settled(&self) -> bool {
        self.coming.is_none()
    }

    pub fn memory(&self) -> u64 {
        self.shown.as_ref().map_or(0, |p| p.memory())
    }
}
