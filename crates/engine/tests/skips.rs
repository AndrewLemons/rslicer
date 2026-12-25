//! Prints with objects left out, as users can do during a print. A small model of the firmware reads the G-code once in full
//! and once without an object. Whatever is still printed has to be the same: lines, heights, speeds, accelerations, fans,
//! temperatures, and filament that is ready at the nozzle.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use rslicer_config::{DynamicConfig, OptionId, Step};
use rslicer_engine::{Keep, Object, Part, Print, Session, Snapshot};
use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::Mesh;
use rslicer_presets::{Catalog, Choice, Kind, Library};

type Setting = (&'static str, &'static str);

const BAMBU: &str = "Bambu Lab P1S 0.4 nozzle";
const KLIPPER: &str = "Voron 2.4 350 0.4 nozzle";
const MARLIN: &str = "Anker M5 0.4 nozzle";
/// It has an acceleration of its own for travels.
const MARLIN_2: &str = "Prusa MK4 0.4 nozzle";
const PRINTERS: [&str; 4] = [BAMBU, KLIPPER, MARLIN, MARLIN_2];

fn set(config: &mut DynamicConfig, settings: &[Setting]) {
    for (key, value) in settings {
        config.set_text(OptionId::from_key(key).unwrap(), value).unwrap();
    }
}

fn config(printer: &str, settings: &[Setting]) -> DynamicConfig {
    let catalog = Catalog::new(Library::embedded());
    let is_bambu = printer == BAMBU;
    let printer: Choice = catalog.find(Kind::Printer, printer).unwrap().preset().unwrap().into();
    let mut selection = catalog.start(printer).unwrap();
    selection.add_filament(selection.filaments[0].clone());
    let mut config = selection.full_config();
    set(&mut config, &[("exclude_object", "1"), ("skirt_loops", "1"), ("enable_support", "1")]);
    set(&mut config, &[("wipe_tower_x", "100"), ("wipe_tower_y", "150")]);
    if !is_bambu {
        // Some prime more than they were asked for, which then comes out wherever the print goes on.
        set(&mut config, &[("change_filament_gcode", "")]);
    }
    set(&mut config, settings);
    config
}

/// Boxes given by two corners.
fn boxes(corners: &[[[f32; 3]; 2]]) -> Arc<Mesh> {
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let one = |[low, high]: &[[f32; 3]; 2]| {
        let corner = |i: usize| Vec3::from([0, 1, 2].map(|axis| [low, high][i >> axis & 1][axis]));
        quads
            .map(|[a, b, c, d]| [[a, b, c], [a, c, d]].map(|t| t.map(corner)))
            .into_iter()
            .flatten()
            .collect()
    };
    let triangles: Vec<[Vec3; 3]> = corners.iter().flat_map(|c| -> Vec<_> { one(c) }).collect();
    Arc::new(Mesh::from_soup(&triangles).unwrap())
}

/// A block, a table with supports and a low block of the other filament, each with settings of its own.
fn slice(config: DynamicConfig) -> Arc<Print> {
    slice_with(config, 2.0, &[])
}

/// The same with a low block of another height, and more settings for the table.
fn slice_with(config: DynamicConfig, height: f32, of_table: &[Setting]) -> Arc<Print> {
    let meshes = [
        boxes(&[[[0.0; 3], [12.0, 12.0, 3.0]]]),
        boxes(&[[[4.0, 4.0, 0.0], [8.0, 8.0, 2.5]], [[0.0, 0.0, 2.0], [12.0, 12.0, 4.0]]]),
        boxes(&[[[0.0; 3], [12.0, 9.0, height]]]),
    ];
    let own: [&[Setting]; 3] = [
        &[("wall_loops", "3")],
        &[("outer_wall_speed", "33"), ("default_acceleration", "1500"), ("outer_wall_acceleration", "900")],
        &[("extruder", "2"), ("inner_wall_speed", "44"), ("top_surface_acceleration", "700")],
    ];
    let objects = meshes.into_iter().zip(own).zip([70.0, 110.0, 150.0]).map(|((mesh, own), x)| {
        let mut config = DynamicConfig::default();
        set(&mut config, own);
        if x == 110.0 {
            set(&mut config, of_table);
        }
        Object {
            name: format!("thing {x}").into(),
            parts: vec![Part::new(mesh)].into(),
            config: Arc::new(config),
            instances: vec![DAffine3::from_translation(DVec3::new(x, 100.0, 0.0))],
            ..Object::default()
        }
    });
    let snapshot = Snapshot { objects: objects.collect(), config: Arc::new(config), ..Snapshot::default() };
    let sliced = Session::new(Keep::Nothing).start(snapshot, Step::Gcode, Arc::new(())).wait().unwrap();
    sliced.print.clone().unwrap()
}

