//! Reads finished G-code from either slicer into typed moves grouped by layer.

use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};

/// Chord error allowed when flattening G2/G3, in mm.
const ARC_TOLERANCE: f64 = 0.005;
/// Feature given to plastic pushed out without XY motion beyond what was retracted.
pub const PURGE: &str = "Purge";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn distance(self, other: Point) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

/// Machine state in force during a move.
#[derive(Clone, Copy, Debug, Default)]
pub struct State {
    /// mm/s
    pub speed: f64,
    pub accel: f64,
    pub jerk: f64,
    /// Part-cooling fan, 0..=255.
    pub fan: f64,
    pub nozzle_temp: f64,
    pub bed_temp: f64,
}

/// One straight extruding move (arcs are flattened).
#[derive(Clone, Copy, Debug)]
pub struct Extrusion {
    pub feature: u16,
    pub tool: u16,
    pub from: Point,
    pub to: Point,
    /// mm³
    pub volume: f64,
    /// Width of a flat line with this cross-section and height.
    pub width: f64,
    pub height: f64,
    /// True when the nozzle was not extruding just before.
    pub starts_path: bool,
    pub state: State,
}

impl Extrusion {
    pub fn length(&self) -> f64 {
        self.from.distance(self.to)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Travel {
    pub from: Point,
    pub to: Point,
    pub state: State,
}

#[derive(Clone, Debug, Default)]
pub struct Layer {
    pub z: f64,
    pub height: f64,
    /// Seconds that the moves take before the first line, at their full speed.
    pub lead_time: f64,
    /// Seconds from the first line on.
    pub time: f64,
    pub extrusions: Vec<Extrusion>,
    pub travels: Vec<Travel>,
    /// Total filament pulled back before each un-retract, in mm.
    pub retractions: Vec<f64>,
    /// Volume extruded without XY motion.
    pub purge_volume: f64,
    /// Commands that are not moves, progress, fan or acceleration changes.
    pub commands: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Print {
    pub features: Vec<String>,
    pub layers: Vec<Layer>,
    pub start_gcode: Vec<String>,
    pub end_gcode: Vec<String>,
    pub config: BTreeMap<String, String>,
    /// Seconds, as estimated by the slicer.
    pub time: Option<f64>,
    /// mm³
    pub volume: f64,
    pub lines: usize,
}

impl Print {
    pub fn feature(&self, id: u16) -> &str {
        &self.features[id as usize]
    }

    pub fn parse(text: &str) -> Print {
        Parser::new(text).run(text)
    }
}

/// A layer-change tag, a feature tag and so on: `;TYPE:x` in general, `; FEATURE: x` for Bambu printers.
fn tag<'a>(line: &'a str, names: [&str; 2]) -> Option<&'a str> {
    let body = line.strip_prefix(';')?.trim_start();
    names.iter().find_map(|name| body.strip_prefix(name)).map(str::trim)
}

struct Parser {
    print: Print,
    diameters: Vec<f64>,
    position: [f64; 3],
    e: f64,
    relative_xyz: bool,
    relative_e: bool,
    tool: usize,
    /// All filaments go through the same nozzle.
    one_nozzle: bool,
    temps: BTreeMap<usize, f64>,
    /// Those besides the part fan.
    fans: BTreeMap<usize, f64>,
    state: State,
    travel_accel: f64,
    feature: u16,
    height: f64,
    /// The height of the layer that just began is still to come.
    expects_height: bool,
    extruding: bool,
    retracted: f64,
    /// Filament pulled back since the last extrusion.
    retraction: f64,
}

impl Parser {
    fn new(text: &str) -> Self {
        let mut print = Print { features: vec!["Unlabelled".into()], ..Print::default() };
        read_trailer(text, &mut print);
        let diameters = print
            .config
            .get("filament_diameter")
            .map(|v| v.split([',', ';']).filter_map(|n| n.trim().parse().ok()).collect::<Vec<f64>>())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec![1.75]);
        let one_nozzle = print.config.get("nozzle_diameter").is_some_and(|v| !v.contains([',', ';']));
        Parser {
            print,
            one_nozzle,
            diameters,
            position: [0.0; 3],
            e: 0.0,
            relative_xyz: false,
            relative_e: false,
            tool: 0,
            temps: BTreeMap::new(),
            fans: BTreeMap::new(),
            state: State::default(),
            travel_accel: 0.0,
            feature: 0,
            height: 0.2,
            expects_height: false,
            extruding: false,
            retracted: 0.0,
            retraction: 0.0,
        }
    }

