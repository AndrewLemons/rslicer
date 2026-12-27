//! What is printed has to match what the user is told: geometry from the models, values from the finished G-code.

use rslicer_gcode::{Cmd, Feature, GcodeFile, Heater, MoveKind, State};
use rslicer_geometry::{AreaOps, MM_PER_UNIT, MultiPolygon, Point};
use rslicer_mesh::{Monitor, SliceParams, slice};
use rslicer_model::{Document, Instance};
use rslicer_presets::PrinterInUse;

use super::*;
use crate::engine::tests::job;
use crate::engine::{Engine, JobCtx, Scripting, Severity, about};
use crate::state::catalog::Scope;
use crate::state::models::with_nozzle;
use crate::state::project::tests::{key, libraries, resolved};

const P1S: (&str, f64) = ("bambu/p1s", 0.4);

/// Every kind of firmware, tube and direct drive, round and small beds, several tools, and all sizes of nozzles.
const PRINTERS: [(&str, f64); 10] = [
    P1S,
    ("bambu/p1s", 0.2),
    ("bambu/p1s", 0.8),
    ("bambu/a1-mini", 0.4),
    ("bambu/h2d", 0.4),
    ("creality/ender-3-v2", 0.4),
    ("prusa/xl-5t", 0.4),
    ("voron/2.4-300", 0.4),
    ("flsun/qq-s-pro", 0.4),
    ("vivedino/troodon-2.0-rrf", 0.4),
];

/// Settings for ordinary prints that a test must not follow.
const HOSTILE: [(&str, &str); 26] = [
    ("support.enabled", "1"),
    ("support.type", "tree_auto"),
    ("raft.layers", "2"),
    ("sequence.mode", "by_object"),
    ("layer.first_layer_height", "0.3"),
    ("spiral_vase.enabled", "1"),
    ("fuzzy_skin.walls", "all_walls"),
    ("ironing.type", "top"),
    ("seam.scarf.walls", "contour_and_hole"),
    ("wall.alternate_extra", "1"),
    ("layer.precise_z", "1"),
    ("skirt.draft_shield", "enabled"),
    ("prime_tower.enabled", "1"),
    ("slicing.mode", "even_odd"),
    ("timelapse.type", "smooth"),
    ("speed.slow_layers", "9"),
    ("overhang.reversal.enabled", "1"),
    ("overhang.make_printable.enabled", "1"),
    ("interlocking.enabled", "1"),
    ("extrusion_rate_smoothing.max_slope", "50"),
    ("flow_ratio.per_feature", "1"),
    ("flow_ratio.outer_wall", "0.8"),
    ("flow_ratio.top_surface", "0.9"),
    ("flow_ratio.overall", "0.97"),
    ("filament_for.outer_wall", "1"),
    ("filament_for.sparse_infill", "1"),
];

const HOSTILE_FILAMENT: [(&str, &str); 7] = [
    ("flow.ratio", "0.93"),
    ("pressure_advance.enabled", "1"),
    ("pressure_advance.value", "0.05"),
    ("pressure_advance.adaptive.enabled", "1"),
    ("flow.adaptive_volumetric_speed", "1"),
    ("cooling.min_layer_time", "30"),
    ("retraction.length", "1.5"),
];

fn project((printer, nozzle): (&str, f64)) -> Document {
    let printer = key(&format!("rslicer:{printer}"));
    let printer = PrinterInUse { installed: with_nozzle(nozzle), ..printer.into() };
    let mut project = Document::default();
    project.set_setup(libraries().start(printer).unwrap());
    // Corners of circles are easier to measure than arcs.
    change(&mut project, Scope::Print, 0, &[("output.arc_fitting", "disabled")]);
    project
}

fn change(project: &mut Document, scope: Scope, slot: usize, settings: &[(&str, &str)]) {
    let presets = resolved(project);
    let usual = &presets.part(scope, slot).unwrap().settings;
    let setup = project.setup.as_mut().unwrap().edit();
    let edits = match scope {
        Scope::Print => &mut setup.process.edits,
        Scope::Printer => &mut setup.printer.edits,
        Scope::Filament => &mut setup.filaments[slot].edits,
    };
    for (name, text) in settings {
        let id = OptionId::from_name_in(scope.kind(), name).unwrap_or_else(|| panic!("{name}"));
        let count = usual.value(id).and_then(|v| v.list_len()).unwrap_or(1).max(1);
        let text = if id.def().is_list { vec![*text; count].join(",") } else { (*text).to_owned() };
        edits.set_text(id, &text).unwrap_or_else(|_| panic!("{name}: {text}"));
    }
}