/// What firmware ignores of an object that is left out. It differs.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ignores {
    Everything,
    Moves,
}

/// A line that was printed, with all that matters for it.
#[derive(Clone, Debug, PartialEq)]
struct Printed {
    from: [f64; 3],
    to: [f64; 3],
    filament: f64,
    speed: f64,
    /// By command and parameter.
    settings: Rc<BTreeMap<String, f64>>,
    /// Filament that is missing at the nozzle, and that came out in place since the last line.
    pulled: f64,
    spilled: f64,
    /// The lowest point of the way from the last line.
    lowest: f64,
    /// The filament that it is made of.
    tool: u32,
}

struct Firmware<'a> {
    print: &'a Print,
    /// The object left out, from a layer on.
    skipped: Option<(usize, usize, Ignores)>,
    at: [f64; 3],
    e: f64,
    speed: f64,
    relative: bool,
    relative_e: bool,
    settings: Rc<BTreeMap<String, f64>>,
    pulled: f64,
    spilled: f64,
    lowest: f64,
    tool: u32,
    layer: usize,
    /// The current object, and the layer on which its mark is.
    object: Option<(usize, usize)>,
    lines: Vec<(Option<(usize, usize)>, Printed)>,
}

impl<'a> Firmware<'a> {
    fn run(print: &'a Print, text: &str, skipped: Option<(usize, usize, Ignores)>) -> Self {
        let mut it = Self {
            print,
            skipped,
            at: [0.0; 3],
            e: 0.0,
            speed: 0.0,
            relative: false,
            relative_e: false,
            settings: Rc::default(),
            pulled: 0.0,
            spilled: 0.0,
            lowest: f64::MAX,
            tool: 0,
            layer: 0,
            object: None,
            lines: Vec::new(),
        };
        text.lines().for_each(|line| it.line(line));
        it
    }

    /// The object that a mark begins, or `None` inside if it ends one.
    fn mark(&self, line: &str) -> Option<Option<usize>> {
        let of = |is: &dyn Fn(usize) -> bool| (0..self.print.labels.len()).find(|&i| is(i));
        if let Some(name) = line.strip_prefix("EXCLUDE_OBJECT_START NAME=") {
            return Some(Some(of(&|i| self.print.labels[i].name == name).unwrap()));
        }
        if let Some(set) = line.strip_prefix("M624 ") {
            // Those for several objects count as long as one of them is printed.
            return Some(of(&|i| set == rslicer_gcode::emit::object_set([i].into_iter())));
        }
        if let Some(number) = line.strip_prefix("M486 S") {
            return Some(of(&|i| self.print.labels[i].number.to_string() == number));
        }
        (line == "M625" || line.starts_with("EXCLUDE_OBJECT_END")).then_some(None)
    }

