//! The whole step on small shapes, given by their outline at each height.

use std::f64::consts::FRAC_PI_3;
use std::sync::Arc;

use rslicer_config::{DynamicConfig, ObjectConfig, OptionId, PrintConfig, RegionConfig, Settings};
use rslicer_geometry::{
    AreaOps, ExPolygon, Keep, MultiPolygon, Path, Point, Polygon, Rect, Ring, UNITS_PER_MM, Vector,
};
use rslicer_print::{
    CancelToken, ChainRef, GroupRef, Hazards, HeightProfile, IslandLayer, Job, LayerId, LayerPlan, Layered,
    ObjectContext, ObjectId, PlanOptions, RegionAreas, RegionContext, Role, Roles, SlicingParams,
    StrokeWidth, Toolpaths, Tools, WallAreas,
};

use crate::walls;

const GENERATORS: [&str; 2] = ["classic", "arachne"];
const SEQUENCES: [&str; 3] = ["inner wall/outer wall", "outer wall/inner wall", "inner-outer-inner wall"];

const MM: f64 = UNITS_PER_MM;

type Options<'a> = &'a [(&'a str, &'a str)];

struct Printed {
    layers: Vec<MultiPolygon>,
    toolpaths: Layered<Toolpaths>,
    areas: Layered<WallAreas>,
    hazards: Layered<Hazards>,
}

/// Layers of 0.2 mm. A layer has the outline of the shape in its middle, once for each region.
fn print_regions(
    height: f64,
    regions: &[(&dyn Fn(f64) -> MultiPolygon, Options)],
    options: Options,
    rotation: f64,
) -> Printed {
    let config = |own: Options| {
        let mut config = DynamicConfig::new();
        let common = [
            ("layer_height", "0.2"),
            ("initial_layer_print_height", "0.2"),
            ("initial_layer_line_width", "0"),
            ("nozzle_diameter", "0.4"),
            ("sparse_infill_density", "15%"),
            ("brim_type", "no_brim"),
        ];
        for (key, value) in common.iter().chain(options).chain(own) {
            config.set_orca_text(OptionId::from_orca_name(key).unwrap(), value).unwrap();
        }
        config
    };
    let common = config(&[]);
    let (print, object) = (PrintConfig::from_lookup(&common), ObjectConfig::from_lookup(&common));
    let tools = Tools::new(&print, false);
    let slicing = SlicingParams::new(&print, &object, &tools, &[], height, 1.0).unwrap();
    let plan =
        LayerPlan::new(&slicing, &HeightProfile::from_ranges(&slicing, &[]), PlanOptions::default()).unwrap();
    let outlines: Layered<RegionAreas> = plan
        .iter()
        .map(|(_, layer)| {
            let areas: Vec<_> =
                regions.iter().map(|(shape, _)| shape(layer.print_z - layer.height / 2.0)).collect();
            RegionAreas::from_regions(areas.iter().map(|areas| areas.iter()))
        })
        .collect();
    let layers: Vec<MultiPolygon> = outlines.iter().map(|(_, areas)| areas.all().merged()).collect();
    let islands: Layered<IslandLayer> = layers.iter().cloned().map(IslandLayer::new).collect();
    let object = ObjectContext {
        id: ObjectId(0),
        print: Arc::new(print),
        config: Arc::new(object),
        regions: regions
            .iter()
            .map(|(_, own)| RegionContext { config: Arc::new(RegionConfig::from_lookup(&config(own))) })
            .collect(),
        tools: Arc::new(tools),
        slicing,
        plan: Arc::new(plan),
        bounds: layers.iter().filter(|l| !l.is_empty()).fold(Rect::EMPTY, |all, l| all.union(l.bounds())),
    };
    let job = Job::new(CancelToken::default(), Arc::new(()));
    let (toolpaths, areas, hazards) = walls(&job, &object, &islands, &outlines, rotation).unwrap();
    Printed { layers, toolpaths, areas, hazards }
}

fn print(height: f64, shape: impl Fn(f64) -> MultiPolygon, options: Options) -> Printed {
    print_regions(height, &[(&shape, &[])], options, 0.0)
}

impl Printed {
    fn layer(&self, index: usize) -> &Toolpaths {
        &self.toolpaths[LayerId::from_index(index)]
    }

    fn fill(&self, index: usize) -> MultiPolygon {
        self.areas[LayerId::from_index(index)].fill.all().merged()
    }

    /// Length of the walls of a layer in mm.
    fn length(&self, index: usize) -> f64 {
        self.layer(index).paths().filter(|p| p.role() != Role::GapFill).map(|p| p.length()).sum::<f64>() / MM
    }

    fn length_of(&self, index: usize, role: Role) -> f64 {
        self.layer(index).paths().filter(|p| p.role() == role).map(|p| p.length()).sum::<f64>() / MM
    }

    fn length_within(&self, index: usize, role: Role, area: &MultiPolygon) -> f64 {
        let paths = self.layer(index).paths().filter(|p| p.role() == role).map(|p| Path::new(p.points()));
        area.clip_paths(paths, Keep::Inside).iter().map(|p| p.length()).sum::<f64>() / MM
    }

