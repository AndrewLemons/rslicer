//! Compares the order of filaments and the prime tower with the reference:
//! towers <reference.gcode> <model.obj>...
//!
//! The settings are those at the end of the G-code. Models print with filaments 1, 2 and so on. `DUMP=<file>` writes the
//! lines of the tower as SVG, one group for each layer.

use std::collections::BTreeMap;
use std::fs::{File, read_to_string};
use std::io::BufReader;

use rslicer_config::{Step, files};
use rslicer_engine::{Keep, Object, Observer, Part, Session, Snapshot};
use rslicer_gcode::Cmd;
use rslicer_geometry::glam::{DAffine3, DVec2, DVec3, Vec3};
use rslicer_geometry::{Arc, Point};
use rslicer_mesh::Mesh;
use rslicer_plan::tools::{self, Request};
use rslicer_plan::tower::{Expected, Script, Tower, estimate};

struct Quiet;

impl Observer for Quiet {}

/// Filament in mm for each mm of way above which a move loads a filament.
const LOADING: f64 = 0.35;

/// The tower and the changes of a print.
#[derive(Default)]
struct Seen {
    /// The filaments of each layer, by height in 1/1000 mm.
    layers: BTreeMap<i64, Vec<usize>>,
    /// Lines of the tower and their height.
    lines: Vec<(f64, DVec2, DVec2)>,
    /// mm for each filament.
    used: BTreeMap<usize, f64>,
}

impl Seen {
    /// `arc` is the center of an arc, and whether it turns left.
    fn line(&mut self, z: f64, tool: usize, [from, to]: [DVec2; 2], e: f64, arc: Option<(DVec2, bool)>) {
        if let Some((center, ccw)) = arc.filter(|_| e > 0.0) {
            let [center, a, b] = [center, from, to].map(Point::from_mm);
            let points: Vec<_> = Arc::new(center, a, b, ccw).flattened(500.0).map(|p| p.to_mm()).collect();
            let length: f64 = points.windows(2).map(|w| w[0].distance(w[1])).sum();
            for w in points.windows(2) {
                self.line(z, tool, [w[0], w[1]], e * w[0].distance(w[1]) / length, None);
            }
            return;
        }
        let length = from.distance(to);
        if e > 0.0 && length > 1e-6 && e / length < LOADING {
            self.lines.push((z, from, to));
            *self.used.entry(tool).or_default() += e;
        }
    }

    fn enter(&mut self, z: f64, tool: usize) {
        let layer = self.layers.entry((z * 1000.0).round() as i64).or_default();
        if layer.last() != Some(&tool) {
            layer.push(tool);
        }
    }

    fn print(&self, name: &str) {
        let bounds = |z0: f64, z1: f64| {
            let lines = self.lines.iter().filter(|l| l.0 >= z0 && l.0 <= z1).flat_map(|l| [l.1, l.2]);
            let empty = (DVec2::INFINITY, DVec2::NEG_INFINITY);
            lines.fold(empty, |(a, b), p| (a.min(p), b.max(p)))
        };
        let top = self.lines.iter().map(|l| l.0).fold(0.0, f64::max);
        let ((a, b), (c, d)) = (bounds(0.0, 0.31), bounds(0.31, 1e9));
        let used: Vec<String> = self.used.values().map(|e| format!("{:.0}", e * 2.405)).collect();
        let changes: usize = self
            .layers
            .values()
            .flatten()
            .fold((0, None), |(n, last), f| (n + usize::from(last.is_some_and(|l| l != f)), Some(f)))
            .0;
        println!(
            "{name}: {changes} changes; first layer {:.1} x {:.1} at {:.1}, {:.1}; above {:.1} x {:.1}; {top:.2} high; mm3 {}",
            b.x - a.x,
            b.y - a.y,
            a.x,
            a.y,
            d.x - c.x,
            d.y - c.y,
            used.join(" + ")
        );
    }
}

