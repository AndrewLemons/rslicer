//! Runs finished G-code on a pretend printer and reports what would damage a real one.
//!
//! This is a second opinion, so it shares no code with the slicer or with the comparison: it reads nothing but the text
//! and the settings written at its end. What the file says about itself (layers, their heights) is only used to tell the
//! layer that is being printed from what is finished.

use std::collections::{BTreeMap, HashSet};
use std::f64::consts::{PI, TAU};

use crate::score::{Row, Status};

/// Width of the squares that remember how high the print is, in mm.
const CELL: f64 = 0.2;
/// Width of the squares for the clearance of the toolhead, in mm.
const COARSE: f64 = 1.0;
/// Distance between the points of a move that are looked at, in mm.
const STEP: f64 = 0.1;
/// Height that rounding may take away, in mm.
const TOLERANCE: f64 = 0.021;
/// Firmware refuses to extrude below this, in °C.
const COLD: f64 = 170.0;
/// How far below its target a nozzle may be when it prints, in °C. The rates of the profile are rough.
const LAG: f64 = 10.0;
/// Rate of nozzles whose profile gives none, in °C/s.
const USUAL_RATE: f64 = 2.0;
/// Filament that is pulled out this far, in mm, has left the nozzle.
const UNLOADED: f64 = 10.0;
/// Lines that follow the surface of the model differ by this much in height within a square, in mm.
const CONTOUR: f64 = 0.1;
/// Room that a nozzle has to leave above finished objects, in mm. Their tops may have blobs or have warped.
const ABOVE_FINISHED: f64 = 0.4;
/// How many places the row lists for each kind of violation.
const LISTED: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// The nozzle goes through something that is already printed.
    Collision,
    /// The toolhead runs into a finished object.
    Clearance,
    /// The nozzle slides over the top of a finished object.
    Grazing,
    /// The nozzle comes down from above the usual lift while it crosses the plate.
    Dive,
    Outside,
    ColdExtrusion,
    /// The nozzle prints before it is hot enough, or while it already cools down.
    TooCool,
    Flow,
    HeaterLeftOn,
    /// Placeholders, or numbers that are none.
    Malformed,
    /// There is nothing to check, or no settings to check it by.
    Unreadable,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Collision => "through the print",
            Kind::Clearance => "toolhead into an object",
            Kind::Grazing => "no room above an object",
            Kind::Dive => "sinks on the way",
            Kind::Outside => "outside the machine",
            Kind::ColdExtrusion => "cold extrusion",
            Kind::TooCool => "nozzle not hot enough",
            Kind::Flow => "too much flow",
            Kind::HeaterLeftOn => "heater left on",
            Kind::Malformed => "malformed",
            Kind::Unreadable => "unreadable",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Violation {
    pub kind: Kind,
    /// From 1.
    pub line: usize,
    pub text: String,
}

/// The row of the report. Any violation fails, also one that the reference has too.
pub fn row(candidate: &str, reference: Option<&str>) -> Row {
    let found = check(candidate);
    let mut value = summary(&found);
    if let Some(reference) = reference {
        value += &format!("; reference: {}", summary(&check(reference)));
    }
    let mut worst = Vec::new();
    for (kind, _) in count(&found) {
        let of_kind = found.iter().filter(|v| v.kind == kind).take(LISTED);
        worst.extend(of_kind.map(|v| format!("{}, line {}: {}", kind.name(), v.line, v.text)));
    }
    let status = if found.is_empty() { Status::Pass } else { Status::Fail };
    Row { name: "Safety".into(), value, target: "no violation".into(), status, worst }
}

fn count(found: &[Violation]) -> BTreeMap<Kind, usize> {
    let mut counts = BTreeMap::new();
    found.iter().for_each(|v| *counts.entry(v.kind).or_default() += 1);
    counts
}

fn summary(found: &[Violation]) -> String {
    if found.is_empty() {
        return "no violation".into();
    }
    let parts: Vec<String> = count(found).iter().map(|(kind, n)| format!("{n}× {}", kind.name())).collect();
    parts.join(", ")
}

pub fn check(text: &str) -> Vec<Violation> {
    let machine = Machine::read(text);
    let mut printer = Printer::new(machine);
    for (i, line) in text.lines().enumerate() {
        printer.line(i + 1, line.trim());
    }
    printer.finish(text.lines().count())
}

type Polygon = Vec<[f64; 2]>;

fn contains(polygon: &[[f64; 2]], [x, y]: [f64; 2]) -> bool {
    let edges = polygon.iter().zip(polygon.iter().cycle().skip(1));
    let crossed = edges
        .filter(|&(a, b)| (a[1] > y) != (b[1] > y) && x < a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
    crossed.count() % 2 == 1
}

fn distance_to_edge(polygon: &[[f64; 2]], [x, y]: [f64; 2]) -> f64 {
    let edges = polygon.iter().zip(polygon.iter().cycle().skip(1));
    edges.fold(f64::INFINITY, |least, (a, b)| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let t = ((x - a[0]) * dx + (y - a[1]) * dy) / (dx * dx + dy * dy).max(1e-12);
        let t = t.clamp(0.0, 1.0);
        least.min((x - a[0] - t * dx).hypot(y - a[1] - t * dy))
    })
}

/// Whether a point is in the polygon or no more than rounding away from it.
fn covers(polygon: &[[f64; 2]], p: [f64; 2]) -> bool {
    contains(polygon, p) || distance_to_edge(polygon, p) < TOLERANCE
}

/// What the settings at the end of the file say about the printer.
struct Machine {
    settings: BTreeMap<String, String>,
    area: Polygon,
    /// Where each nozzle can print, if not everywhere.
    areas: Vec<Polygon>,
    excluded: Vec<Polygon>,
    /// Where the printer feels for clumps on the nozzle, so nothing may be printed there. Empty if it does not.
    probed: Polygon,
    height: f64,
    z_offset: f64,
    hop: f64,
    by_object: bool,
    clearance_radius: f64,
    nozzle_height: f64,
    rod_height: f64,
    lid_height: f64,
    follows_surface: bool,
    max_flow: Vec<f64>,
    /// While a tip is formed before the filament leaves the nozzle.
    max_ramming_flow: f64,
    /// Cross-sections of the filaments, in mm².
    filament: Vec<f64>,
    nozzles: usize,
    /// Nozzle of each filament, if they are not the same.
    nozzle_of: Vec<usize>,
    /// Lowest temperature that each filament prints at.
    least_temperature: Vec<f64>,
    /// Of each nozzle, in °C/s.
    heating: Vec<f64>,
    cooling: Vec<f64>,
    templates: Templates,
}

