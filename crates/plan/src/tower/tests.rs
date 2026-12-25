use rslicer_config::enums::{
    FilamentMapMode, NozzleVolumeType, TimelapseMode, WipeTowerType, WipeTowerWallType,
};
use rslicer_config::{CustomGcode, List};
use rslicer_gcode::MoveKind;
use rslicer_geometry::{AreaOps, Location, MultiPolygon, units_to_mm};
use rslicer_print::ToolId;

use super::settings::section;
use super::*;
use crate::tools::group::Nozzle;
use crate::tools::{Change, Pass, Stats, ToolLayer, TowerSpan};

const COUNT: usize = 4;

fn config() -> PrintConfig {
    let mut config = PrintConfig::default();
    config.extruders.nozzle_diameter = List::from(vec![0.4]);
    config.filament.filament_diameter = List::from(vec![1.75; COUNT]);
    config.filament.filament_soluble = List::from(vec![false; COUNT]);
    config.filament.filament_is_support = List::from(vec![false; COUNT]);
    config.filament.filament_adhesiveness_category = List::from(vec![0; COUNT]);
    config.filament.filament_max_volumetric_speed = List::from(vec![15.0]);
    config.filament_change.single_extruder_multi_material = true;
    config.first_layer.initial_layer_print_height = 0.2;
    config.tower.enable_prime_tower = true;
    config.tower.prime_tower_width = 40.0;
    config.tower.prime_tower_brim_width = 3.0;
    config.tower.wipe_tower_x = List::from(vec![100.0]);
    config.tower.wipe_tower_y = List::from(vec![120.0]);
    let bed = [[0.0, 0.0], [250.0, 0.0], [250.0, 250.0], [0.0, 250.0]];
    config.bed.printable_area = List::from(bed.map(DVec2::from).to_vec());
    config
}

/// Layers of 0.2 mm, each with a list of filaments. Every change has to purge 60 mm³.
fn plan_of(layers: &[&[u16]], nozzle_of: [u8; COUNT]) -> ToolPlan {
    let mut last: Option<u16> = None;
    let layers = layers.iter().enumerate().map(|(i, filaments)| {
        let mut layer = ToolLayer::default();
        layer.z = 0.2 * (i + 1) as f64;
        layer.height = 0.2;
        layer.tower = Some(TowerSpan { z: layer.z, height: 0.2, is_end: true });
        layer.visits = filaments
            .iter()
            .map(|&f| {
                let from = last.replace(f).filter(|l| *l != f).map(FilamentId);
                let change = from.map(|from| Change {
                    from,
                    flushes: Some(from),
                    volume: 60.0,
                    needed: 60.0,
                    rest: 60.0,
                });
                Visit { filament: FilamentId(f), nozzle: nozzle_of[usize::from(f)], change }
            })
            .collect();
        layer
    });
    ToolPlan {
        passes: vec![Pass { object: None, layers: layers.collect() }],
        nozzles: (0..=*nozzle_of.iter().max().unwrap())
            .map(|t| Nozzle { tool: ToolId(t), volume: NozzleVolumeType::Standard })
            .collect(),
        nozzle_of: nozzle_of.to_vec(),
        filaments: (0..COUNT as u16).map(FilamentId).collect(),
        stats: Stats::default(),
        alternatives: None,
    }
}

fn build(config: &PrintConfig, plan: &ToolPlan, bambu: bool) -> Option<Tower> {
    let custom = CustomGcode::default();
    let request = Request { maps_filaments: bambu, ..Request::new(config, &[], &custom) };
    Tower::new(&request, plan, &[]).unwrap()
}

/// What a script does with the filament, in mm.
#[derive(Debug, Default)]
struct Totals {
    printed: f64,
    /// In lines wider than walls.
    wide: f64,
    moved: f64,
    text: String,
}

