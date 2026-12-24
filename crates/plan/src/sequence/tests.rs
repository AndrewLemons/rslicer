use std::sync::Arc;

use rslicer_config::enums::{LiftSurfaces, LiftType, PrintSequence};
use rslicer_config::{
    CustomGcode, DynamicConfig, List, ObjectConfig, PrintConfig, RegionConfig, TemplateCache,
};
use rslicer_gcode::variables::PrintVariables;
use rslicer_gcode::{Cmd, Feature, Heater, Layer, MoveKind, ObjectLabel, Section};
use rslicer_geometry::{Point, Rect, Ring, UNITS_PER_MM, Vector, mm_to_units};
use rslicer_print::{
    ChainInfo, Flow, GroupInfo, HeightProfile, IslandId, IslandLayer, Job, LayerPlan, ObjectContext,
    ObjectId, ObjectLayers, Order, PathStyle, PlanOptions, RegionContext, RegionId, Role, SlicingParams,
    Toolpaths, Tools,
};

use super::*;
use crate::tools::{self, Request};

const LAYERS: usize = 5;

struct Settings {
    print: PrintConfig,
    object: ObjectConfig,
    region: RegionConfig,
}

fn settings() -> Settings {
    let mut print = PrintConfig::default();
    print.first_layer.initial_layer_print_height = 0.2;
    print.templates.machine_start_gcode = "START T[initial_tool] ; of {total_layer_count}".into();
    print.templates.machine_end_gcode = "END".into();
    print.templates.layer_change_gcode = "LAYER {layer_num}".into();
    print.temperature.nozzle_temperature_initial_layer = List::from(vec![215]);
    print.temperature.nozzle_temperature = List::from(vec![205]);
    let mut object = ObjectConfig::default();
    object.slicing.layer_height = 0.2;
    Settings { print, object, region: RegionConfig::default() }
}

fn square(size: f64) -> Vec<Point> {
    let s = mm_to_units(size / 2.0);
    [(-s, -s), (s, -s), (s, s), (-s, s)].map(|(x, y)| Point::new(x, y)).to_vec()
}

/// Two walls and a line of infill, 20 mm wide.
fn toolpaths(roles: &[Role]) -> Toolpaths {
    let mut out = Toolpaths::new();
    for role in roles {
        let style = PathStyle::new(*role, &Flow::new(0.45, 0.2, 0.4).unwrap());
        let mut group = out.group(GroupInfo::new(RegionId(0), IslandId(0), Order::Any));
        match role {
            Role::OuterWall => group.ring(&style, Ring::new(&square(19.55)), ChainInfo::LOOP),
            Role::InnerWall => group.ring(&style, Ring::new(&square(18.7)), ChainInfo::LOOP),
            _ => group.line(&style, &[Point::from_mm((-9.0, 0.0).into()), Point::from_mm((9.0, 0.0).into())]),
        };
    }
    out
}

/// Cubes side by side.
fn cubes(settings: &Settings, copies: usize) -> Input {
    let config = Arc::new(settings.print.clone());
    let object = Arc::new(settings.object.clone());
    let tools = Arc::new(Tools::new(&config, false));
    let slicing = SlicingParams::new(&config, &object, &tools, &[], 0.2 * LAYERS as f64, 1.0).unwrap();
    let profile = HeightProfile::from_ranges(&slicing, &[]);
    let plan = Arc::new(LayerPlan::new(&slicing, &profile, PlanOptions::default()).unwrap());
    let bounds = Rect::from_points(square(20.0));
    let context = Arc::new(ObjectContext {
        id: ObjectId(0),
        print: config.clone(),
        config: object,
        regions: vec![RegionContext { config: Arc::new(settings.region.clone()) }],
        tools: tools.clone(),
        slicing,
        plan: plan.clone(),
        bounds,
    });
    let of = |roles: &[Role]| Some(Arc::new((0..LAYERS).map(|_| toolpaths(roles)).collect()));
    let island = IslandLayer::new(rslicer_geometry::ExPolygon::new(bounds.into()).into());
    let layers = ObjectLayers {
        plan: Some(plan),
        walls: of(&[Role::InnerWall, Role::OuterWall]),
        fills: of(&[Role::SparseInfill]),
        islands: Some(Arc::new((0..LAYERS).map(|_| island.clone()).collect())),
        ..ObjectLayers::default()
    };
    let custom_gcode = Arc::new(CustomGcode::default());
    let objects = [tools::Object { context: &context, layers: &layers, copies }];
    let plan = Arc::new(tools::plan(&Request::new(&config, &objects, &custom_gcode)).unwrap());
    let copy = |i: usize| Copy {
        shift: Vector::new(i64::from(mm_to_units(50.0 + 40.0 * i as f64)), i64::from(mm_to_units(50.0))),
        label: ObjectLabel::default(),
    };
    Input {
        settings: Arc::new(DynamicConfig::default()),
        config,
        tools,
        plan,
        tower: None,
        objects: vec![Object { context, layers, copies: (0..copies).map(copy).collect(), seams: None }],
        skirts: vec![],
        brims: vec![],
        custom_gcode,
        variables: PrintVariables::default(),
        templates: TemplateCache::default(),
    }
}

