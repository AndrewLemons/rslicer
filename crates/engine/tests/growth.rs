//! Notices work that grows faster than the model, like a look at the whole layer for each of its islands.
//!
//! Such work makes arrangements and indices of the same outlines over and over, so the number of points in them tells, on any
//! machine and however busy it is. A clock would not. Each shape is sliced with a number of parts and with four times as many.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Once};

use rslicer_config::{DynamicConfig, Step, enums::SupportType, keys};
use rslicer_engine::{Keep, Object, Part, Session, Snapshot};
use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::Mesh;
use rslicer_presets::{Catalog, Choice, Kind, Library};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

/// Adds up what `rslicer-clipper` says about its work.
struct Counting;

static POINTS: AtomicU64 = AtomicU64::new(0);

impl Visit for Counting {
    fn record_u64(&mut self, _: &Field, value: u64) {
        POINTS.fetch_add(value, Relaxed);
    }

    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

impl Subscriber for Counting {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == "rslicer_clipper::work"
    }

    fn event(&self, event: &Event<'_>) {
        event.record(&mut Self);
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

/// The count is of the whole process.
static ALONE: Mutex<()> = Mutex::new(());

fn config() -> DynamicConfig {
    let catalog = Catalog::new(Library::embedded());
    let choose = |kind, name| -> Choice { catalog.find(kind, name).unwrap().preset().unwrap().into() };
    let mut selection = catalog.start(choose(Kind::Printer, "Bambu Lab P1S 0.4 nozzle")).unwrap();
    selection.process = choose(Kind::Process, "0.20mm Standard @BBL X1C");
    selection.filaments[0] = choose(Kind::Filament, "Bambu PLA Basic @BBL P1S 0.4 nozzle");
    selection.full_config()
}

/// Points looked at to slice a model.
fn work(triangles: &[[Vec3; 3]], config: &Arc<DynamicConfig>) -> u64 {
    let mesh = Arc::new(Mesh::from_soup(triangles).unwrap());
    let place = DAffine3::from_translation(DVec3::new(60.0, 60.0, 0.0));
    let object = Object { parts: vec![Part::new(mesh)].into(), instances: vec![place], ..Object::default() };
    let snapshot = Snapshot { objects: vec![object], config: config.clone(), ..Snapshot::default() };
    let before = POINTS.load(Relaxed);
    let sliced = Session::new(Keep::Nothing).start(snapshot, Step::Gcode, Arc::new(())).wait().unwrap();
    assert!(sliced.print.is_some());
    POINTS.load(Relaxed) - before
}

/// How much more work four times as many parts are.
fn growth(shape: impl Fn(u16) -> Vec<[Vec3; 3]>, side: u16, config: DynamicConfig) -> f64 {
    static START: Once = Once::new();
    START.call_once(|| tracing::subscriber::set_global_default(Counting).unwrap());
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let config = Arc::new(config);
    let [few, many] = [side, 2 * side].map(|side| work(&shape(side), &config));
    let growth = many as f64 / few as f64;
    println!("{few} and {many} points: {growth:.2}");
    growth
}

fn quad([a, b, c, d]: [Vec3; 4]) -> [[Vec3; 3]; 2] {
    [[a, b, c], [a, c, d]]
}

/// A plate with a peak or a pit in every square millimeter, with `side * side` of them.
fn rough(side: u16) -> Vec<[Vec3; 3]> {
    let height = |x: u16, y: u16| {
        let mut h = u32::from(x) * 7919 + u32::from(y) * 104_729;
        h = (h ^ (h >> 7)).wrapping_mul(2_654_435_761);
        2.0 + (h >> 16) as f32 / 65_536.0 * 2.0
    };
    let mut out = Vec::new();
    let at =
        |x: u16, y: u16, up: bool| Vec3::new(f32::from(x), f32::from(y), if up { height(x, y) } else { 0.0 });
    for x in 0..side {
        for y in 0..side {
            out.extend(quad([(x, y), (x + 1, y), (x + 1, y + 1), (x, y + 1)].map(|(x, y)| at(x, y, true))));
            out.extend(quad([(x, y), (x, y + 1), (x + 1, y + 1), (x + 1, y)].map(|(x, y)| at(x, y, false))));
        }
    }
    for i in 0..side {
        let n = side;
        for [(x, y), (u, v)] in
            [[(i, 0), (i + 1, 0)], [(i + 1, n), (i, n)], [(0, i + 1), (0, i)], [(n, i), (n, i + 1)]]
        {
            out.extend(quad([at(x, y, false), at(u, v, false), at(u, v, true), at(x, y, true)]));
        }
    }
    out
}

/// Boxes given by two corners.
fn boxes(corners: impl IntoIterator<Item = [Vec3; 2]>) -> Vec<[Vec3; 3]> {
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let one = |[low, high]: [Vec3; 2]| {
        let corner = move |i: u8| {
            let axis = |axis: usize| if i >> axis & 1 == 1 { high[axis] } else { low[axis] };
            Vec3::from([0, 1, 2].map(axis))
        };
        quads.into_iter().flat_map(move |q: [u8; 4]| quad(q.map(corner)))
    };
    corners.into_iter().flat_map(one).collect()
}

/// A grid of bars, which leaves `side * side` holes.
fn holes(side: u16) -> Vec<[Vec3; 3]> {
    let length = f32::from(side) * 4.0 + 1.5;
    let bars = (0..=side).flat_map(|i| {
        let at = f32::from(i) * 4.0;
        [
            [Vec3::new(at, 0.0, 0.0), Vec3::new(at + 1.5, length, 1.6)],
            [Vec3::new(0.0, at, 0.0), Vec3::new(length, at + 1.5, 1.6)],
        ]
    });
    boxes(bars)
}

/// `side * side` tables with one leg each.
fn tables(side: u16) -> Vec<[Vec3; 3]> {
    let all =
        (0..side).flat_map(|x| (0..side).map(move |y| Vec3::new(f32::from(x), f32::from(y), 0.0) * 7.0));
    boxes(all.flat_map(|at| {
        [
            [at + Vec3::new(2.0, 2.0, 0.0), at + Vec3::new(4.0, 4.0, 4.1)],
            [at + Vec3::new(0.0, 0.0, 4.0), at + Vec3::new(6.0, 6.0, 5.0)],
        ]
    }))
}

/// A plate that stands on `side * side` feet and has as many bumps.
fn relief(side: u16) -> Vec<[Vec3; 3]> {
    let length = f32::from(side) * 2.2;
    let plate = [Vec3::new(0.0, 0.0, 1.0), Vec3::new(length, length, 2.0)];
    let places = (0..side).flat_map(|x| (0..side).map(move |y| [x, y].map(|i| f32::from(i) * 2.2 + 0.5)));
    boxes(places.map(|[x, y]| [Vec3::new(x, y, 0.0), Vec3::new(x + 1.2, y + 1.2, 3.0)]).chain([plate]))
}

#[test]
fn work_on_rough_surfaces_grows_with_their_size() {
    let growth = growth(rough, 12, config());
    assert!(growth < LIMIT, "{growth}");
}

#[test]
fn work_on_plates_grows_with_their_holes() {
    let growth = growth(holes, 8, config());
    assert!(growth < LIMIT, "{growth}");
}

#[test]
fn work_on_solid_surfaces_grows_with_their_details() {
    let growth = growth(relief, 12, config());
    assert!(growth < LIMIT, "{growth}");
}

#[test]
fn work_on_supports_grows_with_what_they_hold() {
    for kind in [SupportType::TreeAuto, SupportType::NormalAuto] {
        let mut config = config();
        config.set(keys::ENABLE_SUPPORT, true);
        config.set(keys::SUPPORT_TYPE, kind);
        let growth = growth(tables, 4, config);
        assert!(growth < LIMIT, "{kind:?}: {growth}");
    }
}

/// A bit more than four, as there is less edge for the area.
const LIMIT: f64 = 4.7;
