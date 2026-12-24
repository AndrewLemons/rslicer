use rslicer_geometry::{Path, Polygon, UNITS_PER_MM, mm_to_units, order_paths};

use super::*;
use crate::{IslandId, RegionId};

fn mm(coords: &[(f64, f64)]) -> Vec<Point> {
    coords.iter().map(|&(x, y)| Point::new(mm_to_units(x), mm_to_units(y))).collect()
}

fn style(role: Role) -> PathStyle {
    PathStyle::new(role, &Flow::new(0.45, 0.2, 0.4).unwrap())
}

fn walls() -> GroupInfo {
    GroupInfo::new(RegionId(0), IslandId(0), Order::Fixed)
}

#[track_caller]
fn assert_near(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} != {b}");
}

/// A 10 mm square whose second side is an overhang.
fn square_with_overhang() -> Toolpaths {
    let mut out = Toolpaths::new();
    out.group(walls())
        .chain(ChainInfo::LOOP.with_inset(1))
        .path(&style(Role::OuterWall), &mm(&[(0.0, 0.0), (10.0, 0.0)]))
        .path(&style(Role::OverhangWall), &mm(&[(10.0, 0.0), (10.0, 10.0)]))
        .path(&style(Role::OuterWall), &mm(&[(10.0, 10.0), (0.0, 10.0), (0.0, 0.0)]));
    out
}

#[test]
fn records_are_small() {
    // The reference takes 120 bytes for an ExtrusionPath, which it allocates one by one, 48 for a loop or a collection,
    // and 24 per vertex.
    assert_eq!((size_of::<PathRecord>(), size_of::<ChainRecord>(), size_of::<GroupRecord>()), (20, 20, 12));
    assert_eq!((size_of::<Point>(), size_of::<Lift>()), (8, 8));

    let mut paths = Toolpaths::new();
    let line = mm(&[(0.0, 0.0), (10.0, 0.0)]);
    let mut group = paths.group(GroupInfo::new(RegionId(0), IslandId(0), Order::Any));
    (0..1000).for_each(|_| group.line(&style(Role::SparseInfill), &line));
    drop(group);
    paths.shrink_to_fit();
    // The reference: a path, its pointer in the collection, and two vertices.
    assert_eq!(paths.heap_size(), 1000 * (20 + 20 + 16) + 12);
    assert!(paths.heap_size() * 3 < 1000 * (120 + 8 + 48));
}

#[test]
fn chains_share_their_joints() {
    let paths = square_with_overhang();
    let chain = paths.chain_at(0);
    assert_eq!(
        (chain.points().len(), chain.path_count(), chain.is_closed(), chain.info().inset),
        (5, 3, true, 1)
    );
    assert_eq!(chain.path_at(1).points(), mm(&[(10.0, 0.0), (10.0, 10.0)]));
    assert_eq!(chain.path_at(2).points().len(), 3);
    assert_eq!(chain.roles(), Roles::of(&[Role::OuterWall, Role::OverhangWall]));
    assert_near(chain.length(), 40.0 * UNITS_PER_MM, 1e-6);
    assert_near(paths.volume(), 40.0 * Flow::new(0.45, 0.2, 0.4).unwrap().area(), 1e-5);
    assert_eq!(paths.bounds(), Rect::from_points(mm(&[(0.0, 0.0), (10.0, 10.0)])));
}

#[test]
fn chains_come_apart_at_gaps() {
    let mut paths = Toolpaths::new();
    let s = style(Role::InnerWall);
    paths
        .group(walls())
        .chain(ChainInfo::LOOP)
        .path(&s, &mm(&[(0.0, 0.0), (1.0, 0.0)]))
        .path(&s, &mm(&[(1.00005, 0.0), (2.0, 0.0)]))
        .path(&s, &mm(&[(3.0, 0.0), (4.0, 0.0)]));
    assert_eq!((paths.chain_count(), paths.path_count()), (2, 2), "a rounding error is no gap");
    assert!(paths.chains().all(|c| !c.is_closed()));
    assert_eq!(paths.chain_at(0).points().len(), 3);
}