/// Follows a script and checks that it stays within the tower.
fn follow(script: &Script, area: Option<&MultiPolygon>) -> Totals {
    let mut out = Totals::default();
    let mut at = script.start;
    let mut width = 0.0;
    for step in script.steps() {
        match step {
            Step::Text(text) => out.text.push_str(text),
            Step::Cmd(Cmd::Line(line)) => width = line.width,
            Step::Cmd(Cmd::Filament { e }) => out.moved += f64::from(e),
            Step::Cmd(Cmd::Move { kind, to, e, dz }) => {
                assert_eq!(dz, 0);
                out.moved += f64::from(e);
                if kind == MoveKind::Extrude {
                    out.printed += f64::from(e);
                    out.wide += if width > 0.6 { f64::from(e) } else { 0.0 };
                }
                if let Some(area) = area {
                    assert!(area.iter().any(|a| a.locate(to) != Location::Outside), "{:?}", to.to_mm());
                }
                at = to;
            }
            Step::Cmd(_) => {}
        }
    }
    assert_eq!(at, script.end());
    out
}

fn area(tower: &Tower) -> MultiPolygon {
    tower.shape.footprint.snug()
}

fn stops(tower: &Tower) -> impl Iterator<Item = (usize, &Stop)> {
    let layers = tower.layers.iter().enumerate();
    layers.flat_map(|(i, l)| l.iter().flat_map(|l| l.stops.iter().flatten()).map(move |s| (i, s)))
}

const FILAMENT: f64 = std::f64::consts::PI / 4.0 * 1.75 * 1.75;

fn check(tower: &Tower) {
    let area = area(tower);
    for (layer, stop) in stops(tower) {
        for script in stop.before.iter().chain(&stop.after) {
            follow(script, Some(&area));
        }
        if !stop.swaps {
            for script in stop.before.iter().chain(&stop.after) {
                let totals = follow(script, None);
                assert!((totals.moved - totals.printed).abs() < 1e-3, "layer {layer}: {totals:?}");
            }
        }
    }
}

#[test]
fn every_design_stays_in_its_footprint() {
    let layers: Vec<&[u16]> = vec![&[0, 1, 2], &[2, 1, 0], &[0], &[0, 1], &[1, 2, 0], &[0], &[0], &[0, 2]];
    for bambu in [false, true] {
        for wall in [WipeTowerWallType::Rectangle, WipeTowerWallType::Cone, WipeTowerWallType::Rib] {
            for rotation in [0.0, 30.0] {
                for swaps in [true, false] {
                    let mut config = config();
                    config.tower.wipe_tower_wall_type = wall;
                    config.tower.wipe_tower_rotation_angle = rotation;
                    config.tower.wipe_tower_fillet_wall = rotation > 0.0;
                    config.tower.prime_tower_skip_points = true;
                    config.filament_change.single_extruder_multi_material = swaps;
                    let plan = plan_of(&layers, [0; COUNT]);
                    let tower = build(&config, &plan, bambu).unwrap();
                    check(&tower);
                    assert_eq!(tower.layers.iter().flatten().count(), layers.len());
                    assert_eq!(stops(&tower).count(), 11);
                }
            }
        }
    }
}

#[test]
fn purges_what_was_asked_for() {
    let plan = plan_of(&[&[0, 1], &[1, 0], &[0, 1], &[1, 0]], [0; COUNT]);
    let mut config = config();
    config.tower.enable_filament_ramming = false;
    let tower = build(&config, &plan, false).unwrap();
    for (_, stop) in stops(&tower) {
        // Together with walls and fill.
        let printed = follow(stop.after.as_ref().unwrap(), None).printed * FILAMENT;
        assert!(printed > 59.0, "{printed}");
        assert!(stop.before.is_none());
    }
    // A layer of the tower takes what the change needs, and hardly more.
    let used: f64 = tower.used.iter().sum();
    let first = follow(tower.stop(0, 1).unwrap().after.as_ref().unwrap(), None).printed * FILAMENT;
    assert!(used - first < 3.0 * 60.0 * 1.25, "{used} {first}");
}