/// Ordinary settings, or those that would spoil a test, with the second of two filaments.
fn project_with(printer: (&str, f64), is_hostile: bool) -> Document {
    let mut project = project(printer);
    if is_hostile {
        change(&mut project, Scope::Print, 0, &HOSTILE);
        if project.filament_count() < 2 {
            let second = project.setup.as_ref().unwrap().filaments[0].clone();
            project.add_choice(second, rslicer_model::Color::rgb(9, 9, 9)).unwrap();
        }
        change(&mut project, Scope::Filament, 1, &HOSTILE_FILAMENT);
    }
    project
}

fn wish(project: &Document, filament: usize) -> Wish {
    Wish::new(&job(project.clone()), filament)
}

/// The cross-section of an object.
fn section(object: &Object, z: f64) -> MultiPolygon {
    let of_kind = |kind| {
        let mut area = MultiPolygon::new();
        for part in object.parts.iter().filter(|part| part.kind == kind) {
            let params = SliceParams { transform: part.transform, ..SliceParams::default() };
            let layers = slice(part.mesh.mesh(), &[z as f32], &params, Monitor::default()).unwrap();
            area = area.union(&layers[0]);
        }
        area
    };
    of_kind(PartKind::Solid).difference(&of_kind(PartKind::Negative))
}

fn mm(units: f64) -> f64 {
    units * MM_PER_UNIT
}

/// The plate as the application puts it into a project.
fn placed(mut project: Document, made: &Calibrated) -> SliceRequest {
    let plate = project.plates[0].id;
    let middle = job(project.clone()).volume.outline.bounds().center();
    project.objects = Default::default();
    for (object, place) in &made.objects {
        let mut object = object.clone();
        let at = middle + place.expect("a place");
        object.instances.push(Instance::new(plate, DAffine3::from_translation(at.extend(0.0))));
        project.insert(object);
    }
    let on = project.plates.get_mut(plate).unwrap();
    on.settings = made.settings.clone();
    on.custom_gcode.items = made.events.clone();
    on.trial = Some(made.trial.clone());
    job(project)
}

/// A move that prints, with everything that a calibration can be about.
struct Line {
    /// The middle of its layer.
    z: f64,
    layer: usize,
    feature: Feature,
    from: DVec2,
    to: DVec2,
    /// mm³
    volume: f64,
    /// mm/s
    speed: f64,
    celsius: f64,
    advance: f64,
}

impl Line {
    fn length(&self) -> f64 {
        self.from.distance(self.to)
    }
}

fn at(p: Point) -> DVec2 {
    DVec2::new(mm(p.x.into()), mm(p.y.into()))
}

