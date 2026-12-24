use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rslicer_arrange::*;
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::*;

/// Rounding may bring parts closer by up to a micrometre.
const ROUNDING: f64 = 1e-3;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(DVec2::new(x, y))
}

fn rect(x: f64, y: f64) -> Polygon {
    Rect::new(Point::ZERO, at(x, y)).into()
}

fn item(outline: Polygon) -> Item {
    Item { outline: outline.merged(), height: 20.0, filaments: vec![0], ..Item::default() }
}

fn plate(area: Polygon) -> Plate {
    Plate { area, ..Plate::default() }
}

fn exact() -> Options {
    Options { edge_margin: 0.0, ..Options::default() }
}

/// Starts with one plate and adds more like it.
fn go(plate: &Plate, max: usize, items: &[Item], options: &Options) -> Arrangement {
    arrange(&[], Some(plate), max, items, options, Monitor::NONE).unwrap()
}

struct Random(u64);

impl Random {
    fn next(&mut self, low: f64, high: f64) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        low + (high - low) * ((self.0 >> 11) as f64 / (1u64 << 53) as f64)
    }

    fn below(&mut self, n: usize) -> usize {
        self.next(0.0, n as f64) as usize
    }

    /// A star with random spikes, a bent bar, a frame, or a plain convex shape.
    fn outline(&mut self, size: f64) -> MultiPolygon {
        let turn = Rotation::new(self.next(0.0, 6.0));
        let mut area = match self.below(4) {
            0 => {
                let n = 5 + self.below(12);
                let points = (0..n).map(|i| {
                    let angle = i as f64 * std::f64::consts::TAU / n as f64;
                    Point::from_mm(DVec2::from_angle(angle) * self.next(0.2, 1.0) * size)
                });
                Polygon::from(points.collect::<Vec<_>>()).merged()
            }
            1 => {
                let inner = rect(size, size * self.next(0.3, 0.9));
                rect(size * 1.2, size).difference(&inner)
            }
            2 => {
                let mut inner = rect(size * 0.8, size * 0.8);
                inner.translate(Vector::from_mm(DVec2::splat(size * 0.1)));
                rect(size, size).difference(&inner)
            }
            _ => rect(size, size * self.next(0.3, 1.0)).merged(),
        };
        area.points_mut().rotate(turn);
        area
    }
}

/// The least distance between two areas in mm, zero when they overlap.
fn distance(a: &MultiPolygon, b: &MultiPolygon) -> f64 {
    if a.offset(-60.0).overlaps(&b.offset(-60.0)) {
        return 0.0;
    }
    let one_way = |a: &MultiPolygon, b: &MultiPolygon| {
        a.points()
            .iter()
            .flat_map(|p| b.iter().filter_map(|r| r.closest_point(*p)).map(|q| p.distance(q)))
            .fold(f64::INFINITY, f64::min)
    };
    units_to_mm(one_way(a, b).min(one_way(b, a)))
}

/// All parts of a plate where they ended up.
fn placed(result: &Arrangement, items: &[Item], plate: usize) -> Vec<(usize, MultiPolygon)> {
    let here = |(i, p): (usize, &Result<Placement, Reason>)| {
        let p = p.ok().filter(|p| p.plate == plate)?;
        Some((i, p.pose.apply(&items[i].outline)))
    };
    result.placements.iter().enumerate().filter_map(here).collect()
}

fn check_apart(parts: &[(usize, MultiPolygon)], gap: impl Fn(usize, usize) -> f64) {
    for (k, (i, a)) in parts.iter().enumerate() {
        for (j, b) in &parts[..k] {
            let (found, wanted) = (distance(a, b), gap(*i, *j));
            assert!(found >= wanted - ROUNDING, "{i} and {j} are {found} apart, not {wanted}");
        }
    }
}

fn check_inside(area: &MultiPolygon, plate: &Polygon, margin: f64) {
    let allowed = plate.offset(-mm_to_units_f64(margin) + mm_to_units_f64(ROUNDING));
    let outside = area.difference(&allowed);
    assert!(outside.is_empty(), "sticks out by {} mm²", outside.area() / UNITS_PER_MM.powi(2));
}