impl Machine {
    fn read(text: &str) -> Self {
        let mut settings = BTreeMap::new();
        for line in text.lines().filter(|l| l.starts_with("; ")) {
            if let Some((key, value)) = line[2..].split_once(" =")
                && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                settings.insert(key.to_owned(), value.trim().to_owned());
            }
        }
        let text_of = |key: &str| settings.get(key).map_or("", String::as_str);
        let numbers = |key: &str| -> Vec<f64> {
            text_of(key).split([',', ';']).filter_map(|v| v.trim().parse().ok()).collect()
        };
        let number = |key: &str, or: f64| numbers(key).first().copied().unwrap_or(or);
        let polygon = |text: &str| -> Polygon {
            let corner = |v: &str| {
                let (x, y) = v.trim().split_once('x')?;
                Some([x.parse().ok()?, y.parse().ok()?])
            };
            text.split(',').filter_map(corner).collect()
        };
        let excluded = polygon(text_of("bed_exclude_area"));
        let nozzles = numbers("nozzle_diameter").len().max(1);
        // Width and spacing in percent, and then the flows.
        let flows_of = |curve: &str| -> Vec<f64> {
            let list = curve.trim_matches('"').split('|').next().unwrap_or("");
            list.split_ascii_whitespace().skip(2).filter_map(|v| v.parse().ok()).collect()
        };
        let ramming = text_of("filament_ramming_parameters").split(';').flat_map(flows_of);
        let physical = numbers("physical_extruder_map");
        let nozzle_of = |n: f64| {
            let n = (n as usize).saturating_sub(1);
            physical.get(n).map_or(n, |p| *p as usize)
        };
        // Someone who prints below the usual range wants that.
        let usual = numbers("nozzle_temperature");
        let least_temperature = numbers("nozzle_temperature_range_low").into_iter().enumerate();
        let first = numbers("nozzle_temperature_initial_layer");
        let least_temperature = least_temperature
            .map(|(i, low)| [&usual, &first].iter().filter_map(|t| t.get(i)).fold(low, |a, &b| a.min(b)))
            .collect();
        let diameters = Some(numbers("filament_diameter")).filter(|d| !d.is_empty()).unwrap_or(vec![1.75]);
        Machine {
            area: polygon(text_of("printable_area")),
            areas: text_of("extruder_printable_area")
                .split('#')
                .map(polygon)
                .filter(|p| p.len() > 2)
                .collect(),
            // One rectangle after the other.
            excluded: excluded.as_chunks::<4>().0.iter().map(|p| p.to_vec()).collect(),
            probed: if text_of("enable_wrapping_detection") == "1" {
                polygon(text_of("wrapping_exclude_area"))
            } else {
                Vec::new()
            },
            height: number("printable_height", f64::INFINITY),
            z_offset: number("z_offset", 0.0),
            hop: numbers("z_hop").into_iter().chain(numbers("filament_z_hop")).fold(0.0, f64::max),
            by_object: text_of("print_sequence") == "by object",
            clearance_radius: number("extruder_clearance_radius", 0.0),
            nozzle_height: number("nozzle_height", 0.0),
            rod_height: number("extruder_clearance_height_to_rod", f64::INFINITY),
            lid_height: number("extruder_clearance_height_to_lid", f64::INFINITY),
            follows_surface: text_of("zaa_enabled") == "1",
            max_flow: numbers("filament_max_volumetric_speed"),
            max_ramming_flow: ramming.chain(numbers("filament_multitool_ramming_flow")).fold(0.0, f64::max),
            filament: diameters.iter().map(|d| PI * d * d / 4.0).collect(),
            nozzles,
            nozzle_of: match nozzles {
                1 => vec![],
                // With a tool for each filament there is nothing to choose, whatever the map says.
                _ if text_of("single_extruder_multi_material") == "0" => vec![],
                _ => numbers("filament_map").into_iter().map(nozzle_of).collect(),
            },
            least_temperature,
            heating: numbers("hotend_heating_rate"),
            cooling: numbers("hotend_cooling_rate"),
            templates: Templates::new(&settings),
            settings,
        }
    }

    /// How fast a nozzle gets hotter, or cooler, in °C/s.
    fn rate(&self, nozzle: usize, heats: bool) -> f64 {
        let rates = if heats { &self.heating } else { &self.cooling };
        rates.get(nozzle).or(rates.first()).copied().filter(|r| *r > 0.0).unwrap_or(USUAL_RATE)
    }

    fn nozzle(&self, tool: usize) -> usize {
        if self.nozzles == 1 { 0 } else { self.nozzle_of.get(tool).copied().unwrap_or(tool) }
    }
}

/// Moves that the templates of the printer ask for. Their author knows the machine better than its printable area.
#[derive(Default)]
struct Templates {
    fixed: HashSet<Vec<String>>,
    /// Words of which `*` stands for anything.
    open: Vec<Vec<String>>,
}

impl Templates {
    fn new(settings: &BTreeMap<String, String>) -> Self {
        let mut out = Self::default();
        for (_, text) in settings.iter().filter(|(key, _)| key.ends_with("_gcode")) {
            for line in text.replace("\\n", "\n").lines() {
                let words: Vec<String> =
                    with_wildcards(line).split_ascii_whitespace().map(str::to_owned).collect();
                if !words.first().is_some_and(|w| matches!(w.as_str(), "G0" | "G1" | "G2" | "G3")) {
                    continue;
                }
                let is_fixed = |w: &String| !w.contains('*');
                let of = |axes: &'static str| {
                    words[1..].iter().filter(move |w| w.starts_with(|c| axes.contains(c)))
                };
                // A template that computes both coordinates looks like any other move.
                if words.iter().all(is_fixed) {
                    out.fixed.insert(words);
                } else if of("XYZ").any(is_fixed) || of("X").next().is_none() || of("Y").next().is_none() {
                    out.open.push(words);
                }
            }
        }
        out
    }

    fn has(&self, code: &str) -> bool {
        let words: Vec<String> = code.split_ascii_whitespace().map(str::to_owned).collect();
        let fits = |pattern: &String, word: &String| match pattern.split_once('*') {
            Some((start, _)) => word.starts_with(start),
            None => pattern == word,
        };
        self.fixed.contains(&words)
            || self
                .open
                .iter()
                .any(|p| p.len() == words.len() && p.iter().zip(&words).all(|(p, w)| fits(p, w)))
    }
}