    /// The area that lines of a layer cover in mm², and by how much more plastic than that they take.
    fn coverage(&self, index: usize) -> (f64, f64) {
        let layer = self.layer(index);
        let strokes = layer.paths().flat_map(|path| path.strokes(StrokeWidth::Line));
        let strokes: Vec<_> = strokes
            .map(|s| {
                let round = rslicer_geometry::Join::Round { tolerance: 200.0 };
                let cap = rslicer_geometry::Cap::Butt;
                rslicer_geometry::stroke([Path::new(s.points)], s.radius, round, cap)
            })
            .collect();
        (strokes.merged().area() / MM / MM, layer.volume() / 0.2)
    }
}

fn mm(value: f64) -> i32 {
    (value * MM).round() as i32
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> MultiPolygon {
    let corners = [(x, y), (x + width, y), (x + width, y + height), (x, y + height)];
    let ring: Polygon = corners.iter().map(|&(x, y)| Point::new(mm(x), mm(y))).collect();
    ExPolygon::from(ring).into()
}

fn circle(radius: f64) -> MultiPolygon {
    ExPolygon::from(Polygon::regular(radius * MM, 90)).into()
}

fn moved(area: &MultiPolygon, x: f64, y: f64) -> MultiPolygon {
    let mut area = area.clone();
    area.translate(Vector::from_mm((x, y).into()));
    area
}

const RADIUS: f64 = 11.5;

fn tube(wall: f64) -> MultiPolygon {
    circle(RADIUS).difference(&circle(RADIUS - wall))
}

/// With walls of 0.5 mm, two of them fill a tube wall of 1 mm, and each 0.5 mm more make room for another.
fn tube_options<'a>(generator: &'a str, loops: &'a str, sequence: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("wall_generator", generator),
        ("wall_loops", loops),
        ("wall_sequence", sequence),
        ("wall_direction", "ccw"),
        ("outer_wall_line_width", "0.5"),
        ("inner_wall_line_width", "0.5"),
        ("precise_outer_wall", "1"),
        ("detect_overhang_wall", "1"),
        ("overhang_reverse_threshold", "0%"),
        ("only_one_wall_top", "0"),
        ("only_one_wall_first_layer", "0"),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Contour,
    Hole,
    /// In the middle, and so part of both sides.
    Center,
}

/// The side, inset and direction of the loops around a tube.
fn tube_loops(layer: &Toolpaths, wall: f64) -> Vec<(Side, u8, bool)> {
    let center = RADIUS - wall / 2.0;
    let side = |chain: ChainRef<'_>| {
        let points = chain.points();
        let radius = points.iter().map(|p| p.distance(Point::ZERO)).sum::<f64>() / points.len() as f64 / MM;
        match radius - center {
            d if d > 0.1 => Side::Contour,
            d if d < -0.1 => Side::Hole,
            _ => Side::Center,
        }
    };
    let loops = layer.chains().filter(|chain| chain.is_closed() && !chain.roles().contains(Role::GapFill));
    loops.map(|chain| (side(chain), chain.info().inset, is_ccw(chain))).collect()
}

fn is_ccw(chain: ChainRef<'_>) -> bool {
    Ring::new(chain.points()).is_ccw()
}

fn insets_on(side: Side, loops: &[(Side, u8, bool)]) -> Vec<u8> {
    loops.iter().filter(|l| l.0 == side || l.0 == Side::Center).map(|l| l.1).collect()
}

fn expected_insets(sequence: &str, first_layer: bool, deepest: u8) -> Vec<u8> {
    if sequence == SEQUENCES[0] || (sequence == SEQUENCES[2] && first_layer) {
        (0..=deepest).rev().collect()
    } else if sequence == SEQUENCES[1] || deepest < 2 {
        (0..=deepest).collect()
    } else {
        (2..=deepest).rev().chain([0, 1]).collect()
    }
}

// Orca: test_perimeters.cpp, "Each side of a tube wall prints its walls in the wall sequence order"
#[test]
fn both_sides_of_a_tube_follow_the_sequence() {
    let cases =
        [(1.5, "3", [1, 2]), (2.0, "2", [2, 2]), (2.5, "3", [2, 3]), (3.0, "3", [3, 3]), (4.0, "4", [4, 4])];
    for (wall, loops, counts) in cases {
        for (generator, count) in GENERATORS.into_iter().zip(counts) {
            for sequence in SEQUENCES {
                let printed = print(1.0, |_| tube(wall), &tube_options(generator, loops, sequence));
                for layer in 0..5 {
                    let loops = tube_loops(printed.layer(layer), wall);
                    for side in [Side::Contour, Side::Hole] {
                        let expected = expected_insets(sequence, layer == 0, count - 1);
                        let what = format!(
                            "{side:?} of {wall} mm, {generator}, {sequence}, layer {layer}: {loops:?}"
                        );
                        assert_eq!(insets_on(side, &loops), expected, "{what}");
                    }
                }
            }
        }
    }
}