#[test]
fn nothing_is_stored_for_nothing() {
    let mut paths = Toolpaths::new();
    let s = style(Role::GapFill);
    let mut group = paths.group(walls());
    group.line(&s, &[]);
    group.line(&s, &mm(&[(1.0, 1.0)]));
    group.line(&s, &mm(&[(1.0, 1.0), (1.0, 1.0)]));
    group.ring(&s, &Polygon::new(Vec::new()), ChainInfo::LOOP);
    drop(group);
    assert_eq!(paths, Toolpaths::new());
    assert_eq!(paths.units().count(), 0);
}

#[test]
fn rings_close() {
    let mut paths = Toolpaths::new();
    let ring = Polygon::new(mm(&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)]));
    paths.group(walls()).ring(
        &style(Role::OuterWall),
        &ring,
        ChainInfo { hole: true, ..ChainInfo::default() },
    );
    let chain = paths.chain_at(0);
    assert!(chain.is_closed() && chain.info().hole);
    assert_eq!((chain.path_count(), chain.points().len()), (1, 4));
}

// Orca: test_extrusion_entity.cpp "Polygon flattening". There, flattening a tree of collections keeps those that must
// not be sorted whole. Here the groups say so themselves.
#[test]
fn groups_say_what_may_move() {
    let (mut paths, s) = (Toolpaths::new(), style(Role::Support));
    let line = |y: f64| mm(&[(0.0, y), (5.0, y)]);
    let info = |order| GroupInfo::without_island(RegionId(0), order);
    let mut any = paths.group(info(Order::Any));
    (0..3).for_each(|y| any.line(&s, &line(y.into())));
    drop(any);
    let mut fixed = paths.group(info(Order::Fixed));
    (3..6).for_each(|y| fixed.line(&s, &line(y.into())));
    drop(fixed);
    paths.group(info(Order::Together).after_previous()).line(&s, &line(7.0));
    paths.group(info(Order::Any)).line(&s, &line(8.0));

    assert_eq!(paths.units().collect::<Vec<_>>(), [0..1, 1..3, 3..4]);
    let fixed = paths.group_at(1);
    assert_eq!((fixed.info().order, fixed.info().island), (Order::Fixed, None));
    let starts: Vec<_> = fixed.chains().map(|c| c.points()[0]).collect();
    assert_eq!(starts, mm(&[(0.0, 3.0), (0.0, 4.0), (0.0, 5.0)]));
    assert_eq!((fixed.ends().first, fixed.ends().last), (starts[0], line(5.0)[1]));

    let ends: Vec<_> = paths.group_at(0).chains().map(ChainRef::ends).collect();
    let steps = order_paths(&ends, Some(Point::ZERO));
    assert_eq!(
        steps.iter().map(|s| (s.index, s.reversed)).collect::<Vec<_>>(),
        [(0, false), (1, true), (2, false)]
    );

    let mut copy = Toolpaths::new();
    copy.append(&paths);
    assert_eq!(copy, paths);
}

#[test]
fn width_can_vary() {
    let mut paths = Toolpaths::new();
    let s = style(Role::InnerWall);
    paths
        .group(walls())
        .chain(ChainInfo::default())
        .path(&s, &mm(&[(0.0, 0.0), (10.0, 0.0)]))
        .variable(&s, &mm(&[(10.0, 0.0), (20.0, 0.0), (30.0, 0.0)]), &[0.45, 0.65, 0.65])
        .variable(&s, &mm(&[(30.0, 0.0), (40.0, 0.0)]), &[0.3, 0.3]);
    let chain = paths.chain_at(0);
    assert_eq!(chain.path_count(), 2, "the jump in width does not need another path");
    let area = |w: f64| Flow::new(w, 0.2, 0.4).unwrap().area();
    let lines: Vec<_> = chain.paths().flat_map(|p| p.lines()).collect();
    assert_eq!(lines.len(), 4);
    for (line, width) in lines.iter().zip([0.45, 0.55, 0.65, 0.3]) {
        assert_near(line.width.into(), width, 1e-6);
        assert_near(line.flow, area(width), 1e-6);
    }
    assert_near(chain.volume(), 10.0 * (area(0.45) + area(0.55) + area(0.65) + area(0.3)), 1e-4);
    // Flow ratios carry over to every width.
    assert_near(s.with_flow_ratio(0.9).flow_at(0.6), 0.9 * area(0.6), 1e-6);

    let widths: Vec<_> =
        chain.path_at(1).strokes(StrokeWidth::Line).map(|s| s.radius / UNITS_PER_MM * 2.0).collect();
    assert_near(widths[0], 0.55, 1e-6);
}

