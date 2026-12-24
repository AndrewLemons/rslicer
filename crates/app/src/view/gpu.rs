//! Geometry on its way to the GPU. Uploads run on workers, so that a large model never stalls a frame.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Weak};

use rslicer_mesh::{Mesh, Paint, State};
use rslicer_model::{Shared, SharedMesh};
use rslicer_render::{ColorMode, GpuMesh, GpuToolpath, Toolpath, UploadError};

/// A value being made by a worker.
pub(super) enum Slot<T> {
    Pending(Receiver<Option<T>>),
    Ready(T),
    /// Not tried again. Says whether the user still has to hear of it.
    Failed {
        is_news: bool,
    },
}

impl<T: Send + 'static> Slot<T> {
    pub fn start(
        ctx: &egui::Context,
        make: impl FnOnce() -> Result<T, UploadError> + Send + 'static,
    ) -> Self {
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        rayon::spawn(move || {
            // A panic that leaves a rayon thread would end the process.
            let made = match catch_unwind(AssertUnwindSafe(make)) {
                Ok(Ok(value)) => Some(value),
                Ok(Err(error)) => {
                    tracing::error!(%error, "an upload failed");
                    None
                }
                Err(_) => {
                    tracing::error!("an upload panicked");
                    None
                }
            };
            _ = sender.send(made);
            ctx.request_repaint();
        });
        Self::Pending(receiver)
    }

    /// As of the last [`Self::get`].
    pub fn ready(&self) -> Option<&T> {
        if let Self::Ready(value) = self { Some(value) } else { None }
    }

    pub fn get(&mut self) -> Option<&T> {
        if let Self::Pending(receiver) = self
            && let Ok(made) = receiver.try_recv()
        {
            *self = made.map_or(Self::Failed { is_news: true }, Self::Ready);
        }
        self.ready()
    }

    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Pending(_))
    }

    /// Whether it failed, once.
    pub fn take_failure(&mut self) -> bool {
        if let Self::Failed { is_news } = self { std::mem::take(is_news) } else { false }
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
            let make = move || GpuMesh::new(&device, source.vertices(), source.triangles()).map(Arc::new);
            (Arc::downgrade(mesh), Slot::start(ctx, make))
        });
        entry.1.get().cloned()
    }

    /// Whether the mesh can only be shown as something simpler.
    pub fn has_failed(&self, mesh: &Arc<Mesh>) -> bool {
        self.meshes.get(&(Arc::as_ptr(mesh) as usize)).is_some_and(|m| matches!(m.1, Slot::Failed { .. }))
    }

    /// Whether a mesh failed since the last time.
    pub fn take_failure(&mut self) -> bool {
        self.meshes.values_mut().fold(false, |any, (_, slot)| slot.take_failure() | any)
    }

    /// Frees meshes that are gone. The weak reference keeps their address from being reused until then.
    pub fn sweep(&mut self) {
        self.meshes.retain(|_, (mesh, _)| mesh.strong_count() > 0);
    }

    pub fn is_settled(&mut self) -> bool {
        self.meshes.values_mut().all(|(_, slot)| slot.get().is_some() || !slot.is_pending())
    }

    pub fn memory(&mut self) -> u64 {
        self.meshes.values_mut().filter_map(|(_, slot)| slot.get().map(|m| m.memory())).sum()
    }
}

type Skins = Vec<(State, Arc<GpuMesh>)>;

/// Painted parts of surfaces, by the versions of the mesh and of the paint. Those not asked for between two sweeps go.
#[derive(Default)]
pub struct SkinCache {
    skins: HashMap<(u64, u64), (bool, Slot<Skins>)>,
}

impl SkinCache {
    pub fn get(
        &mut self,
        device: &wgpu::Device,
        ctx: &egui::Context,
        mesh: &SharedMesh,
        paint: &Shared<Paint>,
    ) -> &[(State, Arc<GpuMesh>)] {
        if paint.is_empty() {
            return &[];
        }
        let entry = self.skins.entry((mesh.version(), paint.version())).or_insert_with(|| {
            let (device, mesh, paint) = (device.clone(), mesh.mesh().clone(), paint.clone());
            let make = move || {
                let patches = paint.patches(&mesh).into_iter();
                let upload = |patch: rslicer_mesh::Patch| {
                    let skin = GpuMesh::new(&device, patch.mesh.vertices(), patch.mesh.triangles())?;
                    Ok((patch.state, Arc::new(skin)))
                };
                patches.map(upload).collect()
            };
            (true, Slot::start(ctx, make))
        });
        entry.0 = true;
        entry.1.get().map(Vec::as_slice).unwrap_or_default()
    }