// Orca: test_perimeters.cpp, "A thin wall hole is printed before the contour unless the outer walls go first" and
// "Inner/Outer/Inner prints the hole of a narrow tube wall first and the middle last"
#[test]
fn hole_of_a_narrow_tube_goes_first() {
    for generator in GENERATORS {
        for sequence in SEQUENCES {
            let printed = print(1.0, |_| tube(1.0), &tube_options(generator, "3", sequence));
            for layer in 0..5 {
                let sides: Vec<Side> = tube_loops(printed.layer(layer), 1.0).iter().map(|l| l.0).collect();
                let mut expected = [Side::Hole, Side::Contour];
                if sequence == SEQUENCES[1] {
                    expected.reverse();
                }
                assert_eq!(sides, expected, "{generator}, {sequence}, layer {layer}");
            }
        }
        let printed = print(1.0, |_| tube(1.5), &tube_options(generator, "3", SEQUENCES[2]));
        let order: Vec<_> = tube_loops(printed.layer(2), 1.5).iter().map(|l| (l.0, l.1)).collect();
        let mut expected = vec![(Side::Hole, 0), (Side::Contour, 0)];
        if generator == "arachne" {
            expected.push((Side::Center, 1));
        }
        assert_eq!(order, expected, "{generator}");
    }
}

// Orca: test_perimeters.cpp, "Inner/Outer/Inner prints both outer walls of a pinched wall before the inner walls they
// share"
#[test]
fn pinched_wall_is_sandwiched() {
    let lobe = circle(12.0);
    let shape = moved(&lobe, 0.0, 7.0).union(&moved(&lobe, 0.0, -7.0)).difference(&circle(8.75));
    let printed = print(1.0, |_| shape.clone(), &tube_options("arachne", "3", SEQUENCES[2]));
    for layer in 1..5 {
        let insets: Vec<u8> = printed.layer(layer).chains().map(|chain| chain.info().inset).collect();
        let first = insets.iter().position(|&inset| inset == 0).unwrap();
        assert!(insets[..first].iter().all(|&inset| inset >= 2) && first > 0, "{insets:?}");
        assert_eq!(insets[first + 1], 0, "{insets:?}");
        assert!(
            insets[first + 2..].iter().all(|&inset| inset == 1) && insets.len() > first + 2,
            "{insets:?}"
        );
    }
}

// Orca: test_perimeters.cpp, "Tube walls run in the wall direction and hole walls against it"
#[test]
fn walls_run_in_the_wanted_direction() {
    for wall in [1.0, 1.5, 2.0, 3.0] {
        for generator in GENERATORS {
            for direction in ["ccw", "cw"] {
                let mut options = tube_options(generator, "3", SEQUENCES[0]);
                options.push(("wall_direction", direction));
                let printed = print(0.6, |_| tube(wall), &options);
                for (side, inset, ccw) in tube_loops(printed.layer(1), wall) {
                    let with_contour = side != Side::Hole || wall == 1.0;
                    let what = format!("{side:?} {inset} of {wall} mm, {generator}, {direction}");
                    assert_eq!(ccw, with_contour == (direction == "ccw"), "{what}");
                }
            }
        }
    }
}

// Orca: test_perimeters.cpp, "Reverse on even reverses the tube walls of every other layer"
#[test]
fn every_other_layer_is_reversed() {
    for wall in [1.0, 1.5, 3.0] {
        for generator in GENERATORS {
            for internal_only in ["0", "1"] {
                let loops = |reverse| {
                    let mut options = tube_options(generator, "3", SEQUENCES[0]);
                    options.extend([
                        ("overhang_reverse", reverse),
                        ("overhang_reverse_internal_only", internal_only),
                    ]);
                    let printed = print(1.0, |_| tube(wall), &options);
                    (0..5).map(|layer| tube_loops(printed.layer(layer), wall)).collect::<Vec<_>>()
                };
                for (layer, (plain, reversed)) in loops("0").into_iter().zip(loops("1")).enumerate() {
                    let expected: Vec<_> = plain
                        .into_iter()
                        .map(|(side, inset, ccw)| {
                            let flips = layer % 2 == 1 && (internal_only == "0" || inset > 0);
                            (side, inset, ccw != flips)
                        })
                        .collect();
                    assert_eq!(reversed, expected, "{wall} mm, {generator}, {internal_only}, layer {layer}");
                }
            }
        }
    }
}

// Orca: test_perimeters.cpp, "A brim against the outer walls makes the first layer print them first"
#[test]
fn outer_walls_go_first_next_to_a_brim() {
    let brims = [
        ("no_brim", "5", false),
        ("inner_only", "5", false),
        ("auto_brim", "5", false),
        ("outer_only", "0", false),
        ("outer_only", "5", true),
        ("outer_and_inner", "5", true),
    ];
    for (kind, width, outer_first) in brims {
        for generator in GENERATORS {
            for sequence in [SEQUENCES[0], SEQUENCES[2]] {
                let mut options = tube_options(generator, "3", sequence);
                options.extend([("brim_type", kind), ("brim_width", width)]);
                let printed = print(0.6, |_| tube(3.0), &options);
                for layer in 0..2 {
                    let loops = tube_loops(printed.layer(layer), 3.0);
                    let sequence = if outer_first && layer == 0 { SEQUENCES[1] } else { sequence };
                    let expected = expected_insets(sequence, layer == 0, 2);
                    assert_eq!(
                        insets_on(Side::Contour, &loops),
                        expected,
                        "{kind} {width}, {generator}, {layer}"
                    );
                    assert_eq!(
                        insets_on(Side::Hole, &loops),
                        expected,
                        "{kind} {width}, {generator}, {layer}"
                    );
                }
            }
        }
    }
}

