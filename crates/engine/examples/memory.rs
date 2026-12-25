//! Finds the outline of models as an arrangement does, slices them over and over, and says what the heap holds meanwhile
//! and after everything is dropped:
//! memory <settings.gcode> <repeat> <model file | blob:n>...
//!
//! `BUDGET_GB` limits the memory. With `KEEP_NOTHING` set, results go as soon as no step needs them, as on the command line. The settings are those at the end of the G-code. `blob:n` is a rippled ball of `4 * n²` triangles. Start it through
//! `tools/capped.py`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs::File;
use std::io::BufReader;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use rslicer_config::{Step, files};
use rslicer_engine::memory::{Budget, used};
use rslicer_engine::{Keep, Object, Observer, Part, Session, Snapshot};
use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::{Mesh, Monitor, project, shapes};
use rslicer_print::{ObjectContext, ObjectLayers};

/// Counts what is in use, which the system's numbers do not tell: freed memory may stay with the process.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: everything is passed on to the allocator of the system.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        PEAK.fetch_max(LIVE.fetch_add(layout.size(), Relaxed) + layout.size(), Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(at, layout) }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let live = LIVE.fetch_add(size, Relaxed) + size;
        PEAK.fetch_max(live - layout.size(), Relaxed);
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static HEAP: Counting = Counting;

fn read(name: &str) -> Mesh {
    let Some(n) = name.strip_prefix("blob:") else {
        let contents = rslicer_formats::read(name.as_ref(), Default::default()).unwrap();
        return match contents {
            rslicer_formats::Contents::Scene(scene) => (**scene.objects[0].parts[0].mesh.mesh()).clone(),
            _ => panic!("{name} is not a plain model"),
        };
    };
    let (mut vertices, triangles) = shapes::sphere(50.0, 2 * n.parse::<usize>().unwrap()).into_parts();
    for v in &mut vertices {
        *v *= 1.0 + 0.03 * (v.x * 0.5).sin() * (v.y * 0.4).cos() * (v.z * 0.6).sin();
    }
    Mesh::new(vertices, triangles).unwrap()
}

/// Says what is alive after each step.
struct Steps(Instant);

impl Observer for Steps {
    fn output(&self, _: &ObjectContext, step: Step, _: &ObjectLayers) {
        let time = self.0.elapsed().as_secs_f64();
        println!(
            "  {step:?}: {time:.2} s, {:.0} MB, peak {:.0} MB",
            mb(LIVE.load(Relaxed)),
            mb(PEAK.load(Relaxed))
        );
    }

    fn progress(&self, step: Step, _: f32) {
        if step > Step::Support {
            println!(
                "  {step:?} goes on: {:.0} MB, peak {:.0} MB",
                mb(LIVE.load(Relaxed)),
                mb(PEAK.load(Relaxed))
            );
        }
    }
}

fn mb(bytes: usize) -> f64 {
    bytes as f64 / 1e6
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [settings, repeat, models @ ..] = &args[..] else {
        panic!("usage: memory <settings.gcode> <repeat> <model file | blob:n>...")
    };
    let (config, _) = files::from_gcode(BufReader::new(File::open(settings).unwrap())).unwrap();
    let config = Arc::new(config);
    let keep = if std::env::var_os("KEEP_NOTHING").is_some() { Keep::Nothing } else { Keep::Latest };
    let budget = std::env::var("BUDGET_GB")
        .map_or(Budget::UNLIMITED, |gb| Budget::new((gb.parse::<f64>().unwrap() * 1e9) as u64));
    for name in models {
        let mesh = read(name);
        println!("{name}: {mesh:?}");
        let low = mesh.bounds().min.z;
        let placed = mesh.translated(DVec3::Z * -f64::from(low)).unwrap();
        drop(mesh);
        let mesh = Arc::new(placed);
        let middle = mesh.bounds().center() * Vec3::new(1.0, 1.0, 0.0);
        let before = LIVE.load(Relaxed);
        PEAK.store(before, Relaxed);
        let start = Instant::now();
        drop(project(&mesh, &DAffine3::IDENTITY, Monitor::NONE).unwrap());
        println!(
            "{:.3} s for the outline, at most {:.0} MB more than the mesh, {:.1} MB left over",
            start.elapsed().as_secs_f64(),
            mb(PEAK.load(Relaxed) - before),
            mb(LIVE.load(Relaxed)) - mb(before)
        );
        for _ in 0..repeat.parse().unwrap() {
            let place = DAffine3::from_translation(DVec3::new(128.0, 128.0, 0.0) - middle.as_dvec3());
            let part = Part::new(mesh.clone());
            let object = Object { parts: vec![part].into(), instances: vec![place], ..Object::default() };
            let snapshot = Snapshot { objects: vec![object], config: config.clone(), ..Snapshot::default() };
            let session = Session::new(keep).with_budget(budget);
            PEAK.store(LIVE.load(Relaxed), Relaxed);
            let start = Instant::now();
            let sliced = session.start(snapshot, Step::Gcode, Arc::new(Steps(start))).wait();
            if let Err(failure) = &sliced {
                println!("  {failure}");
            }
            let seconds = start.elapsed().as_secs_f64();
            let result = LIVE.load(Relaxed);
            drop((sliced, session));
            println!(
                "{seconds:.3} s, at most {:.0} MB, {:.0} MB with the result, {:.1} MB left over, footprint {:.0} MB",
                mb(PEAK.load(Relaxed)),
                mb(result),
                mb(LIVE.load(Relaxed)) - mb(before),
                mb(used().unwrap_or(0) as usize)
            );
        }
    }
}