#[test]
fn strokes_cover_width_or_spacing() {
    let radius = |style: PathStyle, kind| {
        let mut paths = Toolpaths::new();
        paths.group(walls()).line(&style, &mm(&[(0.0, 0.0), (5.0, 0.0)]));
        paths.paths().flat_map(|p| p.strokes(kind)).next().unwrap().radius / UNITS_PER_MM
    };
    let flow = Flow::new(0.45, 0.2, 0.4).unwrap();
    assert_near(radius(style(Role::OuterWall), StrokeWidth::Line), 0.225, 1e-6);
    assert_near(radius(style(Role::OuterWall), StrokeWidth::Spacing), 0.5 * flow.spacing(), 1e-6);
    let bridge = PathStyle::new(Role::Bridge, &Flow::bridging(0.4, 0.4).unwrap());
    assert_near(radius(bridge, StrokeWidth::Spacing), 0.225, 1e-6);
}

#[test]
fn coverage_merges_strokes() {
    let mut paths = Toolpaths::new();
    let mut group = paths.group(walls());
    let flow = Flow::new(0.5, 0.2, 0.4).unwrap();
    let s = PathStyle::new(Role::SolidInfill, &flow);
    (0..3).for_each(|i| {
        let y = f64::from(i) * 0.4;
        group.line(&s, &mm(&[(0.0, y), (10.0, y)]));
    });
    group.chain(ChainInfo::default()).variable(
        &s,
        &mm(&[(20.0, 0.0), (30.0, 0.0), (40.0, 0.0)]),
        &[0.4, 0.4, 0.6],
    );
    drop(group);
    let covered = coverage(paths.paths().flat_map(|p| p.strokes(StrokeWidth::Line)));
    assert_eq!(covered.len(), 2, "lines that overlap merge");
    let area = covered.area() / UNITS_PER_MM / UNITS_PER_MM;
    assert_near(area, 10.0 * 1.3 + 10.0 * 0.4 + 10.0 * 0.5, 1e-3);
    assert!(coverage([]).is_empty());
}

#[test]
fn dry_paths_have_no_volume() {
    let mut paths = Toolpaths::new();
    let dry = PathStyle { dry: true, ..style(Role::SupportInterface) };
    paths.group(walls()).line(&dry, &mm(&[(0.0, 0.0), (5.0, 0.0)]));
    assert!(
        paths.volume() == 0.0 && paths.paths().all(|p| p.style().dry && p.lines().all(|l| l.flow == 0.0))
    );
}

#[test]
fn loops_start_at_the_seam() {
    let paths = square_with_overhang();
    let mut buf = ChainBuf::new(paths.chain_at(0));
    // On the overhang, but told to avoid it.
    let seam = Point::from_mm((10.2, 2.0).into());
    assert_eq!(buf.nearest(seam, false).unwrap(), ChainPoint { segment: 1, point: mm(&[(10.0, 2.0)])[0] });
    let at = buf.nearest(seam, true).unwrap();
    assert_eq!(at.point, mm(&[(10.0, 0.0)])[0]);

    let middle = buf.nearest(Point::from_mm((4.0, -1.0).into()), true).unwrap();
    buf.start_at(middle, 100.0);
    let chain = buf.chain();
    assert!(chain.is_closed());
    let expected = mm(&[(4.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 0.0), (4.0, 0.0)]);
    assert_eq!(chain.points(), expected);
    let roles: Vec<_> = chain.paths().map(|p| (p.role(), p.points().len())).collect();
    assert_eq!(
        roles,
        [(Role::OuterWall, 2), (Role::OverhangWall, 2), (Role::OuterWall, 4)],
        "the old seam is gone"
    );
    assert_near(chain.volume(), paths.volume(), 1e-6);

    // Close to a vertex, that vertex will do.
    let near = buf.nearest(Point::from_mm((9.9995, 0.0).into()), false).unwrap();
    buf.start_at(near, 100.0);
    assert_eq!((buf.chain().points()[0], buf.chain().points().len()), (mm(&[(10.0, 0.0)])[0], 6));
}