/// 60 x 60 x 5 mm with a 54 mm wide column on top.
fn step(z: f64) -> MultiPolygon {
    if z < 5.0 { rect(0.0, 0.0, 60.0, 60.0) } else { rect(3.0, 3.0, 54.0, 54.0) }
}

const LEDGE: usize = 24;

fn one_wall_options<'a>(
    generator: &'a str,
    one: &'a str,
    density: &'a str,
    expansion: &'a str,
) -> Vec<(&'a str, &'a str)> {
    vec![
        ("wall_generator", generator),
        ("wall_loops", "3"),
        ("only_one_wall_top", one),
        ("only_one_wall_first_layer", "0"),
        ("top_shell_layers", "3"),
        ("bottom_shell_layers", "3"),
        ("top_surface_density", density),
        ("top_surface_expansion", expansion),
        ("min_width_top_surface", "0"),
    ]
}

// Orca: test_perimeters.cpp, "Only one wall on top surfaces drops inner walls only where a top fill replaces them"
#[test]
fn one_wall_below_the_top() {
    for generator in GENERATORS {
        let length = |one, density, expansion| {
            print(6.0, step, &one_wall_options(generator, one, density, expansion)).length(LEDGE)
        };
        let plain = length("0", "100%", "2");
        let one = length("1", "100%", "2");
        assert!(one < plain, "{generator}: {one} {plain}");
        for other in [length("1", "0%", "2"), length("1", "100%", "0")] {
            assert!(one < other && other < plain, "{generator}: {one} {other} {plain}");
        }
    }
}

// Orca: test_perimeters.cpp, "Top surface density does not affect a slice without a top shell"
#[test]
fn no_top_surface_without_a_top_shell() {
    for generator in GENERATORS {
        let print = |one| {
            let mut options = one_wall_options(generator, one, "100%", "0");
            options.push(("top_shell_layers", "0"));
            print(6.0, step, &options)
        };
        assert_eq!(print("1").layer(LEDGE), print("0").layer(LEDGE), "{generator}");
    }
}

// Orca: test_perimeters.cpp, "Only one wall on the first layer needs a bottom shell"
#[test]
fn one_wall_on_the_first_layer() {
    for generator in GENERATORS {
        let length = |one, shells| {
            let mut options = one_wall_options(generator, "0", "100%", "0");
            options.extend([("only_one_wall_first_layer", one), ("bottom_shell_layers", shells)]);
            print(1.0, step, &options).length(0)
        };
        assert!(length("1", "3") < 0.4 * length("0", "3"), "{generator}");
        assert_eq!(length("1", "0"), length("0", "0"), "{generator}");
    }
}

// Orca: test_perimeters.cpp, "Only one wall on top surfaces keeps the top fill off inner walls that cross it between
// their vertices" and "... keeps the Arachne inner walls under the geometry that keeps rising"
#[test]
fn inner_walls_stay_off_the_top_between_posts() {
    let posts = |z: f64| {
        let corners = [(0.0, 0.0), (30.0, 0.0), (0.0, 30.0), (30.0, 30.0)];
        let posts: Vec<_> = corners.iter().map(|&(x, y)| rect(x, y, 10.0, 10.0)).collect();
        if z < 5.0 { rect(0.0, 0.0, 40.0, 40.0) } else { posts.merged() }
    };
    for generator in GENERATORS {
        let printed = print(6.0, posts, &one_wall_options(generator, "1", "100%", "2"));
        let above = &printed.layers[LEDGE + 1];
        let top = printed.layers[LEDGE].difference(&above.offset(0.5 * MM));
        let below = printed.length_within(LEDGE - 1, Role::InnerWall, &top);
        assert!(below > 100.0, "{generator}: {below}");
        assert!(printed.length_within(LEDGE, Role::InnerWall, &top) < 1.0, "{generator}");
        if generator == "arachne" {
            let kept = printed.length_within(LEDGE, Role::InnerWall, above);
            assert!(kept > 80.0, "{kept}");
        }
    }
}

// Orca: test_perimeters.cpp, "Only one wall on top surfaces keeps the top fill off the inner wall beside the outer wall"
#[test]
fn inner_walls_stay_off_a_ledge() {
    for generator in GENERATORS {
        let mut options = one_wall_options(generator, "1", "100%", "2");
        options.push(("precise_outer_wall", "0"));
        let printed = print(6.0, step, &options);
        let top = printed.layers[LEDGE].difference(&printed.layers[LEDGE + 1].offset(0.5 * MM));
        assert!(printed.length_within(LEDGE, Role::InnerWall, &top) < 1.0, "{generator}");
        assert!(printed.length_within(LEDGE - 1, Role::InnerWall, &top) > 100.0, "{generator}");
    }
}