    fn run(mut self, text: &str) -> Print {
        let mut in_config = false;
        // Commands since the last extrusion or since the last custom block: at the end of the file, the end G-code.
        let mut tail: Vec<String> = Vec::new();
        for line in text.lines() {
            self.print.lines += 1;
            let line = line.trim();
            if line.starts_with(';') {
                match line {
                    "; CONFIG_BLOCK_START" => in_config = true,
                    "; CONFIG_BLOCK_END" => in_config = false,
                    _ if in_config => {}
                    _ => {
                        if self.comment(line) {
                            tail.clear();
                        }
                    }
                }
                continue;
            }
            let code = line.split(';').next().unwrap_or("").trim();
            if code.is_empty() {
                continue;
            }
            let before = self.extrusion_count();
            self.command(code);
            if self.extrusion_count() != before {
                tail.clear();
            } else if !["M73", "M204", "SET_VELOCITY_LIMIT"].iter().any(|name| code.starts_with(name)) {
                // Ours states the acceleration again after an object that may be left out.
                tail.push(code.to_owned());
            }
        }
        self.print.end_gcode = tail;
        self.print
    }

    fn extrusion_count(&self) -> usize {
        self.print.layers.last().map_or(0, |layer| layer.extrusions.len())
    }

    /// Returns true when a custom G-code block starts.
    fn comment(&mut self, line: &str) -> bool {
        if tag(line, ["LAYER_CHANGE", "CHANGE_LAYER"]) == Some("") {
            self.print.layers.push(Layer { height: self.height, ..Layer::default() });
            self.expects_height = true;
        } else if let Some(name) = tag(line, ["TYPE:", "FEATURE:"]) {
            self.feature = match self.print.features.iter().position(|f| f == name) {
                Some(index) => index as u16,
                None => {
                    self.print.features.push(name.to_owned());
                    (self.print.features.len() - 1) as u16
                }
            };
            return name == "Custom";
        } else if let Some(z) = tag(line, ["Z:", "Z_HEIGHT:"]).and_then(|v| v.parse().ok()) {
            if let Some(layer) = self.print.layers.last_mut().filter(|l| l.extrusions.is_empty()) {
                layer.z = z;
            }
        } else if let Some(height) = tag(line, ["HEIGHT:", "LAYER_HEIGHT:"]).and_then(|v| v.parse().ok()) {
            self.height = height;
            // Support on the same layer may be higher, so only the tag of the layer itself counts.
            if std::mem::take(&mut self.expects_height)
                && let Some(layer) = self.print.layers.last_mut()
            {
                layer.height = height;
            }
        }
        false
    }

