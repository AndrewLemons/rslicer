//! The whole step on small shapes, given by their outline at each height.

use std::sync::Arc;

use rslicer_config::{DynamicConfig, ObjectConfig, OptionId, PrintConfig, RegionConfig, Settings};
use rslicer_geometry::{
    AreaOps, EPSILON_MM, MultiPolygon, Point, Polygon, Rect, glam::DVec2, mm_to_units_f64,
};
use rslicer_print::{
    CancelToken, HeightProfile, IslandLayer, Job, LayerPlan, Layered, Listener, ObjectContext, ObjectId,
    PlanOptions, RegionAreas, RegionContext, Role, SlicingParams, SupportLayer, Tools, Warning,
};

use crate::{Kind, Stack, SupportInput, plan, support};

const MM2: f64 = 1e10;

const STYLES: [[(&str, &str); 2]; 6] = [
    [("support_type", "normal(auto)"), ("support_style", "grid")],
    [("support_type", "normal(auto)"), ("support_style", "snug")],
    [("support_type", "tree(auto)"), ("support_style", "tree_slim")],
    [("support_type", "tree(auto)"), ("support_style", "tree_strong")],
    [("support_type", "tree(auto)"), ("support_style", "tree_hybrid")],
    [("support_type", "tree(auto)"), ("support_style", "organic")],
];

pub(crate) struct Model {
    pub object: ObjectContext,
    pub islands: Layered<IslandLayer>,
    pub outlines: Layered<RegionAreas>,
    enforcers: Vec<MultiPolygon>,
    blockers: Vec<MultiPolygon>,
}

impl Model {
    /// Layers of 0.2 mm. A layer has the outline of the shape in its middle.
    pub fn new(height: f64, shape: impl Fn(f64) -> MultiPolygon, options: &[(&str, &str)]) -> Self {
        let mut config = DynamicConfig::new();
        let common = [
            ("enable_support", "1"),
            ("layer_height", "0.2"),
            ("initial_layer_print_height", "0.2"),
            ("nozzle_diameter", "0.4"),
            ("brim_type", "no_brim"),
        ];
        for (key, value) in common.iter().chain(options) {
            config.set_orca_text(OptionId::from_orca_name(key).unwrap(), value).unwrap();
        }
        let (print, object) = (PrintConfig::from_lookup(&config), ObjectConfig::from_lookup(&config));
        let tools = Tools::new(&print, false);
        let slicing = SlicingParams::new(&print, &object, &tools, &[], height, 1.0).unwrap();
        let profile = HeightProfile::from_ranges(&slicing, &[]);
        let plan = LayerPlan::new(&slicing, &profile, PlanOptions::default()).unwrap();
        let bottom = slicing.object_bottom();
        let layers: Vec<MultiPolygon> =
            plan.iter().map(|(_, l)| shape(l.print_z - l.height / 2.0 - bottom)).collect();
        Self {
            islands: layers.iter().cloned().map(IslandLayer::new).collect(),
            outlines: layers.iter().map(|l| RegionAreas::from_regions([l.iter()])).collect(),
            object: ObjectContext {
                id: ObjectId(0),
                print: Arc::new(print),
                config: Arc::new(object),
                regions: vec![RegionContext { config: Arc::new(RegionConfig::from_lookup(&config)) }],
                tools: Arc::new(tools),
                slicing,
                plan: Arc::new(plan),
                bounds: layers.iter().fold(Rect::EMPTY, |all, l| all.union(l.bounds())),
            },
            enforcers: Vec::new(),
            blockers: Vec::new(),
        }
    }

    fn input(&self) -> SupportInput<'_> {
        SupportInput {
            islands: &self.islands,
            outlines: &self.outlines,
            enforcers: &self.enforcers,
            blockers: &self.blockers,
            enforced_points: &[],
            bed: None,
        }
    }

    fn support(&self) -> Stack {
        plan(&job(), &self.object, &self.input()).unwrap()
    }
}

pub(crate) fn job() -> Job {
    Job::new(CancelToken::default(), Arc::new(()))
}

pub(crate) fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> MultiPolygon {
    let corner = |x, y| Point::from_mm(DVec2::new(x, y));
    Polygon::from(Rect::new(corner(x0, y0), corner(x1, y1))).merged()
}