#[test]
fn ends_can_be_cut() {
    let paths = square_with_overhang();
    let mut buf = ChainBuf::new(paths.chain_at(0));
    buf.clip_end(25.0 * UNITS_PER_MM);
    assert!(!buf.chain().is_closed());
    assert_eq!(buf.chain().points(), mm(&[(0.0, 0.0), (10.0, 0.0), (10.0, 5.0)]));
    assert_eq!(buf.chain().path_count(), 2);
    buf.clip_start(12.0 * UNITS_PER_MM);
    assert_eq!(buf.chain().points(), mm(&[(10.0, 2.0), (10.0, 5.0)]));
    assert_eq!(buf.chain().path_at(0).role(), Role::OverhangWall);
    buf.clip_end(3.0 * UNITS_PER_MM);
    assert!(buf.is_empty());

    buf.load(paths.chain_at(0));
    let at = buf.at_length(15.0 * UNITS_PER_MM).unwrap();
    let rest = buf.split_off(at);
    assert_near(buf.chain().length(), 15.0 * UNITS_PER_MM, 1e-6);
    assert_near(rest.chain().length(), 25.0 * UNITS_PER_MM, 1e-6);
    assert_eq!((buf.chain().path_count(), rest.chain().path_count()), (2, 2));
    assert_eq!(buf.at_length(1e9), None);
}

#[test]
fn reversing_twice_changes_nothing() {
    let mut paths = square_with_overhang();
    let lifts = [Lift { z: 0.05, flow: 1.1 }, Lift::NONE];
    paths.group(walls()).chain(ChainInfo::default()).lifted(
        &style(Role::TopSurface),
        &mm(&[(0.0, 0.0), (3.0, 0.0)]),
        &lifts,
    );
    for chain in paths.chains() {
        let mut buf = ChainBuf::new(chain);
        let original = buf.chain().paths().map(|p| (p.style(), p.points().to_vec())).collect::<Vec<_>>();
        buf.reverse();
        let mut reversed: Vec<_> = buf.chain().paths().map(|p| (p.style(), p.points().to_vec())).collect();
        reversed.iter_mut().for_each(|(_, points)| points.reverse());
        reversed.reverse();
        assert_eq!(original, reversed);
        assert_near(buf.chain().volume(), chain.volume(), 1e-9);
    }
}

#[test]
fn lifts_change_height_and_volume() {
    let mut paths = Toolpaths::new();
    let lifts = [Lift::NONE, Lift { z: 0.1, flow: 1.5 }];
    paths.group(walls()).chain(ChainInfo::default()).lifted(
        &style(Role::TopSurface),
        &mm(&[(0.0, 0.0), (4.0, 0.0)]),
        &lifts,
    );
    let line = paths.paths().next().unwrap().lines().next().unwrap();
    assert_eq!(line.z, [0.0, 0.1]);
    assert_near(line.flow, 1.25 * Flow::new(0.45, 0.2, 0.4).unwrap().area(), 1e-6);
    assert!(paths.chain_at(0).is_lifted());
    // Everything else on the layer pays nothing for it.
    assert_eq!(square_with_overhang().lifts.len(), 0);
}

#[test]
fn simplifies_within_paths() {
    let mut paths = Toolpaths::new();
    let wavy: Vec<_> = (0..=100).map(|i| (f64::from(i) * 0.1, 0.004 * f64::from(i % 2))).collect();
    let mut group = paths.group(walls());
    group.line(&style(Role::OuterWall), &mm(&wavy));
    group.line(&style(Role::SparseInfill), &mm(&wavy));
    let widths: Vec<_> = (0..=100).map(|i| if i == 50 { 0.6 } else { 0.45 }).collect();
    let straight: Vec<_> = wavy.iter().map(|&(x, _)| (x, 0.0)).collect();
    group.chain(ChainInfo::default()).variable(&style(Role::InnerWall), &mm(&straight), &widths);
    group.chain(ChainInfo::default()).lifted(&style(Role::TopSurface), &mm(&wavy), &[Lift::NONE; 101]);
    drop(group);

    let simple = paths.simplified(|s| if s.role == Role::OuterWall { 100.0 } else { 0.01 * UNITS_PER_MM });
    let counts: Vec<_> = simple.chains().map(|c| c.points().len()).collect();
    assert_eq!(counts, [101, 2, 5, 101], "too fine, simplified, kept around the bulge, lifted");
    assert_near(simple.chain_at(2).volume(), paths.chain_at(2).volume(), 1e-4);
    assert_eq!(simple.group_count(), 1);
}

