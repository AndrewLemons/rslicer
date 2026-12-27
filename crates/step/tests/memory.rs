//! Proves that a small file cannot make the reader use much memory or time, by counting every allocation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::time::Instant;

use rslicer_mesh::Monitor;
use rslicer_step::{Quality, Step, StepError};

#[path = "suite/writer/mod.rs"]
mod writer;
use writer::{O, P, Writer, X, Z};

struct Counter;

static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    /// What this thread has not told the others yet. Otherwise they would mostly wait for each other to count.
    static OWN: Cell<isize> = const { Cell::new(0) };
}

fn count(change: isize) {
    let change = OWN.try_with(|own| {
        let sum = own.get() + change;
        let is_much = sum.unsigned_abs() >= 64 << 10;
        own.set(if is_much { 0 } else { sum });
        if is_much { sum } else { 0 }
    });
    // Threads that are ending do not count.
    if let Ok(change) = change
        && change != 0
    {
        PEAK.fetch_max(LIVE.fetch_add(change, Relaxed) + change, Relaxed);
    }
}

// SAFETY: everything is passed on to the allocator of the system as it is.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        // SAFETY: the caller keeps the rules of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        // SAFETY: the caller keeps the rules of `dealloc`.
        unsafe { System.dealloc(at, layout) }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(size as isize);
        count(-(layout.size() as isize));
        // SAFETY: the caller keeps the rules of `realloc`.
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static COUNTER: Counter = Counter;

/// A small file, in bytes.
const SMALL: usize = 5 << 20;
/// What reading it may take.
const MOST: usize = 1000 << 20;

/// The same item many times in a list.
fn many(id: usize, count: usize) -> String {
    let mut text = format!("#{id},").repeat(count);
    text.pop();
    text
}

fn with(make: impl FnOnce(&mut Writer) -> Vec<usize>) -> String {
    let mut w = Writer::default();
    let items = make(&mut w);
    let context = w.context(None);
    w.product("part", &items, context);
    w.file()
}

/// A whole sphere or the like without any edges.
fn whole(w: &mut Writer, keyword: &str, rest: &str) -> usize {
    let frame = w.frame(O, Z, X);
    let surface = w.surface(keyword, frame, rest);
    w.face(surface, true, &[]);
    w.solid()
}

fn spline(w: &mut Writer, points: &[P], count: usize) -> usize {
    let points: Vec<usize> = points.iter().map(|p| w.point(*p)).collect();
    let list: Vec<usize> = (0..count).map(|i| points[i % points.len()]).collect();
    w.add(format!(
        "B_SPLINE_CURVE_WITH_KNOTS('',1,({}),.U.,.F.,.F.,({}2),({}),.U.)",
        writer::refs(&list),
        "2,".to_owned() + &"1,".repeat(count - 2),
        (0..count).map(|i| format!("{i}.")).collect::<Vec<_>>().join(",")
    ))
}