    fn line(&mut self, line: &str) {
        self.layer += usize::from(line.starts_with("; CHANGE_LAYER") || line.starts_with(";LAYER_CHANGE"));
        let line = line.split(';').next().unwrap_or_default().trim();
        if let Some(object) = self.mark(line) {
            // What came out before was for a change of filament.
            self.spilled = 0.0;
            self.object = object.map(|object| (object, self.layer));
            return;
        }
        let ignores = self
            .skipped
            .filter(|(object, from, _)| self.object.is_some_and(|(o, layer)| o == *object && layer >= *from))
            .map(|(.., ignores)| ignores);
        if ignores == Some(Ignores::Everything) {
            return;
        }
        let mut words = line.split_ascii_whitespace();
        let Some(command) = words.next() else { return };
        let number = |letter: char| -> Option<f64> {
            line.split_ascii_whitespace().skip(1).find_map(|w| w.strip_prefix(letter)?.parse().ok())
        };
        match command {
            "G0" | "G1" | "G2" | "G3" => {
                self.speed = number('F').unwrap_or(self.speed);
                let e = number('E');
                let along = e.map_or(0.0, |e| if self.relative_e { e } else { e - self.e });
                self.e = e.unwrap_or(self.e);
                if ignores.is_none() {
                    self.go([number('X'), number('Y'), number('Z')], along, command);
                }
            }
            "G90" => self.relative = false,
            "G91" => self.relative = true,
            "M82" => self.relative_e = false,
            "M83" => self.relative_e = true,
            "G92" => self.e = number('E').unwrap_or(self.e),
            // The firmware's own way of pulling filament back.
            "G10" => self.pulled += 1.0,
            "G11" => self.push(1.0),
            "M104"
            | "M109"
            | "M106"
            | "M107"
            | "M140"
            | "M190"
            | "M201"
            | "M204"
            | "M205"
            | "M221"
            | "M900"
            | "SET_VELOCITY_LIMIT"
            | "SET_PRESSURE_ADVANCE" => {
                let settings = Rc::make_mut(&mut self.settings);
                let name = match command {
                    "M109" => "M104",
                    "M190" => "M140",
                    "M107" => "M106",
                    _ => command,
                };
                let fan = number('P').filter(|_| name == "M106").map(|p| p.to_string()).unwrap_or_default();
                if command == "M107" {
                    settings.insert(format!("{name}{fan} S"), 0.0);
                }
                for word in words {
                    let (key, value) = word.split_once('=').unwrap_or_else(|| word.split_at(1));
                    settings.insert(format!("{name}{fan} {key}"), value.parse().unwrap_or_default());
                }
            }
            // Bambu has others for its own purposes.
            _ => {
                let tool = command.strip_prefix('T').and_then(|tool| tool.parse().ok());
                self.tool = tool.filter(|tool| *tool < 64).unwrap_or(self.tool);
            }
        }
    }

    fn push(&mut self, e: f64) {
        self.spilled += (e - self.pulled).max(0.0);
        self.pulled = (self.pulled - e).max(0.0);
    }

    fn go(&mut self, to: [Option<f64>; 3], e: f64, command: &str) {
        let from = self.at;
        for axis in 0..3 {
            if let Some(v) = to[axis] {
                self.at[axis] = if self.relative { self.at[axis] + v } else { v };
            }
        }
        let is_flat = from[..2] != self.at[..2] || command != "G1";
        if !is_flat || e <= 0.0 {
            if e > 0.0 {
                self.push(e);
            }
            self.pulled -= e.min(0.0);
            if is_flat {
                self.lowest = self.lowest.min(from[2]).min(self.at[2]);
            }
            return;
        }
        let printed = Printed {
            from,
            to: self.at,
            filament: e,
            speed: self.speed,
            settings: self.settings.clone(),
            pulled: self.pulled,
            spilled: std::mem::take(&mut self.spilled),
            lowest: std::mem::replace(&mut self.lowest, f64::MAX),
            tool: self.tool,
        };
        // Start G-code is not ours.
        if self.layer > 0 {
            self.lines.push((self.object, printed));
        }
    }
}

fn is_near(a: &[f64], b: &[f64]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-3)
}

/// Checks a print without each of its objects. With `flushes`, filament that comes out in place may differ, because changes
/// of filament are left out too.
fn check(name: &str, print: &Print, flushes: bool) {
    let mut text = Vec::new();
    print.write("", &mut text).unwrap();
    let text = String::from_utf8(text).unwrap();
    let full = Firmware::run(print, &text, None);
    let mut seen = [0; 3];
    full.lines.iter().filter_map(|(object, _)| *object).for_each(|(object, _)| seen[object] += 1);
    assert!(seen.iter().all(|n| *n > 100), "{name}: {seen:?}");
    for object in 0..3 {
        for (from, ignores) in
            [(0, Ignores::Everything), (4, Ignores::Everything), (0, Ignores::Moves), (4, Ignores::Moves)]
        {
            let case = format!("{name} without {object} from layer {from}, ignoring {ignores:?}");
            let rest = Firmware::run(print, &text, Some((object, from, ignores)));
            let is_left =
                |of: &Option<(usize, usize)>| of.is_none_or(|(o, layer)| o != object || layer < from);
            let expected: Vec<_> = full.lines.iter().filter(|(of, _)| is_left(of)).collect();
            assert_eq!(rest.lines.len(), expected.len(), "{case}");
            let mut last = 0.0;
            for (i, ((of, now), (_, wanted))) in rest.lines.iter().zip(expected).enumerate() {
                let at = || format!("{case}, line {i}:\n{now:?}\ninstead of\n{wanted:?}");
                assert!(is_near(&now.from, &wanted.from) && is_near(&now.to, &wanted.to), "{}", at());
                assert!(is_near(&[now.filament, now.speed], &[wanted.filament, wanted.speed]), "{}", at());
                assert!(is_near(&[now.pulled], &[wanted.pulled]), "{}", at());
                assert!(flushes || is_near(&[now.spilled], &[wanted.spilled]), "{}", at());
                assert!(now.tool == wanted.tool || flushes && of.is_none(), "{}", at());
                assert_eq!(now.settings, wanted.settings, "{}", at());
                assert!(
                    now.lowest > wanted.lowest.min(last).min(now.from[2]) - 1e-3,
                    "too low before {}",
                    at()
                );
                last = now.to[2];
            }
        }
    }
}

