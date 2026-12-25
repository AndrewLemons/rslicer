//! Slices a plate with thousands of holes, which once took gigabytes: a table of all ways between the pieces of one solid
//! surface grows with the square of the number of holes. And stops when a plate needs more memory than it may have.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use rslicer_config::{Step, keys};
use rslicer_engine::memory::{Budget, used};
use rslicer_engine::{Failure, Keep, Object, Part, Session, Slicing, Snapshot};
use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::{Mesh, shapes};
use rslicer_presets::{Catalog, Choice, Kind, Library};

/// Holes along each side.
const SIDE: u16 = 60;
/// From one to the next, in mm.
const PITCH: f32 = 3.0;
/// It takes about 200 MB. The table alone took 3700 for each thread.
const MOST_MEMORY: usize = 600_000_000;
/// It takes about one second.
const MOST_TIME: Duration = Duration::from_secs(30);

/// Refuses to go beyond the limit, so that a relapse ends the test before it takes the memory.
struct Limited;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: everything is passed on to the allocator of the system, or refused. `realloc` and `alloc_zeroed` are the default
// ones, made of these two.
unsafe impl GlobalAlloc for Limited {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
        if live > MOST_MEMORY {
            LIVE.fetch_sub(layout.size(), Relaxed);
            return null_mut();
        }
        PEAK.fetch_max(live, Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static HEAP: Limited = Limited;

/// A plate with square holes, made of one closed surface. `height` in mm.
fn plate(height: f32) -> Mesh {
    let mut triangles: Vec<[Vec3; 3]> = Vec::new();
    let mut quad = |[a, b, c, d]: [Vec3; 4]| triangles.extend([[a, b, c], [a, c, d]]);
    let corners = |x: f32, y: f32, size: f32| [(x, y), (x + size, y), (x + size, y + size), (x, y + size)];
    let at = |(x, y): (f32, f32), z: f32| Vec3::new(x, y, z);
    for column in 0..SIDE {
        for row in 0..SIDE {
            let (x, y) = (f32::from(column) * PITCH, f32::from(row) * PITCH);
            let (outer, hole) = (corners(x, y, PITCH), corners(x + 1.0, y + 1.0, PITCH - 2.0));
            let is_border = [row == 0, column + 1 == SIDE, row + 1 == SIDE, column == 0];
            for i in 0..4 {
                let (a, b, c, d) = (outer[i], outer[(i + 1) % 4], hole[(i + 1) % 4], hole[i]);
                quad([at(a, height), at(b, height), at(c, height), at(d, height)]);
                quad([at(d, 0.0), at(c, 0.0), at(b, 0.0), at(a, 0.0)]);
                quad([at(d, height), at(c, height), at(c, 0.0), at(d, 0.0)]);
                if is_border[i] {
                    quad([at(a, 0.0), at(b, 0.0), at(b, height), at(a, height)]);
                }
            }
        }
    }
    Mesh::from_soup(&triangles).unwrap()
}

fn snapshot(mesh: Mesh) -> Snapshot {
    let catalog = Catalog::new(Library::embedded());
    let choose = |kind, name| -> Choice { catalog.find(kind, name).unwrap().preset().unwrap().into() };
    let mut selection = catalog.start(choose(Kind::Printer, "Bambu Lab P1S 0.4 nozzle")).unwrap();
    selection.process = choose(Kind::Process, "0.20mm Standard @BBL X1C");
    selection.filaments[0] = choose(Kind::Filament, "Bambu PLA Basic @BBL P1S 0.4 nozzle");
    let place = DAffine3::from_translation(DVec3::new(40.0, 40.0, 0.0));
    let parts = vec![Part::new(Arc::new(mesh))].into();
    let object = Object { parts, instances: vec![place], ..Object::default() };
    let mut config = selection.full_config();
    // Leaves room for lines between the holes.
    config.set(keys::WALL_LOOPS, 1);
    let config = Arc::new(config);
    Snapshot { objects: vec![object], config, ..Snapshot::default() }
}

fn slice(session: &Session, snapshot: &Snapshot) -> Result<Slicing, Failure> {
    session.start(snapshot.clone(), Step::Gcode, Arc::new(())).wait()
}

#[test]
fn thousands_of_holes_need_little_memory_and_time() {
    let snapshot = snapshot(plate(1.0));
    let start = Instant::now();
    let sliced = slice(&Session::new(Keep::Nothing), &snapshot).unwrap();
    assert!(sliced.print.is_some());
    let (time, peak) = (start.elapsed(), PEAK.load(Relaxed) / 1_000_000);
    eprintln!("{time:.1?}, {peak} MB");
    assert!(time < MOST_TIME, "{time:?}");
}

#[test]
fn stops_at_its_budget_and_goes_on() {
    /// Less than the plate takes.
    const ROOM: u64 = 60_000_000;
    let (large, small) = (snapshot(plate(1.0)), snapshot(shapes::cuboid(10.0, 10.0, 2.0)));
    // What is set up only once is not a leak.
    slice(&Session::new(Keep::Nothing), &small).unwrap();
    let session = Session::new(Keep::Latest).with_budget(Budget::new(used().unwrap() + ROOM));
    let before = LIVE.load(Relaxed);
    let left = [(); 8].map(|()| {
        let Failure::Memory(reason) = slice(&session, &large).unwrap_err() else { panic!("another failure") };
        assert_eq!(reason.foreseen, None);
        LIVE.load(Relaxed).saturating_sub(before)
    });
    // Threads keep up to 7 MB of room to work in, now more and now less, but it does not add up.
    assert!(left.iter().all(|&bytes| bytes < 15_000_000), "{left:?} bytes are left over");
    assert!(slice(&session, &small).unwrap().print.is_some());
}

#[test]
fn foresees_that_a_plate_is_hopeless() {
    // It has 1000 layers, of which some are cut to see that.
    let large = snapshot(plate(200.0));
    let session = Session::new(Keep::Nothing).with_budget(Budget::new(MOST_MEMORY as u64));
    let start = Instant::now();
    let Failure::Memory(reason) = slice(&session, &large).unwrap_err() else { panic!("another failure") };
    assert!(reason.foreseen.is_some_and(|bytes| bytes > MOST_MEMORY as u64), "{reason:?}");
    assert!(start.elapsed() < MOST_TIME);
}
