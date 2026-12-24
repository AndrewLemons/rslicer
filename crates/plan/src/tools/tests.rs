use std::sync::Arc;

use rslicer_config::enums::{PrintSequence, ToolChangeOrder};
use rslicer_config::{CustomGcode, CustomGcodeItem, CustomGcodeKind, List, ToolMode};
use rslicer_config::{ObjectConfig, PrintConfig, RegionConfig};
use rslicer_geometry::{Point, Rect, mm_to_units};
use rslicer_print::{
    Flow, GroupInfo, HeightProfile, IslandId, LayerPlan, ObjectContext, ObjectId, ObjectLayers, Order,
    PathStyle, PlanOptions, RegionContext, Role, SlicingParams, SupportLayer, Tools,
};

use super::*;

const LAYERS: usize = 10;

struct Settings {
    print: PrintConfig,
    object: ObjectConfig,
    region: RegionConfig,
}

/// Four filaments in one nozzle, where changes between neighbours are the cheapest. Layers of 0.2 mm.
fn settings() -> Settings {
    let mut print = PrintConfig::default();
    print.extruders.nozzle_diameter = List::from(vec![0.4]);
    print.filament.filament_diameter = List::from(vec![1.75; 4]);
    print.filament.filament_soluble = List::from(vec![false; 4]);
    print.filament.filament_is_support = List::from(vec![false; 4]);
    print.filament_change.single_extruder_multi_material = true;
    print.first_layer.initial_layer_print_height = 0.2;
    print.tower.enable_prime_tower = true;
    let volume = |i: i32| 100.0 * f64::from((i / 4 - i % 4).abs());
    print.flush.flush_volumes_matrix = List::from((0..16).map(volume).collect::<Vec<_>>());
    print.flush.flush_multiplier = List::from(vec![1.0]);
    let mut object = ObjectConfig::default();
    object.slicing.layer_height = 0.2;
    let mut region = RegionConfig::default();
    region.walls.outer_wall_filament_id = 1;
    region.walls.inner_wall_filament_id = 1;
    region.infill.sparse_infill_filament_id = 1;
    region.shells.internal_solid_filament_id = 1;
    region.shells.top_surface_filament_id = 1;
    region.shells.bottom_surface_filament_id = 1;
    Settings { print, object, region }
}

fn lines(roles: &[(Role, f64)]) -> Toolpaths {
    let mut out = Toolpaths::new();
    for (i, (role, length)) in roles.iter().enumerate() {
        let y = mm_to_units(i as f64);
        let style = PathStyle::new(*role, &Flow::new(0.45, 0.2, 0.4).unwrap());
        out.group(GroupInfo::new(RegionId(0), IslandId(0), Order::Any))
            .line(&style, &[Point::new(0, y), Point::new(mm_to_units(*length), y)]);
    }
    out
}

struct Model {
    context: ObjectContext,
    layers: ObjectLayers,
    copies: usize,
}

impl Model {
    /// A wall and 20 mm of infill (about 1.7 mm³) on every layer.
    fn new(settings: &Settings) -> Self {
        let print = Arc::new(settings.print.clone());
        let object = Arc::new(settings.object.clone());
        let tools = Tools::new(&print, false);
        let height = 0.2 * LAYERS as f64;
        let slicing = SlicingParams::new(&print, &object, &tools, &[], height, 1.0).unwrap();
        let profile = HeightProfile::from_ranges(&slicing, &[]);
        let plan = LayerPlan::new(&slicing, &profile, PlanOptions::default()).unwrap();
        let count = plan.iter().count();
        let context = ObjectContext {
            id: ObjectId(0),
            print,
            config: object,
            regions: vec![RegionContext { config: Arc::new(settings.region.clone()) }],
            tools: Arc::new(tools),
            slicing,
            plan: Arc::new(plan),
            bounds: Rect::EMPTY,
        };
        let repeat = |roles: &[(Role, f64)]| Some(Arc::new((0..count).map(|_| lines(roles)).collect()));
        let layers = ObjectLayers {
            walls: repeat(&[(Role::OuterWall, 40.0)]),
            fills: repeat(&[(Role::SparseInfill, 20.0)]),
            ..ObjectLayers::default()
        };
        Self { context, layers, copies: 1 }
    }

