//! Times what happens while a user types a text or drags it over a model:
//! `cargo run --profile fast -p rslicer-emboss --example bench [font file]`

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use rslicer_emboss::*;
use rslicer_geometry::glam::{DAffine3, DVec3};
use rslicer_mesh::{Mesh, Monitor, shapes};

/// Counts the memory in use and its peak.
struct Counting;

static USED: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: passes everything on to the system's allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let used = USED.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(used, Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        USED.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn main() {
    let default =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../ui/assets/fonts/AtkinsonHyperlegibleNext-Regular.ttf");
    let path = std::env::args().nth(1).unwrap_or_else(|| default.to_owned());
    let font = Font::open(Path::new(&path), 0, &[]).expect("a font");
    time("find the system fonts", 1, || Fonts::system().families().len());

    let label = "Rslicer 2026";
    let long = ["The quick brown fox jumps over the lazy dog."; 8].join("\n");
    let style = TextStyle { size: 8.0, ..TextStyle::default() };
    let text = |text: &str| lay_out(&font, text, &style, TEXT_TOLERANCE).unwrap().drawing;
    time("lay out a label", 20, || text(label));
    time("lay out 8 lines", 20, || text(&long));

    let bumpy = |sides: usize| {
        // A ball with waves, so that nothing is regular.
        let ball = shapes::sphere(40.0, sides);
        let wave = |v: &rslicer_geometry::glam::Vec3| {
            *v * (1.0 + 0.01 * ((v.x * 0.9).sin() + (v.y * 0.7).cos() + (v.z * 0.8).sin()))
        };
        Mesh::new(ball.vertices().iter().map(wave).collect(), ball.triangles().to_vec()).expect("a mesh")
    };
    for sides in [320, 1000] {
        let mesh = Arc::new(bumpy(sides));
        println!("\nmodel with {} triangles", mesh.triangles().len());
        let part = || (mesh.clone(), DAffine3::IDENTITY);
        let other =
            || (Arc::new(shapes::cuboid(30.0, 30.0, 30.0)), DAffine3::from_translation(DVec3::splat(15.0)));
        time("prepare one part", 3, || Surface::new([part()], Monitor::NONE).expect("a surface"));
        time("prepare two overlapping parts", 3, || {
            Surface::new([part(), other()], Monitor::NONE).expect("a surface")
        });
        let surface = Surface::new([part()], Monitor::NONE).expect("a surface");
        let ray = |i: f64| surface.hit(DVec3::new(100.0, i, 5.0), DVec3::NEG_X).expect("a hit");
        time("first hit, with the index", 1, || ray(0.0));
        time("hit under the mouse", 1000, || ray(1.0));
        let at = place::on_surface(&ray(0.0));
        for (name, content) in [("label", text(label)), ("8 lines", text(&long))] {
            for (kind, per_glyph, on_surface) in [
                ("flat", false, false),
                ("letters", true, false),
                ("surface", false, true),
                ("letters on surface", true, true),
            ] {
                let how = Emboss { per_glyph, on_surface, ..Emboss::default() };
                let run = || emboss(&content, &how, Some((&surface, &at)), Monitor::NONE).expect("a solid");
                let triangles = run().triangles().len();
                time(&format!("{name}: {kind} ({triangles} triangles)"), 10, run);
            }
        }
    }
}

/// Prints the median time of some runs and the most memory that one needs.
fn time<T>(what: &str, runs: usize, mut run: impl FnMut() -> T) {
    let before = USED.load(Relaxed);
    PEAK.store(before, Relaxed);
    let mut times: Vec<f64> = (0..runs)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(run());
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    times.sort_by(f64::total_cmp);
    let memory = PEAK.load(Relaxed).saturating_sub(before) as f64 / 1e6;
    println!("{what:<48} {:9.3} ms {memory:8.1} MB", times[runs / 2]);
}