/// A wide plate on a column.
fn table(z: f64) -> MultiPolygon {
    if z < 10.0 { rect(-3.0, -3.0, 3.0, 3.0) } else { rect(-15.0, -15.0, 15.0, 15.0) }
}

/// A plate that reaches out over a lower, longer one.
fn shelf(z: f64) -> MultiPolygon {
    match z {
        z if z < 2.0 => rect(0.0, 0.0, 30.0, 20.0),
        z if z < 12.0 => rect(0.0, 0.0, 5.0, 20.0),
        _ => rect(0.0, 0.0, 20.0, 20.0),
    }
}

fn volume(stack: &Stack) -> f64 {
    stack.layers().iter().flat_map(|l| &l.slabs).map(|s| s.area.area() / MM2 * s.height).sum()
}

fn all_at(stack: &Stack, z: f64) -> MultiPolygon {
    let layers = stack.layers();
    let layer = layers.iter().find(|l| (l.print_z - z).abs() < EPSILON_MM);
    layer.map_or_else(MultiPolygon::new, |l| l.slabs.iter().map(|s| &s.area).collect::<Vec<_>>().merged())
}

/// Everything that is close below the plate of the table.
fn under_plate(stack: &Stack) -> MultiPolygon {
    let layers = stack.layers();
    let slabs = layers.iter().filter(|l| l.print_z > 9.5).flat_map(|l| &l.slabs);
    slabs.map(|s| &s.area).collect::<Vec<_>>().merged()
}

#[test]
fn a_cube_needs_none() {
    for style in STYLES {
        let model = Model::new(10.0, |_| rect(0.0, 0.0, 20.0, 20.0), &style);
        assert!(model.support().is_empty(), "{style:?}");
    }
}

#[test]
fn every_style_holds_a_plate() {
    for style in STYLES {
        let model = Model::new(12.0, table, &style);
        let stack = model.support();
        let plate = rect(-15.0, -15.0, 15.0, 15.0).difference(&rect(-3.0, -3.0, 3.0, 3.0));
        let held =
            under_plate(&stack).offset(mm_to_units_f64(0.5)).intersection(&plate).area() / plate.area();
        assert!(held > 0.95, "{style:?} holds {held}");

        let layers = stack.layers();
        let mut below = MultiPolygon::new();
        let mut z = 0.0;
        for layer in &layers {
            assert!(layer.print_z > z && layer.height > 0.0 && layer.height < 0.4 + EPSILON_MM, "{style:?}");
            z = layer.print_z;
            let area: MultiPolygon = layer.slabs.iter().map(|s| &s.area).collect::<Vec<_>>().merged();
            let inside = area.intersection(&table(z - 0.01).offset(mm_to_units_f64(0.1))).area() / MM2;
            assert!(inside < 0.01, "{style:?} at {z}: {inside} mm²");
            if !below.is_empty() {
                let floating = area.iter().find(|a| a.area() > 0.1 * MM2 && !a.overlaps(&below));
                assert!(floating.is_none(), "{style:?} floats at {z}");
            }
            below = area;
        }
        assert!(layers[0].print_z < 0.2 + EPSILON_MM, "{style:?} stands on the bed");
        assert!(z < 10.0 - 0.1, "{style:?} leaves a gap below the plate");
    }
}

/// A plate above a smaller one, both on a column.
fn shelves(z: f64) -> MultiPolygon {
    match z {
        z if z > 24.0 => rect(-12.0, -6.0, 12.0, 6.0),
        z if z > 8.0 && z < 10.0 => rect(-8.0, -6.0, 8.0, 6.0),
        _ => rect(-3.0, -6.0, 3.0, 6.0),
    }
}

/// Branches that merge with far ones first leave some of their neighbours to stand alone, as thin as a single wall.
#[test]
fn organic_trees_stand_on_thick_trunks() {
    let stack = Model::new(26.0, shelves, &STYLES[STYLES.len() - 1]).support();
    let trunks: Vec<f64> = all_at(&stack, 3.0).iter().map(|p| p.area() / MM2).collect();
    let two_walls = std::f64::consts::PI * 2.5 * 2.5;
    assert!(trunks.len() >= 2 && trunks.iter().all(|&area| area > two_walls), "{trunks:?}");
}