#[test]
fn moves_and_turns() {
    let mut paths = square_with_overhang();
    paths.rotate(Rotation::new(std::f64::consts::FRAC_PI_2));
    paths.translate(Vector::from_mm((1.0, 0.0).into()));
    assert_eq!(paths.bounds(), Rect::from_points(mm(&[(-9.0, 0.0), (1.0, 10.0)])));
}

#[test]
fn corners_are_not_smooth() {
    let ring = |n: u32| {
        let corner = |i: u32| {
            let a = std::f64::consts::TAU * f64::from(i) / f64::from(n);
            (5.0 * a.cos(), 5.0 * a.sin())
        };
        let mut paths = Toolpaths::new();
        let polygon = Polygon::new(mm(&(0..n).map(corner).collect::<Vec<_>>()));
        paths.group(walls()).ring(&style(Role::OuterWall), &polygon, ChainInfo::LOOP);
        ChainBuf::new(paths.chain_at(0))
    };
    let (angle, arm) = (155f64.to_radians(), 0.2 * UNITS_PER_MM);
    assert!(ring(72).is_smooth(angle, arm) && !ring(4).is_smooth(angle, arm));
    assert!(!ring(72).is_smooth(angle, 1e9), "too short to tell");
}

/// A loop that goes along `points` and then back over a detour far from them.
fn seam_loop(pieces: &[&[(f64, f64)]]) -> ChainBuf {
    let mut paths = Toolpaths::new();
    let (first, last) = (pieces[0][0], *pieces[pieces.len() - 1].last().unwrap());
    let mut group = paths.group(walls());
    let mut chain = group.chain(ChainInfo::LOOP);
    for (i, piece) in pieces.iter().enumerate() {
        chain.path(&style(if i % 2 == 0 { Role::OuterWall } else { Role::OverhangWall }), &mm(piece));
    }
    let detour = mm(&[last, (last.0, -50.0), (first.0, -50.0), first]);
    chain.path(&style(Role::InnerWall), &detour);
    drop(chain);
    drop(group);
    ChainBuf::new(paths.chain_at(0))
}

/// Adds a scarf 20 mm long in 10 steps, and returns the x of the vertices of the start ramp and of the wall after it.
fn scarf(mut buf: ChainBuf, max_segment: f64) -> (Vec<f64>, Vec<f64>) {
    let params = ScarfParams {
        length: 20.0 * UNITS_PER_MM,
        max_segment: max_segment * UNITS_PER_MM,
        start_ratio: 0.0,
        gap: 0.0,
    };
    let volume = buf.chain().volume();
    let parts = buf.scarf(&params).unwrap();
    let chain = buf.chain();
    assert!(!chain.is_closed());
    let xs = |p: PathRef<'_>| p.points().iter().map(|p| p.to_mm().x).collect::<Vec<_>>();
    let ramp: Vec<_> = chain.paths().take(parts.start).collect();
    assert!(ramp.iter().all(|p| p.is_scarf()));
    let end: Vec<_> = chain.paths().skip(chain.path_count() - parts.end).collect();
    assert_eq!(ramp.iter().map(|&p| xs(p)).collect::<Vec<_>>().len(), end.len());
    assert_near(ramp[0].lifts().unwrap()[0].z.into(), -0.2, 1e-6);
    let top = *ramp[ramp.len() - 1].lifts().unwrap().last().unwrap();
    assert_eq!(top, Lift::NONE);
    assert_near(end[end.len() - 1].lifts().unwrap().last().unwrap().flow.into(), 0.0, 1e-9);
    // What the start leaves out, the end adds.
    assert_near(chain.volume(), volume, 2e-4 * volume);
    let flat = chain.path_at(parts.start);
    assert!(!flat.is_scarf());
    let mut start = Vec::new();
    ramp.into_iter().for_each(|p| start.extend(xs(p)));
    (start, xs(flat))
}

fn along_x(xs: &[f64]) -> Vec<(f64, f64)> {
    xs.iter().map(|&x| (x, 0.0)).collect()
}