// Orca: test_perimeters.cpp, "Only one wall on top surfaces keeps the inner walls of narrow walls away from the top
// surface"
#[test]
fn narrow_walls_away_from_the_top_keep_theirs() {
    const WALL: f64 = 1.186;
    let shape = |z: f64| {
        let bore = rect(WALL, WALL, 20.0 - 2.0 * WALL, 30.0 - 2.0 * WALL);
        let tube = rect(0.0, 0.0, 20.0, 30.0).difference(&bore);
        if z < 5.0 { tube.union(&rect(0.0, -8.0, 20.0, 8.5).difference(&bore)) } else { tube }
    };
    let far = rect(-1.0, 27.0, 22.0, 4.0);
    for expansion in ["0", "2"] {
        let print = |one| {
            let mut options = one_wall_options("arachne", one, "100%", expansion);
            options.extend([
                ("wall_loops", "2"),
                ("line_width", "0.42"),
                ("outer_wall_line_width", "0.42"),
                ("inner_wall_line_width", "0.45"),
                ("min_bead_width", "85%"),
                ("precise_outer_wall", "1"),
                ("wall_sequence", SEQUENCES[0]),
            ]);
            print(6.0, shape, &options)
        };
        let (plain, one) = (print("0"), print("1"));
        assert!(one.length(LEDGE) < plain.length(LEDGE));
        let far = [&plain, &one].map(|printed| printed.length_within(LEDGE, Role::InnerWall, &far));
        assert!(far[0] > 10.0 && (far[0] - far[1]).abs() < 1.0, "{expansion}: {far:?}");
    }
}

// Orca: test_perimeters.cpp, "Walls beside a top surface keep their order by depth with only one wall on top"
#[test]
fn walls_beside_a_top_are_ordered_by_depth() {
    // A slab with a collar around a hole, and a cup with a floor.
    let slab = |z: f64| {
        let collar = circle(5.0);
        let slab = if z < 2.0 { rect(-12.0, -12.0, 24.0, 24.0).union(&collar) } else { collar };
        slab.difference(&circle(3.0))
    };
    let cup = |z: f64| if z < 1.2 { circle(6.0) } else { circle(6.0).difference(&circle(4.0)) };
    let shapes: [(&dyn Fn(f64) -> MultiPolygon, usize); 2] = [(&slab, 9), (&cup, 5)];
    for (shape, layer) in shapes {
        for sequence in SEQUENCES {
            let mut options = tube_options("arachne", "3", sequence);
            options.extend([("only_one_wall_top", "1"), ("top_surface_expansion", "0")]);
            let printed = print(4.0, shape, &options);
            let mut radii = Vec::new();
            for chain in printed.layer(layer).chains() {
                let points = chain.points();
                let radius =
                    points.iter().map(|p| p.distance(Point::ZERO)).sum::<f64>() / points.len() as f64 / MM;
                if radius < 8.0 {
                    radii.push((radius, chain.info().inset));
                }
            }
            let outer = radii.iter().position(|r| r.1 == 0).unwrap();
            let others = (0..radii.len()).filter(|&i| i != outer);
            let (third, second): (Vec<_>, Vec<_>) =
                others.partition(|&i| (radii[i].0 - radii[outer].0).abs() > 0.75);
            let before = |a: &[usize], b: &[usize]| a.iter().max() < b.iter().min();
            assert!(!second.is_empty() && !third.is_empty());
            let right = match sequence {
                "inner wall/outer wall" => before(&third, &second) && before(&second, &[outer]),
                "outer wall/inner wall" => before(&[outer], &second) && before(&second, &third),
                _ => before(&third, &[outer]) && before(&[outer], &second),
            };
            assert!(right, "{sequence}, layer {layer}: {radii:?}");
        }
    }
}

/// Its radius grows by 1 mm per layer, so that each layer's outer walls are next to those below.
fn flared(z: f64) -> MultiPolygon {
    circle(3.0 + 5.0 * z)
}

/// 30 mm wide with a cavity below 6 mm and a small hole down through its ceiling.
fn over_cavity(z: f64) -> MultiPolygon {
    let block = rect(0.0, 0.0, 30.0, 30.0);
    match z {
        z if z < 2.0 => block,
        z if z < 6.0 => block.difference(&rect(5.0, 5.0, 20.0, 20.0)),
        _ => block.difference(&rect(13.0, 13.0, 4.0, 4.0)),
    }
}

fn hangs(chain: ChainRef<'_>) -> bool {
    chain.is_closed() && chain.paths().all(|path| path.role() == Role::OverhangWall)
}

fn unsupported_options<'a>(generator: &'a str, last: &'a str) -> [(&'a str, &'a str); 5] {
    [
        ("wall_generator", generator),
        ("wall_loops", "3"),
        ("detect_overhang_wall", "1"),
        ("wall_sequence", SEQUENCES[1]),
        ("unsupported_wall_last", last),
    ]
}

// Orca: test_perimeters.cpp, "Unsupported wall loops are extruded after the walls that anchor them"
#[test]
fn unsupported_loops_go_last() {
    for generator in GENERATORS {
        let [off, on] = ["0", "1"].map(|last| print(3.0, flared, &unsupported_options(generator, last)));
        let hanging = |printed: &Printed| -> Vec<Vec<(bool, u8)>> {
            let layers = printed.toolpaths.iter();
            layers.map(|(_, layer)| layer.chains().map(|c| (hangs(c), c.info().inset)).collect()).collect()
        };
        let (off, on) = (hanging(&off), hanging(&on));
        assert!(on.iter().flatten().any(|c| c.0), "{generator}");
        assert!(off.iter().any(|layer| !layer.is_sorted_by_key(|c| c.0)), "{generator}: {off:?}");
        for layer in &on {
            assert!(layer.is_sorted_by_key(|c| c.0), "{generator}: {layer:?}");
            let hanging = layer.iter().filter(|c| c.0);
            assert!(hanging.is_sorted_by_key(|c| std::cmp::Reverse(c.1)), "{generator}: {layer:?}");
        }
    }
}