#[test]
fn swaps_filament_without_losing_any() {
    let mut config = config();
    config.filament_change.filament_cooling_moves = List::from(vec![4]);
    let tower = build(&config, &plan_of(&[&[0, 1], &[1, 0]], [0; COUNT]), false).unwrap();
    let stop = tower.stop(0, 1).unwrap();
    assert!(stop.swaps);
    let change = &config.filament_change;
    let out = follow(stop.before.as_ref().unwrap(), None);
    let ramming = settings::Settings::new(&config, WipeTowerType::Type2, ToolId(0), [0.0; 2]).filaments[0]
        .ramming
        .clone()
        .unwrap()
        .volume();
    let parked = ramming / FILAMENT - change.parking_pos_retraction;
    assert!((out.moved - parked).abs() < 0.01, "{} {parked}", out.moved);
    let unload = tower.unload.as_ref().unwrap();
    assert!((follow(&unload.script, Some(&area(&tower))).moved - parked).abs() < 0.5);
    assert!((unload.z - 0.6).abs() < 1e-9);
}

#[test]
fn a_nozzle_that_rests_is_emptied_on_both_sides() {
    // Orca: test_multifilament.cpp
    let mut config = config();
    config.extruders.nozzle_diameter = List::from(vec![0.4; 2]);
    config.filament_change.filament_change_length = List::from(vec![10.0; COUNT]);
    let layers: Vec<&[u16]> = vec![&[0, 1], &[1, 0], &[0, 1], &[1, 0]];
    let tower = build(&config, &plan_of(&layers, [0, 1, 0, 0]), true).unwrap();
    check(&tower);
    let lengths: Vec<f64> =
        (1..4).map(|l| follow(tower.stop(l, 1).unwrap().before.as_ref().unwrap(), None).wide).collect();
    assert!(lengths.iter().all(|l| *l >= 10.0 && (l - lengths[0]).abs() < 0.01), "{lengths:?}");
    // The same nozzle keeps its pressure.
    let tower = build(&config, &plan_of(&layers, [0; COUNT]), true).unwrap();
    assert!(stops(&tower).flat_map(|(_, s)| &s.before).all(|s| follow(s, None).wide == 0.0));
}

#[test]
fn kinds_that_do_not_stick_get_their_own_blocks() {
    let mut config = config();
    config.filament.filament_adhesiveness_category = List::from(vec![100, 702, 100, 100]);
    let mixed = build(&config, &plan_of(&[&[0, 1], &[1, 0], &[0, 1]], [0; COUNT]), true).unwrap();
    let same = build(&config, &plan_of(&[&[0, 2], &[2, 0], &[0, 2]], [0; COUNT]), true).unwrap();
    assert!(mixed.shape.depth * mixed.shape.width > 1.5 * same.shape.depth * same.shape.width);
    check(&mixed);
}

#[test]
fn leaves_out_or_joins_layers_without_changes() {
    let layers: Vec<&[u16]> = vec![&[0], &[0, 1], &[1], &[1], &[1], &[1, 0]];
    let plan = plan_of(&layers, [0; COUNT]);
    let mut config = config();
    config.tower.wipe_tower_no_sparse_layers = true;
    let tower = build(&config, &plan, false).unwrap();
    let z: Vec<_> = tower.layers.iter().map(|l| l.as_ref().map(|l| (l.z * 10.0).round() as i32)).collect();
    assert_eq!(z, [None, Some(2), None, None, None, Some(4)]);
    assert!((tower.shape.height - 0.4).abs() < 1e-9);

    // A smooth timelapse needs all of them.
    config.output.timelapse_type = TimelapseMode::Smooth;
    assert!(build(&config, &plan, false).unwrap().layers.iter().all(Option::is_some));

    config.output.timelapse_type = TimelapseMode::Traditional;
    config.tower.wipe_tower_no_sparse_layers = false;
    config.tower.wipe_tower_sparse_layers_combination = true;
    config.extruders.max_layer_height = List::from(vec![0.4]);
    let tower = build(&config, &plan, false).unwrap();
    let heights: Vec<_> =
        tower.layers.iter().map(|l| l.as_ref().map(|l| (l.height * 10.0).round() as i32)).collect();
    assert_eq!(heights, [Some(2), Some(2), None, Some(4), Some(2), Some(2)]);
}

