//! What infill has to do whatever the pattern, checked on blocks without a model or a reference.

use std::sync::Arc;

use rslicer_config::{DynamicConfig, ObjectConfig, OptionId, PrintConfig, RegionConfig, Settings};
use rslicer_fill::{Model, infill, shells};
use rslicer_geometry::{
    AreaOps, Mesh, MultiPolygon, Point, Polygon, Rect, SegmentTree, UNITS_PER_MM,
    glam::{DVec2, Vec3},
};
use rslicer_print::{
    HeightProfile, IslandLayer, Job, LayerId, LayerPlan, Layered, ObjectContext, ObjectId, PlanOptions,
    RegionAreas, RegionContext, Role, SlicingParams, StrokeWidth, Toolpaths, Tools, WallAreas, coverage,
};

const PATTERNS: [&str; 27] = [
    "rectilinear",
    "alignedrectilinear",
    "zigzag",
    "crosszag",
    "lockedzag",
    "line",
    "grid",
    "triangles",
    "tri-hexagon",
    "cubic",
    "adaptivecubic",
    "quartercubic",
    "supportcubic",
    "lightning",
    "honeycomb",
    "3dhoneycomb",
    "lateral-honeycomb",
    "lateral-lattice",
    "crosshatch",
    "tpmsd",
    "tpmsfk",
    "gyroid",
    "concentric",
    "hilbertcurve",
    "archimedeanchords",
    "octagramspiral",
    "monotonic",
];

/// A stack of layers 0.2 mm high, all of the same rectangles, given by their corners in mm.
struct Block {
    bodies: Vec<[f64; 4]>,
    layers: usize,
    settings: Vec<(&'static str, &'static str)>,
}

impl Block {
    fn cube(settings: &[(&'static str, &'static str)]) -> Self {
        Self { bodies: vec![[-10.0, -10.0, 10.0, 10.0]], layers: 50, settings: settings.to_vec() }
    }

    fn outline(&self) -> MultiPolygon {
        let corner = |x: f64, y: f64| Point::from_f64(DVec2::new(x, y) * UNITS_PER_MM);
        let bodies = self.bodies.iter();
        bodies
            .map(|b| Polygon::from(Rect::new(corner(b[0], b[1]), corner(b[2], b[3]))))
            .collect::<Vec<_>>()
            .merged()
    }

    /// The area within the walls.
    fn room(&self) -> MultiPolygon {
        self.outline().offset(-0.8 * UNITS_PER_MM)
    }

    fn context(&self) -> ObjectContext {
        let mut config = DynamicConfig::default();
        for (key, value) in
            [("layer_height", "0.2"), ("initial_layer_print_height", "0.2")].iter().chain(&self.settings)
        {
            let id = OptionId::from_orca_name(key).unwrap_or_else(|| panic!("no option {key}"));
            config.set_orca_text(id, value).unwrap();
        }
        let print = PrintConfig::from_lookup(&config);
        let object = ObjectConfig::from_lookup(&config);
        let tools = Tools::new(&print, false);
        let height = 0.2 * self.layers as f64;
        let slicing = SlicingParams::new(&print, &object, &tools, &[], height, 1.0).unwrap();
        let profile = HeightProfile::from_ranges(&slicing, &[]);
        let plan = LayerPlan::new(&slicing, &profile, PlanOptions::default()).unwrap();
        assert_eq!(plan.len(), self.layers);
        ObjectContext {
            id: ObjectId(0),
            print: Arc::new(print),
            config: Arc::new(object),
            regions: vec![RegionContext { config: Arc::new(RegionConfig::from_lookup(&config)) }],
            tools: Arc::new(tools),
            slicing,
            plan: Arc::new(plan),
            bounds: self.outline().bounds(),
        }
    }