#[test]
fn random_jobs_keep_all_rules() {
    let mut random = Random(0x1234_5678_9ABC);
    for round in 0..60 {
        let bed = match round % 3 {
            0 => rect(200.0, 160.0),
            1 => Polygon::regular(mm_to_units_f64(100.0), 72),
            // With a dent.
            _ => [
                (0.0, 0.0),
                (200.0, 0.0),
                (200.0, 180.0),
                (120.0, 180.0),
                (120.0, 100.0),
                (80.0, 100.0),
                (80.0, 180.0),
                (0.0, 180.0),
            ]
            .map(|(x, y)| at(x, y))
            .to_vec()
            .into(),
        };
        let mut the_plate = plate(bed.clone());
        let mut corner = rect(25.0, 30.0);
        corner.translate(bed.bounds().center() - Point::ZERO);
        if round % 2 == 0 {
            the_plate.keep_outs.push(KeepOut { area: corner.merged(), gap: 1.0, ..KeepOut::default() });
        }
        if round % 5 == 0 {
            let part = Item { reach: 2.0, ..item(rect(20.0, 20.0)) };
            let offset = bed.bounds().center() - at(60.0, 10.0);
            the_plate.fixed.push(Fixed { part, offset });
        }
        let options = Options {
            spacing: (round % 4 == 0).then_some(3.0),
            rotate: round % 7 < 3,
            skirt: if round % 6 == 0 { 2.0 } else { 0.0 },
            ..Options::default()
        };
        let mut items = Vec::new();
        for _ in 0..3 + random.below(20) {
            let size = random.next(5.0, 60.0);
            let copy = Item {
                outline: random.outline(size),
                rotation: random.next(-3.0, 3.0),
                reach: random.next(0.0, 4.0),
                filaments: vec![random.below(3) as u16],
                height: 10.0,
                ..Item::default()
            };
            items.extend(vec![copy; 1 + random.below(3)]);
        }
        let result = go(&the_plate, 20, &items, &options);
        assert_eq!(result.left_over().count(), 0, "round {round}");
        for (k, order) in result.print_order.iter().enumerate() {
            let parts = placed(&result, &items, k);
            assert_eq!(order.len(), parts.len() + the_plate.fixed.len());
            check_apart(&parts, |i, j| options.spacing.unwrap_or(items[i].reach + items[j].reach));
            for (i, area) in &parts {
                check_inside(area, &bed, options.skirt);
                for keep_out in &the_plate.keep_outs {
                    assert!(distance(area, &keep_out.area) >= 1.0 + items[*i].reach - ROUNDING);
                }
                for fixed in &the_plate.fixed {
                    let other = Pose { rotation: 0.0, offset: fixed.offset }.apply(&fixed.part.outline);
                    let gap = options.spacing.unwrap_or(items[*i].reach + 2.0);
                    assert!(distance(area, &other) >= gap - ROUNDING);
                }
                if !options.rotate {
                    let turned = result.placements[*i].unwrap().pose.rotation - items[*i].rotation;
                    assert!(turned.sin().abs() < 1e-9 && turned.cos() > 0.0);
                }
            }
        }
    }
}

/// The reference's own check of plates printed by object, for any order of heights.
// Orca: Print.cpp::sequential_print_clearance_valid
#[test]
fn printing_by_object_is_safe() {
    let head = Clearance {
        radius: 30.0,
        nozzle_radius: 4.0,
        nozzle_height: 2.5,
        rod_height: 25.0,
        rod_distance: 15.0,
        lid_height: 90.0,
    };
    let mut random = Random(77);
    for round in 0..30 {
        let high = if round % 3 == 0 { 2.0 } else { 120.0 };
        let items: Vec<Item> = (0..12)
            .map(|_| Item {
                height: random.next(1.0, high),
                reach: random.next(3.0, 6.0),
                high_reach: random.next(0.0, 3.0),
                ..item(rect(random.next(5.0, 40.0), random.next(5.0, 40.0)))
            })
            .collect();
        let options =
            Options { by_object: Some(head), edge_margin: 5.0, rotate: round % 2 == 0, ..Options::default() };
        let result = go(&plate(rect(250.0, 250.0)), 20, &items, &options);
        assert_eq!(result.left_over().count(), 0);
        let low = items.iter().all(|i| i.height < head.nozzle_height);
        for (k, order) in result.print_order.iter().enumerate() {
            let parts = placed(&result, &items, k);
            let turn = |i| order.iter().position(|p| *p == Part::Item(i));
            check_apart(&parts, |i, j| {
                let (first, later) = if turn(i) < turn(j) { (i, j) } else { (j, i) };
                let head = if low { head.nozzle_radius } else { head.radius };
                head + items[first].high_reach + items[later].reach
            });
            let bounds = |p: &Part| {
                let &Part::Item(i) = p else { unreachable!() };
                (items[i].height, parts.iter().find(|x| x.0 == i).unwrap().1.bounds())
            };
            for (n, first) in order.iter().enumerate() {
                let (height, a) = bounds(first);
                for later in &order[n + 1..] {
                    assert!(height <= head.lid_height);
                    let (_, b) = bounds(later);
                    let apart = units_to_mm((b.min.y - a.max.y).max(a.min.y - b.max.y));
                    assert!(height <= head.rod_height || apart >= head.rod_distance - ROUNDING);
                }
            }
        }
    }
}