#[test]
fn layers_that_share_a_tower_layer_print_it_once() {
    let mut plan = plan_of(&[&[0], &[0, 1], &[1, 0]], [0; COUNT]);
    let layers = &mut plan.passes[0].layers;
    layers[2].z = 0.42;
    for (layer, is_end) in [(1, false), (2, true)] {
        layers[layer].tower = Some(TowerSpan { z: 0.42, height: 0.22, is_end });
    }
    let tower = build(&config(), &plan, false).unwrap();
    let [a, b] = [1, 2].map(|l| tower.layers[l].as_ref().unwrap());
    assert_eq!((a.z, b.z), (0.42, 0.42));
    // The second change wipes behind the first one.
    let y = |stop: &Stop| stop.after.as_ref().unwrap().start.y;
    assert_ne!(y(a.stops[1].as_ref().unwrap()), y(b.stops[1].as_ref().unwrap()));
}

#[test]
fn waits_beside_the_tower() {
    let mut config = config();
    config.filament_change.single_extruder_multi_material = false;
    config.tower.wait_for_temp_on_wipe_tower = true;
    for x in [100.0, 4.0, 209.0] {
        config.tower.wipe_tower_x = List::from(vec![x]);
        let tower = build(&config, &plan_of(&[&[0, 1], &[1, 0], &[0, 1]], [0; COUNT]), false).unwrap();
        for (_, stop) in stops(&tower) {
            let at = stop.wait.unwrap().at;
            assert!(!tower.shape.outline.contains(at));
            assert!(at.x >= 0 && units_to_mm(at.x) <= 250.0);
        }
    }
}

#[test]
fn interfaces_get_more_heat_and_filament() {
    let mut config = config();
    config.filament.filament_adhesiveness_category = List::from(vec![100, 702, 100, 100]);
    config.tower.enable_tower_interface_features = true;
    config.filament_change.filament_tower_interface_print_temp = List::from(vec![260]);
    let plan = plan_of(&[&[0], &[0], &[0], &[0, 1], &[1, 0], &[0, 1]], [0; COUNT]);
    let tower = build(&config, &plan, true).unwrap();
    let is_interface: Vec<_> = stops(&tower).map(|(_, s)| s.is_interface).collect();
    assert_eq!(is_interface, [false, false, false, true, false, false]);
    let hot = stops(&tower).find(|(_, s)| s.is_interface).unwrap().1.after.as_ref().unwrap();
    let temperatures: Vec<_> = hot
        .steps()
        .filter_map(|s| match s {
            Step::Cmd(Cmd::Temperature { celsius, .. }) => Some(celsius),
            _ => None,
        })
        .collect();
    assert_eq!(temperatures[0], 260.0);
    assert_eq!(temperatures.len(), 2);
}

#[test]
fn primes_all_filaments_before_the_print() {
    // Orca: test_multifilament.cpp
    let mut config = config();
    config.tower.single_extruder_multi_material_priming = true;
    let tower = build(&config, &plan_of(&[&[0, 1, 2, 3], &[3, 2]], [0; COUNT]), false).unwrap();
    let order: Vec<_> = tower.priming.iter().map(|(f, _)| f.0).collect();
    assert_eq!(order, [1, 2, 3, 0]);
    let bed = shared_area(&config).snug();
    let moved: Vec<f64> =
        tower.priming.iter().map(|(_, s)| follow(s.after.as_ref().unwrap(), Some(&bed)).moved).collect();
    // All but the last are pulled out again.
    assert!(moved[..3].iter().all(|m| *m < 30.0) && moved[3] > 90.0, "{moved:?}");
}