// Orca: test_perimeters.cpp, "A wall loop out of reach of the layer below waits for the infill"
#[test]
fn loops_out_of_reach_wait_for_infill() {
    const CEILING: usize = 30;
    for generator in GENERATORS {
        let waiting = |shape: fn(f64) -> MultiPolygon, last| -> Vec<Vec<bool>> {
            let printed = print(6.6, shape, &unsupported_options(generator, last));
            let layers = printed.toolpaths.iter();
            layers
                .map(|(_, l)| l.chains().filter(|&c| hangs(c)).map(|c| c.info().after_infill).collect())
                .collect()
        };
        let ceiling = &waiting(over_cavity, "1")[CEILING];
        assert!(ceiling.len() >= 3 && ceiling.iter().all(|&waits| waits), "{generator}: {ceiling:?}");
        assert!(waiting(over_cavity, "0")[CEILING].iter().all(|&waits| !waits), "{generator}");
        assert!(waiting(flared, "1").iter().flatten().all(|&waits| !waits), "{generator}");
    }
}

// Orca: test_perimeters.cpp, "A lower layer sliver too thin to print does not support the wall above it"
#[test]
fn unprintable_slivers_support_nothing() {
    for generator in GENERATORS {
        for thin in ["0", "1"] {
            let overhang = |rib: f64| {
                let shape = |z: f64| {
                    let tower = rect(0.0, 0.0, 4.0, 5.0);
                    match z {
                        z if z > 5.0 => rect(0.0, 0.0, 24.0, 5.0),
                        _ if rib > 0.0 => tower.union(&rect(3.9, 0.0, 20.1, rib)),
                        _ => tower,
                    }
                };
                let options = [
                    ("wall_generator", generator),
                    ("wall_loops", "2"),
                    ("detect_thin_wall", thin),
                    ("detect_overhang_wall", "1"),
                    ("outer_wall_line_width", "0.42"),
                    ("inner_wall_line_width", "0.45"),
                    ("min_feature_size", "25%"),
                ];
                print(6.0, shape, &options).length_of(25, Role::OverhangWall)
            };
            let [none, unprintable, printable] = [0.0, 0.08, 0.3].map(overhang);
            let what = format!("{generator}, {thin}: {none} {unprintable} {printable}");
            assert!(none > 30.0 && (none - unprintable).abs() < 1.0 && printable < none - 15.0, "{what}");
        }
    }
}

// Orca: test_perimeters.cpp, "Fuzzy skin leaves the walls of a bridge smooth" and "... over an empty layer smooth"
#[test]
fn walls_in_the_air_are_not_fuzzy() {
    let bridge = |z: f64| {
        let deck = rect(0.0, 0.0, 50.0, 10.0);
        if z > 5.0 { deck } else { deck.difference(&rect(5.0, -1.0, 40.0, 12.0)) }
    };
    let floating =
        |z: f64| if (3.0..5.0).contains(&z) { MultiPolygon::new() } else { rect(0.0, 0.0, 50.0, 10.0) };
    for generator in GENERATORS {
        let options = [("wall_generator", generator), ("wall_loops", "1"), ("fuzzy_skin", "external")];
        for printed in [print(6.0, bridge, &options), print(6.0, floating, &options)] {
            // How far the lower wall strays from being straight between the pillars.
            let spread = |layer: usize| {
                let points = printed
                    .layer(layer)
                    .points()
                    .iter()
                    .filter(|p| p.y < mm(5.0) && (mm(10.0)..mm(40.0)).contains(&p.x));
                let (low, high) = points.fold((i32::MAX, i32::MIN), |(a, b), p| (a.min(p.y), b.max(p.y)));
                f64::from(high.saturating_sub(low)) / MM
            };
            assert!(spread(25) < 0.001, "{generator}: {}", spread(25));
            assert!(spread(27) > 0.1, "{generator}: {}", spread(27));
        }
    }
}

#[test]
fn walls_and_infill_fill_the_layer() {
    for generator in GENERATORS {
        for wall in [2.0, 2.3, 2.9, 3.4, 6.0] {
            let mut options = tube_options(generator, "3", SEQUENCES[0]);
            options.push(("gap_infill_speed", "30"));
            let printed = print(0.6, |_| tube(wall), &options);
            let whole = printed.layers[1].area() / MM / MM;
            let fill = printed.areas[LayerId::from_index(1)].without_overlap.all().merged().area() / MM / MM;
            let (covered, plastic) = printed.coverage(1);
            let what =
                format!("{generator} {wall}: {whole} mm², {covered} covered, {plastic} plastic, {fill} fill");
            // Constant widths leave gaps that are too narrow for a line of their own.
            let least = if generator == "classic" { 0.9 } else { 0.95 };
            assert!((least..1.02).contains(&((plastic + fill) / whole)), "{what}");
            assert!(covered + fill > 0.93 * whole && covered < 1.02 * whole, "{what}");
            if wall < 3.0 {
                assert!(fill < 0.01 * whole, "{what}");
            }
        }
    }
}