fn stream(input: &Input) -> Vec<Layer> {
    sequence(&Job::default(), input).unwrap().collect::<Result<_, _>>().unwrap()
}

fn sections(layers: &[Layer]) -> Vec<Section> {
    layers.iter().map(|l| l.section).collect()
}

/// Filament that extruding moves use, in mm.
fn filament(layer: &Layer) -> f64 {
    let of = |cmd| match cmd {
        Cmd::Move { kind: MoveKind::Extrude, e, .. } => f64::from(e),
        _ => 0.0,
    };
    layer.ops.iter().map(|op| of(op.cmd())).sum()
}

#[test]
fn prints_a_cube() {
    let input = cubes(&settings(), 1);
    let layers = stream(&input);
    let mut expected = vec![Section::Layer; LAYERS + 2];
    (expected[0], expected[LAYERS + 1]) = (Section::Start, Section::End);
    assert_eq!(sections(&layers), expected);
    assert!(layers[0].text.contains("START T0 ; of 5"), "{}", layers[0].text);
    assert!(layers[1].text.contains("LAYER 0") && layers[LAYERS].text.contains("LAYER 4"));
    assert!(layers[LAYERS + 1].text.contains("END"));
    let used: Vec<f64> = layers[1..=LAYERS].iter().map(filament).collect();
    assert!(used.iter().all(|u| (u - used[0]).abs() < 1e-4 && *u > 5.0), "{used:?}");
}

#[test]
fn temperatures_change_after_the_first_layer() {
    let layers = stream(&cubes(&settings(), 1));
    let of_nozzle = |layer: &Layer| -> Vec<f32> {
        let cmds = layer.ops.iter().map(|op| op.cmd());
        cmds.filter_map(|cmd| match cmd {
            Cmd::Temperature { heater: Heater::Nozzle, celsius, .. } => Some(celsius),
            _ => None,
        })
        .collect()
    };
    assert_eq!(of_nozzle(&layers[0]), [215.0]);
    assert_eq!(of_nozzle(&layers[2]), [205.0]);
    assert!(of_nozzle(&layers[1]).is_empty() && layers[3..].iter().all(|l| of_nozzle(l).is_empty()));
}

/// Every retraction is undone, and the nozzle is at the height of the layer when it extrudes.
#[test]
fn moves_add_up() {
    let mut settings = settings();
    settings.print.retraction.z_hop = List::from(vec![0.4]);
    let layers = stream(&cubes(&settings, 2));
    let (mut pulled, mut height) = (0.0f32, 0);
    for layer in &layers[1..=LAYERS] {
        for op in &layer.ops {
            match op.cmd() {
                Cmd::Filament { e } => pulled += e,
                Cmd::Move { kind, dz, .. } => {
                    height += dz;
                    if kind == MoveKind::Extrude {
                        assert!(pulled.abs() < 1e-4, "{pulled}");
                        assert_eq!(height, mm_to_units(layer.z));
                    }
                }
                _ => (),
            }
        }
    }
}

#[test]
fn objects_one_after_the_other() {
    let mut settings = settings();
    settings.print.sequence.print_sequence = PrintSequence::ByObject;
    settings.print.templates.printing_by_object_gcode = "NEXT".into();
    let layers = stream(&cubes(&settings, 2));
    assert_eq!(layers.len(), 2 * LAYERS + 2);
    let texts: Vec<usize> = (0..layers.len()).filter(|&i| layers[i].text.contains("NEXT")).collect();
    // Still in the last layer of the first object, where the printer can go on heating before the tag of the next.
    assert_eq!(texts, [LAYERS]);
    let heights: Vec<i32> = layers[1..=2 * LAYERS].iter().map(|l| mm_to_units(l.z)).collect();
    assert_eq!(heights[..LAYERS], heights[LAYERS..]);
}

#[test]
fn is_the_same_every_time() {
    let input = cubes(&settings(), 3);
    let (a, b) = (stream(&input), stream(&input));
    assert!(a.iter().zip(&b).all(|(a, b)| a.ops == b.ops && a.text == b.text));
}