fn read_reference(text: &str) -> Seen {
    let mut seen = Seen::default();
    let (mut at, mut z, mut layer_z, mut tool) = (DVec2::ZERO, 0.0, 0.0, 0);
    let mut in_tower = false;
    let mut started = false;
    for line in text.lines() {
        if let Some(height) = line.strip_prefix("; Z_HEIGHT: ").or_else(|| line.strip_prefix(";Z:")) {
            layer_z = height.trim().parse().unwrap();
            started = true;
        }
        if let Some(kind) = line.strip_prefix("; FEATURE: ").or_else(|| line.strip_prefix(";TYPE:")) {
            in_tower = kind.trim() == "Prime tower";
            if started && kind.trim() != "Custom" {
                seen.enter(layer_z, tool);
            }
        }
        let line = line.split(';').next().unwrap();
        let mut words = line.split_whitespace();
        let command = words.next().unwrap_or("");
        if let Some(t) = command.strip_prefix('T').and_then(|t| t.parse::<usize>().ok()).filter(|t| *t < 32) {
            tool = t;
        }
        if !matches!(command, "G0" | "G1" | "G2" | "G3") {
            continue;
        }
        let from = at;
        let (mut e, mut center) = (0.0, at);
        for word in words {
            let Ok(v) = word[1..].parse::<f64>() else { continue };
            match word.as_bytes()[0] {
                b'X' => at.x = v,
                b'Y' => at.y = v,
                b'Z' => z = v,
                b'E' => e = v,
                b'I' => center.x += v,
                b'J' => center.y += v,
                _ => {}
            }
        }
        if in_tower && started {
            let arc = matches!(command, "G2" | "G3").then_some((center, command == "G3"));
            seen.line(z, tool, [from, at], e, arc);
        }
    }
    seen
}

fn read_script(seen: &mut Seen, script: &Script, z: f64, tool: usize) {
    let (mut at, mut arc) = (script.start, None);
    for op in &script.ops {
        match op.cmd() {
            Cmd::Arc { center, ccw } => arc = Some((center.to_mm(), ccw)),
            Cmd::Move { to, e, .. } => {
                seen.line(z, tool, [at.to_mm(), to.to_mm()], f64::from(e), arc.take());
                at = to;
            }
            _ => {}
        }
    }
}

