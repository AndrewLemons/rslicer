use std::sync::Mutex;

use rslicer_config::{DynamicConfig, FloatOrPercent, keys};
use rslicer_geometry::glam::{DAffine3, DVec3};
use rslicer_model::{PartKind, SeamModifier};

use super::*;
use crate::seams::all_seams;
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
    Arc::make_mut(&mut snapshot.config).set(keys::LINE_WIDTH_OUTER_WALL, FloatOrPercent::Value(0.5));
    assert_eq!(run(&snapshot).1, [(0, Step::Walls), (1, Step::Walls)]);

    // Seams are placed long after walls.
    let mut parts = snapshot.objects[0].parts.to_vec();
    parts[0].seams.edit().set(0, ENFORCED);
    snapshot.objects[0].parts = parts.into();
    assert_eq!(run(&snapshot).1, []);
}

/// How well the surface can be seen is kept for seams, but not for those in another place.
#[test]
fn seams_move_with_their_setting() {
    use rslicer_config::enums::SeamPosition;

    let session = Session::new(Keep::Latest);
    let mut snapshot = plate(vec![cube(50.0)]);
    let mut seen = Vec::new();
    for position in
        [SeamPosition::Aligned, SeamPosition::Aligned, SeamPosition::Back, SeamPosition::AlignedBack]
    {
        Arc::make_mut(&mut snapshot.config).set(keys::SEAM_POSITION, position);
        let start =
            |session: &Session| session.start(snapshot.clone(), Step::Gcode, Arc::new(())).wait().unwrap();
        let (kept, fresh) = (start(&session), start(&Session::new(Keep::Nothing)));
        let ops = |sliced: &Slicing| -> Vec<_> {
            sliced.print.as_ref().unwrap().layers.iter().map(|layer| layer.ops.clone()).collect()
        };
        assert_eq!(ops(&kept), ops(&fresh), "{position:?}");
        assert!(fresh.objects[0].visibility.is_none(), "nothing needs it any more");
        seen.push(kept.objects[0].visibility.clone().unwrap());
        assert!(seen.last().unwrap().is_for(position));
    }
    assert!(Arc::ptr_eq(&seen[0], &seen[1]));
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
    config.set(keys::SUPPORT_ENABLED, true);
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
    Arc::make_mut(&mut snapshot.config).set(keys::BED_EXCLUDED_AREA, area.into());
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
fn equal_objects_share_seams_unless_they_have_zones() {
    let seams_of = |objects: Vec<Object>| {
        let session = Session::new(Keep::Nothing);
        let result = session.start(plate(objects), Step::Walls, Arc::new(())).wait().unwrap();
        let of_object = |o: &SlicedObject| Finished {
            context: Arc::new(o.context.clone()),
            layers: o.layers.clone(),
            visibility: None,
        };
        let finished: Vec<Finished> = result.objects.iter().map(of_object).collect();
        all_seams(&Job::default(), &finished, &result.plate.objects).unwrap()
    };
    let seams = seams_of(vec![cube(50.0), cube(70.0)]);
    assert!(Arc::ptr_eq(&seams[0], &seams[1]));

    // What is wrong with a zone is said of each object.
    let mut zoned = [cube(50.0), cube(70.0)];
    for object in &mut zoned {
        let mut zone = object.parts[0].clone();
        zone.kind = PartKind::Seam(SeamModifier::Blocked);
        object.parts = [object.parts[0].clone(), zone].into();
    }
    let seams = seams_of(zoned.into());
    assert!(!Arc::ptr_eq(&seams[0], &seams[1]));
}

#[test]
fn too_much_memory_is_a_reason_of_its_own() {
    let mut session = Session::new(Keep::Latest);
    let snapshot = plate(vec![cube(50.0)]);
    let walls = |sliced: Slicing| sliced.objects[0].layers.walls.clone().unwrap();
    let first = walls(session.start(snapshot.clone(), Step::Walls, Arc::new(())).wait().unwrap());
    session.budget = Some(Budget::new(1));
    let mut large = cube(50.0);
    large.parts = [Part::new(cuboid(DVec3::ZERO, DVec3::splat(40.0)))].into();
    let large = plate(vec![large]);
    let failure = session.start(large, Step::Gcode, Arc::new(())).wait().unwrap_err();
    assert_eq!(failure, Failure::Memory(OutOfMemory { budget: Budget::new(1), foreseen: None }));
    assert!(failure.to_string().contains("simpler model"), "{failure}");
    assert!(lock(&session.made).is_empty(), "what is kept would be in the way of the next job");
    session.budget = None;
    let again = walls(session.start(snapshot, Step::Walls, Arc::new(())).wait().unwrap());
    assert_eq!(first, again);
}

#[test]
fn a_new_job_cancels_the_last_one() {
    let session = Session::new(Keep::Latest);
    let snapshot = plate(vec![cube(50.0)]);
    let first = session.start(snapshot.clone(), Step::Walls, Arc::new(()));
    let second = session.start(snapshot, Step::Walls, Arc::new(()));
    assert!(second.wait().is_ok());
    // It may have been done before it was canceled.
    assert!(matches!(first.wait(), Err(Failure::Canceled) | Ok(_)));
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
    assert_eq!(failure.to_string(), "The object is not entirely on the plate.");
}

/// The nozzle touches the bed there to find out whether filament has wrapped around it.
#[test]
fn the_place_to_look_for_clumps_stays_free() {
    let mut snapshot = plate(vec![cube(50.0)]);
    let config = Arc::make_mut(&mut snapshot.config);
    let corners = [(40.0, 40.0), (52.0, 40.0), (52.0, 60.0), (40.0, 60.0)];
    let area = corners.map(rslicer_geometry::glam::DVec2::from).to_vec();
    config.set(keys::CLUMPING_DETECTION_EXCLUDED_AREA, area.into());
    let is_in_the_way = |snapshot: &Snapshot| {
        let (_, problems) = crate::check(snapshot).unwrap_or_else(|problems| panic!("{problems:?}"));
        problems.iter().any(|p| p.is_error() && p.reason == crate::Reason::InExcludedArea)
    };
    assert!(!is_in_the_way(&snapshot));
    Arc::make_mut(&mut snapshot.config).set(keys::CLUMPING_DETECTION_ENABLED, true);
    assert!(is_in_the_way(&snapshot));
}

#[test]
fn says_which_seam_zones_do_little() {
    use rslicer_model::{PartKind, SeamModifier};
    use rslicer_print::{Warning, ZoneTrouble};
    let zone = |name: &str, kind, from: DVec3, to: DVec3| Part {
        name: name.into(),
        kind: PartKind::Seam(kind),
        ..Part::new(cuboid(from, to))
    };
    let troubles = |zones: Vec<Part>| -> Vec<(String, ZoneTrouble)> {
        let mut object = cube(50.0);
        object.parts = object.parts.iter().cloned().chain(zones).collect();
        let slicing = slice(&plate(vec![object])).unwrap();
        let of_zone = |w: &Warning| match w {
            Warning::SeamZone { name, trouble, .. } => Some((name.to_string(), *trouble)),
            _ => None,
        };
        slicing.warnings.iter().filter_map(of_zone).collect()
    };
    let everywhere = [DVec3::splat(-1.0), DVec3::splat(5.0)];
    let corner = zone("corner", SeamModifier::Left, DVec3::splat(-1.0), DVec3::new(1.0, 1.0, 5.0));
    assert_eq!(troubles(vec![corner.clone()]), []);
    let away = zone("away", SeamModifier::Neutral, DVec3::splat(20.0), DVec3::splat(21.0));
    let around = zone("around", SeamModifier::Center, everywhere[0], everywhere[1]);
    let across = zone("across", SeamModifier::Right, DVec3::new(-1.0, 1.0, -1.0), DVec3::new(5.0, 3.0, 5.0));
    let block = zone("block", SeamModifier::Blocked, everywhere[0], everywhere[1]);
    let expected = |name: &str, trouble| (name.to_owned(), trouble);
    assert_eq!(troubles(vec![away]), [expected("away", ZoneTrouble::Unreached)]);
    assert_eq!(troubles(vec![around]), [expected("around", ZoneTrouble::AllAround)]);
    assert_eq!(troubles(vec![across]), [expected("across", ZoneTrouble::ManyPlaces)]);
    assert_eq!(troubles(vec![block.clone()]), [expected("block", ZoneTrouble::BlocksAll)]);
    // Zones that come first count more.
    let open = zone("open", SeamModifier::Neutral, everywhere[0], everywhere[1]);
    assert_eq!(troubles(vec![open, block]), []);
}

/// Two cubes of different filaments, and a tower at a place on a bed of 200 mm.
fn with_tower(at: [f64; 2]) -> Snapshot {
    let mut red = cube(20.0);
    let mut config = DynamicConfig::default();
    config.set(keys::FILAMENT_FOR_OBJECT, 2);
    red.config = config.into();
    let mut snapshot = plate(vec![cube(50.0), red]);
    let config = Arc::make_mut(&mut snapshot.config);
    let corners = [(0.0, 0.0), (200.0, 0.0), (200.0, 200.0), (0.0, 200.0)];
    config.set(keys::BED_PRINTABLE_AREA, corners.map(rslicer_geometry::glam::DVec2::from).to_vec().into());
    config.set(keys::MATERIAL_DIAMETER, vec![1.75; 2].into());
    config.set(keys::PROJECT_FLUSH_VOLUMES, vec![0.0, 70.0, 70.0, 0.0].into());
    config.set(keys::MULTI_MATERIAL_SINGLE_EXTRUDER, true);
    config.set(keys::OUTPUT_RELATIVE_EXTRUSION, true);
    config.set(keys::PRIME_TOWER_ENABLED, true);
    config.set(keys::PRIME_TOWER_WIDTH, 30.0);
    config.set(keys::SKIRT_LOOPS, 0);
    config.set(keys::PROJECT_PRIME_TOWER_X, vec![at[0]].into());
    config.set(keys::PROJECT_PRIME_TOWER_Y, vec![at[1]].into());
    snapshot
}

fn slice(snapshot: &Snapshot) -> Result<Slicing, Failure> {
    Session::new(Keep::Nothing).start(snapshot.clone(), Step::Gcode, Arc::new(())).wait()
}

#[test]
fn prints_the_tower_that_it_expects() {
    let mut snapshot = with_tower([100.0, 100.0]);
    // Each plate has its own position.
    Arc::make_mut(&mut snapshot.config).set(keys::PROJECT_PRIME_TOWER_X, vec![10.0, 120.0].into());
    snapshot.about.plate_number = 2;
    let sliced = slice(&snapshot).unwrap();
    let about_tower = |p: &&Problem| p.setting.as_ref().is_none_or(|s| s.to_string().contains("tower"));
    assert_eq!(sliced.problems.iter().find(about_tower), None);
    let shape = &sliced.tower.as_ref().unwrap().shape;
    let bounds = shape.footprint.bounds();
    assert!(bounds.min.to_mm().x > 100.0, "{:?}", bounds.min.to_mm());
    let expected = sliced.plate.expected_tower().unwrap().unwrap();
    assert!((expected.width - shape.width).abs() < 1e-6 && expected.depth + 1e-6 >= shape.depth);
    let print = sliced.print.unwrap();
    let mut file = Vec::new();
    print.write("", &mut file).unwrap();
    let file = String::from_utf8(file).unwrap();
    assert!(file.contains("; wipe_tower_x = 120\n"));
    assert!(file.contains("Prime tower"));
}

#[test]
fn a_tower_needs_room() {
    use crate::tower::Overlap;
    let reasons = |snapshot: &Snapshot| match slice(snapshot) {
        Err(Failure::Problems(problems)) => {
            problems.into_iter().filter(Problem::is_error).map(|p| (p.object, p.reason)).collect()
        }
        other => panic!("{:?}", other.map(|s| s.problems)),
    };
    let on_cube: Vec<_> = reasons(&with_tower([45.0, 45.0]));
    assert_eq!(on_cube, [(Some(0), Reason::TowerOverlap(Overlap::Object))]);
    let guessed = crate::check(&with_tower([45.0, 45.0])).unwrap().1;
    assert!(guessed.iter().any(|p| p.object == Some(0) && !p.is_error()), "{guessed:?}");
    assert_eq!(reasons(&with_tower([190.0, 100.0])), [(None, Reason::TowerOffBed)]);
    let mut narrow = with_tower([100.0, 100.0]);
    Arc::make_mut(&mut narrow.config).set(keys::PRIME_TOWER_WIDTH, 2.0);
    assert!(matches!(reasons(&narrow)[..], [(None, Reason::Tower(_))]));
}

#[test]
fn a_tower_makes_room() {
    for at in [[45.0, 45.0], [190.0, 100.0], [15.0, 220.0]] {
        let mut snapshot = with_tower(at);
        let to = crate::make_room_for_tower(&mut snapshot, 5.0).unwrap();
        assert!(slice(&snapshot).is_ok(), "{at:?} {to:?}");
        assert_eq!(crate::make_room_for_tower(&mut snapshot, 5.0), None);
    }
}

/// A frame around the tower has the tower in its hull, but not in its way.
#[test]
fn a_tower_may_stand_inside_of_an_object() {
    let mut snapshot = with_tower([80.0, 80.0]);
    let bar = |x: f64, y: f64, w: f64, d: f64| {
        Part::new(cuboid(DVec3::new(x, y, 0.0), DVec3::new(x + w, y + d, 2.0)))
    };
    let parts = [
        bar(0.0, 0.0, 120.0, 4.0),
        bar(0.0, 116.0, 120.0, 4.0),
        bar(0.0, 0.0, 4.0, 120.0),
        bar(116.0, 0.0, 4.0, 120.0),
    ];
    snapshot.objects[0].parts = parts.into();
    snapshot.objects[0].instances = vec![DAffine3::from_translation(DVec3::new(40.0, 40.0, 0.0))];
    snapshot.objects[1].instances = vec![DAffine3::from_translation(DVec3::new(10.0, 10.0, 0.0))];
    assert!(slice(&snapshot).unwrap().tower.is_some());
}

/// The nozzle must not go down to a low tower beside something high.
#[test]
fn a_low_tower_needs_more_room() {
    let kept = |z_other: f64, x: f64| {
        let mut snapshot = with_tower([100.0, 100.0]);
        let config = Arc::make_mut(&mut snapshot.config);
        config.set(keys::PRIME_TOWER_SKIP_SPARSE_LAYERS, true);
        let tall = Part::new(cuboid(DVec3::ZERO, DVec3::new(4.0, 4.0, z_other)));
        snapshot.objects[0].parts = [tall].into();
        snapshot.objects[0].instances = vec![DAffine3::from_translation(DVec3::new(x, 100.0, 0.0))];
        snapshot.objects[0].config = {
            let mut config = DynamicConfig::default();
            // A change far above the last one of the cubes.
            config.set(keys::FILAMENT_FOR_TOP_SURFACE, 2);
            config.into()
        };
        let sliced = slice(&snapshot).unwrap();
        sliced.problems.iter().any(|p| p.reason == Reason::TowerKeptWhole)
    };
    assert!(kept(20.0, 92.0));
    assert!(!kept(20.0, 20.0));
}

/// Only slicing tells how wide automatic brims get.
#[test]
fn the_toolhead_needs_room_for_what_only_slicing_finds() {
    use rslicer_config::enums::{BrimType, PrintSequence};
    let tower = |x: f64| Object {
        parts: [Part::new(cuboid(DVec3::ZERO, DVec3::new(6.0, 6.0, 60.0)))].into(),
        ..cube(x)
    };
    let missing = |brim, gap: f64| {
        let mut snapshot = plate(vec![tower(50.0), tower(56.0 + gap)]);
        let config = Arc::make_mut(&mut snapshot.config);
        config.set(keys::SEQUENCE_MODE, PrintSequence::ByObject);
        config.set(keys::CLEARANCE_RADIUS, 20.0);
        config.set(keys::CLEARANCE_HEIGHT_TO_ROD, 100.0);
        config.set(keys::CLEARANCE_HEIGHT_TO_LID, 100.0);
        config.set(keys::SKIRT_LOOPS, 0);
        config.set(keys::BRIM_TYPE, brim);
        assert!(!crate::check(&snapshot).unwrap().1.iter().any(Problem::is_error));
        match slice(&snapshot) {
            Err(Failure::Problems(problems)) => match problems[0].reason {
                Reason::TooCloseInTurn { earlier: 0, missing } => missing,
                ref other => panic!("{other:?}"),
            },
            other => other.map(|_| 0.0).unwrap(),
        }
    };
    assert_eq!(missing(BrimType::None, 21.0), 0.0);
    let brim = missing(BrimType::Auto, 21.0);
    assert!((3.0..18.0).contains(&brim), "{brim}");
    assert_eq!(missing(BrimType::Auto, 21.0 + brim), 0.0);
}

fn on_bed(size: f64) -> Snapshot {
    let mut snapshot = plate(vec![cube(50.0)]);
    let config = Arc::make_mut(&mut snapshot.config);
    let corners = [(0.0, 0.0), (size, 0.0), (size, size), (0.0, size)];
    config.set(keys::BED_PRINTABLE_AREA, corners.map(rslicer_geometry::glam::DVec2::from).to_vec().into());
    config.set(keys::SKIRT_LOOPS, 0);
    config.set(keys::BRIM_TYPE, rslicer_config::enums::BrimType::None);
    snapshot
}

fn problem_of(sliced: Result<Slicing, Failure>) -> Option<Problem> {
    match sliced {
        Ok(_) => None,
        Err(Failure::Problems(mut problems)) => {
            assert!(problems[0].is_error());
            Some(problems.swap_remove(0))
        }
        Err(other) => panic!("{other:?}"),
    }
}

/// Many settings move what is printed. Whatever they do, a print that leaves the bed has no result.
#[test]
fn nothing_is_printed_beside_the_bed() {
    let with = |key: &str, value: &str| {
        let mut snapshot = on_bed(200.0);
        // On a post, near the edge.
        snapshot.objects[0].parts = [
            Part::new(cuboid(DVec3::ZERO, DVec3::new(6.0, 6.0, 5.0))),
            Part::new(cuboid(DVec3::new(0.0, 0.0, 4.0), DVec3::new(24.0, 24.0, 6.0))),
        ]
        .into();
        snapshot.objects[0].instances = vec![DAffine3::from_translation(DVec3::new(170.0, 50.0, 0.0))];
        let config = Arc::make_mut(&mut snapshot.config);
        config.set(keys::SUPPORT_ENABLED, true);
        config.set(keys::SUPPORT_TYPE, rslicer_config::enums::SupportType::NormalAuto);
        config.set(keys::RAFT_FIRST_LAYER_EXPANSION, 0.0);
        config.set(keys::RAFT_EXPANSION, 0.0);
        config.set_orca_text(rslicer_config::OptionId::from_orca_name(key).unwrap(), value).unwrap();
        problem_of(slice(&snapshot))
    };
    assert_eq!(with("support_expansion", "0"), None);
    let problem = with("support_expansion", "12").unwrap();
    let Reason::PathOutside { feature: Some(_), beyond, x, .. } = problem.reason else {
        panic!("{problem:?}")
    };
    assert!(beyond > 5.0 && (x - 200.0 - beyond).abs() < 1.0, "{beyond} {x}");

    // Too large to slice at all.
    let grown = |key: &str, value: &str| {
        let mut snapshot = on_bed(200.0);
        let config = Arc::make_mut(&mut snapshot.config);
        config.set(keys::RAFT_LAYERS, 2);
        config.set_orca_text(rslicer_config::OptionId::from_orca_name(key).unwrap(), value).unwrap();
        crate::check(&snapshot).unwrap().1.into_iter().find(|p| p.reason == Reason::GrownOffBed)
    };
    assert_eq!(grown("raft_first_layer_expansion", "5"), None);
    for (key, value) in [("raft_first_layer_expansion", "95"), ("xy_contour_compensation", "95")] {
        let problem = grown(key, value).unwrap();
        assert!(
            problem.is_error() && problem.setting.is_some_and(|id| id.orca_name() == Some(key)),
            "{problem:?}"
        );
    }
}

/// What the G-code at the start takes off the height for a kind of plate counts too.
#[test]
fn the_first_layer_is_above_a_textured_plate() {
    let with = |height: f64, model: &str| {
        let mut snapshot = on_bed(200.0);
        let config = Arc::make_mut(&mut snapshot.config);
        config.set(keys::BOOKKEEPING_PRINTER_MODEL, model.into());
        config.set(keys::LAYER_FIRST_LAYER_HEIGHT, height);
        config.set(keys::GCODE_START, "G28\nG29.1 Z{-0.04} ; textured\nG92 E0".into());
        let problem = match slice(&snapshot) {
            Ok(sliced) => sliced.problems.into_iter().find(|p| matches!(p.reason, Reason::BelowBed { .. })),
            Err(Failure::Problems(found)) => found.into_iter().find(|p| p.is_error()),
            Err(failure) => panic!("{failure}"),
        };
        problem.map(|p| (p.is_error(), p.reason))
    };
    let below = |z, is_error| Some((is_error, Reason::BelowBed { z, offset: -0.04 }));
    assert_eq!(with(0.2, "Bambu Lab P1S"), None);
    assert_eq!(with(0.08, "Bambu Lab P1S"), below(0.04, false));
    assert_eq!(with(0.04, "Bambu Lab P1S"), below(0.0, true));
    assert_eq!(with(0.08, "Voron"), None);
}

/// The same moves on printers that have less room.
#[test]
fn finished_moves_are_compared_with_all_of_the_printer() {
    use rslicer_geometry::glam::DVec2;
    let mut snapshot = on_bed(200.0);
    // The vendors know what is beside their beds.
    let config = Arc::make_mut(&mut snapshot.config);
    config.set(keys::GCODE_START, "G28\nG1 X-30 Y265 Z5 F9000\nG1 X-3 E5\nG92 E0".into());
    config.set(keys::GCODE_END, "G1 X-30 Y265 F9000".into());
    let sliced = slice(&snapshot).unwrap();
    let layers = &sliced.print.as_ref().unwrap().layers;
    let found = |change: &dyn Fn(&mut DynamicConfig)| {
        let mut plate = (*sliced.plate).clone();
        change(Arc::make_mut(&mut plate.config));
        crate::outside::find_outside(&plate, layers).map(|p| p.reason)
    };
    let area = |from: f64, to: f64| {
        let corners = [(from, from), (to, from), (to, to), (from, to)];
        corners.map(DVec2::from).to_vec()
    };
    assert_eq!(found(&|_| {}), None);
    // The cube is from 50 to 54.
    assert_eq!(found(&|c| c.set(keys::BED_PRINTABLE_AREA, area(0.0, 54.0).into())), None);
    let small = found(&|c| c.set(keys::BED_PRINTABLE_AREA, area(0.0, 53.0).into()));
    assert!(matches!(small, Some(Reason::PathOutside { .. })), "{small:?}");
    let low = found(&|c| c.set(keys::BED_PRINTABLE_HEIGHT, 3.0));
    let Some(Reason::PathOutside { beyond, z, .. }) = low else { panic!("{low:?}") };
    assert!((beyond - 1.0).abs() < 0.03 && (z - 4.0).abs() < 0.03, "{beyond} {z}");
    assert_eq!(found(&|c| c.set(keys::BED_EXCLUDED_AREA, area(54.0, 60.0).into())), None);
    let kept = found(&|c| c.set(keys::BED_EXCLUDED_AREA, area(53.0, 60.0).into()));
    assert!(matches!(kept, Some(Reason::PathInExcludedArea { .. })), "{kept:?}");
    // The outline of a small thing within an area that is much larger than it.
    let within = found(&|c| c.set(keys::BED_EXCLUDED_AREA, area(30.0, 80.0).into()));
    assert!(matches!(within, Some(Reason::PathInExcludedArea { .. })), "{within:?}");
}

/// The outlines that are printed count, not those of the models.
#[test]
fn compensation_needs_room_when_printed_one_by_one() {
    use rslicer_config::enums::PrintSequence;
    let missing = |gap: f64, growth: f64| {
        let tall = [Part::new(cuboid(DVec3::ZERO, DVec3::new(20.0, 20.0, 60.0)))];
        let object = |x: f64| Object { parts: tall.clone().into(), ..cube(x) };
        let mut snapshot = on_bed(400.0);
        snapshot.objects = vec![object(100.0), object(120.0 + gap)];
        let config = Arc::make_mut(&mut snapshot.config);
        config.set(keys::SEQUENCE_MODE, PrintSequence::ByObject);
        config.set(keys::CLEARANCE_RADIUS, 18.0);
        config.set(keys::CLEARANCE_HEIGHT_TO_ROD, 200.0);
        config.set(keys::CLEARANCE_HEIGHT_TO_LID, 200.0);
        config.set(keys::XY_COMPENSATION_CONTOUR, growth);
        let problems = crate::check(&snapshot).unwrap().1;
        problems.iter().find_map(|p| match p.reason {
            Reason::TooCloseInTurn { missing, .. } => Some(missing.round()),
            _ => None,
        })
    };
    assert_eq!(missing(20.0, 0.0), None);
    let far = missing(20.0, 45.0).unwrap();
    assert!((85.0..95.0).contains(&far), "{far}");
    assert_eq!(missing(110.0, 45.0), None);
}
