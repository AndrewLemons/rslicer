//! What operations on areas leave behind. A file of its own, as it counts all memory of the process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};

use rslicer_geometry::{AreaOps, MultiPolygon, Point, Polygon, Rect};

struct Counting;

static LIVE: AtomicIsize = AtomicIsize::new(0);

// SAFETY: everything is passed on to the allocator of the system.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size() as isize, Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static HEAP: Counting = Counting;

/// Squares of 1 mm whose corners touch, which takes the general arrangement.
fn islands(count: i32) -> MultiPolygon {
    let side = f64::from(count).sqrt() as i32;
    let square = |i: i32| {
        let (x, y) = (i % side, i / side);
        let corner = |x, y| Point::new(x * 100_000, y * 100_000);
        let x = 2 * x + y % 2;
        Polygon::from(Rect::new(corner(x, y), corner(x + 1, y + 1)))
    };
    (0..side * side).map(square).collect::<Vec<_>>().merged()
}

#[test]
fn a_large_layer_does_not_stay_in_memory() {
    let before = LIVE.load(Relaxed);
    let layer = islands(40_000);
    assert!(layer.points().len() > 100_000);
    drop(layer.offset(-20_000.0));
    drop(layer.offset(30_000.0));
    drop(layer.union(&layer.offset(-20_000.0)));
    drop(layer.simplify(100.0));
    drop(layer);
    let left = LIVE.load(Relaxed) - before;
    assert!(left < 4_000_000, "{left} bytes are left over");

    // Buffers of a usual size wait for the next layer.
    let layer = islands(400);
    drop(layer.offset(30_000.0));
    let kept = LIVE.load(Relaxed);
    drop(layer.offset(30_000.0));
    assert_eq!(LIVE.load(Relaxed), kept);
    assert!(kept - before > 100_000);
}