/// The nozzle retracts on the way to each part, and right below interface every tip would be one: 263 here.
#[test]
fn organic_branches_are_linked_where_they_are_close() {
    let stack = Model::new(12.0, table, &STYLES[STYLES.len() - 1]).support();
    let parts: Vec<usize> = stack
        .layers()
        .iter()
        .map(|l| l.slabs.iter().filter(|s| s.kind == Kind::Branch).map(|s| s.area.len()).sum())
        .collect();
    assert!(parts.iter().all(|&count| count <= 40), "{parts:?}");
}

#[test]
fn stays_the_same_on_any_number_of_threads() {
    let one = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    for style in STYLES {
        let model = Model::new(14.0, shelf, &style);
        let (a, b) = (model.support(), one.install(|| model.support()));
        let slabs = |stack: &Stack| -> Vec<(Kind, MultiPolygon)> {
            stack.layers().iter().flat_map(|l| &l.slabs).map(|s| (s.kind, s.area.clone())).collect()
        };
        assert!(slabs(&a) == slabs(&b), "{style:?}");
    }
}

#[test]
fn can_stay_off_the_object() {
    for style in STYLES {
        let anywhere = Model::new(14.0, shelf, &style).support();
        let options: Vec<_> = style.into_iter().chain([("support_on_build_plate_only", "1")]).collect();
        let on_bed = Model::new(14.0, shelf, &options).support();
        assert!(volume(&anywhere) > 100.0, "{style:?}");
        // Slanted branches reach in from the side, but nothing begins on the plate.
        let plate = rect(0.0, 0.0, 30.0, 20.0);
        let low = all_at(&on_bed, 2.2);
        assert!(
            low.iter()
                .all(|a| a.area() < 1e8 || a.overlaps(&rect(-50.0, -50.0, 80.0, 70.0).difference(&plate))),
            "{style:?}"
        );
    }
}

#[test]
fn enforcers_and_blockers_win() {
    for style in STYLES {
        let mut model = Model::new(12.0, table, &style);
        let layers = model.object.plan.len();
        let half = rect(0.0, -20.0, 20.0, 20.0);
        model.blockers = vec![half.clone(); layers];
        let stack = model.support();
        let area = under_plate(&stack);
        assert!(area.area() / MM2 > 100.0, "{style:?}");
        let blocked = area.intersection(&rect(3.5, -20.0, 20.0, 20.0)).area() / MM2;
        assert!(blocked < 1.0, "{style:?} has {blocked} mm² where it must not");

        // A slope that holds itself, unless asked for.
        let slope = |z: f64| rect(0.0, 0.0, 10.0 + z * 0.5, 20.0);
        assert!(Model::new(12.0, slope, &style).support().is_empty(), "{style:?}");
        let mut model = Model::new(12.0, slope, &style);
        model.enforcers = vec![rect(0.0, 0.0, 30.0, 20.0); layers];
        let volume = volume(&model.support());
        assert!(volume > 10.0, "{style:?} has {volume} mm³");
    }
}

#[test]
fn rafts_have_the_configured_layers() {
    for style in STYLES {
        let options: Vec<_> = style.into_iter().chain([("raft_layers", "3")]).collect();
        for (height, shape) in
            [(4.0, (|_| rect(0.0, 0.0, 20.0, 20.0)) as fn(f64) -> MultiPolygon), (12.0, table)]
        {
            let model = Model::new(height, shape, &options);
            let stack = model.support();
            let below = model.object.slicing.object_bottom();
            let layers = stack.layers().iter().filter(|l| l.print_z < below - EPSILON_MM).count();
            assert!(layers >= 3, "{style:?} has {layers} layers below the object");
            let first = &stack.layers()[0];
            let area: MultiPolygon = first.slabs.iter().map(|s| &s.area).collect::<Vec<_>>().merged();
            assert!(shape(0.1).difference(&area).is_empty(), "{style:?}");
        }
    }
}