    fn with_support(mut self, layers: &[(f64, Role)]) -> Self {
        let layers = layers.iter().map(|&(print_z, role)| SupportLayer {
            print_z,
            height: 0.2,
            raft: false,
            toolpaths: lines(&[(role, 20.0)]),
            islands: rslicer_geometry::MultiPolygon::new(),
        });
        self.layers.support = Some(Arc::new(layers.collect()));
        self
    }

    fn copies(self, copies: usize) -> Self {
        Self { copies, ..self }
    }
}

fn plan_with(
    settings: &Settings,
    models: &[Model],
    custom: &CustomGcode,
    edit: impl FnOnce(&mut Request),
) -> ToolPlan {
    let objects: Vec<Object> =
        models.iter().map(|m| Object { context: &m.context, layers: &m.layers, copies: m.copies }).collect();
    let mut request = Request::new(&settings.print, &objects, custom);
    edit(&mut request);
    plan(&request).unwrap()
}

fn plan_of(settings: &Settings, models: &[Model]) -> ToolPlan {
    plan_with(settings, models, &CustomGcode::default(), |_| ())
}

/// The filaments of each layer.
fn sequences(pass: &Pass) -> Vec<Vec<u16>> {
    pass.layers.iter().map(|l| l.filaments().map(|f| f.0).collect()).collect()
}

fn assigned(plan: &ToolPlan, model: &Model, layer: usize, copy: usize, source: Source) -> FilamentId {
    let layer = &plan.passes[0].layers[layer];
    let object = Object { context: &model.context, layers: &model.layers, copies: model.copies };
    let toolpaths = object.toolpaths(&layer.parts[0], source).unwrap();
    let unit = toolpaths.units().next().unwrap();
    match layer.assigned(&model.context, (0, copy), source, toolpaths, unit) {
        Assigned::One(filament) => filament,
        Assigned::Sublayers(parts) => panic!("{parts:?}"),
    }
}

#[test]
fn one_filament_needs_no_changes() {
    let settings = settings();
    let plan = plan_of(&settings, &[Model::new(&settings)]);
    assert_eq!(sequences(&plan.passes[0]), vec![vec![0]; LAYERS]);
    assert_eq!(plan.stats.changes, 0);
    assert!(plan.passes[0].layers.iter().all(|l| l.tower.is_none() && l.skirt));
}

#[test]
fn layers_start_with_the_loaded_filament() {
    let mut settings = settings();
    settings.region.infill.sparse_infill_filament_id = 2;
    let plan = plan_of(&settings, &[Model::new(&settings)]);
    let sequences = sequences(&plan.passes[0]);
    assert_eq!(sequences.len(), LAYERS);
    assert!(sequences.windows(2).all(|w| w[0].last() == w[1].first()), "{sequences:?}");
    assert_eq!((plan.stats.changes, plan.stats.flushes), (LAYERS as u32, LAYERS as u32));
    assert_eq!(plan.stats.volume(), 100.0 * LAYERS as f64);
}

#[test]
fn towers_end_at_the_last_change() {
    let mut settings = settings();
    settings.region.infill.sparse_infill_filament_id = 2;
    let mut model = Model::new(&settings);
    // Infill on the lower half only.
    let fills = |i| if i < 5 { lines(&[(Role::SparseInfill, 20.0)]) } else { Toolpaths::new() };
    model.layers.fills = Some(Arc::new((0..LAYERS).map(fills).collect()));
    let plan = plan_of(&settings, &[model]);
    let layers = &plan.passes[0].layers;
    let top = layers.iter().rposition(|l| l.tower.is_some()).unwrap();
    let last_change = layers.iter().rposition(|l| l.visits.iter().any(|v| v.change.is_some())).unwrap();
    assert_eq!(top, last_change);
    let mut bottom = 0.0;
    for span in layers.iter().filter_map(|l| l.tower) {
        assert!((span.z - span.height - bottom).abs() < 1e-9 && span.is_end);
        bottom = span.z;
    }
}