// Orca: test_arrange.cpp "An item filling the printable area is arranged", "Items almost as wide as the bed ..."
#[test]
fn exact_fits() {
    let bed = plate(rect(200.0, 200.0));
    // Brim and margin are given up when there is no room for them.
    let full = Item { reach: 6.0, ..item(rect(200.0, 200.0)) };
    let result = go(&bed, 1, &[full], &Options::default());
    let offset = result.placements[0].unwrap().pose.offset;
    assert!(offset.length_mm() < ROUNDING, "{offset:?}");

    // Three rows of three that leave nothing over.
    let result =
        go(&bed, 1, &[(); 9].map(|()| item(rect(60.0, 60.0))), &Options { spacing: Some(10.0), ..exact() });
    assert_eq!(result.left_over().count(), 0);

    // But never the skirt.
    let result = go(&bed, 1, &[item(rect(198.0, 100.0))], &Options { skirt: 2.0, ..exact() });
    assert_eq!(result.placements[0], Err(Reason::TooLarge));

    // A long bar only fits along the diagonal.
    let bar = item(rect(240.0, 10.0));
    assert_eq!(go(&bed, 1, std::slice::from_ref(&bar), &exact()).placements[0], Err(Reason::TooLarge));
    let options = Options { rotate: true, ..exact() };
    let result = go(&bed, 1, std::slice::from_ref(&bar), &options);
    check_inside(&placed(&result, &[bar], 0)[0].1, &bed.area, 0.0);
}

#[test]
fn a_single_part_goes_to_the_middle() {
    let mut l_shape = rect(50.0, 40.0).difference(&{
        let mut cut = rect(50.0, 40.0);
        cut.translate(Vector::from_mm(DVec2::splat(10.0)));
        cut
    });
    l_shape.translate(Vector::from_mm(DVec2::new(-300.0, 20.0)));
    let part = Item { outline: l_shape, ..item(rect(1.0, 1.0)) };
    for (center, expected) in
        [(DVec2::splat(0.5), at(125.0, 105.0)), (DVec2::new(0.4, 0.6), at(100.0, 126.0))]
    {
        let options = Options { center, ..Options::default() };
        let result = go(&plate(rect(250.0, 210.0)), 1, std::slice::from_ref(&part), &options);
        let middle = placed(&result, std::slice::from_ref(&part), 0)[0].1.bounds().center();
        assert!(middle.distance(expected) <= 2.0, "{middle:?}");
    }
    // Next to something in the way it moves over as little as possible.
    let mut bed = plate(rect(250.0, 210.0));
    let mut block = rect(20.0, 210.0);
    block.translate(Vector::from_mm(DVec2::new(115.0, 0.0)));
    bed.keep_outs.push(KeepOut { area: block.merged(), ..KeepOut::default() });
    let part = item(rect(30.0, 30.0));
    let result = go(&bed, 1, std::slice::from_ref(&part), &Options::default());
    let bounds = placed(&result, &[part], 0)[0].1.bounds();
    assert!((bounds.center().to_mm().x - 125.0).abs() - 25.0 < 0.01, "{bounds:?}");
}

