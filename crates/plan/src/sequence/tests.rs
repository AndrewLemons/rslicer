use std::sync::Arc;

use rslicer_config::enums::{GcodeFlavor, LiftSurfaces, LiftType, PrintSequence};
use rslicer_config::{
    CustomGcode, CustomGcodeItem, CustomGcodeKind, DynamicConfig, List, ObjectConfig, PrintConfig,
    RegionConfig, TemplateCache,
};
use rslicer_gcode::variables::PrintVariables;
use rslicer_gcode::{Cmd, Feature, Heater, Layer, Mark, MoveKind, ObjectLabel, Section};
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

/// Printers with several toolheads that can copy each other would go on doing so.
#[test]
fn ends_the_copying_of_an_earlier_print() {
    let mut settings = settings();
    settings.print.imex.imex_mode_names = ["copy".into(), "primary".into()].into_iter().collect();
    settings.print.imex.imex_mode_gcodes =
        ["COPY".into(), "SINGLE {imex_mode_index}".into()].into_iter().collect();
    let start = |settings: &Settings| stream(&cubes(settings, 1))[0].text.to_string();
    assert!(!start(&settings).contains("SINGLE"));
    settings.print.imex.is_imex = true;
    let text = start(&settings);
    assert!(text.find("SINGLE 1").unwrap() < text.find("START T0").unwrap());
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

/// A cube with walls of one filament and infill of another on some layers, beside a tower.
fn with_tower(settings: &mut Settings, infill_on: &[usize]) -> Input {
    let print = &mut settings.print;
    print.filament.filament_diameter = List::from(vec![1.75; 2]);
    print.filament_change.single_extruder_multi_material = true;
    print.templates.change_filament_gcode = "CHANGE".into();
    print.bed.printable_area = [(0.0, 0.0), (200.0, 0.0), (200.0, 200.0), (0.0, 200.0)]
        .map(rslicer_geometry::glam::DVec2::from)
        .to_vec()
        .into();
    print.tower.enable_prime_tower = true;
    print.tower.prime_tower_width = 30.0;
    print.tower.wipe_tower_x = List::from(vec![120.0]);
    print.tower.wipe_tower_y = List::from(vec![100.0]);
    print.skirt.skirt_loops = 0;
    print.flush.flush_volumes_matrix = List::from(vec![0.0, 70.0, 70.0, 0.0]);
    settings.region.infill.sparse_infill_filament_id = 2;
    let mut input = cubes(settings, 1);
    let fill = |i: usize| {
        if infill_on.contains(&i) { toolpaths(&[Role::SparseInfill]) } else { Toolpaths::new() }
    };
    input.objects[0].layers.fills = Some(Arc::new((0..LAYERS).map(fill).collect()));
    let object = &input.objects[0];
    let objects = [tools::Object { context: &object.context, layers: &object.layers, copies: 1 }];
    let request = Request::new(&input.config, &objects, &input.custom_gcode);
    let plan = tools::plan(&request).unwrap();
    let tower = crate::tower::Tower::new(&request, &plan, &[]).unwrap();
    (input.plan, input.tower) = (Arc::new(plan), tower.map(Arc::new));
    input
}

/// What happens at the tower and with the filament.
#[derive(Debug, Default)]
struct Visits {
    scripts: usize,
    changes: usize,
    /// The nozzle was below the print.
    sinks: bool,
}

/// Checks that scripts are printed at the tower and the rest is not, and that the nozzle is only below the print there.
fn follow(input: &Input, layers: &[Layer]) -> Visits {
    use rslicer_geometry::AreaOps;
    let tower = input.tower.as_ref().unwrap();
    let footprint = tower.shape.footprint.offset(2.0);
    let mut out = Visits::default();
    // Up to the first line, the start G-code decides about the height.
    let (mut before, mut has_printed) = (0, false);
    for layer in &layers[1..=LAYERS] {
        out.changes += layer.text.matches("CHANGE").count();
        let (mut at, mut height, mut in_script) = (layer.start.pos, layer.start.z, false);
        for op in &layer.ops {
            match op.cmd() {
                Cmd::Mark(Mark::TowerStart) => {
                    in_script = true;
                    out.scripts += 1;
                }
                Cmd::Mark(Mark::TowerEnd) => in_script = false,
                Cmd::Move { kind, to, dz, .. } => {
                    let is_inside = [at, to].iter().all(|p| footprint.iter().any(|a| a.contains(*p)));
                    // Entering a layer may lead up from the one below.
                    let low = height.max(height + dz) < mm_to_units(layer.z) - rslicer_geometry::EPSILON
                        || height.min(height + dz) < before - rslicer_geometry::EPSILON;
                    if low && to != at && has_printed {
                        assert!(is_inside, "{} at {:?}", layer.z, to.to_mm());
                        out.sinks = true;
                    }
                    if kind == MoveKind::Extrude {
                        has_printed = true;
                        assert_eq!(is_inside, in_script, "{} at {:?}", layer.z, to.to_mm());
                    }
                    height += dz;
                    at = to;
                }
                _ => {}
            }
        }
        before = mm_to_units(layer.z);
    }
    out
}

#[test]
fn changes_filaments_at_the_tower() {
    let mut settings = settings();
    settings.print.filament_change.single_extruder_multi_material = false;
    let input = with_tower(&mut settings, &[0, 1, 2, 3, 4]);
    let visits = follow(&input, &stream(&input));
    assert_eq!(visits.changes, LAYERS, "{visits:?}");
    assert!(visits.scripts >= LAYERS && !visits.sinks, "{visits:?}");
}

#[test]
fn a_lower_tower_is_only_entered_from_above() {
    let mut settings = settings();
    settings.print.retraction.z_hop = List::from(vec![0.4]);
    settings.print.tower.wipe_tower_no_sparse_layers = true;
    let input = with_tower(&mut settings, &[0, 4]);
    assert!(!input.tower.as_ref().unwrap().kept_sparse);
    let visits = follow(&input, &stream(&input));
    assert!(visits.changes == 3 && visits.sinks, "{visits:?}");
}

/// The tower pulls out the old filament and pushes in the new one: retracting as well would leave gaps or blobs.
#[test]
fn swaps_do_not_retract() {
    let input = with_tower(&mut settings(), &[0, 1, 2, 3, 4]);
    let tower = input.tower.as_ref().unwrap();
    assert!(tower.layers.iter().flatten().flat_map(|l| l.stops.iter().flatten()).any(|s| s.swaps));
    let layers = stream(&input);
    follow(&input, &layers);
    // What happens to the filament between two scripts.
    let (mut gap, mut printed, mut swaps) = (vec![], true, 0);
    for op in layers[1..=LAYERS].iter().flat_map(|l| &l.ops) {
        match op.cmd() {
            Cmd::Mark(Mark::TowerEnd) => (gap, printed) = (vec![], false),
            Cmd::Mark(Mark::TowerStart) if !printed => {
                assert!(gap.is_empty(), "{gap:?}");
                swaps += 1;
            }
            Cmd::Filament { e } => gap.push(e),
            Cmd::Move { kind: MoveKind::Extrude, .. } => printed = true,
            _ => {}
        }
    }
    assert_eq!(swaps, LAYERS);
    assert!(input.tower.as_ref().unwrap().unload.is_some());
    let end: f32 = layers[LAYERS + 1]
        .ops
        .iter()
        .map(|op| if let Cmd::Filament { e } = op.cmd() { e } else { 0.0 })
        .sum();
    // Out of the hotend, and not pulled back once more.
    assert!(end < -20.0, "{end}");
}

/// Changers that purge by themselves are told how much, although the tower only primes the nozzle.
#[test]
fn templates_know_what_to_flush() {
    for on_tower in [false, true] {
        let mut settings = settings();
        settings.print.tower.purge_in_prime_tower = on_tower;
        let mut input = with_tower(&mut settings, &[0, 1, 2, 3, 4]);
        let mut config = (*input.config).clone();
        config.templates.change_filament_gcode = "CHANGE {flush_length}".into();
        input.config = Arc::new(config);
        let layers = stream(&input);
        let text = layers[2].text.split("CHANGE ").nth(1).unwrap();
        let length: f64 = text.split_whitespace().next().unwrap().parse().unwrap();
        let area = std::f64::consts::PI * 1.75 * 1.75 / 4.0;
        assert!((length * area - 70.0 * settings.print.flush.flush_multiplier.at(0)).abs() < 0.1, "{length}");
    }
}

/// Marlin adds up relative positions too.
#[test]
fn the_extruder_starts_over_on_each_layer() {
    let resets = |before: &str, flavor: GcodeFlavor, relative: bool| {
        let mut settings = settings();
        settings.print.templates.before_layer_change_gcode = before.into();
        settings.print.output.gcode_flavor = flavor;
        settings.print.output.use_relative_e_distances = relative;
        let layers = stream(&cubes(&settings, 1));
        let count = |layer: &Layer| layer.ops.iter().filter(|op| op.cmd() == Cmd::Mark(Mark::ResetE)).count();
        layers[1..=LAYERS].iter().map(count).collect::<Vec<_>>()
    };
    for flavor in [GcodeFlavor::MarlinLegacy, GcodeFlavor::Marlin2] {
        assert_eq!(resets("", flavor, true), [1; LAYERS]);
        assert_eq!(resets("G92 E0", flavor, true), [1; LAYERS]);
    }
    assert_eq!(resets("", GcodeFlavor::Klipper, true), [0; LAYERS]);
}

/// Some start G-code wipes the nozzle on the bed. After homing nobody knows how high it is.
#[test]
fn the_nozzle_does_not_scratch_the_bed() {
    let way = |start: &str| {
        let mut settings = settings();
        settings.print.templates.machine_start_gcode = start.into();
        let layers = stream(&cubes(&settings, 1));
        let mut z = layers[1].start.z;
        // The first way across, and how high the nozzle is then.
        let across = layers[1].ops.iter().find_map(|op| match op.cmd() {
            Cmd::Move { to, dz, .. } => {
                z += dz;
                (to != layers[1].start.pos).then_some(z)
            }
            _ => None,
        });
        across.unwrap()
    };
    let first = mm_to_units(0.2);
    assert_eq!(way("G28\nG1 Z0.2\nG91\nG1 X-1 Z-0.3\nG90"), first);
    assert_eq!(way("G28\nG1 Z0"), first);
    assert_eq!(way("G28\nG1 Z5"), mm_to_units(5.0));
    assert_eq!(way("G28"), 0);
    assert_eq!(way("G1 Z0.1\nG28"), 0);
}

/// Printed boxes as (cube, height), and the ways of the nozzle over them that are too low, with the layer.
fn dives(layers: &[Layer]) -> Vec<String> {
    // Of the cubes that `cubes` puts on the plate.
    let cube_at = |p: rslicer_geometry::glam::DVec2| {
        let i = ((p.x - 50.0) / 40.0).round();
        (i >= 0.0 && (p.x - 50.0 - 40.0 * i).abs() < 9.9 && (p.y - 50.0).abs() < 9.9).then_some(i as usize)
    };
    let mut tops = [0; 4];
    let mut found = vec![];
    for (n, layer) in layers.iter().enumerate().filter(|(_, l)| l.section == Section::Layer) {
        let (mut at, mut z) = (layer.start.pos, layer.start.z);
        for op in &layer.ops {
            let Cmd::Move { kind, to, dz, .. } = op.cmd() else { continue };
            let [a, b] = [at, to].map(|p| p.to_mm());
            for i in 0..=200 {
                let t = f64::from(i) / 200.0;
                let height = z + (f64::from(dz) * t).round() as i32;
                if cube_at(a.lerp(b, t)).is_some_and(|cube| height < tops[cube]) {
                    found.push(format!("layer {n}: {a} {z} to {b} {}", z + dz));
                    break;
                }
            }
            (at, z) = (to, z + dz);
            if let (MoveKind::Extrude, Some(cube)) = (kind, cube_at(b)) {
                tops[cube] = tops[cube].max(z);
            }
        }
    }
    found
}

/// Cubes one after the other, with walls of one filament and infill of the other.
fn two_colours_by_object(change: &str, z_hop: f64) -> Input {
    let mut settings = settings();
    let print = &mut settings.print;
    print.filament.filament_diameter = List::from(vec![1.75; 2]);
    print.filament_change.single_extruder_multi_material = true;
    print.sequence.print_sequence = PrintSequence::ByObject;
    print.retraction.z_hop = List::from(vec![z_hop; 2]);
    print.retraction.z_hop_types = List::from(vec![LiftType::Spiral; 2]);
    print.flush.flush_volumes_matrix = List::from(vec![0.0, 70.0, 70.0, 0.0]);
    print.templates.change_filament_gcode = change.into();
    settings.region.infill.sparse_infill_filament_id = 2;
    cubes(&settings, 2)
}

/// A filament change leaves the nozzle somewhere behind the finished cube.
#[test]
fn comes_back_from_a_change_over_finished_objects() {
    // High up, low, and back where it was as far as anyone can tell.
    for change in ["G1 Z{max_layer_z + 0.4}\nG1 X10 Y50", "G1 Z{max_layer_z + 0.4}\nG1 X10 Y50\nG1 Z0.1", "T"]
    {
        for z_hop in [0.0, 0.4] {
            let layers = stream(&two_colours_by_object(change, z_hop));
            assert_eq!(dives(&layers), Vec::<String>::new(), "{change:?} {z_hop}");
        }
    }
}

/// Also without lifts, or the nozzle would slide over the finished cube.
#[test]
fn leaves_room_above_finished_objects() {
    let mut settings = settings();
    settings.print.sequence.print_sequence = PrintSequence::ByObject;
    settings.print.retraction.z_hop = List::from(vec![0.0]);
    for input in [cubes(&settings, 3), two_colours_by_object("T", 0.0)] {
        let (mut top, mut ways) = (0, 0);
        for layer in stream(&input).iter().filter(|l| l.section == Section::Layer) {
            let (mut at, mut z) = (layer.start.pos, layer.start.z);
            for op in &layer.ops {
                let Cmd::Move { kind, to, dz, .. } = op.cmd() else { continue };
                if at.distance(to) > 30.0 * UNITS_PER_MM && top > 0 {
                    assert!(z.min(z + dz) >= top + mm_to_units(0.4), "{z} {dz} {top}");
                    ways += 1;
                }
                (at, z) = (to, z + dz);
                if kind == MoveKind::Extrude {
                    top = top.max(z);
                }
            }
        }
        assert!(ways > 0);
    }
}

/// No travel sinks while it crosses the plate, and no circle leads down.
#[test]
fn sinks_only_in_place() {
    let mut settings = settings();
    settings.print.retraction.z_hop = List::from(vec![0.4]);
    settings.print.retraction.z_hop_types = List::from(vec![LiftType::Spiral]);
    settings.print.output.enable_arc_fitting = rslicer_config::enums::ArcFitting::Enabled;
    let by_layer = cubes(&settings, 2);
    settings.print.sequence.print_sequence = PrintSequence::ByObject;
    let inputs = [
        by_layer,
        cubes(&settings, 2),
        two_colours_by_object("G1 Z{max_layer_z + 3}\nG1 X10 Y50", 0.4),
        two_colours_by_object("T", 0.4),
    ];
    let mut sinking = [0; 4];
    for (input, sinking) in inputs.iter().zip(&mut sinking) {
        for layer in stream(input).iter().filter(|l| l.section == Section::Layer) {
            let (mut at, mut is_arc) = (layer.start.pos, false);
            for op in &layer.ops {
                match op.cmd() {
                    Cmd::Arc { .. } => is_arc = true,
                    Cmd::Move { to, dz, .. } => {
                        *sinking += usize::from(dz < 0 && (at != to || is_arc));
                        (at, is_arc) = (to, false);
                    }
                    _ => (),
                }
            }
        }
    }
    assert_eq!(sinking, [0; 4]);
}

/// Where the printer looks for clumps, once a layer and never while it prints.
#[test]
fn probes_for_clumps() {
    let mut settings = settings();
    settings.print.templates.wrapping_detection_gcode = "PROBE {layer_num} {max_layer_z}".into();
    let count = |input: &Input| -> Vec<usize> {
        stream(input)[1..=LAYERS].iter().map(|l| l.text.matches("PROBE").count()).collect()
    };
    assert_eq!(count(&cubes(&settings, 2)), [0; LAYERS]);
    settings.print.bed.enable_wrapping_detection = true;
    let alone = cubes(&settings, 2);
    assert_eq!(count(&alone), [1; LAYERS]);
    assert!(stream(&alone)[3].text.contains("PROBE 2 0.6"));
    let input = with_tower(&mut settings, &[0, 1, 2, 3, 4]);
    assert_eq!(count(&input), [1; LAYERS]);
    follow(&input, &stream(&input));
}

/// Printers can leave out the change of filament if all objects that it is for are skipped.
#[test]
fn changes_name_the_objects_they_are_for() {
    for by_object in [false, true] {
        let mut settings = settings();
        let print = &mut settings.print;
        print.output.printer_model = "Bambu Lab P2S".into();
        print.filament.filament_diameter = List::from(vec![1.75; 2]);
        print.filament_change.single_extruder_multi_material = true;
        print.flush.flush_volumes_matrix = List::from(vec![0.0, 70.0, 70.0, 0.0]);
        print.templates.change_filament_gcode = "CHANGE".into();
        if by_object {
            print.sequence.print_sequence = PrintSequence::ByObject;
        }
        settings.region.infill.sparse_infill_filament_id = 2;
        for enabled in [false, true] {
            settings.print.flush.support_object_skip_flush = enabled;
            let mut input = cubes(&settings, 2);
            for (i, copy) in input.objects[0].copies.iter_mut().enumerate() {
                copy.label.number = 10 + i as u32;
            }
            let text: String =
                stream(&input).iter().filter(|l| l.section == Section::Layer).map(|l| &*l.text).collect();
            let commands: Vec<&str> = text
                .lines()
                .filter(|l| ["M624", "CHANGE", "M625"].iter().any(|c| l.starts_with(c)))
                .collect();
            // Pictures name objects as well.
            let named =
                commands.windows(3).filter(|c| c[0].starts_with("M624 ") && c[1..] == ["CHANGE", "M625"]);
            let named: Vec<&str> = named.map(|c| &c[0][5..]).collect();
            let changes = commands.iter().filter(|c| **c == "CHANGE").count();
            assert!(changes >= LAYERS);
            assert_eq!(named.len(), if enabled { changes } else { 0 }, "{commands:?}");
            let both = rslicer_gcode::emit::object_set([0, 1].into_iter());
            assert!(named.iter().all(|set| (*set == both) != by_object), "{named:?}");
        }
    }
}

/// A few KB in a project, once more on every layer, could otherwise fill the memory.
#[test]
fn custom_gcode_is_limited() {
    // Text alone, and short lines that are mostly ops.
    for (line, size) in [("; nothing at all to do here\n", 15 << 20), ("G1X1\nG1X2\n", 9 << 20)] {
        let mut settings = settings();
        let text = line.repeat(size / line.len());
        settings.print.templates.layer_change_gcode = text.as_str().into();
        settings.print.templates.before_layer_change_gcode = text.as_str().into();
        let input = cubes(&settings, 1);
        let layers = sequence(&Job::default(), &input).unwrap();
        let error = layers.collect::<Result<Vec<_>, _>>().unwrap_err().to_string();
        assert!(error.contains("too long for a print"), "{error}");
    }
    // The user's own G-code does not come from a template, so there need not be any.
    let mut settings = settings();
    settings.print.templates = Default::default();
    settings.print.templates.filament_start_gcode = List::default();
    settings.print.templates.filament_end_gcode = List::default();
    settings.print.templates.machine_end_gcode = "".into();
    let mut input = cubes(&settings, 1);
    let item = |i: usize| CustomGcodeItem {
        print_z: 0.2 * (i + 1) as f64,
        kind: CustomGcodeKind::Custom,
        extra: "; nothing at all to do here\n".repeat(2 << 20),
        ..CustomGcodeItem::default()
    };
    input.custom_gcode =
        Arc::new(CustomGcode { items: (0..LAYERS).map(item).collect(), ..CustomGcode::default() });
    let object = &input.objects[0];
    let objects = [tools::Object { context: &object.context, layers: &object.layers, copies: 1 }];
    let plan = tools::plan(&Request::new(&input.config, &objects, &input.custom_gcode)).unwrap();
    input.plan = Arc::new(plan);
    let layers = sequence(&Job::default(), &input).unwrap();
    let error = layers.collect::<Result<Vec<_>, _>>().map(|_| ()).unwrap_err().to_string();
    assert!(error.contains("too long for a print"), "{error}");
}

/// Only the user's own G-code is G-code; a message or whatever else a file says about other insertions is not.
#[test]
fn only_custom_gcode_is_written() {
    use CustomGcodeKind::{ColorChange, Custom, Pause, Template, ToolChange, Unknown};
    for kind in [ColorChange, Pause, ToolChange, Template, Unknown, Custom] {
        let settings = settings();
        let mut input = cubes(&settings, 1);
        let item = CustomGcodeItem {
            print_z: 0.4,
            kind,
            extruder: 1,
            extra: "M104 S401".into(),
            ..CustomGcodeItem::default()
        };
        input.custom_gcode = Arc::new(CustomGcode { items: vec![item], ..CustomGcode::default() });
        let object = &input.objects[0];
        let objects = [tools::Object { context: &object.context, layers: &object.layers, copies: 1 }];
        let plan = tools::plan(&Request::new(&input.config, &objects, &input.custom_gcode)).unwrap();
        input.plan = Arc::new(plan);
        let layers: Vec<Layer> =
            sequence(&Job::default(), &input).unwrap().collect::<Result<_, _>>().unwrap();
        let text = format!("{layers:?}");
        assert_eq!(text.contains("M104 S401"), kind == Custom, "{kind:?}");
    }
}