// Orca: test_extrusion_entity.cpp "Scarf ramp leaves no short stub before the next loop vertex". The loops there are open
// lines; these return to their start, because a scarf needs a loop.
#[test]
fn scarf_leaves_no_stub() {
    let run = |xs: &[f64], max_segment| {
        let (ramp, flat) = scarf(seam_loop(&[&along_x(xs)]), max_segment);
        (*ramp.last().unwrap(), flat)
    };
    for vertex in [20.09, 20.1, 20.4] {
        let (end, flat) = run(&[0.0, 5.0, 10.0, 15.0, vertex, 25.0, 30.0], 2.0);
        assert_near(end, 20.0, 1e-4);
        assert_near(flat[1], 25.0, 1e-4);
        assert_near(*flat.last().unwrap(), 30.0, 1e-4);
    }
    let long = [0.0, 5.0, 10.0, 15.0, 21.5, 25.0, 30.0];
    for max_segment in [2.0, 20.0] {
        let (end, flat) = run(&long, max_segment);
        assert_near(end, 20.0, 1e-4);
        assert_near(flat[1], 21.5, 1e-4);
    }

    let bend = [(0.0, 0.0), (15.0, 0.0), (20.3, 0.0), (25.28, 0.436), (30.26, 0.872)];
    let (ramp, flat) = scarf(seam_loop(&[&bend]), 2.0);
    assert_near(*ramp.last().unwrap(), 20.0, 1e-4);
    assert_eq!(flat.len(), 3);
    let corner = [(0.0, 0.0), (15.0, 0.0), (20.3, 0.0), (24.63, 2.5), (28.96, 5.0)];
    let (ramp, flat) = scarf(seam_loop(&[&corner]), 2.0);
    assert_near(*ramp.last().unwrap(), 20.3, 1e-4);
    assert_eq!(flat.len(), 3);

    // The vertex also stays where the style changes.
    let (ramp, _) =
        scarf(seam_loop(&[&along_x(&[0.0, 5.0, 10.0, 15.0, 20.5]), &along_x(&[20.5, 30.0])]), 2.0);
    assert_near(*ramp.last().unwrap(), 20.5, 1e-4);
    // A ramp over two paths.
    let (ramp, flat) =
        scarf(seam_loop(&[&along_x(&[0.0, 5.0, 12.0]), &along_x(&[12.0, 15.0, 20.2, 25.0, 30.0])]), 2.0);
    assert_near(*ramp.last().unwrap(), 20.0, 1e-4);
    assert_near(flat[1], 25.0, 1e-4);
}

// Orca: test_extrusion_entity.cpp "Scarf loop drops the micro segments the seam insertion leaves at both ends"
#[test]
fn scarf_drops_micro_segments() {
    let rest = [5.0, 10.0, 15.0, 21.5, 25.0, 30.0];
    let whole: Vec<_> = [0.0, 0.003].into_iter().chain(rest).collect();
    let (ramp, _) = scarf(seam_loop(&[&along_x(&whole)]), 2.0);
    assert_eq!(ramp[0], 0.0);
    assert_near(ramp[1], 1.25, 1e-3);
    let tail: Vec<_> = [0.003].into_iter().chain(rest).collect();
    let (ramp, _) = scarf(seam_loop(&[&along_x(&[0.0, 0.003]), &along_x(&tail)]), 2.0);
    assert_near(ramp[1], 1.25, 1e-3);
    let coarse: Vec<_> = [0.0, 0.3].into_iter().chain(rest).collect();
    let (ramp, _) = scarf(seam_loop(&[&along_x(&coarse)]), 2.0);
    assert_near(ramp[1], 0.3, 1e-4);
}

#[test]
fn scarf_over_the_whole_loop() {
    let mut buf = ChainBuf::new(square_with_overhang().chain_at(0));
    let volume = buf.chain().volume();
    let length = buf.chain().length();
    let params = ScarfParams { length, max_segment: length / 10.0, start_ratio: 0.3, gap: 0.0 };
    let parts = buf.scarf(&params).unwrap();
    assert_eq!((parts, buf.chain().path_count()), (Scarf { start: 3, end: 3 }, 6));
    assert_near(buf.chain().volume(), volume, 1e-4);
    assert_near(buf.chain().path_at(2).lifts().unwrap().last().unwrap().z.into(), 0.0, 1e-9);
    assert_eq!(buf.scarf(&params), None, "not a loop anymore");

    // A gap shortens both ends, by twice its size.
    let mut gapped = ChainBuf::new(square_with_overhang().chain_at(0));
    gapped.scarf(&ScarfParams { gap: 0.1 * UNITS_PER_MM, ..params }).unwrap();
    let total = Path::new(gapped.chain().points()).length();
    assert_near(total, 2.0 * length - 0.4 * UNITS_PER_MM, 5.0);
}