    fn print(&self) -> Layered<Toolpaths> {
        let context = self.context();
        let (outline, room) = (self.outline(), self.room());
        let islands: Layered<_> = vec![IslandLayer::new(outline.clone()); self.layers].into();
        let outlines: Layered<_> = vec![RegionAreas::from_regions([outline.iter()]); self.layers].into();
        let areas = RegionAreas::from_regions([room.iter()]);
        let areas = WallAreas { fill: areas.clone(), without_overlap: areas };
        let areas: Layered<_> = vec![areas; self.layers].into();

        let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
        for &[x0, y0, x1, y1] in &self.bodies {
            let first = vertices.len() as u32;
            for z in [0.0, 0.2 * self.layers as f64] {
                let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
                vertices.extend(corners.map(|(x, y)| Vec3::new(x as f32, y as f32, z as f32)));
            }
            let mut face = |a: u32, b: u32, c: u32, d: u32| {
                triangles.extend([[a, b, c], [a, c, d]].map(|t| t.map(|i| first + i)));
            };
            face(0, 3, 2, 1);
            face(4, 5, 6, 7);
            (0..4).for_each(|i| face(i, (i + 1) % 4, 4 + (i + 1) % 4, 4 + i));
        }
        let mesh = Mesh { vertices: &vertices, triangles: &triangles };
        let model = Model { rotation: 0.0, mesh: Some(mesh) };
        let job = Job::default();
        let made = shells(&job, &context, &islands, &outlines, &areas, &model).unwrap();
        infill(&job, &context, &islands, &made.exposed, &made.fill, &areas, &made.guides, &model).unwrap()
    }
}

/// Lines of a role on a layer.
fn lines(layer: &Toolpaths, role: Role) -> Vec<Vec<Point>> {
    layer.paths().filter(|p| p.role() == role).map(|p| p.points().to_vec()).collect()
}

/// The main direction of the lines in degrees from 0 to 180.
fn direction(layer: &Toolpaths, role: Role) -> Option<f64> {
    let mut lengths = [0.0; 180];
    for piece in lines(layer, role).iter().flat_map(|l| l.windows(2)) {
        let along = (piece[1] - piece[0]).as_f64();
        let degrees = along.to_angle().to_degrees().round().rem_euclid(180.0);
        lengths[degrees as usize] += along.length();
    }
    let best = (0..180).max_by(|&a, &b| lengths[a].total_cmp(&lengths[b]))?;
    (lengths[best] > 0.0).then_some(best as f64)
}

/// The largest distance from places on `from` within `area` to the lines `to`, in mm.
fn farthest(from: &[Vec<Point>], to: &[Vec<Point>], area: &MultiPolygon) -> f64 {
    let to = SegmentTree::from_segments(
        to.iter().flat_map(|l| l.windows(2)).map(|p| rslicer_geometry::Segment::new(p[0], p[1])),
    );
    let mut found = 0.0_f64;
    for piece in from.iter().flat_map(|l| l.windows(2)) {
        let count = (piece[0].distance(piece[1]) / (0.2 * UNITS_PER_MM)).ceil() as u32;
        for i in 0..=count {
            let p = piece[0].lerp(piece[1], f64::from(i) / f64::from(count.max(1)));
            if area.contains(p) {
                found = found.max(to.nearest(p).map_or(f64::MAX, |n| n.distance));
            }
        }
    }
    found / UNITS_PER_MM
}

const NO_SHELLS: [(&str, &str); 2] = [("top_shell_layers", "0"), ("bottom_shell_layers", "0")];

fn sparse(pattern: &'static str, more: &[(&'static str, &'static str)]) -> Block {
    let own = [("sparse_infill_pattern", pattern), ("sparse_infill_density", "20%")];
    Block::cube(&[&own[..], &NO_SHELLS, more].concat())
}

#[test]
fn patterns_stay_inside_and_hold_as_much_as_asked() {
    for pattern in PATTERNS {
        let block = sparse(pattern, &[]);
        let layers = block.print();
        let limit = block.room().offset(20.0);
        let mut volume = 0.0;
        for (layer, paths) in layers.iter() {
            volume += paths.volume();
            for line in lines(paths, Role::SparseInfill) {
                assert!(line.iter().all(|&p| limit.contains(p)), "{pattern}, layer {}", layer.0);
            }
        }
        let share = volume / (block.room().area() / UNITS_PER_MM.powi(2) * 0.2 * 50.0);
        // Links along walls and hooks come on top. These follow the surface instead.
        let expected = match pattern {
            "lightning" | "supportcubic" => 0.0..0.3,
            // Its skin has a density of its own.
            "lockedzag" => 0.17..0.45,
            "adaptivecubic" => 0.08..0.3,
            _ => 0.17..0.32,
        };
        assert!(expected.contains(&share), "{pattern}: {share:.3}");
    }
}

