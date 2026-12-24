use std::sync::Mutex;

use rslicer_config::{DynamicConfig, FloatOrPercent, keys};
use rslicer_geometry::glam::{DAffine3, DVec3};

use super::*;
use crate::snapshot::{ENFORCED, Object, Part};
use crate::testing::{cuboid, settings};

#[derive(Default)]
struct Log {
    ran: Mutex<Vec<(ObjectId, Step)>>,
    progress: Mutex<Vec<f32>>,
}

impl Observer for Log {
    fn progress(&self, _: Step, total: f32) {
        lock(&self.progress).push(total);
    }

    fn output(&self, object: &ObjectContext, step: Step, layers: &ObjectLayers) {
        assert!(step != Step::Walls || layers.walls.is_some());
        lock(&self.ran).push((object.id, step));
    }
}

impl Log {
    fn steps(&self) -> Vec<(u32, Step)> {
        let mut ran: Vec<_> = std::mem::take(&mut *lock(&self.ran)).iter().map(|(o, s)| (o.0, *s)).collect();
        ran.sort_by_key(|(object, step)| (*object, *step as u8));
        ran
    }
}

fn cube(x: f64) -> Object {
    Object {
        name: "cube".into(),
        parts: [Part::new(cuboid(DVec3::ZERO, DVec3::splat(4.0)))].into(),
        instances: vec![DAffine3::from_translation(DVec3::new(x, 50.0, 0.0))],
        ..Object::default()
    }
}

fn plate(objects: Vec<Object>) -> Snapshot {
    Snapshot { config: settings().into(), objects, ..Snapshot::default() }
}

#[test]
fn only_redoes_what_changed() {
    let session = Session::new(Keep::Latest);
    let log = Arc::new(Log::default());
    let run = |snapshot: &Snapshot| {
        let result = session.start(snapshot.clone(), Step::Walls, log.clone()).wait().unwrap();
        (result, log.steps())
    };
    let taller = {
        let mut object = cube(20.0);
        object.parts = [Part::new(cuboid(DVec3::ZERO, DVec3::splat(5.0)))].into();
        object
    };
    let mut snapshot = plate(vec![cube(50.0), taller]);
    let (first, steps) = run(&snapshot);
    assert_eq!(steps, [(0, Step::Slice), (0, Step::Walls), (1, Step::Slice), (1, Step::Walls)]);
    assert_eq!(first.objects.len(), 2);
    assert_eq!(first.timings.len(), 4);
    let progress = std::mem::take(&mut *lock(&log.progress));
    assert!(progress.is_sorted() && progress.last() == Some(&1.0), "{progress:?}");

    // Moving, and putting the objects in another order.
    snapshot.objects.swap(0, 1);
    snapshot.objects[0].instances[0].translation.x += 5.0;
    let (second, steps) = run(&snapshot);
    assert_eq!(steps, []);
    let walls = |s: &Slicing, i: usize| s.objects[i].layers.walls.clone().unwrap();
    assert!(Arc::ptr_eq(&walls(&first, 0), &walls(&second, 1)));
    assert_eq!(second.objects[1].context.id, ObjectId(1));

    // A setting of walls, for one object.
    let mut config = DynamicConfig::default();
    config.set(keys::WALL_LOOPS, 1);
    snapshot.objects[1].config = config.into();
    let (third, steps) = run(&snapshot);
    assert_eq!(steps, [(1, Step::Walls)]);
    assert_ne!(walls(&second, 1), walls(&third, 1));

    // The result is that of a fresh start.
    let fresh = Session::new(Keep::Latest).start(snapshot.clone(), Step::Walls, Arc::new(())).wait().unwrap();
    assert_eq!(walls(&fresh, 1), walls(&third, 1));

    // A new shape, and settings for everything.
    snapshot.objects[1].parts = [Part::new(cuboid(DVec3::ZERO, DVec3::splat(6.0)))].into();
    assert_eq!(run(&snapshot).1, [(1, Step::Slice), (1, Step::Walls)]);
    Arc::make_mut(&mut snapshot.config).set(keys::OUTER_WALL_LINE_WIDTH, FloatOrPercent::Value(0.5));
    assert_eq!(run(&snapshot).1, [(0, Step::Walls), (1, Step::Walls)]);

    // Seams are placed long after walls.
    let mut parts = snapshot.objects[0].parts.to_vec();
    parts[0].seams.edit().set(0, ENFORCED);
    snapshot.objects[0].parts = parts.into();
    assert_eq!(run(&snapshot).1, []);
}