    fn command(&mut self, code: &str) {
        let mut words = code.split_ascii_whitespace();
        let name = words.next().unwrap_or("");
        let arg = |letter: char| {
            code.split_ascii_whitespace().skip(1).find_map(|w| w.strip_prefix(letter)?.parse::<f64>().ok())
        };
        let named = |key: &str| {
            code.split_ascii_whitespace()
                .find_map(|w| w.strip_prefix(key)?.strip_prefix('=')?.parse::<f64>().ok())
        };
        let mut record = true;
        match name {
            "G0" | "G1" | "G2" | "G3" => {
                self.motion(name, arg);
                record = false;
            }
            "G10" if arg('P').is_none() && arg('L').is_none() => self.retraction += 1.0,
            "G11" => self.finish_retraction(),
            "G90" => self.relative_xyz = false,
            "G91" => self.relative_xyz = true,
            "M82" => self.relative_e = false,
            "M83" => self.relative_e = true,
            "G92" => {
                for (axis, letter) in ['X', 'Y', 'Z'].into_iter().enumerate() {
                    if let Some(v) = arg(letter) {
                        self.position[axis] = v;
                    }
                }
                if let Some(e) = arg('E') {
                    self.e = e;
                }
                record = false;
            }
            "M104" | "M109" => {
                let tool = arg('T').map_or(self.tool, |t| t as usize);
                let tool = if self.one_nozzle { 0 } else { tool };
                if let Some(temp) = arg('S').or_else(|| arg('R')) {
                    self.temps.insert(tool, temp);
                }
            }
            "M140" | "M190" => {
                if let Some(temp) = arg('S').or_else(|| arg('R')) {
                    self.state.bed_temp = temp;
                }
            }
            "M106" | "M107" => {
                let speed = if name == "M107" { 0.0 } else { arg('S').unwrap_or(255.0) };
                if let Some(fan) = arg('P').filter(|&p| p >= 2.0) {
                    // Saying it again changes nothing.
                    record = self.fans.insert(fan as usize, speed) != Some(speed);
                } else {
                    self.state.fan = speed;
                    record = false;
                }
            }
            "M204" => {
                if let Some(a) = arg('S') {
                    self.state.accel = a;
                    self.travel_accel = a;
                }
                if let Some(a) = arg('P') {
                    self.state.accel = a;
                }
                if let Some(a) = arg('T') {
                    self.travel_accel = a;
                }
                record = false;
            }
            "M205" | "M566" => {
                if let Some(j) = arg('X').or_else(|| arg('J')) {
                    self.state.jerk = j;
                }
                record = false;
            }
            "SET_VELOCITY_LIMIT" => {
                if let Some(a) = named("ACCEL") {
                    self.state.accel = a;
                    self.travel_accel = a;
                }
                if let Some(j) = named("SQUARE_CORNER_VELOCITY") {
                    self.state.jerk = j;
                }
                record = false;
            }
            "M73" => return,
            // Marks around what belongs to certain objects.
            "M624" | "M625" => record = false,
            // Arc plane selection, written with the first arc of a layer.
            "G17" => record = false,
            _ => {
                if let Some(tool) = name.strip_prefix('T').and_then(|t| t.parse::<usize>().ok()) {
                    // Bambu uses T255 and T1000 as service pseudo-tools.
                    if tool < 64 {
                        self.tool = tool;
                    }
                }
            }
        }
        if self.print.layers.is_empty() {
            self.print.start_gcode.push(code.to_owned());
        } else if record && let Some(layer) = self.print.layers.last_mut() {
            layer.commands.push(code.to_owned());
        }
    }

    fn finish_retraction(&mut self) {
        if self.retraction > 1e-6
            && let Some(layer) = self.print.layers.last_mut()
        {
            layer.retractions.push(self.retraction);
        }
        self.retraction = 0.0;
    }