// Orca: test_fill.cpp, "Lightning infill slices the same model the same way twice"
#[test]
fn the_same_model_gives_the_same_lines() {
    for pattern in PATTERNS {
        assert_eq!(sparse(pattern, &[]).print(), sparse(pattern, &[]).print(), "{pattern}");
    }
}

#[test]
fn strands_of_several_lines_do_not_cross() {
    for pattern in ["grid", "triangles", "tri-hexagon", "cubic", "adaptivecubic", "honeycomb", "gyroid"] {
        for multiline in ["2", "3"] {
            let layers = sparse(pattern, &[("fill_multiline", multiline)]).print();
            for layer in [10, 11, 12] {
                let found = lines(&layers[LayerId(layer)], Role::SparseInfill);
                let pieces = found
                    .iter()
                    .flat_map(|l| l.windows(2))
                    .map(|p| rslicer_geometry::Segment::new(p[0], p[1]));
                let mut crossings = SegmentTree::from_segments(pieces.clone()).self_intersections();
                let pieces: Vec<_> = pieces.collect();
                // Lines may touch, and share ends with those they go on in.
                crossings.retain(|&(a, b, p)| {
                    let inside =
                        |s: rslicer_geometry::Segment| s.a.distance(p) > 100.0 && s.b.distance(p) > 100.0;
                    inside(pieces[a]) && inside(pieces[b])
                });
                assert!(crossings.is_empty(), "{pattern} x{multiline}, layer {layer}: {crossings:?}");
            }
        }
    }
}

// Orca: test_fill.cpp, "Multiline infill of an object matches the infill of a larger object with the same center",
// "Gyroid infill of an object matches the infill of a larger object with the same center"
/// Links along the walls are equally long in regular patterns, and a bad choice among them leaves many pieces.
#[test]
fn strands_of_two_lines_print_in_few_pieces() {
    for (pattern, most) in [("tpmsd", 2.5), ("3dhoneycomb", 1.3)] {
        let layers = sparse(pattern, &[("fill_multiline", "2")]).print();
        let pieces: Vec<_> = layers.iter().map(|(_, layer)| lines(layer, Role::SparseInfill).len()).collect();
        let filled = pieces.iter().filter(|&&n| n > 0).count();
        let mean = pieces.iter().sum::<usize>() as f64 / filled as f64;
        assert!(mean <= most, "{pattern}: {mean} pieces per layer");
    }
}

#[test]
fn patterns_are_centered_on_the_object() {
    for pattern in
        ["grid", "triangles", "tri-hexagon", "cubic", "gyroid", "honeycomb", "3dhoneycomb", "crosshatch"]
    {
        for multiline in ["1", "2"] {
            let small = sparse(pattern, &[("fill_multiline", multiline)]);
            let mut large = sparse(pattern, &[("fill_multiline", multiline)]);
            large.bodies = vec![[-16.0, -16.0, 16.0, 16.0]];
            let inner = small.room().offset(-UNITS_PER_MM);
            let (small, large) = (small.print(), large.print());
            for layer in [3, 10, 11, 12, 20] {
                let [a, b] = [&small, &large].map(|l| lines(&l[LayerId(layer)], Role::SparseInfill));
                let distance = farthest(&a, &b, &inner).max(farthest(&b, &a, &inner));
                assert!(distance < 0.06, "{pattern} x{multiline}, layer {layer}: {distance}");
            }
        }
    }
}