#[test]
fn users_and_cycles_set_the_order() {
    let mut settings = settings();
    settings.region.infill.sparse_infill_filament_id = 2;
    settings.print.sequence.first_layer_print_sequence = List::from(vec![2, 1, 3, 4]);
    settings.print.sequence.toolchange_ordering = ToolChangeOrder::Cyclic;
    let plan = plan_of(&settings, &[Model::new(&settings)]);
    let first = sequences(&plan.passes[0]);
    assert_eq!(first[0], [1, 0]);
    assert_eq!(first[1..], vec![vec![0, 1]; LAYERS - 1]);

    settings.print.sequence.toolchange_cyclic_order = "2, x, 9,1,2".into();
    let plan = plan_of(&settings, &[Model::new(&settings)]);
    assert_eq!(sequences(&plan.passes[0]), vec![vec![1, 0]; LAYERS]);
}

// Orca: test_toolordering_nozzle_group.cpp "parse_cyclic_order"
#[test]
fn cyclic_orders_are_read_leniently() {
    assert_eq!(cyclic("3,1,2", 3), [2, 0, 1]);
    assert_eq!(cyclic(" 2 , 2,abc,,0,-1,7,1", 4), [1, 0]);
    assert_eq!(cyclic("", 4), [0u16; 0]);
    fn cyclic(text: &str, count: usize) -> Vec<u16> {
        layers::cyclic_order(text, count)
    }
}

#[test]
fn support_takes_what_is_loaded() {
    let mut settings = settings();
    settings.object.support.support_filament = 0;
    settings.object.support.support_interface_filament = 2;
    settings.region.walls.outer_wall_filament_id = 3;
    settings.region.infill.sparse_infill_filament_id = 3;
    let support = [(0.2, Role::Support), (0.4, Role::SupportInterface), (0.6, Role::SupportInterface)];
    let model = Model::new(&settings).with_support(&support);
    let plan = plan_of(&settings, std::slice::from_ref(&model));
    let sequences = sequences(&plan.passes[0]);
    assert_eq!(sequences[0], [2]);
    assert_eq!(sequences[1..3], [vec![2, 1], vec![1, 2]]);
    // The interface starts higher up, so the bed is not heated for it.
    assert_eq!(plan.on_bed().collect::<Vec<_>>(), [FilamentId(2)]);
    assert_eq!(assigned(&plan, &model, 0, 0, Source::Support), FilamentId(2));
    assert_eq!(assigned(&plan, &model, 1, 0, Source::Support), FilamentId(1));
}

#[test]
fn infill_takes_up_purges() {
    let mut settings = settings();
    settings.region.infill.sparse_infill_filament_id = 2;
    settings.region.shells.internal_solid_filament_id = 2;
    settings.object.purge.flush_into_infill = true;
    let mut model = Model::new(&settings).copies(2);
    // Solid infill keeps the second filament on each layer.
    let fills = || lines(&[(Role::SparseInfill, 20.0), (Role::SolidInfill, 20.0)]);
    model.layers.fills = Some(Arc::new((0..LAYERS).map(|_| fills()).collect()));
    let plan = plan_of(&settings, std::slice::from_ref(&model));
    let flushed = plan.stats.volume();
    assert!(flushed < 100.0 * f64::from(plan.stats.flushes), "{flushed}");
    for layer in &plan.passes[0].layers {
        for change in layer.visits.iter().filter_map(|v| v.change) {
            assert!(change.rest <= change.volume);
        }
    }
    // Nothing is given to a filament that does not print on the layer.
    for (i, layer) in plan.passes[0].layers.iter().enumerate() {
        for copy in 0..2 {
            let filament = assigned(&plan, &model, i, copy, Source::Fills);
            assert!(layer.filaments().any(|f| f == filament));
        }
    }
}

#[test]
fn soluble_filaments_take_no_purge() {
    let mut settings = settings();
    settings.region.infill.sparse_infill_filament_id = 2;
    settings.object.purge.flush_into_infill = true;
    settings.object.purge.flush_into_objects = true;
    settings.print.filament.filament_soluble = List::from(vec![true, true, false, false]);
    let plan = plan_of(&settings, &[Model::new(&settings)]);
    assert!(plan.passes[0].layers.iter().all(|l| !l.has_takers()));
    assert_eq!(plan.stats.volume(), 100.0 * LAYERS as f64);
}