#[test]
fn thin_lines_need_an_option() {
    let shape = |_: f64| rect(0.0, 0.0, 10.0, 10.0).union(&rect(9.0, 5.0, 10.0, 0.3));
    let length = |generator, thin| {
        let options =
            [("wall_generator", generator), ("detect_thin_wall", thin), ("outer_wall_line_width", "0.42")];
        let printed = print(0.6, shape, &options);
        printed.length_within(1, Role::OuterWall, &rect(11.0, 4.0, 10.0, 2.0))
    };
    assert_eq!(length("classic", "0"), 0.0);
    assert!(length("classic", "1") > 7.0);
    assert!(length("arachne", "0") > 7.0);
}

#[test]
fn walls_that_hang_over_are_split() {
    for generator in GENERATORS {
        // Reaches 2 mm out on one side from 1 mm up.
        let shape = |z: f64| rect(0.0, 0.0, if z < 1.0 { 20.0 } else { 22.0 }, 10.0);
        let print = |detect| {
            let options =
                [("wall_generator", generator), ("wall_loops", "2"), ("detect_overhang_wall", detect)];
            print(2.0, shape, &options)
        };
        let printed = print("1");
        let overhang = printed.length_of(5, Role::OverhangWall);
        // Two loops with one long and two short sides each.
        assert!((20.0..30.0).contains(&overhang), "{generator}: {overhang}");
        assert_eq!(printed.length_of(4, Role::OverhangWall) + printed.length_of(6, Role::OverhangWall), 0.0);
        for chain in printed.layer(5).chains() {
            assert!(chain.is_closed() && chain.paths().len() > 1);
            assert_eq!(chain.points().first(), chain.points().last());
        }
        assert_eq!(print("0").length_of(5, Role::OverhangWall), 0.0);
        let hazards = &printed.hazards[LayerId::from_index(5)];
        assert!(hazards.overhangs.area() > 15.0 * MM * MM, "{generator}");
        assert!(printed.hazards[LayerId::from_index(6)].overhangs.is_empty());
    }
}

#[test]
fn extra_walls_hold_up_overhangs() {
    for generator in GENERATORS {
        let shape = |z: f64| rect(0.0, 0.0, if z < 1.0 { 20.0 } else { 24.0 }, 20.0);
        let [without, with] = ["0", "1"].map(|extra| {
            let options = [
                ("wall_generator", generator),
                ("wall_loops", "2"),
                ("detect_overhang_wall", "1"),
                ("extra_perimeters_on_overhangs", extra),
            ];
            print(2.0, shape, &options)
        });
        let lengths = [&without, &with].map(|printed| printed.length_of(5, Role::OverhangWall));
        assert!(lengths[1] > lengths[0] + 60.0, "{generator}: {lengths:?}");
        assert!(with.fill(5).area() < without.fill(5).area() - 40.0 * MM * MM, "{generator}");
        assert_eq!(with.layer(7), without.layer(7), "{generator}");
    }
}

#[test]
fn inner_and_outer_walls_can_have_two_filaments() {
    // The ledge takes extra walls.
    let shape = |z: f64| rect(0.0, 0.0, if z < 1.0 { 20.0 } else { 24.0 }, 20.0);
    for generator in GENERATORS {
        for loops in ["1", "3"] {
            let options = [
                ("wall_generator", generator),
                ("wall_loops", loops),
                ("detect_overhang_wall", "1"),
                ("extra_perimeters_on_overhangs", "1"),
                ("filament_diameter", "1.75,1.75"),
                ("inner_wall_filament_id", "2"),
            ];
            let printed = print(2.0, shape, &options);
            for (_, layer) in printed.toolpaths.iter() {
                let walls = layer.groups().filter(|g| g.roles().intersects(Roles::WALLS));
                let inner: Vec<bool> = walls.clone().map(|g| g.is_inner_wall()).collect();
                let expected: &[bool] = if loops == "1" { &[false] } else { &[true, false] };
                assert_eq!(inner, expected, "{generator}, {loops} walls");
                let outer = walls.filter(|g| !g.is_inner_wall()).flat_map(|g| g.chains());
                assert!(outer.filter(|c| c.is_closed()).all(|c| c.info().inset == 0), "{generator}");
            }
            let hanging = |g: GroupRef| g.is_inner_wall() && g.roles().contains(Role::OverhangWall);
            let any = printed.toolpaths.iter().any(|(_, layer)| layer.groups().any(hanging));
            assert_eq!(any, loops == "3", "{generator}");
        }
    }
}