#[test]
fn estimates_the_size_of_the_print() {
    for (bambu, wall) in [
        (false, WipeTowerWallType::Rectangle),
        (true, WipeTowerWallType::Rib),
        (true, WipeTowerWallType::Rectangle),
    ] {
        let mut config = config();
        config.tower.wipe_tower_wall_type = wall;
        config.flush.flush_volumes_matrix =
            List::from((0..16).map(|i| if i % 5 == 0 { 0.0 } else { 60.0 }).collect::<Vec<_>>());
        config.flush.flush_multiplier = List::from(vec![1.0]);
        config.sequence.filament_map_mode = FilamentMapMode::AutoForFlush;
        let layers: Vec<&[u16]> =
            (0..100).map(|i| if i % 2 == 0 { &[0u16, 1, 2][..] } else { &[2, 1, 0] }).collect();
        let tower = build(&config, &plan_of(&layers, [0; COUNT]), bambu).unwrap();
        let expected = Expected {
            filaments: [0, 1, 2].map(FilamentId).to_vec(),
            height: 20.0,
            layer_height: 0.2,
            maps_filaments: bambu,
        };
        let shape = estimate(&config, &expected).unwrap().unwrap();
        assert!((shape.depth - tower.shape.depth).abs() < 1e-6, "{} {}", shape.depth, tower.shape.depth);
        assert_eq!(shape.footprint, tower.shape.footprint);
    }
}

#[test]
fn depths_are_those_of_the_reference() {
    // Orca: test_wipe_tower_estimate.cpp, estimate_tower_blocks_depth
    let mut config = config();
    config.tower.prime_tower_width = 35.0;
    config.tower.wipe_tower_wall_type = WipeTowerWallType::Rectangle;
    config.tower.prime_tower_infill_gap = rslicer_config::Percent(150.0);
    config.filament_change.filament_prime_volume = List::from(vec![30.0, 45.0]);
    config.first_layer.initial_layer_print_height = 0.21;
    let expected = Expected {
        filaments: vec![FilamentId(0), FilamentId(1)],
        height: 5.0,
        layer_height: 0.21,
        maps_filaments: true,
    };
    config.filament.filament_adhesiveness_category = List::from(vec![100, 0]);
    let depth = |config: &PrintConfig| estimate(config, &expected).unwrap().unwrap().depth;
    assert!((depth(&config) - 18.5).abs() < 1e-6, "{}", depth(&config));
    config.filament.filament_adhesiveness_category = List::from(vec![0, 0]);
    assert!((depth(&config) - 11.0).abs() < 1e-6, "{}", depth(&config));
}

/// Drawing it would take all memory, so this only looks at the layout: it must not have lines without end.
#[test]
fn nothing_makes_a_tower_without_end() {
    let mut config = config();
    config.tower.wipe_tower_wall_type = WipeTowerWallType::Rectangle;
    let custom = CustomGcode::default();
    let result = |height: f64, volume: f32, bambu: bool| {
        let mut plan = plan_of(&[&[0, 1]], [0; COUNT]);
        let layer = &mut plan.passes[0].layers[0];
        (layer.z, layer.height) = (height, height);
        layer.tower = Some(TowerSpan { z: height, height, is_end: true });
        for change in layer.visits.iter_mut().filter_map(|v| v.change.as_mut()) {
            (change.volume, change.rest) = (volume, volume);
        }
        let request = Request { maps_filaments: bambu, ..Request::new(&config, &[], &custom) };
        let settings = settings_for(&request, &plan);
        let (needs, _) = needs(&settings, &plan);
        let layout = layout::Layout::new(&settings, &needs, height, |_, _| 0.0)?;
        Ok(layout.rows.iter().flat_map(|r| &r.changes).map(|c| c.wipe.rows).max().unwrap_or(0))
    };
    for bambu in [false, true] {
        assert!(matches!(result(0.2, 60.0, bambu), Ok(1..100)), "{:?}", result(0.2, 60.0, bambu));
        // Nothing else is printed low down, so one layer goes all the way up.
        for height in [1.5, 10.0] {
            let found = result(height, 60.0, bambu);
            assert!(matches!(found, Err(TowerError::LayerTooHigh { .. })), "{found:?}");
        }
    }
    for volume in [1e7, f32::INFINITY] {
        assert_eq!(result(0.2, volume, false), Err(TowerError::TooLarge));
    }
}