#[test]
fn reports_what_does_not_fit() {
    let bed = plate(rect(100.0, 100.0));
    let mut items = vec![item(rect(60.0, 60.0)); 3];
    items.push(item(rect(120.0, 10.0)));
    items.push(Item { height: 300.0, ..item(rect(10.0, 10.0)) });
    items.push(Item::default());
    let options = Options { max_height: 250.0, ..Options::default() };
    let result = go(&bed, 2, &items, &options);
    let reasons: Vec<_> = result.left_over().collect();
    assert_eq!(
        reasons,
        [(2, Reason::NoRoom), (3, Reason::TooLarge), (4, Reason::TooHigh), (5, Reason::Empty)]
    );
    let none = arrange(&[], None, 5, &items, &options, Monitor::NONE).unwrap();
    assert_eq!(none.left_over().count(), items.len());
    assert_eq!(go(&plate(Polygon::default()), 5, &items, &options).left_over().count(), items.len());
    assert!(go(&bed, 2, &[], &options).placements.is_empty());
}

#[test]
fn locked_plates_and_priorities() {
    let bed = plate(rect(100.0, 100.0));
    let locked = Plate { locked: true, ..bed.clone() };
    let mut items = vec![item(rect(70.0, 70.0)); 2];
    items[1].priority = 1;
    let result =
        arrange(&[locked, bed.clone()], None, 2, &items, &Options::default(), Monitor::NONE).unwrap();
    assert_eq!(result.placements[0], Err(Reason::NoRoom));
    assert_eq!(result.placements[1].unwrap().plate, 1);
    // A big part of low priority does not push out a small one of high priority.
    let mut items = vec![item(rect(90.0, 90.0)), item(rect(20.0, 20.0))];
    items[1].priority = 1;
    let result = go(&bed, 1, &items, &Options::default());
    assert!(result.placements[0].is_err() && result.placements[1].is_ok());
}

#[test]
fn materials_share_plates_only_when_they_can() {
    let bed = plate(rect(200.0, 200.0));
    let part = |filaments: &[u16], temperature| Item {
        filaments: filaments.to_vec(),
        temperature,
        ..item(rect(20.0, 20.0))
    };
    let plates = |items: &[Item], options: &Options| -> Vec<usize> {
        go(&bed, 9, items, options).placements.iter().map(|p| p.unwrap().plate).collect()
    };
    let items = [
        part(&[0], Temperature::Low),
        part(&[1], Temperature::High),
        part(&[2], Temperature::Any),
        part(&[0], Temperature::Low),
    ];
    let used = plates(&items, &Options::default());
    assert_eq!((used[0], used[2]), (used[3], 0));
    assert_ne!(used[0], used[1]);
    let any = Temperature::Any;
    let items = [part(&[0], any), part(&[1], any), part(&[0, 1], any), part(&[0], any)];
    assert_eq!(plates(&items, &Options::default()), [0; 4]);
    let used = plates(&items, &Options { mix_filaments: false, ..Options::default() });
    assert!(
        used[0] == used[2] && used[0] == used[3] && used.iter().any(|&p| p > 0) || used[1] == used[2],
        "{used:?}"
    );
}

// Orca: test_arrange.cpp "Bed exclusions apply by physical nozzle and overlapping Z range"
#[test]
fn keep_outs_apply_to_nozzles_and_heights() {
    let bed = rect(100.0, 100.0);
    let with =
        |k: KeepOut| Plate { keep_outs: vec![KeepOut { area: bed.merged(), ..k }], ..plate(bed.clone()) };
    let part = Item { nozzles: vec![1], ..item(rect(20.0, 20.0)) };
    let fits =
        |k: KeepOut| go(&with(k), 1, std::slice::from_ref(&part), &Options::default()).placements[0].is_ok();
    assert!(!fits(KeepOut::default()));
    assert!(fits(KeepOut { nozzle: Some(0), ..KeepOut::default() }));
    assert!(!fits(KeepOut { nozzle: Some(1), ..KeepOut::default() }));
    assert!(fits(KeepOut { heights: Some((20.5, 100.0)), ..KeepOut::default() }));
    assert!(!fits(KeepOut { heights: Some((20.0, 100.0)), ..KeepOut::default() }));
    assert!(fits(KeepOut { soft: true, ..KeepOut::default() }));

    // Soft areas stay free as long as there is room elsewhere.
    let mut strip = plate(bed.clone());
    strip.keep_outs.push(KeepOut { area: rect(100.0, 15.0).merged(), soft: true, ..KeepOut::default() });
    let items = [item(rect(80.0, 80.0)), item(rect(90.0, 95.0))];
    let result = go(&strip, 2, &items, &Options::default());
    let bottoms: Vec<f64> = result
        .placements
        .iter()
        .zip(&items)
        .map(|(p, i)| p.unwrap().pose.apply(&i.outline).bounds().min.to_mm().y)
        .collect();
    assert!(bottoms[0] >= 15.0 - ROUNDING && bottoms[1] < 15.0, "{bottoms:?}");
}