/// A line of a template without its comment and conditions, with `*` for each value.
fn with_wildcards(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line.trim();
    while let Some(at) = rest.find(['{', '[', ';']) {
        out += &rest[..at];
        let close = match rest.as_bytes()[at] {
            b'{' => '}',
            b'[' => ']',
            _ => return out,
        };
        let end = rest[at..].find(close).map_or(rest.len(), |e| at + e + 1);
        let inner = rest[at + 1..end].trim_start();
        let is_condition = ["if", "else", "elsif", "endif"].iter().any(|word| inner.starts_with(word));
        if !is_condition && !out.ends_with('*') {
            out.push('*');
        }
        rest = &rest[end..];
    }
    out + rest
}

/// How high the print is, by place.
struct HeightMap {
    cell: f64,
    origin: [f64; 2],
    size: [usize; 2],
    /// Height in mm and the layer that got there.
    cells: Vec<(f32, u32)>,
    top: f64,
}

impl HeightMap {
    fn new(area: &[[f64; 2]], cell: f64) -> Self {
        let bound = |axis: usize, sign: f64| {
            area.iter().map(|p| p[axis] * sign).fold(f64::NEG_INFINITY, f64::max) * sign
        };
        let origin = [bound(0, -1.0), bound(1, -1.0)];
        let size = if area.is_empty() {
            [0, 0]
        } else {
            [0, 1].map(|axis| ((bound(axis, 1.0) - origin[axis]) / cell).ceil().clamp(1.0, 1e4) as usize)
        };
        HeightMap { cell, origin, size, cells: vec![(0.0, 0); size[0] * size[1]], top: 0.0 }
    }

    fn index(&self, p: [f64; 2]) -> Option<usize> {
        let [x, y] = [0, 1].map(|axis| ((p[axis] - self.origin[axis]) / self.cell).floor());
        let is_inside = x >= 0.0 && y >= 0.0 && x < self.size[0] as f64 && y < self.size[1] as f64;
        is_inside.then(|| y as usize * self.size[0] + x as usize)
    }

    fn raise(&mut self, [x, y, z]: [f64; 3], layer: u32) {
        if let Some(i) = self.index([x, y])
            && self.cells[i].0 < z as f32
        {
            self.cells[i] = (z as f32, layer);
            self.top = self.top.max(z);
        }
    }
}

/// For one height, how far each square is from the next one in its row that is higher.
struct Obstacles {
    above: f64,
    /// Changes of the map that are taken into account.
    layer: u32,
    /// In squares; infinite in rows without any.
    distance: Vec<f32>,
}

#[derive(Clone, Copy, Default)]
struct Heater {
    target: f64,
    /// As far as the file has waited for it.
    reached: f64,
    /// Where it is if it heats and cools at the rates of the profile.
    actual: f64,
    /// It has taken over from another nozzle and has not yet printed near its target. Once it has, a higher target is a
    /// change on the way, as after the first layer, and nothing has to wait for that.
    takes_over: bool,
}

struct Printer {
    machine: Machine,
    found: Vec<Violation>,
    position: [Option<f64>; 3],
    e: f64,
    relative: bool,
    relative_e: bool,
    /// mm/s
    speed: f64,
    speed_factor: f64,
    saved_speed_factor: f64,
    tool: usize,
    nozzles: BTreeMap<usize, Heater>,
    /// Bed and chamber.
    others: BTreeMap<&'static str, f64>,
    /// From 1; 0 before the first.
    layer: u32,
    layer_z: f64,
    layer_height: f64,
    has_extruded: bool,
    is_on_tower: bool,
    /// Filament that a change has pulled out, in mm. Pushing it back in does not print.
    pulled: f64,
    /// Lines on the tower with too much flow for printing. If the filament is pulled out or changed next, they form its
    /// tip, which has a limit of its own.
    ramming: Vec<Violation>,
    /// A macro after the last line of the print, which may turn off the heaters.
    ends_with_macro: bool,
    /// Level moves since the last line, close above something printed. The next line tells whether that is finished.
    close: Vec<Close>,
    map: HeightMap,
    coarse: HeightMap,
    /// For the heights used last.
    obstacles: Vec<Obstacles>,
}

/// A move with little room to the highest thing below it.
struct Close {
    line: usize,
    text: String,
    top: f64,
    z: f64,
}

/// Letters and their numbers. A letter without a number that can be read has none.
fn words(code: &str) -> impl Iterator<Item = (char, Option<f64>)> + '_ {
    let mut rest = code;
    std::iter::from_fn(move || {
        rest = rest.trim_start();
        let letter = rest.chars().next()?;
        let body = &rest[letter.len_utf8()..];
        let end =
            body.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))).unwrap_or(body.len());
        rest = &body[end..];
        Some((letter.to_ascii_uppercase(), body[..end].parse().ok()))
    })
}

impl Printer {
    fn new(machine: Machine) -> Self {
        Printer {
            map: HeightMap::new(&machine.area, CELL),
            coarse: HeightMap::new(if machine.by_object { &machine.area } else { &[] }, COARSE),
            machine,
            found: vec![],
            close: vec![],
            position: [None; 3],
            e: 0.0,
            relative: false,
            relative_e: false,
            speed: 0.0,
            speed_factor: 1.0,
            saved_speed_factor: 1.0,
            tool: 0,
            nozzles: BTreeMap::new(),
            others: BTreeMap::new(),
            layer: 0,
            layer_z: 0.0,
            layer_height: 0.0,
            has_extruded: false,
            is_on_tower: false,
            pulled: 0.0,
            ramming: vec![],
            ends_with_macro: false,
            obstacles: vec![],
        }
    }

    fn report(&mut self, kind: Kind, line: usize, text: String) {
        self.found.push(Violation { kind, line, text });
    }