/// Lines that fill gaps between walls neither draw the seams of the walls to them, nor are they printed as walls.
#[test]
fn gap_lines_are_infill() {
    let mut input = cubes(&settings(), 1);
    let style = PathStyle::new(Role::GapFill, &Flow::new(0.2, 0.2, 0.4).unwrap());
    let walls = |_| {
        let mut walls = toolpaths(&[Role::InnerWall, Role::OuterWall]);
        let mut group = walls.group(GroupInfo::new(RegionId(0), IslandId(0), Order::Any));
        // Listed so that going through them in order leads back and forth.
        for x in [-9.0, 9.0, -8.0, 8.0] {
            group.line(&style, &[Point::from_mm((x, -9.0).into()), Point::from_mm((x, 9.0).into())]);
        }
        walls
    };
    input.objects[0].layers.walls = Some(Arc::new((0..LAYERS).map(walls).collect()));
    let mesh = rslicer_mesh::shapes::cuboid(20.0, 20.0, 1.0);
    let part = crate::seam::SurfacePart {
        mesh: &mesh,
        transform: rslicer_geometry::glam::DAffine3::IDENTITY,
        is_hole: false,
        paint: &rslicer_mesh::Paint::default(),
    };
    let surface = crate::seam::Surface { parts: vec![part], zones: vec![] };
    let object = &input.objects[0];
    let seams = crate::seam::Seams::new(&Job::default(), &object.context, &object.layers, &surface).unwrap();
    input.objects[0].seams = Some(Arc::new(seams));

    let layers = stream(&input);
    let (mut at, mut role) = (Point::ZERO, None);
    // Which side of the cube each gap line is on.
    let (mut starts, mut sides) = (vec![], vec![]);
    for op in &layers[3].ops {
        match op.cmd() {
            Cmd::Line(line) => role = Some(line.feature),
            Cmd::Move { kind, to, .. } => {
                if kind == MoveKind::Extrude {
                    if starts.last().is_none_or(|(r, _)| *r != role) {
                        starts.push((role, at));
                    }
                    if role == Some(Feature::GapFill) {
                        sides.push(at.x > mm_to_units(50.0));
                    }
                }
                at = to;
            }
            _ => (),
        }
    }
    let start = |role| starts.iter().position(|(r, _)| *r == Some(role)).unwrap();
    let (inner, outer) = (start(Feature::InnerWall), start(Feature::OuterWall));
    assert!(starts[inner].1.distance(starts[outer].1) < UNITS_PER_MM, "{starts:?}");
    assert!(start(Feature::GapFill) > inner.max(outer));
    assert_eq!(sides.len(), 4);
    assert!(sides[0] == sides[1] && sides[2] == sides[3], "{sides:?}");
}

/// Otherwise the time to load it would count.
#[test]
fn a_lone_filament_is_not_chosen() {
    let layers = stream(&cubes(&settings(), 1));
    assert!(!layers.iter().flat_map(|l| &l.ops).any(|op| matches!(op.cmd(), Cmd::Tool(_))));
}

// Orca: test_gcode.cpp "A lift enforced on top surfaces only never lifts before the first top surface"
#[test]
fn lifts_only_where_it_may() {
    let lifts = |surfaces: LiftSurfaces| {
        let mut settings = settings();
        settings.print.retraction.z_hop = List::from(vec![0.4]);
        settings.print.retraction.z_hop_types = List::from(vec![LiftType::Normal]);
        settings.print.retraction.retraction_length = List::from(vec![0.8]);
        settings.print.retraction.retract_lift_enforce = List::from(vec![surfaces]);
        let layers = stream(&cubes(&settings, 2));
        let rises = |layer: &Layer| {
            let of = |cmd| matches!(cmd, Cmd::Move { dz, .. } if dz == mm_to_units(0.4));
            layer.ops.iter().filter(|op| of(op.cmd())).count()
        };
        [rises(&layers[1]), layers[2..=LAYERS].iter().map(rises).sum()]
    };
    let all = lifts(LiftSurfaces::All);
    assert!(all[0] > 0 && all[1] > 0, "{all:?}");
    // The cubes have no top surfaces.
    assert_eq!(lifts(LiftSurfaces::TopOnly), [0, 0]);
    assert_eq!(lifts(LiftSurfaces::BottomOnly), [all[0], 0]);
}

/// A detour is still a single way to the same place, and only longer.
#[test]
fn travels_keep_out_of_excluded_volumes() {
    let mut settings = settings();
    settings.print.bed.printable_area = [(0.0, 0.0), (200.0, 0.0), (200.0, 200.0), (0.0, 200.0)]
        .map(rslicer_geometry::glam::DVec2::from)
        .to_vec()
        .into();
    settings.print.bed.printable_height = 100.0;
    let free = stream(&cubes(&settings, 2));
    settings.print.bed.bed_exclude_volumes = "68x30,72x30,72x90,68x90".into();
    let around = stream(&cubes(&settings, 2));
    let hits = |layers: &[Layer]| {
        let mut count = 0;
        for layer in &layers[1..=LAYERS] {
            let mut at = layer.start.pos;
            for op in &layer.ops {
                if let Cmd::Move { to, .. } = op.cmd() {
                    let [a, b] = [at, to].map(|p| p.to_mm());
                    let t = (70.0 - a.x) / (b.x - a.x);
                    count += usize::from((0.0..1.0).contains(&t) && (30.0..90.0).contains(&a.lerp(b, t).y));
                    at = to;
                }
            }
        }
        count
    };
    assert!(hits(&free) >= LAYERS);
    assert_eq!(hits(&around), 0);
    assert_eq!(filament(&free[2]), filament(&around[2]));
}