// Orca: test_fill.cpp, "... with the smooth factor"
#[test]
fn smoothing_makes_corners_round() {
    for pattern in ["honeycomb", "3dhoneycomb", "crosshatch", "concentric"] {
        let shape = |factor| {
            let layers = sparse(pattern, &[("sparse_infill_smooth_factor", factor)]).print();
            let (mut length, mut sharp) = (0.0, 0);
            for line in layers.iter().flat_map(|(_, l)| lines(l, Role::SparseInfill)) {
                length += line.windows(2).map(|p| p[0].distance(p[1])).sum::<f64>();
                sharp += line
                    .windows(3)
                    .filter(|p| {
                        let (a, b) = ((p[1] - p[0]).as_f64(), (p[2] - p[1]).as_f64());
                        a.angle_to(b).abs() > 30_f64.to_radians()
                    })
                    .count();
            }
            (length, sharp)
        };
        let (plain, smooth) = (shape("0%"), shape("100%"));
        assert!(smooth.0 < plain.0 && smooth.1 < plain.1, "{pattern}: {plain:?} {smooth:?}");
    }
}

// Orca: test_fill.cpp, "Sparse infill rotation template turns the infill layer by layer"
#[test]
fn templates_turn_sparse_infill() {
    let block = sparse("rectilinear", &[("sparse_infill_rotate_template", "0,25,50,75,100,125,150")]);
    for (layer, paths) in block.print().iter() {
        let expected = [0.0, 25.0, 50.0, 75.0, 100.0, 125.0, 150.0][layer.index() % 7];
        assert_eq!(direction(paths, Role::SparseInfill), Some(expected), "layer {}", layer.0);
    }
}

// Orca: test_fill.cpp, "Infill rotation template layer count modifier holds each angle for N layers"
#[test]
fn templates_hold_an_angle_for_layers() {
    let settings = [
        ("solid_infill_rotate_template", "+45#2"),
        ("sparse_infill_density", "100%"),
        ("internal_solid_infill_pattern", "monotonic"),
    ];
    let layers = Block::cube(&settings).print();
    let angles: Vec<_> =
        (5..45).map(|i| direction(&layers[LayerId(i)], Role::SolidInfill).unwrap()).collect();
    let mut runs: Vec<usize> = angles.chunk_by(|a, b| a == b).map(<[f64]>::len).collect();
    runs.pop();
    assert!(runs.len() > 10 && runs[1..].iter().all(|&n| n == 2), "{angles:?}");
}

// Orca: test_fill.cpp, "Infill rotation template is unaffected by a raft"
#[test]
fn rafts_do_not_turn_templates() {
    let angles = |raft| {
        let settings = [
            ("solid_infill_rotate_template", "0,25,50,75,100,125,150"),
            ("sparse_infill_density", "100%"),
            ("raft_layers", raft),
        ];
        let layers = Block::cube(&settings).print();
        layers.iter().map(|(_, l)| direction(l, Role::SolidInfill)).collect::<Vec<_>>()
    };
    assert_eq!(angles("0"), angles("3"));
}

// Orca: test_fill.cpp, "Ironing ..."
#[test]
fn ironing_goes_where_it_is_wanted() {
    let ironed = |kind, more: &[(&'static str, &'static str)]| {
        let settings = [&[("ironing_type", kind)], more].concat();
        let layers = Block::cube(&settings).print();
        layers.iter().filter(|(_, l)| l.roles().contains(Role::Ironing)).map(|(l, _)| l.0).collect::<Vec<_>>()
    };
    assert!(ironed("no ironing", &[]).is_empty());
    assert_eq!(ironed("top", &[]), [49]);
    assert_eq!(ironed("topmost", &[]), [49]);
    assert_eq!(ironed("solid", &[("sparse_infill_density", "100%")]).len(), 50);
    assert!(ironed("top", &NO_SHELLS).is_empty());
}

// Orca: test_fill.cpp, "Ironing spacing below the minimum irons at the minimum spacing"
#[test]
fn ironing_has_a_least_spacing() {
    for pattern in ["rectilinear", "concentric"] {
        let length = |spacing| {
            let settings =
                [("ironing_type", "top"), ("ironing_pattern", pattern), ("ironing_spacing", spacing)];
            let layers = Block::cube(&settings).print();
            let top = &layers[LayerId(49)];
            top.paths().filter(|p| p.role() == Role::Ironing).map(|p| p.length()).sum::<f64>()
        };
        let least = length("0.05");
        assert!(least > 0.0);
        assert_eq!(length("0"), least, "{pattern}");
    }
}