/// Random loops with sudden changes of width, overhangs and lifts go through every operation. Their volume and shape
/// have to survive.
#[test]
fn editing_keeps_the_volume() {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut random = move |below: u32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 33) as u32 % below
    };
    for round in 0..2000 {
        let mut paths = Toolpaths::new();
        let mut group = paths.group(walls());
        let mut chain = group.chain(ChainInfo::LOOP);
        let start = Point::ZERO;
        let mut at = start;
        let pieces = 1 + random(5);
        for piece in 0..pieces {
            let mut points = vec![at];
            points.extend(
                (0..1 + random(4)).map(|_| Point::new(random(500_000) as i32, random(500_000) as i32)),
            );
            if piece == pieces - 1 {
                points.push(Point::new(123_456, 7));
                points.push(start);
            }
            at = points[points.len() - 1];
            let role = [Role::OuterWall, Role::OverhangWall][random(2) as usize];
            let widths: Vec<_> = points.iter().map(|_| 0.3 + 0.1 * random(5) as f32).collect();
            let lifts: Vec<_> =
                points.iter().map(|_| Lift { z: 0.01 * random(9) as f32, flow: 1.0 }).collect();
            let (widths, lifts) =
                ((random(2) == 0).then_some(&widths[..]), (random(3) == 0).then_some(&lifts[..]));
            chain.shaped(&style(role), &points, widths, lifts);
        }
        drop(chain);
        drop(group);
        let chain = paths.chain_at(0);
        assert!(chain.is_closed());
        let (volume, length) = (chain.volume(), chain.length());
        let check = |buf: &ChainBuf, what: &str| {
            let c = buf.chain();
            assert!(c.widths.is_empty() || c.widths.len() == c.points.len());
            assert!(c.lifts.is_empty() || c.lifts.len() == c.points.len());
            assert!(c.paths().all(|p| p.points().len() >= 2 && p.length() > 0.0), "round {round}: {what}");
            assert!(c.paths().zip(c.paths().skip(1)).all(|(a, b)| a.points().last() == b.points().first()));
        };

        let mut buf = ChainBuf::new(chain);
        check(&buf, "load");
        buf.reverse();
        assert_near(buf.chain().volume(), volume, 1e-9 * volume);
        let seam = Point::new(random(500_000) as i32, random(500_000) as i32);
        let at = buf.nearest(seam, random(2) == 0).unwrap();
        buf.start_at(at, 100.0);
        check(&buf, "start");
        assert!(buf.chain().is_closed() && buf.chain().points()[0].distance(at.point) <= 100.0);
        assert_near(buf.chain().volume(), volume, 1e-4 * volume);
        assert_near(buf.chain().length(), length, 20.0);

        let mut cut = buf.clone();
        let at = cut.at_length(length * f64::from(random(100)) / 100.0).unwrap();
        let rest = cut.split_off(at);
        check(&cut, "split");
        check(&rest, "rest");
        assert_near(cut.chain().volume() + rest.chain().volume(), volume, 1e-4 * volume);

        let gap = length * f64::from(random(100)) / 100.0;
        let mut clipped = buf.clone();
        clipped.clip_end(gap);
        check(&clipped, "clip");
        assert_near(clipped.chain().length(), length - gap, 20.0);

        let params = ScarfParams {
            length: length * f64::from(1 + random(120)) / 100.0,
            max_segment: length / 20.0,
            start_ratio: 0.1 * f64::from(random(9)),
            gap: 0.0,
        };
        let parts = buf.scarf(&params).unwrap();
        check(&buf, "scarf");
        let chain = buf.chain();
        let marks: Vec<_> = chain.paths().map(PathRef::is_scarf).collect();
        let wall = marks.len() - parts.start - parts.end;
        assert_eq!(marks, [vec![true; parts.start], vec![false; wall], vec![true; parts.end]].concat());
        // Trimming the seam and skipping a vertex move the line by up to 0.05 mm.
        assert_near(buf.chain().volume(), volume, 2e-2 * volume);
    }
}