fn read_model(path: &str) -> Mesh {
    let (mut vertices, mut triangles) = (vec![], vec![]);
    for line in read_to_string(path).unwrap().lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.first() {
            Some(&"v") => {
                let v: Vec<f32> = words[1..4].iter().map(|w| w.parse().unwrap()).collect();
                vertices.push(Vec3::new(v[0], v[1], v[2]));
            }
            Some(&"f") => {
                let index = |w: &&str| w.split('/').next().unwrap().parse::<usize>().unwrap() - 1;
                let f: Vec<usize> = words[1..].iter().map(index).collect();
                triangles.extend((2..f.len()).map(|i| [f[0], f[i - 1], f[i]]));
            }
            _ => {}
        }
    }
    let low = vertices.iter().map(|v| v.z).fold(f32::INFINITY, f32::min);
    let corners: Vec<[Vec3; 3]> = triangles.iter().map(|t| t.map(|i| vertices[i] - Vec3::Z * low)).collect();
    Mesh::from_soup(&corners).unwrap()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (reference, models) = args.split_first().expect("usage: towers <reference.gcode> <model.obj>...");
    let (mut config, _) = files::from_gcode(BufReader::new(File::open(reference).unwrap())).unwrap();
    // The volumes in G-code are multiplied already.
    let multiplier = rslicer_config::OptionId::from_key("flush_multiplier").unwrap();
    config.set_text(multiplier, "1,1,1,1,1").unwrap();
    let objects = models.iter().enumerate().map(|(i, path)| {
        let mut object = Object { parts: vec![Part::new(read_model(path))].into(), ..Object::default() };
        object.instances = vec![DAffine3::from_translation(DVec3::new(100.0 + 50.0 * i as f64, 120.0, 0.0))];
        if i > 0 {
            let extruder = rslicer_config::OptionId::from_key("extruder").unwrap();
            std::sync::Arc::make_mut(&mut object.config).set_text(extruder, &(i + 1).to_string()).unwrap();
        }
        object
    });
    let snapshot = Snapshot { objects: objects.collect(), config: config.into(), ..Snapshot::default() };
    let session = Session::new(Keep::Nothing);
    let slicing = session.start(snapshot.clone(), Step::Tools, std::sync::Arc::new(Quiet)).wait();
    let slicing = slicing.unwrap_or_else(|e| panic!("{e}"));
    let plan = slicing.tools.as_ref().unwrap();
    let copies = slicing.plate.objects.iter().map(|o| o.copies.len());
    let objects: Vec<tools::Object> = (slicing.objects.iter().zip(copies))
        .map(|(o, copies)| tools::Object { context: &o.context, layers: &o.layers, copies })
        .collect();
    let request = Request {
        maps_filaments: slicing.plate.is_bambu,
        ..Request::new(&slicing.plate.print, &objects, &snapshot.custom_gcode)
    };
    let started = std::time::Instant::now();
    let tower = Tower::new(&request, plan, &[]).unwrap();
    let time = started.elapsed();

    let mut ours = Seen::default();
    for (l, layer) in plan.passes[0].layers.iter().enumerate() {
        for (v, visit) in layer.visits.iter().enumerate() {
            let tool = visit.filament.index();
            ours.enter(layer.z, tool);
            let Some(stop) = tower.as_ref().and_then(|t| t.stop(l, v)) else { continue };
            let z = tower.as_ref().unwrap().layers[l].as_ref().unwrap().z;
            let old = visit.change.map_or(tool, |c| c.from.index());
            stop.before.iter().for_each(|s| read_script(&mut ours, s, z, old));
            stop.after.iter().for_each(|s| read_script(&mut ours, s, z, tool));
        }
    }
    let theirs = read_reference(&read_to_string(reference).unwrap());
    theirs.print("reference");
    ours.print("rslicer  ");
    let apart: Vec<_> = (theirs.layers.iter())
        .filter(|(z, order)| ours.layers.get(z).is_none_or(|o| o != *order))
        .map(|(z, order)| format!("{z}: {order:?} {:?}", ours.layers.get(z)))
        .collect();
    println!(
        "{} of {} layers in another order {:?}",
        apart.len(),
        theirs.layers.len(),
        apart.iter().take(4).collect::<Vec<_>>()
    );
    let stats = &plan.stats;
    println!("flushes {} of {:.0} mm3, in {time:?}", stats.flushes, stats.volume());
    if let Some(tower) = &tower {
        let height = plan.passes[0].layers.last().unwrap().z;
        let layer_height = plan.passes[0].layers[1].height;
        let filaments = plan.filaments.clone();
        let maps_filaments = request.maps_filaments;
        let expected = Expected { filaments, height, layer_height, maps_filaments };
        let shape = estimate(&slicing.plate.print, &expected).unwrap().unwrap();
        println!(
            "box {:.2} x {:.2}, estimated {:.2} x {:.2}; {} ops",
            tower.shape.width,
            tower.shape.depth,
            shape.width,
            shape.depth,
            tower
                .layers
                .iter()
                .flatten()
                .flat_map(|l| l.stops.iter().flatten())
                .flat_map(|s| s.before.iter().chain(&s.after))
                .map(|s| s.ops.len())
                .sum::<usize>()
        );
    }
    if let Ok(path) = std::env::var("DUMP") {
        let mut svg = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 260 260\">");
        for (name, seen) in [("theirs", &theirs), ("ours", &ours)] {
            for (z, a, b) in &seen.lines {
                svg += &format!(
                    "<line class=\"{name}\" data-z=\"{z:.2}\" x1=\"{:.3}\" y1=\"{:.3}\" x2=\"{:.3}\" y2=\"{:.3}\"/>\n",
                    a.x, a.y, b.x, b.y
                );
            }
        }
        std::fs::write(path, svg + "</svg>").unwrap();
    }
}