/// Slices, writes the file and reads it as a printer would.
fn printed(job: &SliceRequest, name: &str) -> Vec<Line> {
    let engine = Engine::default();
    let problems = engine.check(job);
    let errors: Vec<_> = problems.iter().filter(|p| p.severity == Severity::Error).collect();
    assert!(errors.is_empty(), "{name}: {errors:?}");
    let sliced = engine.slice(job, &JobCtx::detached()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let folder = tempfile::tempdir().unwrap();
    // To look at them, and to run them through `cargo parity check`.
    let kept = std::env::var_os("RSLICER_CALIBRATIONS").map(std::path::PathBuf::from);
    let path = kept.as_deref().unwrap_or(folder.path()).join(format!("{name}.gcode"));
    let path = sliced.gcode.save("", &path, &Scripting::Skip, &JobCtx::detached()).unwrap();
    let file = GcodeFile::open(&path).unwrap();

    let radius = file.probe.print_config().material.diameter.at(0) / 2.0;
    let area = std::f64::consts::PI * radius * radius;
    let (mut celsius, mut advance) = (0.0, f64::NAN);
    let tool = job.document.plate(job.plate).unwrap().trial.as_ref().unwrap().filament;
    let mut lines = Vec::new();
    for (index, layer) in file.layers.iter().enumerate() {
        let mut state: State = layer.start.clone();
        for &op in &layer.ops {
            match op.cmd() {
                Cmd::Temperature { heater: Heater::Nozzle, celsius: to, .. } if to > 0.0 => {
                    celsius = to.into()
                }
                Cmd::PressureAdvance(value) => advance = value.into(),
                Cmd::Move { kind: MoveKind::Extrude, to, e, .. } if e > 0.0 => {
                    let is_known = state.line.feature != Feature::Custom;
                    assert!(!is_known || usize::from(state.tool) == tool, "{name}: with T{}", state.tool);
                    lines.push(Line {
                        z: layer.z - f64::from(layer.height) / 2.0,
                        layer: index,
                        feature: state.line.feature,
                        from: at(state.pos),
                        to: at(to),
                        volume: f64::from(e) * area,
                        speed: f64::from(state.feedrate) / 60.0,
                        celsius,
                        advance,
                    });
                }
                _ => {}
            }
            state.apply(op);
        }
    }
    lines.retain(|line| !matches!(line.feature, Feature::Custom | Feature::Unknown | Feature::Skirt));
    assert!(lines.len() > 100, "{name}");
    let supports = [Feature::Support, Feature::SupportInterface, Feature::PrimeTower, Feature::Ironing];
    assert!(lines.iter().all(|line| !supports.contains(&line.feature)), "{name}: only the test itself");
    lines
}

fn slug((printer, nozzle): (&str, f64), kind: Calibration, is_hostile: bool) -> String {
    let name = format!("{printer}-{nozzle}").replace(['/', '.'], "-");
    format!("{}-{name}{}", kind.key(), if is_hostile { "-hostile" } else { "" })
}

/// Runs a check for each printer, by turns with ordinary settings and with such that would spoil a test, and for the first
/// with both.
fn on_all(kind: Calibration, check: impl Fn(&Calibrated, &SliceRequest, &[Line], &str)) {
    for (i, printer) in PRINTERS.into_iter().enumerate() {
        for is_hostile in [false, true].into_iter().filter(|hostile| i == 0 || *hostile == (i % 2 == 1)) {
            let project = project_with(printer, is_hostile);
            let wish = wish(&project, usize::from(is_hostile));
            let made = plate(kind, wish, &job(project.clone()));
            let job = placed(project, &made);
            let name = slug(printer, kind, is_hostile);
            check(&made, &job, &printed(&job, &name), &name);
        }
    }
}

fn value_at(trial: &Trial, z: f64, name: &str) -> f64 {
    trial.values[trial.index_at(z).unwrap_or_else(|| panic!("{name}: nothing at {z}"))]
}

#[test]
fn the_temperature_is_the_one_on_the_pillar() {
    on_all(Calibration::Temperature, |made, _, lines, name| {
        // Printers may heat up in a macro, which the file does not show.
        for line in lines.iter().filter(|line| line.celsius > 0.0 || line.z > made.trial.step) {
            assert_eq!(line.celsius, value_at(&made.trial, line.z, name), "{name} at {}", line.z);
        }
        let bridges = lines.iter().filter(|line| line.feature == Feature::Bridge);
        let mut layers: Vec<_> = bridges.map(|line| line.layer).collect();
        layers.dedup();
        assert!(layers.len() >= made.trial.values.len(), "{name}: {} bridges", layers.len());
    });
}

#[test]
fn the_tower_is_two_pillars_joined_by_bridges() {
    for printer in PRINTERS {
        let project = project(printer);
        let made = plate(Calibration::Temperature, wish(&project, 0), &job(project));
        let (tower, trial) = (&made.objects[0].0, &made.trial);
        let bounds = tower.bounds(&DAffine3::IDENTITY);
        assert!((bounds.max.z - trial.height()).abs() < 1e-3, "{printer:?}");
        assert!((bounds.min + bounds.max).truncate().length() < 1e-3, "{printer:?}: centered");
        for i in 0..trial.values.len() {
            let z = trial.step * i as f64;
            let bridge = section(tower, z + trial.step - 0.1);
            assert_eq!(bridge.len(), 1, "{printer:?}: one body at the bridge above {z}");
            assert!((mm(bridge.bounds().size().x as f64) - bounds.size().x).abs() < 0.01);
            let (foot, number) = (section(tower, z + 0.1), section(tower, z + trial.step / 2.0));
            assert_eq!((foot.len(), number.len()), (2, 2), "{printer:?}: two pillars above {z}");
            let cut = (foot.area() - number.area()) * MM_PER_UNIT * MM_PER_UNIT;
            assert!(cut > 0.2, "{printer:?}: a number above {z}: {cut} mm²");
        }
    }
}

#[test]
fn pressure_advance_is_the_one_for_the_height() {
    on_all(Calibration::PressureAdvance, |made, _, lines, name| {
        let walls =
            lines.iter().filter(|line| matches!(line.feature, Feature::OuterWall | Feature::InnerWall));
        for line in walls {
            let value = value_at(&made.trial, line.z, name);
            assert!(
                (line.advance - value).abs() < 1e-6,
                "{name} at {}: {} for {value}",
                line.z,
                line.advance
            );
        }
        let last = made.trial.values.last().copied().unwrap();
        assert_eq!(last, if is_tube(name) { 1.0 } else { 0.1 }, "{name}");
        // Seams stay away from the corners in front.
        let mut layers = lines.chunk_by(|a, b| a.layer == b.layer);
        let layer = layers.nth(20).unwrap();
        let wall = layer.iter().find(|line| line.feature == Feature::OuterWall).unwrap();
        let ys = layer.iter().map(|line| line.to.y);
        assert!(wall.from.y > ys.fold(f64::MIN, f64::max) - 3.0, "{name}: {}", wall.from);
    });
}

fn is_tube(name: &str) -> bool {
    name.contains("ender") || name.contains("flsun")
}

#[test]
fn the_flow_is_the_one_for_the_height() {
    on_all(Calibration::MaxFlow, |made, job, lines, name| {
        let config = &job.config;
        let first = lines[0].layer;
        let mut tried = vec![false; made.trial.values.len()];
        for line in lines.iter().filter(|line| line.layer > first && line.length() > 5.0) {
            assert_eq!(line.feature, Feature::OuterWall, "{name}: one wall");
            let index = made.trial.index_at(line.z).unwrap();
            let (value, flow) = (made.trial.values[index], line.volume * line.speed / line.length());
            assert!((flow / value - 1.0).abs() < 0.03, "{name} at {}: {flow} for {value}", line.z);
            assert!(line.speed <= config.get_or_default(keys::LIMITS_MAX_SPEED_X).at(0) + 0.1, "{name}");
            tried[index] = true;
        }
        assert!(tried.iter().all(|tried| *tried), "{name}: {tried:?}");
        let usual = job.filament(made.trial.filament, keys::FLOW_MAX_VOLUMETRIC_SPEED.id);
        assert!(made.trial.values[0] < 0.6 * usual, "{name}: {:?} around {usual}", made.trial.values);
    });
}

#[test]
fn each_tile_gets_its_flow() {
    on_all(Calibration::FlowRate, |made, job, lines, name| {
        let middle = job.volume.outline.bounds().center();
        let filament = job.filament(made.trial.filament, keys::FLOW_RATIO.id);
        assert!((made.trial.values[4] - filament).abs() < 1e-4, "{name}");
        let of_tile = |place: Option<DVec2>| {
            let center = middle + place.unwrap();
            let own = lines.iter().filter(|line| line.feature == Feature::TopSurface && line.length() > 1.0);
            // The number and its step are in front.
            let own =
                own.filter(|line| (line.from - center).abs().max_element() < 14.0 && line.from.y > center.y);
            let top = own.clone().map(|line| line.layer).max().unwrap();
            let own: Vec<_> = own.filter(|line| line.layer == top).collect();
            let sum = |of: fn(&Line) -> f64| own.iter().map(|line| of(line)).sum::<f64>();
            (sum(|line| line.volume) / sum(Line::length), own[0].speed)
        };
        let tiles: Vec<_> = made.objects.iter().map(|(_, place)| of_tile(*place)).collect();
        for (tile, value) in tiles.iter().zip(&made.trial.values) {
            let (more, wanted) = (tile.0 / tiles[4].0, value / made.trial.values[4]);
            assert!((more / wanted - 1.0).abs() < 0.01, "{name}: {more} for {wanted}");
            assert!((tile.1 - tiles[4].1).abs() < 0.1, "{name}: all as fast");
        }
    });
}

#[test]
fn tiles_say_what_they_are() {
    for is_fine in [false, true] {
        let project = project(P1S);
        let made = plate(Calibration::FlowRate, Wish { is_fine, ..wish(&project, 0) }, &job(project));
        let names: Vec<_> = made.objects.iter().map(|(object, _)| object.name.as_str()).collect();
        let ends = if is_fine { ["Flow -4%", "Flow +4%"] } else { ["Flow -20%", "Flow +20%"] };
        assert_eq!([names[0], names[8]], ends);
        for (tile, _) in &made.objects {
            // The tile, its step, and the number on the step.
            assert_eq!(section(tile, 0.1).len(), 1);
            let number = tile.parts.iter().find(|part| part.name.parse::<f64>().is_ok()).unwrap();
            assert!(number.mesh.mesh().volume() > 1.0, "{}", tile.name);
        }
    }
}

#[test]
fn the_plate_has_six_round_holes() {
    on_all(Calibration::Tolerance, |made, _, lines, name| {
        let holes = &made.objects[0].0;
        let solid = section(holes, 4.0);
        assert_eq!(solid.len(), 1, "{name}");
        assert_eq!(solid.iter().map(|area| area.holes().count()).sum::<usize>(), 6, "{name}: closed holes");

        // Outer walls of a layer halfway up, as closed loops.
        let layer = lines.iter().find(|line| line.z > 4.0).unwrap().layer;
        let walls: Vec<_> =
            lines.iter().filter(|l| l.layer == layer && l.feature == Feature::OuterWall).collect();
        let loops = walls.chunk_by(|a, b| a.to.distance(b.from) < 0.01);
        let mut sizes = Vec::new();
        for lines in loops {
            let points = lines.iter().flat_map(|line| [line.from, line.to]);
            let (min, max) = points.fold((DVec2::MAX, DVec2::MIN), |(a, b), p| (a.min(p), b.max(p)));
            let gap = lines[0].from.distance(lines[lines.len() - 1].to);
            let size = max - min;
            if size.max_element() < 14.0 && size.min_element() > 8.0 {
                assert!(gap < 0.5, "{name}: open by {gap}");
                sizes.push(size.min_element());
            }
        }
        sizes.sort_by(f64::total_cmp);
        // The pin is the smallest: its wall is inside of its outline, those of holes are outside.
        assert_eq!(sizes.len(), 7, "{name}: {sizes:?}");
        for (size, gap) in sizes[1..].iter().zip(&made.trial.values) {
            let wider = (size - sizes[1]) / 2.0;
            assert!((wider - (gap - 0.05)).abs() < 0.03, "{name}: {wider} for {gap}");
        }
    });
}

#[test]
fn everything_is_told() {
    let project = project(P1S);
    for kind in Calibration::ALL {
        let made = plate(kind, wish(&project, 0), &job(project.clone()));
        let text = about(&made.trial);
        assert!(text.len() > 80, "{text}");
        if made.trial.step > 0.0 {
            let ends = [made.trial.values[0], made.trial.values[made.trial.values.len() - 1]];
            assert!(ends.iter().all(|value| text.contains(&value.to_string())), "{text}");
        }
    }
}

/// Files can only bring such settings of a plate that the list in the model allows.
#[test]
fn files_keep_every_setting() {
    for printer in PRINTERS {
        for is_hostile in [false, true] {
            let project = project_with(printer, is_hostile);
            for kind in Calibration::ALL {
                for (is_bowden, is_fine) in [(false, false), (true, true)] {
                    let wish = Wish { is_bowden, is_fine, ..wish(&project, 0) };
                    let made = plate(kind, wish, &job(project.clone()));
                    assert_eq!(Trial::from_text(&made.trial.to_text()).as_ref(), Some(&made.trial));
                    let mut ids = made.settings.ids();
                    if let Some(id) = ids.find(|id| !made.trial.allows(*id, &made.settings)) {
                        panic!("{printer:?}, {kind:?}: {} = {:?}", id.path(), made.settings.text(id));
                    }
                }
            }
        }
    }
}