fn files() -> Vec<(&'static str, String)> {
    let raw = |body: &str| format!("ISO-10303-21;HEADER;ENDSEC;DATA;{body}ENDSEC;END-ISO-10303-21;");
    vec![
        ("large sphere", with(|w| vec![whole(w, "SPHERICAL_SURFACE", ",900000.")])),
        ("large spheres", with(|w| (0..1000).map(|_| whole(w, "SPHERICAL_SURFACE", ",900000.")).collect())),
        (
            "the same solid",
            with(|w| {
                let solid = whole(w, "TOROIDAL_SURFACE", ",100.,20.");
                let shell = solid - 1;
                (0..50_000).map(|_| w.add(format!("MANIFOLD_SOLID_BREP('',#{shell})"))).collect()
            }),
        ),
        (
            "the same face",
            with(|w| {
                let solid = whole(w, "BLOB", "");
                let face = solid - 2;
                let shell = w.add(format!("CLOSED_SHELL('',({}))", many(face, 100_000)));
                (0..40_000).map(|_| w.add(format!("MANIFOLD_SOLID_BREP('',#{shell})"))).collect()
            }),
        ),
        (
            "large circles",
            with(|w| {
                let frame = w.frame(O, Z, X);
                let plane = w.surface("PLANE", frame, "");
                for _ in 0..8000 {
                    let vertex = w.vertex([900_000.0, 0.0, 0.0]);
                    let circle = w.circle([vertex; 2], O, Z, X, 900_000.0);
                    w.face(plane, true, &[&[(circle, true)]]);
                }
                vec![w.solid()]
            }),
        ),
        (
            "faces with the same long edge",
            with(|w| {
                let points = [[0.0, 0.0, 0.0], [1.0, 0.0, 5.0], [2.0, 1.0, 0.0], [0.0, 1.0, 5.0]];
                let curve = spline(w, &points, 4001);
                let vertex = w.vertex(points[0]);
                let edge = w.edge([vertex; 2], curve);
                let frame = w.frame([1.0, 0.0, 0.0], Z, X);
                let surface = w.surface("CYLINDRICAL_SURFACE", frame, ",1.");
                for _ in 0..10_000 {
                    w.face(surface, true, &[&[(edge, true)]]);
                }
                vec![w.solid()]
            }),
        ),
        (
            "nets of one point",
            with(|w| {
                let point = w.point([1.0, 2.0, 3.0]);
                let row = format!("({})", many(point, 500));
                let net = vec![row; 500].join(",");
                let surface = w.add(format!("QUASI_UNIFORM_SURFACE('',1,1,({net}),.U.,.F.,.F.,.F.)"));
                for _ in 0..500 {
                    w.face(surface, true, &[]);
                    w.solid();
                }
                std::mem::take(&mut w.solids)
            }),
        ),
        (
            "knots",
            with(|w| {
                let p = w.point(O);
                let curve = w.add(format!(
                    "B_SPLINE_CURVE_WITH_KNOTS('',3,(#{p},#{p},#{p},#{p}),.U.,.F.,.F.,(4000000000,4000000000),(0.,1.),.U.)"
                ));
                let vertex = w.vertex(O);
                let edge = w.edge([vertex; 2], curve);
                let frame = w.frame(O, Z, X);
                let plane = w.surface("PLANE", frame, "");
                w.face(plane, true, &[&[(edge, true)]]);
                vec![w.solid()]
            }),
        ),
        (
            "offsets of offsets",
            with(|w| {
                let frame = w.frame(O, Z, X);
                let mut surface = w.surface("TOROIDAL_SURFACE", frame, ",100.,20.");
                let mm =
                    w.add(format!("CARTESIAN_TRANSFORMATION_OPERATOR_3D('','',$,$,#{},1.,$)", frame - 3));
                for _ in 0..7 {
                    surface = w.add(format!("OFFSET_SURFACE('',#{surface},1.,.F.)"));
                    surface = w.add(format!("SURFACE_REPLICA('',#{surface},#{mm})"));
                }
                w.face(surface, true, &[]);
                vec![w.solid()]
            }),
        ),
        (
            "curves of curves",
            with(|w| {
                let mut curve = spline(w, &[O, X], 2);
                for _ in 0..14 {
                    let piece = w.add(format!("COMPOSITE_CURVE_SEGMENT(.CONTINUOUS.,.T.,#{curve})"));
                    curve = w.add(format!("COMPOSITE_CURVE('',({}),.F.)", many(piece, 10)));
                }
                let vertex = w.vertex(O);
                let edge = w.edge([vertex; 2], curve);
                let frame = w.frame(O, Z, X);
                let plane = w.surface("PLANE", frame, "");
                w.face(plane, true, &[&[(edge, true)]]);
                vec![w.solid()]
            }),
        ),
        (
            "tessellated solids in themselves",
            with(|w| {
                let mut solid = w.add("COORDINATES_LIST('',0,())");
                for _ in 0..14 {
                    solid = w.add(format!("TESSELLATED_SOLID('',({}),$)", many(solid, 100)));
                }
                vec![solid]
            }),
        ),
        ("long names in many places", {
            let mut w = Writer::default();
            let block = w.block(O, [1.0; 3]);
            let mm = w.context(None);
            let zero = w.frame(O, Z, X);
            let all: Vec<_> = (0..4).map(|_| w.product(&"n".repeat(500_000), &[block], mm)).collect();
            for level in 0..3 {
                for _ in 0..40 {
                    w.place(all[level + 1], all[level], zero, zero, false);
                }
            }
            w.file()
        }),
        ("representations with the same items", {
            let mut w = Writer::default();
            let block = w.block(O, [1.0; 3]);
            let mm = w.context(None);
            let [_, shape] = w.product("a", &vec![block; 200_000], mm);
            for i in 0..5000 {
                let [_, own] = w.product(&format!("{i}"), &[], mm);
                w.add(format!("SHAPE_REPRESENTATION_RELATIONSHIP('','',#{own},#{})", shape));
            }
            w.file()
        }),
        (
            "holes",
            with(|w| {
                // Many small loops on a cylinder, all at the same place.
                let vertex = w.vertex([10.0, 0.0, 0.0]);
                let curve = spline(w, &[[10.0, 0.0, 0.0], [9.95, 1.0, 0.0], [10.0, 0.0, 1.0]], 4);
                let edge = w.edge([vertex; 2], curve);
                let rims: Vec<usize> = [-50.0, 50.0]
                    .into_iter()
                    .map(|z| {
                        let vertex = w.vertex([10.0, 0.0, z]);
                        w.circle([vertex; 2], [0.0, 0.0, z], Z, X, 10.0)
                    })
                    .collect();
                let frame = w.frame(O, Z, X);
                let surface = w.surface("CYLINDRICAL_SURFACE", frame, ",10.");
                let hole = [(edge, true)];
                let (low, high) = ([(rims[0], true)], [(rims[1], false)]);
                let mut loops: Vec<&[(usize, bool)]> = vec![&low, &high];
                loops.resize(10_000, &hole);
                w.face(surface, true, &loops);
                vec![w.solid()]
            }),
        ),
        ("instances", raw(&"#1=A();".repeat(500_000))),
        ("lists", raw(&format!("#1=A({});", "(".repeat(3_000_000)))),
        ("nothing but the start", raw("#1=").repeat(1000)),
    ]
}