#[test]
fn objects_are_printed_one_by_one() {
    let mut settings = settings();
    settings.print.sequence.print_sequence = PrintSequence::ByObject;
    let mut other = self::settings();
    other.region.walls.outer_wall_filament_id = 2;
    other.region.infill.sparse_infill_filament_id = 2;
    other.print = settings.print.clone();
    let plan = plan_of(&settings, &[Model::new(&settings).copies(2), Model::new(&other)]);
    let passes: Vec<_> = plan.passes.iter().map(|p| p.object).collect();
    assert_eq!(passes, [Some((0, 0)), Some((0, 1)), Some((1, 0))]);
    assert_eq!(plan.stats.changes, 1);
    assert_eq!(sequences(&plan.passes[2]), vec![vec![1]; LAYERS]);
    assert!(plan.passes.iter().flat_map(|p| &p.layers).all(|l| l.tower.is_none()));
}

#[test]
fn the_slider_changes_filaments_of_a_single_coloured_print() {
    let settings = settings();
    let custom = CustomGcode {
        mode: Some(ToolMode::MultiAsSingle),
        items: vec![
            CustomGcodeItem {
                print_z: 1.0,
                kind: CustomGcodeKind::ToolChange,
                extruder: 3,
                ..CustomGcodeItem::default()
            },
            CustomGcodeItem { print_z: 1.6, kind: CustomGcodeKind::Pause, ..CustomGcodeItem::default() },
        ],
    };
    let plan = plan_with(&settings, &[Model::new(&settings)], &custom, |_| ());
    let sequences = sequences(&plan.passes[0]);
    assert_eq!(sequences[..4], vec![vec![0]; 4]);
    assert_eq!(sequences[4..], vec![vec![2]; LAYERS - 4]);
    assert_eq!(plan.stats.volume(), 200.0);
    let pause: Vec<_> =
        plan.passes[0].layers.iter().filter(|l| l.custom.is_some()).map(|l| (l.z * 10.0).round()).collect();
    assert_eq!(pause, [16.0]);
}

#[test]
fn printers_with_a_nozzle_for_each_filament_do_not_flush() {
    let mut settings = settings();
    settings.print.extruders.nozzle_diameter = List::from(vec![0.4; 4]);
    settings.print.filament_change.single_extruder_multi_material = false;
    settings.region.infill.sparse_infill_filament_id = 2;
    let plan = plan_of(&settings, &[Model::new(&settings)]);
    assert_eq!((plan.stats.changes, plan.stats.flushes), (LAYERS as u32, 0));
    assert_eq!(plan.nozzle_of[..2], [0, 1]);
}

#[test]
fn two_nozzles_share_the_filaments() {
    let mut settings = settings();
    settings.print.extruders.nozzle_diameter = List::from(vec![0.4; 2]);
    let one = settings.print.flush.flush_volumes_matrix.to_vec();
    settings.print.flush.flush_volumes_matrix = List::from([one.clone(), one].concat());
    settings.print.flush.flush_multiplier = List::from(vec![1.0; 2]);
    settings.region.infill.sparse_infill_filament_id = 2;
    let plan =
        plan_with(&settings, &[Model::new(&settings)], &CustomGcode::default(), |r| r.maps_filaments = true);
    assert_ne!(plan.nozzle_of[0], plan.nozzle_of[1]);
    assert_eq!(plan.stats.volume(), 0.0);
    let alternatives = plan.alternatives.unwrap();
    assert_eq!(alternatives.one_nozzle.volume(), 100.0 * LAYERS as f64);
    assert_eq!(alternatives.best.volume(), 0.0);
}

#[test]
fn filaments_have_to_exist() {
    let mut settings = settings();
    settings.object.support.support_interface_filament = 7;
    let model = Model::new(&settings).with_support(&[(0.4, Role::SupportInterface)]);
    let object = Object { context: &model.context, layers: &model.layers, copies: 1 };
    let custom = CustomGcode::default();
    let error = plan(&Request::new(&settings.print, &[object], &custom)).unwrap_err();
    assert_eq!(error.to_string(), "there is no filament 7");
}