    fn line(&mut self, n: usize, line: &str) {
        if let Some(comment) = line.strip_prefix(';') {
            return self.comment(comment.trim_start());
        }
        let code = line.split(';').next().unwrap_or("").trim_end();
        if code.is_empty() {
            return;
        }
        let is_placeholder = |(i, c): (usize, char)| {
            c == '{' || c == '[' && code[i + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        };
        if code.char_indices().any(is_placeholder) {
            self.report(Kind::Malformed, n, code.into());
        }
        let (name, rest) = code.split_once(char::is_whitespace).unwrap_or((code, ""));
        let is_nan = |word: &str| {
            let value = word.rsplit('=').next().unwrap_or("");
            let value = value.trim_start_matches(|c: char| "XYZEFIJRSPT-".contains(c)).to_ascii_lowercase();
            matches!(value.as_str(), "nan" | "inf" | "infinity")
        };
        if rest.split_ascii_whitespace().any(is_nan) {
            return self.report(Kind::Malformed, n, code.into());
        }
        let number = |letter: char| words(rest).find(|(l, _)| *l == letter).and_then(|(_, v)| v);
        match name {
            "G0" | "G1" | "G2" | "G3" => {
                if words(rest).any(|(_, value)| value.is_none()) {
                    return self.report(Kind::Malformed, n, code.into());
                }
                self.motion(
                    n,
                    code,
                    name,
                    &words(rest).filter_map(|(l, v)| Some((l, v?))).collect::<Vec<_>>(),
                );
            }
            // Where homing leaves the nozzle, the next moves tell.
            "G28" => self.position = [None; 3],
            "G90" => self.relative = false,
            "G91" => self.relative = true,
            "M82" => self.relative_e = false,
            "M83" => self.relative_e = true,
            "G92" => {
                for (axis, letter) in ['X', 'Y', 'Z'].into_iter().enumerate() {
                    self.position[axis] = number(letter).or(self.position[axis]);
                }
                self.e = number('E').unwrap_or(self.e);
            }
            "M220" => {
                let has = |letter| words(rest).any(|(l, _)| l == letter);
                if has('B') {
                    self.saved_speed_factor = self.speed_factor;
                }
                if has('R') {
                    self.speed_factor = self.saved_speed_factor;
                }
                self.speed_factor = number('S').map_or(self.speed_factor, |s| s / 100.0);
            }
            "M104" | "M109" => {
                let nozzle = match number('T') {
                    Some(_) if self.machine.nozzles == 1 => 0,
                    Some(t) => t as usize,
                    None => self.machine.nozzle(self.tool),
                };
                if let Some(target) = number('S').or(number('R')) {
                    let heater = self.nozzles.entry(nozzle).or_default();
                    heater.target = target;
                    heater.reached = if name == "M109" { target } else { heater.reached.min(target) };
                    if name == "M109" {
                        let actual = heater.actual;
                        self.pass((target - actual).abs() / self.machine.rate(nozzle, target > actual));
                        self.nozzles.entry(nozzle).or_default().actual = target;
                    }
                }
            }
            "G4" | "M400" => {
                self.pass(number('S').unwrap_or(0.0) + number('P').unwrap_or(0.0) / 1000.0);
            }
            "M140" | "M190" | "M141" | "M191" => {
                let heater = if matches!(name, "M140" | "M190") { "bed" } else { "chamber" };
                if let Some(target) = number('S').or(number('R')) {
                    self.others.insert(heater, target);
                }
            }
            // Machines with several nozzles wait by themselves for the one that takes over.
            "M621" if self.machine.nozzles > 1 => {
                let heater = self.nozzles.entry(self.machine.nozzle(self.tool)).or_default();
                heater.reached = heater.target;
                heater.actual = heater.target;
            }
            "TURN_OFF_HEATERS" => {
                self.nozzles.values_mut().for_each(|h| h.target = 0.0);
                self.others.clear();
            }
            _ => {
                if let Some(tool) = name.strip_prefix('T').and_then(|t| t.parse::<usize>().ok()) {
                    // Higher ones are services of the firmware.
                    if tool < 64 {
                        self.ramming.clear();
                        let nozzle = self.machine.nozzle(tool);
                        if nozzle != self.machine.nozzle(self.tool) {
                            self.nozzles.entry(nozzle).or_default().takes_over = true;
                        }
                        self.tool = tool;
                    }
                }
                let is_macro = name.len() > 3 && name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_');
                let is_known = name.starts_with("SET_") || name.starts_with("EXCLUDE_OBJECT");
                self.ends_with_macro |= is_macro && !is_known;
            }
        }
    }

    fn comment(&mut self, text: &str) {
        if matches!(text, "LAYER_CHANGE" | "CHANGE_LAYER") {
            self.layer += 1;
            self.layer_height = 0.0;
        }
        if let Some(feature) = ["TYPE:", "FEATURE:"].iter().find_map(|name| text.strip_prefix(name)) {
            self.is_on_tower = feature.trim() == "Prime tower";
            if !self.is_on_tower {
                self.found.append(&mut self.ramming);
            }
        }
        let number = |names: [&str; 2]| {
            names.iter().find_map(|name| text.strip_prefix(name)).and_then(|v| v.trim().parse::<f64>().ok())
        };
        if let Some(z) = number(["Z:", "Z_HEIGHT:"]) {
            self.layer_z = z + self.machine.z_offset;
        } else if let Some(height) = number(["HEIGHT:", "LAYER_HEIGHT:"]) {
            // Lines have tags of their own if they are lower than the layer.
            self.layer_height = self.layer_height.max(height);
        }
    }

    /// Lets the nozzles heat and cool for some seconds.
    fn pass(&mut self, seconds: f64) {
        for (&nozzle, heater) in &mut self.nozzles {
            let change = heater.target - heater.actual;
            let most = seconds * self.machine.rate(nozzle, change > 0.0);
            heater.actual += change.clamp(-most, most);
        }
    }

    fn motion(&mut self, n: usize, code: &str, name: &str, words: &[(char, f64)]) {
        let of = |letter: char| words.iter().find(|(l, _)| *l == letter).map(|(_, v)| *v);
        if let Some(f) = of('F') {
            self.speed = f / 60.0;
        }
        let before = self.position;
        for (axis, letter) in ['X', 'Y', 'Z'].into_iter().enumerate() {
            if let Some(v) = of(letter) {
                self.position[axis] =
                    Some(if self.relative { self.position[axis].unwrap_or(0.0) + v } else { v });
            }
        }
        let e = of('E').map_or(0.0, |e| if self.relative_e { e } else { e - self.e });
        self.e += e;
        let printed = if self.is_on_tower { (e - self.pulled).max(0.0) } else { e };
        self.pulled = (self.pulled - e).max(0.0);
        if self.pulled > UNLOADED {
            self.ramming.clear();
        }

        if e > 0.0 {
            let heater = self.nozzles.get(&self.machine.nozzle(self.tool)).copied().unwrap_or_default();
            let is_cold = heater.target < COLD || heater.reached < COLD;
            if is_cold && !self.machine.templates.has(code) {
                let text = format!("{code} at {:.0} of {:.0} °C", heater.reached, heater.target);
                self.report(Kind::ColdExtrusion, n, text);
            }
        }
        let moved = [0, 1, 2].map(|i| self.position[i].zip(before[i]).map_or(0.0, |(a, b)| a - b));
        let way = moved[0].hypot(moved[1]).hypot(moved[2]);
        if self.speed > 0.0 {
            self.pass(if way > 0.0 { way } else { e.abs() } / (self.speed * self.speed_factor));
        }
        let ([Some(x0), Some(y0), Some(z0)], [Some(x1), Some(y1), Some(z1)]) = (before, self.position) else {
            return;
        };
        if self.layer == 0 {
            // The start G-code has the plate to itself.
            return;
        }

        let (from, to) = ([x0, y0, z0], [x1, y1, z1]);
        let center = [of('I'), of('J')];
        let is_arc = matches!(name, "G2" | "G3") && center.iter().any(Option::is_some);
        let way = if is_arc {
            Way::arc(from, to, center.map(|v| v.unwrap_or(0.0)), name == "G3")
        } else {
            Way { from, to, arc: None }
        };
        let length = way.length();
        let extrudes = e > 1e-9 && length > 1e-9;
        let is_template = !extrudes && self.machine.templates.has(code);

        if extrudes {
            self.has_extruded = true;
            self.ends_with_macro = false;
            self.check_flow(n, code, printed, length.hypot(z1 - z0));
            self.check_temperature(n, code);
        } else if !is_template && length > 0.01 && z1 < z0 - TOLERANCE {
            let usual = self.layer_z + self.machine.hop + self.layer_height;
            if z0 > usual + TOLERANCE {
                self.report(Kind::Dive, n, format!("{code} from {z0:.3}, layer at {:.3}", self.layer_z));
            }
        }
        if !is_template {
            self.check_bounds(n, code, &way, extrudes);
        }
        self.check_collision(n, code, &way);
        self.check_clearance(n, code, &way);
        // The nozzle wipes on what it has just printed.
        let is_wipe = e < -1e-9;
        if !extrudes && !is_wipe {
            self.look_below(n, code, &way);
        }
        if extrudes {
            self.check_room_above(z1);
            // On a slope a square is as high as its lowest corner, so that the next line along it does not count as deep.
            let slope = CELL * ((z1 - z0) / length).abs();
            for [x, y, z] in way.points(STEP) {
                let p = [x, y, z - slope];
                self.map.raise(p, self.layer);
                self.coarse.raise(p, self.layer);
            }
        }
    }

    fn check_temperature(&mut self, n: usize, code: &str) {
        let least = self.machine.least_temperature.get(self.tool).copied().unwrap_or(0.0);
        let heater = self.nozzles.entry(self.machine.nozzle(self.tool)).or_default();
        let lags = heater.actual < heater.target - LAG;
        heater.takes_over &= lags;
        if heater.takes_over || heater.actual < least - 1.0 {
            let text = format!("{code} at {:.0} of {:.0} °C", heater.actual, heater.target.max(least));
            self.report(Kind::TooCool, n, text);
        }
    }

    fn check_flow(&mut self, n: usize, code: &str, e: f64, length: f64) {
        let of = |list: &[f64]| list.get(self.tool).or(list.first()).copied();
        let limit = of(&self.machine.max_flow).unwrap_or(0.0);
        let area = of(&self.machine.filament).unwrap_or(0.0);
        // Coordinates and filament are rounded, which matters for the shortest of moves.
        let flow = (e - 5e-6).max(0.0) * area * self.speed * self.speed_factor / (length + 0.002);
        let exceeds = |limit: f64| limit > 0.0 && flow > limit * 1.01 + 0.02;
        if exceeds(limit) {
            let text = format!("{code}: {flow:.2} of {limit} mm³/s");
            let violation = Violation { kind: Kind::Flow, line: n, text };
            let may_ram = self.is_on_tower && !exceeds(self.machine.max_ramming_flow);
            if may_ram { &mut self.ramming } else { &mut self.found }.push(violation);
        }
    }

    fn check_bounds(&mut self, n: usize, code: &str, way: &Way, extrudes: bool) {
        let machine = &self.machine;
        let own = machine.areas.get(machine.nozzle(self.tool)).filter(|_| extrudes);
        let is_out = |[x, y, z]: [f64; 3]| {
            !covers(&machine.area, [x, y])
                || own.is_some_and(|area| !covers(area, [x, y]))
                || z > machine.height + TOLERANCE
                || z < machine.z_offset.min(0.0) - TOLERANCE
        };
        let is_excluded = |[x, y, _]: [f64; 3]| {
            let deep = |area: &Polygon| contains(area, [x, y]) && distance_to_edge(area, [x, y]) > TOLERANCE;
            machine.excluded.iter().any(deep) || extrudes && deep(&machine.probed)
        };
        // How far out in the plane and in height, for moves that only bring the nozzle back from where a template left it.
        let excess = |[x, y, z]: [f64; 3]| {
            let aside =
                if covers(&machine.area, [x, y]) { 0.0 } else { distance_to_edge(&machine.area, [x, y]) };
            [aside, (z - machine.height).max(machine.z_offset.min(0.0) - z).max(0.0)]
        };
        let goes_out = || {
            let (a, b) = (excess(way.from), excess(way.to));
            extrudes || (0..2).any(|i| b[i] > a[i] + TOLERANCE)
        };
        // Bounds are convex, so a straight move is inside if its end is.
        let is_out = match way.arc {
            Some(_) => way.points(1.0).any(is_out),
            None => is_out(way.to) && goes_out(),
        };
        // Start G-code may clean the nozzle there, and the first travel leads away.
        let starts_there = machine.excluded.iter().any(|area| covers(area, [way.from[0], way.from[1]]));
        let may_enter = machine.excluded.is_empty() && machine.probed.is_empty();
        let enters = !may_enter && !starts_there && way.points(1.0).any(is_excluded);
        if is_out || enters {
            self.report(Kind::Outside, n, code.into());
        }
    }

    fn check_collision(&mut self, n: usize, code: &str, way: &Way) {
        if way.from[2].min(way.to[2]) >= self.map.top - TOLERANCE {
            return;
        }
        let tolerance = if self.machine.follows_surface { CONTOUR } else { TOLERANCE };
        let mut deepest = 0.0f64;
        for [x, y, z] in way.points(STEP) {
            let Some((top, layer)) = self.map.index([x, y]).map(|i| self.map.cells[i]) else { continue };
            let depth = f64::from(top) - z;
            // Lines of one layer may lie at several heights: ramps at seams, sublayers, surfaces that follow the model.
            let allowed = if layer == self.layer { self.layer_height } else { 0.0 };
            if depth > allowed + tolerance {
                deepest = deepest.max(depth);
            }
        }
        if deepest > 0.0 {
            let [x, y, z] = way.from;
            self.report(
                Kind::Collision,
                n,
                format!("{code} from {x:.3} {y:.3} {z:.3}, {deepest:.2} mm deep"),
            );
        }
    }

    /// Remembers level travel moves that pass closely over something.
    fn look_below(&mut self, n: usize, code: &str, way: &Way) {
        let z = way.to[2];
        let is_short = way.length() < 1.0;
        let least = ABOVE_FINISHED - TOLERANCE;
        if !self.machine.by_object || is_short || (way.from[2] - z).abs() > 1e-6 || z >= self.map.top + least
        {
            return;
        }
        let tops =
            way.points(STEP).filter_map(|[x, y, _]| self.map.index([x, y]).map(|i| self.map.cells[i].0));
        let top = tops.map(f64::from).filter(|top| z - top < least).fold(0.0, f64::max);
        if top > 0.0 {
            self.close.push(Close { line: n, text: code.into(), top, z });
        }
    }

    /// Whatever is higher than the line that is printed next, at `z`, belongs to a finished object.
    fn check_room_above(&mut self, z: f64) {
        for Close { line, text, top, z: height } in std::mem::take(&mut self.close) {
            if top > z + self.layer_height + TOLERANCE {
                self.report(Kind::Grazing, line, format!("{text} at {height:.3}, over a top at {top:.3}"));
            }
        }
    }

    /// Only where objects are printed one after the other is anything higher than the nozzle.
    // The same shapes as in Orca: Print.cpp::Print::sequential_print_clearance_valid.
    fn check_clearance(&mut self, n: usize, code: &str, way: &Way) {
        let machine = &self.machine;
        let lowest = way.from[2].min(way.to[2]);
        let first = machine.nozzle_height.min(machine.rod_height).min(machine.lid_height);
        if !machine.by_object || self.coarse.top <= lowest + first + TOLERANCE {
            return;
        }
        let (nozzle, rod, lid) = (machine.nozzle_height, machine.rod_height, machine.lid_height);
        // The least distance that is allowed is measured between outlines, not between lines, and squares are coarse.
        let radius = machine.clearance_radius - 2.0 * COARSE;
        let mut hit = None;
        for p in way.points(COARSE) {
            let z = p[2];
            if self.coarse.top > z + lid + TOLERANCE {
                hit = Some("the lid");
            } else if self.is_near(p, z + rod, f64::INFINITY, 0.0) {
                hit = Some("the rod");
            } else if self.is_near(p, z + nozzle, radius, radius) {
                hit = Some("the toolhead");
            }
            if hit.is_some() {
                break;
            }
        }
        if let Some(part) = hit {
            let z = way.from[2];
            self.report(Kind::Clearance, n, format!("{code} from height {z:.3} with {part}"));
        }
    }

    /// Whether anything higher than `above` is within `radius` of a point, looking at rows up to `rows` away.
    fn is_near(&mut self, p: [f64; 3], above: f64, radius: f64, rows: f64) -> bool {
        let above = above + TOLERANCE;
        if self.coarse.top <= above {
            return false;
        }
        let map = &self.coarse;
        let [w, h] = map.size;
        let fits = |o: &Obstacles| o.layer == self.layer && (o.above - above).abs() < 1e-6;
        if !self.obstacles.iter().any(fits) {
            let mut distance = vec![f32::INFINITY; w * h];
            for (row, cells) in distance.chunks_exact_mut(w).zip(map.cells.chunks_exact(w)) {
                let mut last = f32::INFINITY;
                for (d, cell) in row.iter_mut().zip(cells) {
                    last = if f64::from(cell.0) > above { 0.0 } else { last + 1.0 };
                    *d = last;
                }
                last = f32::INFINITY;
                for (d, cell) in row.iter_mut().zip(cells).rev() {
                    last = if f64::from(cell.0) > above { 0.0 } else { last + 1.0 };
                    *d = d.min(last);
                }
            }
            self.obstacles.truncate(3);
            self.obstacles.insert(0, Obstacles { above, layer: self.layer, distance });
        }
        let fits = |o: &&Obstacles| o.layer == self.layer && (o.above - above).abs() < 1e-6;
        let obstacles = self.obstacles.iter().find(fits);
        let (Some(at), Some(obstacles)) = (map.index([p[0], p[1]]), obstacles) else { return false };
        let (x, y) = (at % w, at / w);
        let reach = (rows / COARSE).max(0.0) as usize;
        (y.saturating_sub(reach)..(y + reach + 1).min(h)).any(|row| {
            let (dx, dy) = (f64::from(obstacles.distance[row * w + x]), y.abs_diff(row) as f64);
            dx.is_finite() && dx.hypot(dy) * COARSE < radius
        })
    }

    fn finish(mut self, lines: usize) -> Vec<Violation> {
        self.found.append(&mut self.ramming);
        if self.layer == 0 || !self.has_extruded {
            self.report(Kind::Unreadable, lines, "nothing is printed".into());
        }
        if self.machine.area.len() < 3 {
            let count = self.machine.settings.len();
            self.report(Kind::Unreadable, lines, format!("no printable area among {count} settings"));
        }
        if !self.ends_with_macro {
            let nozzles = self.nozzles.iter().map(|(n, h)| (format!("nozzle {n}"), h.target));
            let others = self.others.iter().map(|(name, target)| ((*name).to_owned(), *target));
            let on: Vec<_> = nozzles.chain(others).filter(|(_, target)| *target > 0.0).collect();
            for (name, target) in on {
                self.report(Kind::HeaterLeftOn, lines, format!("{name} at {target} °C"));
            }
        }
        self.found
    }
}

/// The way of the nozzle during one move.
struct Way {
    from: [f64; 3],
    to: [f64; 3],
    arc: Option<Arc>,
}

struct Arc {
    center: [f64; 2],
    radius: f64,
    start: f64,
    /// Counter-clockwise if positive.
    sweep: f64,
}

impl Way {
    fn arc(from: [f64; 3], to: [f64; 3], offset: [f64; 2], ccw: bool) -> Self {
        let center = [from[0] + offset[0], from[1] + offset[1]];
        let angle = |p: [f64; 3]| (p[1] - center[1]).atan2(p[0] - center[0]);
        let start = angle(from);
        // An arc that ends where it starts is a full circle.
        let turn = |a: f64| if a.rem_euclid(TAU) < 1e-9 { TAU } else { a.rem_euclid(TAU) };
        let sweep = if ccw { turn(angle(to) - start) } else { -turn(start - angle(to)) };
        Way { from, to, arc: Some(Arc { center, radius: offset[0].hypot(offset[1]), start, sweep }) }
    }