/// Volume of the lines with each role, after checking that all of them lie within the areas.
fn printed(model: &Model) -> [f64; 3] {
    let layers = support(&job(), &model.object, &model.input()).unwrap();
    let mut volumes = [0.0; 3];
    for layer in &layers {
        // Ends of lines reach over the edge a bit.
        let room = layer.islands.offset(mm_to_units_f64(0.25));
        for path in layer.toolpaths.paths() {
            let role = match path.role() {
                Role::Support => 0,
                Role::SupportInterface => 1,
                Role::Ironing => 2,
                other => panic!("{other:?}"),
            };
            volumes[role] += path.volume();
            let line = rslicer_geometry::Path::new(path.points());
            assert!(
                room.contains_path(line),
                "{:?} at {} with {:?} {:?} {} {}",
                path.role(),
                layer.print_z,
                model.object.config.support.r#type,
                model.object.config.support.style,
                model.object.config.support.wall_count,
                model.object.config.raft.layers
            );
            assert!(f64::from(path.style().height) < layer.height + 0.5 && path.style().flow > 0.0);
        }
    }
    volumes
}

#[test]
fn every_style_prints_base_and_interface() {
    let walls = [("tree_support_wall_count", "0"), ("tree_support_wall_count", "2")];
    let rafts = [("raft_layers", "0"), ("raft_layers", "3")];
    for style in STYLES {
        for (walls, raft) in walls.into_iter().flat_map(|w| rafts.map(|r| (w, r))) {
            let options = [&style[..], &[walls, raft]].concat();
            let [base, interface, ironing] = printed(&Model::new(12.0, table, &options));
            assert!(base > 100.0 && interface > 50.0, "{options:?} {base} {interface}");
            assert_eq!(ironing, 0.0);
        }
    }
}

#[test]
fn interfaces_can_be_ironed_or_have_loops() {
    for style in STYLES {
        let [_, _, ironing] =
            printed(&Model::new(12.0, table, &[&style[..], &[("support_ironing", "1")]].concat()));
        assert!(ironing > 1.0, "{style:?}");
    }
    let plain = printed(&Model::new(12.0, table, &STYLES[0]));
    let looped = [&STYLES[0][..], &[("support_interface_loop_pattern", "1")]].concat();
    let looped = printed(&Model::new(12.0, table, &looped));
    assert!(looped[1] > 0.5 * plain[1] && looped != plain);
}

#[test]
fn a_raft_alone_carries_the_object() {
    let options = [("enable_support", "0"), ("raft_layers", "4")];
    let [base, interface, _] = printed(&Model::new(4.0, |_| rect(0.0, 0.0, 20.0, 20.0), &options));
    assert!(base > 50.0 && interface > 50.0, "{base} {interface}");
}

#[test]
fn trees_can_be_filled_with_branches() {
    let with = |pattern| {
        let options = [&STYLES[2][..], &[("support_base_pattern", pattern)]].concat();
        printed(&Model::new(24.0, table, &options))
    };
    let [hollow, branches] = ["hollow", "lightning"].map(|p| with(p)[0]);
    assert!(hollow < branches && branches < 1.5 * hollow, "{hollow} {branches}");
}

/// Heights at which lines with a role are printed.
fn heights(model: &Model, role: Role) -> Vec<f64> {
    let layers = support(&job(), &model.object, &model.input()).unwrap();
    let has = |l: &&SupportLayer| l.toolpaths.paths().any(|p| p.role() == role);
    layers.iter().filter(has).map(|l| l.print_z).collect()
}

#[test]
fn interfaces_have_the_configured_layers() {
    for style in STYLES {
        let with = |shape: fn(f64) -> MultiPolygon, top, bottom| {
            let layers = [("support_interface_top_layers", top), ("support_interface_bottom_layers", bottom)];
            let options = [&style[..], &layers, &[("independent_support_layer_height", "0")]].concat();
            heights(&Model::new(14.0, shape, &options), Role::SupportInterface)
        };
        assert_eq!(with(table, "4", "0").len(), 4, "{style:?}");
        assert_eq!(with(table, "1", "0").len(), 1, "{style:?}");
        assert!(with(table, "0", "0").is_empty(), "{style:?}");
        let (top, both) = (with(shelf, "3", "0"), with(shelf, "3", "2"));
        assert_eq!(top.len(), 3, "{style:?} {top:?}");
        // Trees can stand next to the lower plate instead.
        if !both.iter().all(|z| top.contains(z)) {
            assert_eq!(both.len(), 5, "{style:?} {both:?}");
            assert_eq!(with(shelf, "3", "-1").len(), 6, "{style:?} has as many below as above");
        }
    }
}