/// One test, as others at the same time would count too.
#[test]
fn small_files_need_little_memory() {
    let only = std::env::var("ONLY").unwrap_or_default();
    for (name, data) in files().into_iter().filter(|(name, _)| name.contains(&only)) {
        assert!(data.len() < SMALL, "{name} is not small: {}", data.len());
        let (before, start) = (LIVE.load(Relaxed), Instant::now());
        PEAK.store(before, Relaxed);
        let result = Step::open(data.as_bytes(), Monitor::NONE)
            .and_then(|step| step.mesh(&Quality::default(), Monitor::NONE));
        let result = match result {
            Ok(model) => {
                let bodies = model.parts.iter().flat_map(|part| &part.bodies);
                let triangles: usize = bodies.map(|body| body.mesh.triangles().len()).sum();
                let first = model.problems.first().map(ToString::to_string);
                format!("{triangles} triangles, {} problems: {first:?}", model.problems.len())
            }
            Err(StepError::Mesh(error)) => panic!("{name}: {error}"),
            Err(error) => error.to_string(),
        };
        let peak = (PEAK.load(Relaxed) - before) as usize;
        println!("{name}: {} KB, {} MB, {:.0?}: {result:.90}", data.len() >> 10, peak >> 20, start.elapsed());
        assert!(peak < MOST && start.elapsed().as_secs() < 120, "{name} takes too much");
    }
}