    fn motion(&mut self, name: &str, arg: impl Fn(char) -> Option<f64>) {
        if let Some(f) = arg('F') {
            self.state.speed = f / 60.0;
        }
        let from = Point { x: self.position[0], y: self.position[1] };
        let from_z = self.position[2];
        for (axis, letter) in ['X', 'Y', 'Z'].into_iter().enumerate() {
            if let Some(v) = arg(letter) {
                self.position[axis] = if self.relative_xyz { self.position[axis] + v } else { v };
            }
        }
        let to = Point { x: self.position[0], y: self.position[1] };
        let mut de = 0.0;
        if let Some(e) = arg('E') {
            de = if self.relative_e { e } else { e - self.e };
            self.e = if self.relative_e { self.e + e } else { e };
        }
        self.state.nozzle_temp =
            self.temps.get(&if self.one_nozzle { 0 } else { self.tool }).copied().unwrap_or(0.0);

        let points = if name == "G2" || name == "G3" {
            flatten_arc(from, to, arg('I'), arg('J'), arg('R'), name == "G2")
        } else {
            vec![from, to]
        };
        let length: f64 = points.windows(2).map(|w| w[0].distance(w[1])).sum();

        if de < 0.0 {
            self.retracted -= de;
            self.retraction -= de;
        }
        let diameter = self.diameters.get(self.tool).or(self.diameters.last()).copied().unwrap_or(1.75);
        let area = PI * diameter * diameter / 4.0;
        if self.print.layers.is_empty() {
            self.extruding = false;
            return;
        }
        if de > 0.0 {
            self.finish_retraction();
        }
        let layer = self.print.layers.last_mut().expect("checked above");
        let feature = self.print.features[usize::from(self.feature)].as_str();
        let is_line = de > 0.0 && length > 1e-6 && !matches!(feature, "Custom" | "Prime tower");
        if self.state.speed > 0.0 {
            let way = length.hypot(self.position[2] - from_z);
            let time = if way > 0.0 { way } else { de.abs() } / self.state.speed;
            if is_line || layer.time > 0.0 {
                layer.time += time;
            } else {
                layer.lead_time += time;
            }
        }
        if de > 0.0 && length > 1e-6 {
            self.retracted = 0.0;
            let section = de * area / length;
            // Inverse of the flat line cross-section w*h - h²(1 - π/4), as in Flow::mm3_per_mm.
            let width = (section / self.height + self.height * (1.0 - PI / 4.0)).clamp(0.01, 5.0);
            for pair in points.windows(2) {
                layer.extrusions.push(Extrusion {
                    feature: self.feature,
                    tool: self.tool as u16,
                    from: pair[0],
                    to: pair[1],
                    volume: section * pair[0].distance(pair[1]),
                    width,
                    height: self.height,
                    starts_path: !self.extruding,
                    state: self.state,
                });
                self.extruding = true;
            }
            self.print.volume += de * area;
        } else {
            if de > 0.0 {
                let purge = (de - self.retracted).max(0.0) * area;
                self.retracted = (self.retracted - de).max(0.0);
                if purge > 1e-3 {
                    layer.purge_volume += purge;
                    self.print.volume += purge;
                }
            } else if length > 1e-6 && de == 0.0 {
                let state = State { accel: self.travel_accel, ..self.state };
                layer.travels.push(Travel { from, to, state });
            }
            if length > 1e-6 || de != 0.0 {
                self.extruding = false;
            }
        }
    }
}

fn flatten_arc(
    from: Point,
    to: Point,
    i: Option<f64>,
    j: Option<f64>,
    r: Option<f64>,
    clockwise: bool,
) -> Vec<Point> {
    let center = if let Some(r) = r {
        let half = from.distance(to) / 2.0;
        if half < 1e-9 {
            return vec![from, to];
        }
        let offset = (r * r - half * half).max(0.0).sqrt() * if clockwise == (r > 0.0) { -1.0 } else { 1.0 };
        let (dx, dy) = ((to.x - from.x) / (2.0 * half), (to.y - from.y) / (2.0 * half));
        Point { x: (from.x + to.x) / 2.0 - dy * offset, y: (from.y + to.y) / 2.0 + dx * offset }
    } else {
        Point { x: from.x + i.unwrap_or(0.0), y: from.y + j.unwrap_or(0.0) }
    };
    let radius = from.distance(center);
    if radius < 1e-6 {
        return vec![from, to];
    }
    let start = (from.y - center.y).atan2(from.x - center.x);
    let end = (to.y - center.y).atan2(to.x - center.x);
    let mut sweep = (end - start).rem_euclid(TAU);
    if clockwise {
        sweep -= TAU;
        if sweep <= -TAU + 1e-9 && from.distance(to) > 1e-6 {
            sweep = 0.0;
        }
    } else if sweep < 1e-9 && from.distance(to) <= 1e-6 {
        sweep = TAU;
    }
    let step = 2.0 * (1.0 - (ARC_TOLERANCE / radius).min(1.0)).acos();
    let count = (sweep.abs() / step.max(1e-3)).ceil().max(1.0) as usize;
    let mut points: Vec<Point> = (0..count)
        .map(|k| {
            let angle = start + sweep * k as f64 / count as f64;
            Point { x: center.x + radius * angle.cos(), y: center.y + radius * angle.sin() }
        })
        .collect();
    points[0] = from;
    points.push(to);
    points
}