#[test]
fn support_keeps_its_distance_above_and_below() {
    for style in STYLES {
        for (top, bottom) in [("0.2", "0.2"), ("0.4", "0.4"), ("0", "0")] {
            let gaps = [("support_top_z_distance", top), ("support_bottom_z_distance", bottom)];
            let model = Model::new(14.0, shelf, &[&style[..], &gaps].concat());
            let layers = support(&job(), &model.object, &model.input()).unwrap();
            let under = rect(6.0, 1.0, 19.0, 19.0);
            let own = layers.iter().filter(|l| !l.islands.intersection(&under).is_empty());
            let within: Vec<_> = own.filter(|l| l.print_z > 1.0 && l.print_z < 12.1).collect();
            let gap = |text: &str| text.parse::<f64>().unwrap();
            let above = 12.0 - within.last().unwrap().print_z;
            assert!((above - gap(top)).abs() < 0.11, "{style:?} {above} instead of {top}");
            let below = within[0].print_z - within[0].height - 2.0;
            assert!(below > gap(bottom) - 0.11, "{style:?} {below} instead of {bottom}");
        }
    }
}

#[test]
fn spacing_thins_out_the_interface() {
    for style in STYLES {
        let with = |spacing| {
            let options = [("support_interface_top_layers", "3"), ("support_interface_spacing", spacing)];
            printed(&Model::new(12.0, table, &[&style[..], &options].concat()))[1]
        };
        let (solid, loose) = (with("0"), with("1.2"));
        assert!(loose < 0.6 * solid, "{style:?} {solid} {loose}");
    }
}

/// Support of layers far apart used to move the lines of all others.
// Orca: tests/fff_print/test_support_material.cpp, "A grid support column keeps its fill lines"
#[test]
fn columns_keep_their_lines() {
    let roofs = |z: f64| {
        let low = if z < 5.0 { rect(0.0, 0.0, 4.0, 4.0) } else { rect(0.0, 0.0, 20.0, 10.0) };
        let high = if z < 29.0 { rect(0.0, 62.0, 4.0, 66.0) } else { rect(0.0, 56.0, 20.0, 72.0) };
        if z < 6.0 { low.union(&high) } else { high }
    };
    let options = [&STYLES[0][..], &[("independent_support_layer_height", "0")]].concat();
    let model = Model::new(30.0, roofs, &options);
    let layers = support(&job(), &model.object, &model.input()).unwrap();
    let mut lowest: Vec<i32> = layers
        .iter()
        .filter(|l| l.print_z > 1.0 && l.print_z < 28.0)
        .map(|l| {
            let points = l.toolpaths.paths().flat_map(|p| p.points().iter().map(|p| p.y));
            points.filter(|y| f64::from(*y) > mm_to_units_f64(40.0)).min().unwrap()
        })
        .collect();
    lowest.sort_unstable();
    lowest.dedup();
    assert!(lowest.len() <= 2, "{lowest:?}");
}

#[test]
fn says_when_support_is_needed() {
    #[derive(Default)]
    struct Warnings(std::sync::Mutex<Vec<Warning>>);
    impl Listener for Warnings {
        fn warning(&self, warning: Warning) {
            self.0.lock().unwrap().push(warning);
        }
    }
    let count = |shape: fn(f64) -> MultiPolygon| {
        let model = Model::new(12.0, shape, &[("enable_support", "0")]);
        let warnings = Arc::new(Warnings::default());
        let job = Job::new(CancelToken::default(), warnings.clone());
        assert!(support(&job, &model.object, &model.input()).unwrap().is_empty());
        let warnings = warnings.0.lock().unwrap();
        warnings.iter().filter(|w| matches!(w, Warning::SupportRecommended { .. })).count()
    };
    assert_eq!((count(table), count(|_| rect(0.0, 0.0, 20.0, 20.0))), (1, 0));
}