#[test]
fn solid_layers_are_covered() {
    for pattern in
        ["monotonic", "monotonicline", "rectilinear", "alignedrectilinear", "concentric", "spiralinset"]
    {
        let settings = [
            ("top_surface_pattern", pattern),
            ("bottom_surface_pattern", pattern),
            ("internal_solid_infill_pattern", pattern),
            ("sparse_infill_density", "100%"),
        ];
        let block = Block::cube(&settings);
        let room = block.room().offset(-0.3 * UNITS_PER_MM);
        for (layer, paths) in block.print().iter() {
            let strokes = paths.paths().flat_map(|path| path.strokes(StrokeWidth::Line));
            let covered = coverage(strokes).offset(500.0);
            let gaps = room.difference(&covered).area() / room.area();
            assert!(gaps < 0.01, "{pattern}, layer {}: {gaps}", layer.0);
        }
    }
}

#[test]
fn shells_are_as_thick_as_asked_for() {
    let solid = |more: &[(&'static str, &'static str)]| {
        let layers = Block::cube(more).print();
        let is_solid = |l: &&Toolpaths| !l.roles().contains(Role::SparseInfill);
        layers.iter().filter(|(_, l)| is_solid(l)).map(|(id, _)| id.0).collect::<Vec<_>>()
    };
    for mode in ["none", "ensure_critical_only", "ensure_moderate", "ensure_all"] {
        let layers = [
            ("ensure_vertical_shell_thickness", mode),
            ("bottom_shell_layers", "3"),
            ("bottom_shell_thickness", "0"),
            ("top_shell_layers", "2"),
        ];
        let by_number = [&layers[..], &[("top_shell_thickness", "0")]].concat();
        assert_eq!(solid(&by_number), [0, 1, 2, 48, 49], "{mode}");
        // More layers than their number if they are thin, and some that nothing exposed asks for.
        let by_thickness =
            [&layers[..], &[("top_shell_thickness", "0.8"), ("extra_solid_infills", "3,20#2")]].concat();
        assert_eq!(solid(&by_thickness), [0, 1, 2, 19, 20, 46, 47, 48, 49], "{mode}");
    }
}

// Orca: test_fill.cpp, "Separated infill fills each body like the body sliced alone"
#[test]
fn separated_bodies_are_filled_as_if_alone() {
    for pattern in ["hilbertcurve", "zigzag", "crosszag", "gyroid", "honeycomb", "crosshatch", "tpmsd"] {
        let pillar = [18.0, 20.0, 34.0, 36.0];
        let block = |bodies: &[[f64; 4]], separated| {
            let mut block = sparse(pattern, &[("separated_infills", separated)]);
            (block.bodies, block.layers) = (bodies.to_vec(), 30);
            block
        };
        let alone = block(&[pillar], "1");
        let inner = alone.room().offset(-2.2 * UNITS_PER_MM);
        let alone = alone.print();
        let distance = |separated| {
            let both = block(&[pillar, [0.0, 0.0, 10.0, 50.0]], separated).print();
            let layers = [5, 11, 17, 23].map(LayerId);
            let of = |l: &Layered<Toolpaths>, layer| lines(&l[layer], Role::SparseInfill);
            layers.map(|l| farthest(&of(&alone, l), &of(&both, l), &inner)).into_iter().fold(0.0, f64::max)
        };
        assert!(distance("1") < 0.06, "{pattern}: {}", distance("1"));
        assert!(distance("0") > 0.1, "{pattern}: {}", distance("0"));
    }
}

/// Monotonic lines never have a line beside them, on the side they come from, that is still to be printed.
#[test]
fn monotonic_lines_go_one_way() {
    let settings = [("top_surface_pattern", "monotonicline")];
    let layers = Block::cube(&settings).print();
    let found = lines(&layers[LayerId(49)], Role::TopSurface);
    assert!(found.len() > 20);
    let along = (found[0][1] - found[0][0]).as_f64().normalize();
    let across: Vec<f64> = found.iter().map(|l| along.perp_dot(l[0].as_f64())).collect();
    let is_rising = across[across.len() - 1] > across[0];
    assert!(across.windows(2).all(|p| (p[1] > p[0]) == is_rising), "{across:?}");
}