    /// Without the way up or down.
    fn length(&self) -> f64 {
        match &self.arc {
            Some(arc) => arc.radius * arc.sweep.abs(),
            None => (self.to[0] - self.from[0]).hypot(self.to[1] - self.from[1]),
        }
    }

    /// Points no more than `step` apart, with both ends.
    fn points(&self, step: f64) -> impl Iterator<Item = [f64; 3]> + '_ {
        let count = (self.length() / step).ceil().max(1.0) as usize;
        (0..=count).map(move |i| {
            let t = i as f64 / count as f64;
            let between = |axis: usize| self.from[axis] + t * (self.to[axis] - self.from[axis]);
            let [x, y] = match &self.arc {
                Some(arc) if i < count => {
                    let (sin, cos) = (arc.start + t * arc.sweep).sin_cos();
                    [arc.center[0] + arc.radius * cos, arc.center[1] + arc.radius * sin]
                }
                _ => [between(0), between(1)],
            };
            [x, y, between(2)]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: &str = r#"; printable_area = 0x0,200x0,200x200,0x200
; printable_height = 100
; bed_exclude_area = 0x0,18x0,18x28,0x28
; print_sequence = by object
; extruder_clearance_radius = 60
; extruder_clearance_height_to_rod = 34
; extruder_clearance_height_to_lid = 90
; nozzle_height = 4
; nozzle_diameter = 0.4
; filament_diameter = 1.75,1.75
; filament_max_volumetric_speed = 12,12
; z_hop = 0.4
; filament_ramming_parameters = "120 100 8 26| 0.05 6.6";"120 100 6 9| 0.05 99"
; change_filament_gcode = G1 Z{max_layer_z + 3.0} F1200\nG1 X70 Y265 F9000 ; to the chute\nG1 X10 Y265 F9000\n{if x}G1 Y{y} F3000{endif}
; machine_end_gcode = G1 X-10 Y190\n
"#;
    const CHANGE: &str = "G1 Z13 F1200\nG1 X70 Y265 F9000\nT1\n";

    /// Two towers of 10 mm, 100 mm apart, the second one with a filament change on each layer. `back` leads from
    /// there to the tower, with `{z}` for the height of the layer.
    fn towers(change: &str, back: &str) -> String {
        let mut text = "M140 S60\nM109 S220\nG28\nG1 X100 Y0 Z0.2 F9000\nM83\n".to_owned();
        for tower in 0..2 {
            let x = 50 + 100 * tower;
            for layer in 1..=50 {
                let z = f64::from(layer) * 0.2;
                text += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n");
                if tower == 0 {
                    text += &format!("G1 X{x} Y50 Z{z:.1} F9000\n");
                } else {
                    text += &format!("{change}{}", back.replace("{z}", &format!("{z:.1}")));
                }
                for (dx, dy) in [(10, 0), (10, 10), (0, 10), (0, 0)] {
                    text += &format!("G1 X{} Y{} E.33 F3600\n", x + dx, 50 + dy);
                }
            }
            text += "G1 E-.8 F1800\nG1 Z10.4\n";
        }
        text + "G1 X-10 Y190\nM104 S0\nM140 S0\n" + SETTINGS
    }

    const BACK: &str = "G1 X150 Y50 F30000\nG1 Z{z}\n";

    fn safe() -> String {
        towers(CHANGE, BACK)
    }

    fn kinds(text: &str) -> Vec<Kind> {
        count(&check(text)).into_keys().collect()
    }

    #[test]
    fn a_good_print_passes() {
        assert_eq!(check(&safe()).iter().map(|v| &v.text).collect::<Vec<_>>(), [""; 0]);
        assert_eq!(row(&safe(), None).status, Status::Pass);
    }

    /// The nozzle comes from the chute behind the first tower and has to pass over it.
    #[test]
    fn finds_dives_through_finished_objects() {
        let change = CHANGE.replace("X70", "X10");
        let old = towers(&change, "G1 X150 Y50 Z{z} F30000\n");
        assert!(kinds(&old).contains(&Kind::Dive));
        // Straight over the first tower, and low enough to hit it.
        let old = towers("G1 Z10.4\nG1 X40 Y55\n", "G1 X150 Y55 Z{z} F30000\nG1 X150 Y50\n");
        assert_eq!(kinds(&old), [Kind::Collision, Kind::Clearance, Kind::Dive]);
        assert_eq!(row(&old, None).status, Status::Fail);
        assert_eq!(kinds(&towers(&change, BACK)), []);
    }

    #[test]
    fn finds_circles_that_lead_down() {
        let circle = "G17\nG1 X150 Y50 F30000\nG3 Z{z} I1.2 J0 P1 F30000\n";
        assert_eq!(kinds(&towers(CHANGE, circle)), [Kind::Dive]);
    }

    /// With lifts off, the way to the next object used to lead over the finished one at exactly its height.
    #[test]
    fn finds_nozzles_that_slide_over_finished_objects() {
        for (lift, expected) in [
            ("G1 Z10.4\n", &[][..]),
            ("G1 X60 Y58 E-.2\nG1 Z10.4\n", &[]),
            ("", &[Kind::Grazing]),
            ("G1 Z10.2\n", &[Kind::Grazing]),
        ] {
            let text =
                towers(CHANGE, BACK).replacen("G1 Z10.4\n", &format!("{lift}G1 X55 Y70\nG1 X55 Y30\n"), 1);
            assert_eq!(kinds(&text), expected, "{lift}");
        }
    }

    /// Replaces a line in the middle of the second tower.
    fn with(planted: &str) -> String {
        let good = safe();
        let at = good.match_indices("X160 Y50 E.33 F3600\n").nth(20).unwrap().0;
        let at = at + good[at..].find('\n').unwrap() + 1;
        format!("{}{planted}\n{}", &good[..at], &good[at..])
    }

    #[test]
    fn nothing_is_printed_where_the_printer_feels_for_clumps() {
        let area = "; wrapping_exclude_area = 170x40,190x40,190x60,170x60\n";
        let over = "G1 X180 Y50 F9000\nG1 X160 Y50";
        let prints = "G1 X180 Y50 E.66 F3600\nG1 X160 Y50";
        for (planted, on, expected) in [(over, 1, &[][..]), (prints, 1, &[Kind::Outside]), (prints, 0, &[])] {
            let text = with(planted) + area + &format!("; enable_wrapping_detection = {on}\n");
            assert_eq!(kinds(&text), expected, "{planted} {on}");
        }
    }

    #[test]
    fn finds_planted_faults() {
        use Kind::*;
        for (planted, expected) in [
            ("", &[][..]),
            // Below what is printed: straight, and on an arc.
            ("G1 X155 Y50 Z3.6\nG1 X160 Y50 Z4.2", &[Collision]),
            ("G1 Z3.6\nG2 X150 Y50 I-5 J0\nG1 X160 Y50 Z4.2", &[Collision]),
            // 40 mm from the first tower, which is 5.8 mm higher than the nozzle.
            ("G1 X100 Y55\nG1 X160 Y50", &[Clearance]),
            ("G1 X160 Y201\nG1 X160 Y50", &[Outside]),
            ("G1 Z101\nG1 Z4.2", &[Outside]),
            ("G1 X160 Y200 F9000\nG1 X160 Y203 E.03\nG1 X150 Y203 E.1\nG1 X160 Y50 F3600", &[Outside]),
            ("G1 Z10.6\nG1 X17 Y27\nG1 X160 Y50\nG1 Z4.2", &[Outside]),
            // The same places on the way of a template.
            ("G1 Z13 F1200\nG1 X70 Y265 F9000\nG1 Y240 F3000\nG1 X160 Y50\nG1 Z4.2 F3600", &[]),
            ("M104 S150\nM104 S220", &[ColdExtrusion]),
            ("M109 S150\nM109 S220", &[]),
            // The new filament is pushed in, and no more than that.
            (";TYPE:Prime tower\nG1 E-20 F1800\nT1\nG1 X160 Y55 E20 F9000\nG1 X160 Y50 F3600", &[]),
            (";TYPE:Prime tower\nG1 E-20 F1800\nT1\nG1 X160 Y55 E22 F9000\nG1 X160 Y50 F3600", &[Flow]),
            // A tip is formed, on the tower and before a change only.
            (";TYPE:Prime tower\nG1 X160 Y55 E.33 F9000\nT0\n;TYPE:Outer wall\nG1 X160 Y50 F3600\nT1", &[]),
            (";TYPE:Prime tower\nG1 X160 Y55 E.33 F18000\nT0\n;TYPE:Outer wall\nG1 X160 Y50 F3600", &[Flow]),
            (
                ";TYPE:Prime tower\nT0\nG1 X160 Y55 E.33 F9000\n;TYPE:Outer wall\nG1 X160 Y50 F3600\nT1",
                &[Flow],
            ),
            ("G1 X160 Y55 E.33 F9000\nG1 X160 Y50 F3600", &[Flow]),
            ("G1 X160 Y55 E.16 F9000\nG1 X160 Y50 F3600", &[]),
            ("M220 S250\nG1 X160 Y55 E.16 F3600\nG1 X160 Y50\nM220 S100", &[]),
            ("M220 S500\nG1 X160 Y55 E.16 F3600\nG1 X160 Y50\nM220 S100", &[Flow]),
            ("G1 XNaN Y50", &[Malformed]),
            ("G1 X Y50", &[Malformed]),
            ("M106 S{fan}", &[Malformed]),
            ("M104 S[temperature]", &[Malformed]),
            ("M140 Sinf", &[Malformed]),
            ("EXCLUDE_OBJECT_DEFINE NAME=a POLYGON=[[1,2],[3,4]]", &[]),
        ] {
            let found = check(&with(planted));
            assert_eq!(count(&found).into_keys().collect::<Vec<_>>(), expected, "{planted}: {found:?}");
        }
    }

    /// Two nozzles in turns on one tower. The one that rests cools down and has to be hot again when it takes over.
    fn turns(change: &str, printing: &str) -> String {
        let mut text = "M140 S60\nM109 T0 S220\nM109 T1 S220\nG1 X50 Y50 Z0.2 F9000\nM83\nT0\n".to_owned();
        for layer in 1..=6 {
            let (own, other) = (layer % 2, 1 - layer % 2);
            let fill =
                |text: &str| text.replace("{own}", &own.to_string()).replace("{other}", &other.to_string());
            let z = f64::from(layer) * 0.2;
            text +=
                &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n{}G1 X50 Y50 Z{z:.1} F9000\n", fill(change));
            // About 8 s.
            text += "G1 X90 Y50 E1.3 F1200\nG1 X90 Y90 E1.3\nG1 X50 Y90 E1.3\nG1 X50 Y51 E1.3\n";
            text += &fill(printing);
            text += "G1 X51 Y80 F9000\nG1 X51 Y60 E.6 F600\n";
        }
        let settings = SETTINGS.replace("nozzle_diameter = 0.4", "nozzle_diameter = 0.4,0.4");
        text + "M104 T0 S0\nM104 T1 S0\nM140 S0\n"
            + &settings
            + "; filament_map = 1,2\n; hotend_heating_rate = 4,4\n; hotend_cooling_rate = 4,4\n; nozzle_temperature = 220,220\n\
               ; nozzle_temperature_range_low = 190,190\n"
    }

    #[test]
    fn finds_nozzles_that_take_over_before_they_are_hot() {
        let rest = "M104 T{other} S180\n";
        for (change, printing, expected) in [
            // It waits, or heats up in time.
            (format!("M109 T{{own}} S220\nT{{own}}\n{rest}"), "", &[][..]),
            (format!("T{{own}}\n{rest}"), "M104 T{other} S220\nG4 S8\n", &[]),
            (format!("T{{own}}\n{rest}"), "M104 T{other} S220\nG4 P8000\n", &[]),
            // Too late, or not at all.
            (format!("T{{own}}\n{rest}"), "M104 T{other} S220\n", &[Kind::TooCool]),
            (format!("T{{own}}\n{rest}"), "", &[Kind::TooCool]),
            // The nozzle that still prints gets the temperature for resting.
            ("M109 T{own} S220\nT{own}\n".into(), "M104 T{own} S172\nG4 S20\n", &[Kind::TooCool]),
            // Hotter from the second layer on, without a wait.
            ("M109 T{own} S220\nT{own}\n".into(), "M104 T{own} S250\n", &[]),
        ] {
            assert_eq!(kinds(&turns(&change, printing)), expected, "{change}{printing}");
        }
    }

    #[test]
    fn finds_heaters_left_on() {
        for heater in ["M104 S0\n", "M140 S0\n"] {
            let on = safe().replace(heater, "");
            assert_eq!(kinds(&on), [Kind::HeaterLeftOn]);
            assert_eq!(kinds(&on.replace("G1 X-10 Y190\n", "G1 X-10 Y190\nPRINT_END\n")), []);
        }
    }

    #[test]
    fn an_empty_file_is_not_safe() {
        assert_eq!(kinds(""), [Kind::Unreadable]);
        assert_eq!(kinds(SETTINGS), [Kind::Unreadable]);
    }

    /// Files from the review that found the nozzle going through a finished object.
    #[test]
    #[ignore = "needs .reference/safety"]
    fn finds_the_fault_of_the_review() {
        let read = |name: &str| {
            let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.reference/safety/");
            std::fs::read_to_string(format!("{dir}{name}.gcode")).unwrap()
        };
        let of = |name: &str| count(&check(&read(name)));
        assert_eq!(of("byobject-twocolour.ours")[&Kind::Collision], 92);
        for good in ["byobject-twocolour.ref", "byobject-onecolour.ref"] {
            assert!(!of(good).contains_key(&Kind::Collision), "{good}");
        }
        assert!(of("byobject-onecolour.ours").contains_key(&Kind::Dive));
    }
}
