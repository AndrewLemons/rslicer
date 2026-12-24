//! What the heap holds at most while large meshes are worked on.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use rslicer_geometry::glam::DAffine3;
use rslicer_mesh::*;

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: everything is passed on to the allocator of the system. `realloc` is the default one, made of these two.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        PEAK.fetch_max(LIVE.fetch_add(layout.size(), Relaxed) + layout.size(), Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static HEAP: Counting = Counting;

/// In MB, beyond what is held already.
fn peak<T>(work: impl FnOnce() -> T) -> usize {
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    drop(work());
    (PEAK.load(Relaxed) - before) / 1_000_000
}

/// One test, since everything in the process counts.
#[test]
fn large_meshes_need_little_working_memory() {
    let ball = shapes::sphere(50.0, 1000);
    assert!(ball.triangles().len() > 990_000);
    // The exact one takes 290, which grows with the mesh.
    let hull = peak(|| ball.convex_hull());
    let outline = peak(|| project(&ball, &DAffine3::IDENTITY, Monitor::NONE).unwrap());
    let count = ball.triangles().len();
    let (vertices, triangles) = ball.into_parts();
    let scattered = (0..count).map(|i| triangles[i * 7919 % count]).collect();
    let scattered = Mesh::new(vertices, scattered).unwrap();
    let scattered = peak(|| project(&scattered, &DAffine3::IDENTITY, Monitor::NONE).unwrap());
    eprintln!("hull {hull} MB, outline {outline} MB, of scattered triangles {scattered} MB");
    assert!(hull < 150);
    // Both take 180 by way of slabs.
    assert!(outline < 40);
    assert!(scattered < 80);
}