#[test]
fn counterbores_are_bridged() {
    // A hole of 3 mm above one of 8 mm.
    let block = rect(-10.0, -10.0, 20.0, 20.0);
    let shape = |z: f64| block.difference(&circle(if z < 1.0 { 4.0 } else { 1.5 }));
    for generator in GENERATORS {
        let [none, partial, closed] = ["none", "partiallybridge", "sacrificiallayer"].map(|mode| {
            let options =
                [("wall_generator", generator), ("wall_loops", "2"), ("counterbore_hole_bridging", mode)];
            print(2.0, shape, &options)
        });
        let hole = circle(1.2);
        let filled = |printed: &Printed| printed.fill(5).intersection(&hole).area() / hole.area();
        assert_eq!(filled(&none), 0.0);
        assert!(filled(&closed) > 0.99, "{generator}: {}", filled(&closed));
        // No walls hang in the air around the small hole.
        let around = circle(2.5);
        let walls = |printed: &Printed| {
            printed.length_within(5, Role::OverhangWall, &around)
                + printed.length_within(5, Role::OuterWall, &around)
        };
        assert!(walls(&none) > 9.0, "{generator}");
        assert!(walls(&closed) == 0.0 && walls(&partial) < 1.0, "{generator}: {}", walls(&partial));
        assert_eq!(none.layer(7), closed.layer(7), "{generator}");
    }
}

#[test]
fn bridges_over_counterbores_turn_with_the_model() {
    let block = rect(-10.0, -10.0, 20.0, 20.0);
    let shape = |z: f64| block.difference(&circle(if z < 1.0 { 4.0 } else { 1.5 }));
    let fill = |angle: &str, align: &str, rotation: f64| {
        let options = [
            ("counterbore_hole_bridging", "partiallybridge"),
            ("bridge_angle", angle),
            ("align_infill_direction_to_model", align),
        ];
        print_regions(2.0, &[(&shape, &[])], &options, rotation).fill(5)
    };
    let differ = |a: &MultiPolygon, b: &MultiPolygon| a.xor(b).area() / MM / MM;
    let turned = fill("30", "1", FRAC_PI_3);
    assert!(differ(&turned, &fill("90", "0", FRAC_PI_3)) < 1e-3);
    assert!(differ(&turned, &fill("30", "0", FRAC_PI_3)) > 1.0);
}

#[test]
fn spirals_have_one_wall() {
    let options =
        [("spiral_mode", "1"), ("wall_loops", "1"), ("bottom_shell_layers", "3"), ("top_shell_layers", "0")];
    let printed = print(3.0, |_| circle(10.0), &options);
    for layer in 4..15 {
        assert_eq!(printed.layer(layer).chain_count(), 1);
        assert!(printed.layer(layer).chain_at(0).is_closed());
    }
}

#[test]
fn extra_wall_on_every_other_layer() {
    for generator in GENERATORS {
        let options = [("wall_generator", generator), ("wall_loops", "2"), ("alternate_extra_wall", "1")];
        let printed = print(1.0, |_| rect(0.0, 0.0, 20.0, 20.0), &options);
        let counts: Vec<usize> = printed.toolpaths.iter().map(|(_, layer)| layer.chain_count()).collect();
        assert_eq!(counts, [2, 3, 2, 3, 2], "{generator}");
    }
}

#[test]
fn regions_with_the_same_walls_share_them() {
    let left = |_: f64| rect(0.0, 0.0, 10.0, 10.0);
    let right = |_: f64| rect(10.0, 0.0, 10.0, 10.0);
    for generator in GENERATORS {
        let print = |own: Options| {
            let regions: [(&dyn Fn(f64) -> MultiPolygon, Options); 2] = [(&left, &[]), (&right, own)];
            print_regions(0.6, &regions, &[("wall_generator", generator), ("wall_loops", "2")], 0.0)
        };
        // Infill makes no difference to walls, but each region gets its part of the area for it.
        let shared = print(&[("sparse_infill_density", "40%")]);
        assert_eq!(shared.layer(1).chain_count(), 2, "{generator}");
        let fill = &shared.areas[LayerId::from_index(1)].fill;
        let [a, b] = [0, 1].map(|i| fill.region(rslicer_print::RegionId::from_index(i)).merged().area());
        assert!(a > 0.0 && (a - b).abs() < 0.01 * a, "{generator}: {a} {b}");
        assert_eq!(print(&[("wall_loops", "3")]).layer(1).chain_count(), 5, "{generator}");
    }
}

#[test]
fn result_does_not_depend_on_threads() {
    let shape =
        |z: f64| flared(z).union(&moved(&tube(1.7), 30.0, z)).difference(&moved(&circle(1.0), 1.0, 0.5));
    for generator in GENERATORS {
        let mut options = tube_options(generator, "3", SEQUENCES[2]);
        options.extend([
            ("fuzzy_skin", "external"),
            ("extra_perimeters_on_overhangs", "1"),
            ("detect_thin_wall", "1"),
        ]);
        let run = |threads| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            pool.install(|| print(4.0, shape, &options))
        };
        let (one, many) = (run(1), run(5));
        for layer in 0..20 {
            let id = LayerId::from_index(layer);
            assert_eq!(one.toolpaths[id], many.toolpaths[id], "{generator} {layer}");
            assert_eq!(one.areas[id].fill, many.areas[id].fill, "{generator} {layer}");
            assert_eq!(one.hazards[id].curled, many.hazards[id].curled, "{generator} {layer}");
        }
    }
}

#[test]
fn nothing_to_print() {
    let printed = print(1.0, |_| MultiPolygon::new(), &[]);
    assert!(printed.toolpaths.iter().all(|(_, layer)| layer.is_empty()));
    // Too thin for anything.
    let printed = print(1.0, |_| rect(0.0, 0.0, 10.0, 0.02), &[]);
    assert!(printed.toolpaths.iter().all(|(_, layer)| layer.is_empty()));
}