    pub fn sweep(&mut self) {
        self.skins.retain(|_, (is_used, _)| std::mem::take(is_used));
    }

    pub fn is_settled(&mut self) -> bool {
        self.skins.values_mut().all(|(_, slot)| slot.get().is_some() || !slot.is_pending())
    }

    /// Whether paint failed since the last time.
    pub fn take_failure(&mut self) -> bool {
        self.skins.values_mut().fold(false, |any, (_, slot)| slot.take_failure() | any)
    }

    pub fn memory(&mut self) -> u64 {
        let skins = self.skins.values_mut().filter_map(|(_, slot)| slot.get()).flatten();
        skins.map(|(_, mesh)| mesh.memory()).sum()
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
                let made = match base {
                    Some(base) => base.recolored(&device, mode),
                    None => GpuToolpath::new(&device, path, mode),
                };
                made.map(Arc::new)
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
        self.coming.as_ref().is_none_or(|(_, _, slot)| !slot.is_pending())
    }

    /// Whether the toolpath failed since the last time.
    pub fn take_failure(&mut self) -> bool {
        self.coming.as_mut().is_some_and(|(_, _, slot)| slot.take_failure())
    }

    pub fn memory(&self) -> u64 {
        self.shown.as_ref().map_or(0, |p| p.memory())
    }
}

/// Keeps errors of the graphics card that no one waits for from ending the program. Returns whether there were any, for the
/// one who shows them.
pub(super) fn survive_errors(device: &wgpu::Device) -> Arc<AtomicBool> {
    let seen = Arc::new(AtomicBool::new(false));
    let any = seen.clone();
    device.on_uncaptured_error(Arc::new(move |error| {
        // Those would be mistakes in our own drawing, which developers should notice.
        assert!(!(cfg!(debug_assertions) && matches!(error, wgpu::Error::Validation { .. })), "{error}");
        // The same is likely to happen in every frame from now on.
        if !any.swap(true, Ordering::Relaxed) {
            tracing::error!(%error, "the graphics card reported an error");
        }
    }));
    seen
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn settle<T: Send + 'static>(mut slot: Slot<T>) -> Slot<T> {
        let start = Instant::now();
        while slot.get().is_none() && slot.is_pending() {
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::yield_now();
        }
        slot
    }

    #[test]
    fn failed_uploads_are_told_once() {
        let ctx = egui::Context::default();
        let error = UploadError { bytes: 1 << 30, reason: "no room".into() };
        // Without the net the second one ends the process.
        let slots = [
            settle(Slot::<u8>::start(&ctx, move || Err(error))),
            settle(Slot::<u8>::start(&ctx, || panic!("on purpose"))),
        ];
        for mut slot in slots {
            assert!(slot.get().is_none());
            assert!(slot.take_failure());
            assert!(!slot.take_failure());
        }
        assert_eq!(settle(Slot::start(&ctx, || Ok(5))).ready(), Some(&5));
    }

    #[test]
    fn a_failed_mesh_is_told_from_one_that_is_coming() {
        let [failed, coming] = [1.0, 2.0].map(|size| Arc::new(rslicer_mesh::shapes::cuboid(size, 1.0, 1.0)));
        let mut cache = MeshCache::default();
        let mut add = |mesh: &Arc<Mesh>, slot| {
            cache.meshes.insert(Arc::as_ptr(mesh) as usize, (Arc::downgrade(mesh), slot));
        };
        add(&failed, Slot::Failed { is_news: true });
        let (_sender, receiver) = channel();
        add(&coming, Slot::Pending(receiver));
        assert!(cache.has_failed(&failed) && !cache.has_failed(&coming));
        assert!(!cache.is_settled());
        cache.meshes.remove(&(Arc::as_ptr(&coming) as usize));
        assert!(cache.is_settled(), "nothing waits for a mesh that will not come");
        assert!(cache.take_failure() && !cache.take_failure());
        // A new try is possible once the mesh was gone.
        drop(failed);
        cache.sweep();
        assert!(cache.meshes.is_empty());
    }
}