#[test]
fn a_tower_that_is_too_narrow_is_an_error() {
    let mut config = config();
    config.tower.prime_tower_width = 1.0;
    let custom = CustomGcode::default();
    let request = Request::new(&config, &[], &custom);
    let plan = plan_of(&[&[0, 1]], [0; COUNT]);
    assert!(matches!(Tower::new(&request, &plan, &[]), Err(TowerError::TooNarrow { .. })));
}

#[test]
fn lines_have_round_sides() {
    assert!((section(0.5, 0.2) / FILAMENT - 0.4941 / 13.0).abs() < 1e-5);
}

#[test]
fn a_low_tower_needs_room_beside_it() {
    let mut config = config();
    config.tower.wipe_tower_no_sparse_layers = true;
    config.skirt.skirt_loops = 0;
    let layers: Vec<&[u16]> = (0..100).map(|i| if i % 10 == 9 { &[0u16, 1][..] } else { &[0] }).collect();
    let plan = plan_of(&layers, [0; COUNT]);
    let custom = CustomGcode::default();
    let request = Request::new(&config, &[], &custom);
    let beside = |x: f64| {
        let corners = [[x, 120.0], [x + 20.0, 120.0], [x + 20.0, 140.0], [x, 140.0]];
        let hull = corners.into_iter().map(|c| Point::from_mm(c.into())).collect();
        Tower::new(&request, &plan, &[Obstacle { hull, top: 20.0 }]).unwrap().unwrap()
    };
    let top = |tower: &Tower| tower.layers.iter().flatten().last().unwrap().z;
    let (far, near) = (beside(220.0), beside(150.0));
    assert!(!far.kept_sparse && top(&far) < 5.0, "{}", top(&far));
    assert!(near.kept_sparse && (top(&near) - 20.0).abs() < 1e-9);
}

/// The tip of the filament gets thin only if a lot of plastic is pushed out quickly.
#[test]
fn rams_faster_than_it_prints() {
    let mut config = config();
    config.filament.filament_max_volumetric_speed = List::from(vec![2.0]);
    let ramming = "120 100 6.6 6.8 7.2| 0.05 6.6 0.45 6.8 0.95 7.2";
    config.filament_change.filament_ramming_parameters = List::from(vec![ramming.into(); COUNT]);
    let mut plan = plan_of(&[&[0, 1], &[1, 0], &[0]], [0; COUNT]);
    // The tower ends below the last layer, where there still is room for this.
    plan.passes[0].layers[2].tower = None;
    let tower = build(&config, &plan, false).unwrap();
    let unload = tower.unload.as_ref().unwrap();
    assert!((unload.z - 0.6).abs() < 1e-9);
    for script in [tower.stop(0, 1).unwrap().before.as_ref().unwrap(), &unload.script] {
        let (mut speed, mut flow) = (0.0, 0.0f64);
        let mut at = script.start;
        for op in &script.ops {
            match op.cmd() {
                Cmd::Feedrate(f) => speed = f64::from(f) / 60.0,
                Cmd::Move { kind, to, e, .. } => {
                    if kind == MoveKind::Extrude {
                        let length = units_to_mm(at.distance(to).round() as i32);
                        flow = flow.max(f64::from(e) * FILAMENT / length * speed);
                    }
                    at = to;
                }
                Cmd::Filament { .. } => break,
                _ => {}
            }
        }
        assert!((flow - 7.2).abs() < 0.1, "{flow}");
    }
}