#[test]
fn fills_what_walls_leave() {
    let mut object = cube(50.0);
    object.parts = [Part::new(cuboid(DVec3::ZERO, DVec3::splat(12.0)))].into();
    let mut snapshot = plate(vec![object]);
    let session = Session::new(Keep::Nothing);
    let run = |snapshot: &Snapshot| {
        let result = session.start(snapshot.clone(), Step::Infill, Arc::new(())).wait().unwrap();
        let layers = result.objects[0].layers.clone();
        assert!(layers.wall_areas.is_none(), "nothing needs them any more");
        layers.fills.unwrap()
    };
    let grid = run(&snapshot);
    assert!(grid.iter().all(|(_, paths)| !paths.is_empty()));
    let pattern = rslicer_config::enums::InfillPattern::Gyroid;
    Arc::make_mut(&mut snapshot.config).set(keys::SPARSE_INFILL_PATTERN, pattern);
    let gyroid = run(&snapshot);
    assert_ne!(grid.as_slice()[30], gyroid.as_slice()[30]);
    assert_eq!(grid.as_slice()[0], gyroid.as_slice()[0]);
}

#[test]
fn support_minds_the_bed_but_not_the_infill() {
    let mut table = cube(50.0);
    table.parts = [
        Part::new(cuboid(DVec3::ZERO, DVec3::new(6.0, 24.0, 10.0))),
        Part::new(cuboid(DVec3::new(0.0, 0.0, 9.0), DVec3::new(24.0, 24.0, 12.0))),
    ]
    .into();
    let mut snapshot = plate(vec![table]);
    let config = Arc::make_mut(&mut snapshot.config);
    config.set(keys::ENABLE_SUPPORT, true);
    config.set(keys::SUPPORT_TYPE, rslicer_config::enums::SupportType::TreeAuto);
    let session = Session::new(Keep::Latest);
    // How much support there is on the bed near the end of the table.
    let run = |snapshot: &Snapshot| {
        let result = session.start(snapshot.clone(), Step::Support, Arc::new(())).wait().unwrap();
        let object = &result.objects[0];
        let support = object.layers.support.clone().unwrap();
        let own = object.layers.islands.as_ref().unwrap()[rslicer_print::LayerId(0)].areas().bounds();
        let far = support[0].islands.bounds().max.x - own.min.x;
        (50.0 + f64::from(far) / rslicer_geometry::UNITS_PER_MM, support)
    };
    let (far, before) = run(&snapshot);
    assert!(far > 74.5, "{far}");

    Arc::make_mut(&mut snapshot.config).set(keys::SPARSE_INFILL_DENSITY, rslicer_config::Percent(40.0));
    assert!(Arc::ptr_eq(&before, &run(&snapshot).1));

    let area = [(74.1, 0.0), (90.0, 0.0), (90.0, 90.0), (74.1, 90.0)];
    let area: Vec<_> = area.map(rslicer_geometry::glam::DVec2::from).to_vec();
    Arc::make_mut(&mut snapshot.config).set(keys::BED_EXCLUDE_AREA, area.into());
    let (far, _) = run(&snapshot);
    assert!(far > 65.0 && far < 74.11, "{far}");
}

#[test]
fn equal_objects_share_results() {
    let log = Arc::new(Log::default());
    let session = Session::new(Keep::Nothing);
    let snapshot = plate(vec![cube(50.0), cube(70.0)]);
    let result = session.start(snapshot, Step::Walls, log.clone()).wait().unwrap();
    assert_eq!(log.steps(), [(0, Step::Slice), (0, Step::Walls)]);
    let [a, b] = &result.objects[..] else { panic!() };
    assert!(Arc::ptr_eq(a.layers.walls.as_ref().unwrap(), b.layers.walls.as_ref().unwrap()));
    assert_eq!((a.context.id, b.context.id), (ObjectId(0), ObjectId(1)));
    assert!(lock(&session.made).is_empty());
}

#[test]
fn a_new_job_cancels_the_last_one() {
    let session = Session::new(Keep::Latest);
    let snapshot = plate(vec![cube(50.0)]);
    let first = session.start(snapshot.clone(), Step::Walls, Arc::new(()));
    let second = session.start(snapshot, Step::Walls, Arc::new(()));
    assert!(second.wait().is_ok());
    // It may have been done before it was cancelled.
    assert!(matches!(first.wait(), Err(Failure::Cancelled) | Ok(_)));
}

#[test]
fn says_what_is_wrong() {
    let session = Session::new(Keep::Latest);
    let run = |snapshot, until| session.start(snapshot, until, Arc::new(())).wait();
    let Err(Failure::Problems(problems)) = run(plate(Vec::new()), Step::Slice) else { panic!() };
    assert_eq!(problems[0].reason, crate::Reason::EmptyPlate);

    struct Bomb;
    impl Observer for Bomb {
        fn output(&self, _: &ObjectContext, _: Step, _: &ObjectLayers) {
            panic!("boom");
        }
    }
    let crash = session.start(plate(vec![cube(50.0)]), Step::Slice, Arc::new(Bomb)).wait();
    assert_eq!(crash.unwrap_err(), Failure::Crashed("boom".into()));
    assert!(run(plate(vec![cube(50.0)]), Step::Slice).is_ok(), "the session goes on");
    let failure = run(plate(vec![cube(-50.0)]), Step::Slice).unwrap_err();
    assert_eq!(failure.to_string(), "The object is not entirely on the bed.");
}