#[test]
fn towers() {
    let tower = Tower { outline: rect(35.0, 20.0).merged(), reach: 3.0, ..Tower::default() };
    let bed = Plate { tower: Some(tower.clone()), ..plate(rect(150.0, 150.0)) };
    let mut items = vec![Item { reach: 1.0, ..item(rect(40.0, 40.0)) }; 12];
    items[6..].iter_mut().for_each(|i| i.filaments = vec![1]);
    let result = go(&bed, 9, &items, &Options::default());
    assert_eq!(result.left_over().count(), 0);
    let mut seen = 0;
    for (k, pose) in result.towers.iter().enumerate() {
        let parts = placed(&result, &items, k);
        let mut filaments: Vec<_> = parts.iter().map(|p| items[p.0].filaments[0]).collect();
        filaments.dedup();
        assert_eq!(pose.is_some(), filaments.len() > 1, "only plates that change filament need a tower");
        let Some(pose) = pose else { continue };
        seen += 1;
        let area = pose.apply(&tower.outline);
        check_inside(&area, &bed.area, 0.0);
        assert!(parts.iter().all(|p| distance(&p.1, &area) >= 4.0 - ROUNDING));
    }
    assert!(seen > 0);
}

// Orca: test_arrange.cpp "Objects taller than the rod clearance stay out of the Y span of a compacted prime tower"
#[test]
fn low_towers_keep_high_parts_away() {
    let low = Clearance {
        radius: 30.0,
        nozzle_radius: 4.0,
        nozzle_height: 2.5,
        rod_height: 25.0,
        rod_distance: 10.0,
        lid_height: 90.0,
    };
    let pose = Pose { rotation: 0.0, offset: Vector::from_mm(DVec2::new(100.0, 100.0)) };
    let outline = rect(35.0, 20.0).merged();
    let tower = Tower { outline: outline.clone(), pose: Some(pose), low: Some(low), ..Tower::default() };
    let bed = Plate { tower: Some(tower), ..plate(rect(250.0, 250.0)) };
    let heights = [2.0, 2.0, 20.0, 20.0, 50.0, 50.0, 100.0];
    let items = heights.map(|height| Item { height, ..item(rect(30.0, 30.0)) });
    let result = go(&bed, 1, &items, &Options::default());
    assert_eq!(result.left_over().collect::<Vec<_>>(), [(6, Reason::NoRoom)]);
    let tower = pose.apply(&outline);
    for (i, area) in placed(&result, &items, 0) {
        assert!(distance(&area, &tower) >= if heights[i] < 2.5 { 4.0 } else { 30.0 } - ROUNDING);
        if heights[i] > 25.0 {
            let (a, b) = (area.bounds(), tower.bounds());
            assert!(units_to_mm((a.min.y - b.max.y).max(b.min.y - a.max.y)) >= 10.0 - ROUNDING);
        }
    }
}