/// Reads the config block and the time estimate, which both slicers write as comments.
fn read_trailer(text: &str, print: &mut Print) {
    let mut in_config = false;
    for line in text.lines().filter(|l| l.starts_with(';')) {
        match line.trim_end() {
            "; CONFIG_BLOCK_START" => in_config = true,
            "; CONFIG_BLOCK_END" => in_config = false,
            line if in_config => {
                if let Some((key, value)) = line[1..].split_once('=') {
                    print.config.insert(key.trim().to_owned(), value.trim().to_owned());
                }
            }
            line => {
                let value = line
                    .strip_prefix("; estimated printing time (normal mode) = ")
                    .or_else(|| line.split_once("total estimated time: ").map(|(_, v)| v));
                if let Some(value) = value {
                    print.time = parse_duration(value);
                }
            }
        }
    }
}

fn parse_duration(text: &str) -> Option<f64> {
    text.split_ascii_whitespace()
        .map(|part| {
            let (number, unit) = part.split_at(part.len() - 1);
            let scale = match unit {
                "d" => 86400.0,
                "h" => 3600.0,
                "m" => 60.0,
                "s" => 1.0,
                _ => return None,
            };
            Some(number.parse::<f64>().ok()? * scale)
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
M104 S210
M83
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
G1 X0 Y0 F6000
G1 E1 F1800
;TYPE:Support
;HEIGHT:0.3
;TYPE:Outer wall
;HEIGHT:0.2
M204 S500
G1 X10 Y0 E0.5 F1200
G1 X10 Y10 E0.5
G1 E-0.8
G1 X0 Y0 F6000
G1 E0.8
G3 X10 Y0 I5 J0 E0.5
T1
;TYPE:Custom
M104 S0
; estimated printing time (normal mode) = 1h 2m 3s
; CONFIG_BLOCK_START
; filament_diameter = 1.75
; CONFIG_BLOCK_END
";

    /// Support that prints first does not give the layer its height.
    #[test]
    fn reads_layers_features_and_state() {
        let print = Print::parse(SAMPLE);
        assert_eq!(print.start_gcode, ["M104 S210", "M83"]);
        assert_eq!(print.end_gcode, ["M104 S0"]);
        assert_eq!(print.time, Some(3723.0));
        let layer = &print.layers[0];
        assert_eq!((layer.z, layer.height), (0.2, 0.2));
        assert_eq!(layer.retractions, [0.8]);
        assert_eq!(layer.commands, ["T1", "M104 S0"]);
        let first = &layer.extrusions[0];
        assert_eq!(print.feature(first.feature), "Outer wall");
        assert!(first.starts_path && !layer.extrusions[1].starts_path && layer.extrusions[2].starts_path);
        assert_eq!((first.state.speed, first.state.accel, first.state.nozzle_temp), (20.0, 500.0, 210.0));
        assert!(layer.purge_volume > 0.0, "the first prime follows no retraction");
    }

    #[test]
    fn filaments_of_one_nozzle_share_its_temperature() {
        for (nozzles, expected) in [("0.4", 210.0), ("0.4,0.4", 0.0)] {
            let line = "G1 X20 E0.5\n; CONFIG_BLOCK_START";
            let text = SAMPLE.replace("; CONFIG_BLOCK_START", line);
            let text = text
                .replace("M104 S0\n", "")
                .replace("; filament", &format!("; nozzle_diameter = {nozzles}\n; filament"));
            let print = Print::parse(&text);
            assert_eq!(print.layers[0].extrusions.last().unwrap().state.nozzle_temp, expected);
        }
    }

    #[test]
    fn arcs_run_the_right_way_round() {
        let print = Print::parse(SAMPLE);
        let arc = &print.layers[0].extrusions[2..];
        let length: f64 = arc.iter().map(Extrusion::length).sum();
        assert!((length - 5.0 * PI).abs() < 0.02, "{length}");
        assert!(arc.iter().all(|e| e.to.y < 1e-9), "counter-clockwise from the left goes below");
    }
}