fn check_all(name: &str, settings: &[Setting]) {
    for printer in PRINTERS {
        check(&format!("{printer}, {name}"), &slice(config(printer, settings)), false);
    }
}

#[test]
fn the_rest_is_the_same_with_two_filaments() {
    check_all("tower", &[("enable_prime_tower", "1")]);
    check_all("no tower", &[("enable_prime_tower", "0")]);
}

#[test]
fn the_rest_is_the_same_in_other_modes() {
    check_all(
        "one by one",
        &[("print_sequence", "by object"), ("extruder_clearance_radius", "12"), ("enable_prime_tower", "0")],
    );
    check_all("absolute", &[("use_relative_e_distances", "0"), ("enable_prime_tower", "0")]);
    check_all("firmware", &[("use_firmware_retraction", "1"), ("enable_prime_tower", "0")]);
}

#[test]
fn the_rest_is_the_same_with_few_retractions() {
    let rare = [
        ("retract_when_changing_layer", "0"),
        ("retraction_minimum_travel", "60"),
        ("z_hop", "0"),
        ("enable_prime_tower", "0"),
    ];
    check_all("rare retractions", &rare);
}

/// Newer printers of Bambu Lab also leave out changes of filament for objects that are left out.
#[test]
fn the_rest_is_the_same_without_flushes() {
    for tower in ["0", "1"] {
        let settings = [("support_object_skip_flush", "1"), ("enable_prime_tower", tower)];
        check(&format!("flushes, tower {tower}"), &slice(config(BAMBU, &settings)), true);
    }
}

/// A change can also be for objects of the next layers, where the filament still is in use.
#[test]
fn changes_serve_later_layers() {
    let settings = [("support_object_skip_flush", "1"), ("enable_prime_tower", "0")];
    // The leg of the table has no infill, so the other filament comes to it where the plate begins.
    let table = [("wall_loops", "4"), ("sparse_infill_filament_id", "2"), ("bottom_shell_layers", "1")];
    for layers in 9..15_u8 {
        let height = f32::from(layers) * 0.2;
        let print = slice_with(config(BAMBU, &settings), height, &table);
        check(&format!("block of {layers} layers"), &print, true);
    }
}

/// Nothing is repeated where the user cannot leave out anything.
#[test]
fn other_prints_stay_as_they_are() {
    use rslicer_gcode::{Cmd, Mark};
    let print = slice(config(MARLIN, &[("exclude_object", "0")]));
    let marks = [Mark::RestateSpeed, Mark::RestateHeight, Mark::RestatePlace];
    let mut ops = print.layers.iter().flat_map(|layer| &layer.ops);
    assert!(ops.all(|op| !matches!(op.cmd(), Cmd::Mark(mark) if marks.contains(&mark))));
}

#[test]
fn an_object_that_goes_on_needs_no_repeats() {
    use rslicer_gcode::Cmd;
    let one_by_one =
        [("print_sequence", "by object"), ("extruder_clearance_radius", "12"), ("enable_prime_tower", "0")];
    let commands = |labels| {
        let print = slice(config(MARLIN, &[&one_by_one[..], &[("exclude_object", labels)]].concat()));
        let is_setting =
            |cmd| matches!(cmd, Cmd::Fan(..) | Cmd::Acceleration { .. } | Cmd::Temperature { .. });
        let count = print.layers.iter().flat_map(|l| &l.ops).filter(|op| is_setting(op.cmd())).count();
        (count, print.layers.len())
    };
    let ((with, layers), (without, _)) = (commands("1"), commands("0"));
    // A few where the object changes, not some on each layer.
    assert!(with < without + layers / 4, "{with} instead of {without} on {layers} layers");
}