// Orca: test_arrange.cpp "Arrange groups the colours of a belt print along the belt"
#[test]
fn belts_print_one_filament_after_the_other() {
    for reversed in [false, true] {
        let belt = Belt { axis: Axis::Y, reversed, lean: 1.0 };
        let mut items = vec![item(rect(30.0, 30.0)); 12];
        items.iter_mut().enumerate().for_each(|(i, item)| item.filaments = vec![i as u16 % 2]);
        let options = Options { belt: Some(belt), ..Options::default() };
        let result = go(&plate(rect(100.0, 1000.0)), 1, &items, &options);
        assert_eq!(result.left_over().count(), 0);
        let order: Vec<u16> = result.print_order[0]
            .iter()
            .map(|p| if let Part::Item(i) = p { items[*i].filaments[0] } else { 9 })
            .collect();
        assert!(order.is_sorted() || order.iter().rev().is_sorted(), "{order:?}");
        let bounds = |f: u16| {
            let parts = placed(&result, &items, 0);
            parts
                .iter()
                .filter(|p| items[p.0].filaments[0] == f)
                .fold(Rect::EMPTY, |b, p| b.union(p.1.bounds()))
        };
        let (a, b) = (bounds(0), bounds(1));
        assert!(units_to_mm((a.min.y - b.max.y).max(b.min.y - a.max.y)) >= 20.0 - ROUNDING);
        let start = if reversed { 1000.0 - a.union(b).max.to_mm().y } else { a.union(b).min.to_mm().y };
        assert!(start < 1.1, "{start}");
    }
}

#[test]
fn long_sides_turn_along_y() {
    let mut bar = item(rect(60.0, 10.0));
    bar.rotation = 0.4;
    let items = [bar, item(rect(20.0, 18.0))];
    let options = Options { align_to_y: true, ..Options::default() };
    let result = go(&plate(rect(200.0, 200.0)), 1, &items, &options);
    let parts = placed(&result, &items, 0);
    let size = parts[0].1.bounds().size().to_mm();
    assert!((size.x - 10.0).abs() < 0.01 && (size.y - 60.0).abs() < 0.01, "{size}");
    assert_eq!(result.placements[1].unwrap().pose.rotation, 0.0);
}

#[test]
fn filling_a_plate() {
    let bed = plate(rect(200.0, 200.0));
    let options = Options { spacing: Some(5.0), ..exact() };
    let copies =
        |plate: &Plate, item: &Item, limit| fill_plate(plate, item, &options, limit, Monitor::NONE).unwrap();
    assert_eq!(copies(&bed, &item(rect(20.0, 20.0)), usize::MAX).len(), 64);
    assert_eq!(copies(&bed, &item(rect(20.0, 20.0)), 10).len(), 10);
    assert_eq!(copies(&bed, &item(rect(20.0, 20.0)), 0).len(), 0);
    assert_eq!(copies(&bed, &item(rect(201.0, 20.0)), 10).len(), 0);
    let mut busy = bed.clone();
    let part = item(rect(20.0, 20.0));
    busy.fixed.push(Fixed { part: part.clone(), offset: Vector::from_mm(DVec2::new(75.0, 75.0)) });
    assert_eq!(copies(&busy, &part, usize::MAX).len(), 63);
    // Discs pack closer than in a grid of 7 by 7.
    let discs = copies(&bed, &item(Polygon::regular(mm_to_units_f64(12.5), 64)), usize::MAX);
    assert!(discs.len() >= 45, "{}", discs.len());
}

#[test]
fn same_result_for_any_number_of_threads() {
    let mut random = Random(5);
    let items: Vec<Item> = (0..40)
        .map(|i| Item { outline: random.outline(30.0), filaments: vec![i % 2], ..Item::default() })
        .collect();
    let options = Options { rotate: true, ..Options::default() };
    let run = |threads| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| go(&plate(rect(180.0, 180.0)), 9, &items, &options))
    };
    let one = run(1);
    assert_eq!(one, run(7));
    assert_eq!(one, run(3));
}

#[test]
fn progress_and_cancelling() {
    let items = vec![item(rect(30.0, 30.0)); 60];
    let bed = [plate(rect(180.0, 180.0))];
    let seen = Mutex::new(Vec::new());
    let progress = |p: f32| seen.lock().unwrap().push(p);
    let monitor = Monitor { cancelled: None, progress: Some(&progress) };
    arrange(&bed, bed.first(), 9, &items, &Options::default(), monitor).unwrap();
    assert!(seen.lock().unwrap().iter().all(|p| (0.0..=1.0).contains(p)));
    assert!(!seen.lock().unwrap().is_empty());

    let calls = AtomicUsize::new(0);
    let cancelled = || calls.fetch_add(1, Ordering::Relaxed) > 20;
    let monitor = Monitor { cancelled: Some(&cancelled), progress: None };
    assert_eq!(arrange(&bed, bed.first(), 9, &items, &Options::default(), monitor), Err(Cancelled));
}
