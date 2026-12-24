//! Compares the slice step with the reference: slices <model.obj> <settings.gcode> <object-1-slices.txt> [marks.txt]
//!
//! The settings are those at the end of a G-code file, and the slices come from `tools/oracle/dump.sh`. The marks
//! have the same format, with support enforcers as region 0 and blockers as region 1. See [`read_model`] for the model.

use std::fs::{File, read_to_string};
use std::io::BufReader;
use std::sync::Arc;
use std::time::Instant;

use rslicer_config::{DynamicConfig, OptionId, files};
use rslicer_engine::{Object, Part, PartKind, Range, Snapshot, slice};
use rslicer_geometry::glam::{DAffine3, Vec3};
use rslicer_geometry::{Area, AreaOps, MultiPolygon, Point, Polygon, UNITS_PER_MM};
use rslicer_mesh::Mesh;
use rslicer_print::{Job, Knot};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let ([model, settings, reference] | [model, settings, reference, _]) = &args[..] else {
        eprintln!("usage: slices <model.obj> <settings.gcode> <object-1-slices.txt> [marks.txt]");
        std::process::exit(2);
    };
    let (config, _) = files::from_gcode(BufReader::new(File::open(settings).unwrap())).unwrap();
    let object = read_model(&read_to_string(model).unwrap());
    let maps_filaments =
        config.text(rslicer_config::keys::PRINTER_MODEL).is_some_and(|m| m.starts_with("Bambu Lab"));
    let snapshot =
        Snapshot { config: config.into(), maps_filaments, objects: vec![object], ..Snapshot::default() };

    let started = Instant::now();
    let (plate, problems) = rslicer_engine::check(&snapshot).unwrap_or_else(|p| panic!("{p:?}"));
    let checked = started.elapsed();
    let sliced = slice::slice(&Job::default(), &plate, &plate.objects[0]).unwrap();
    let elapsed = started.elapsed();
    for p in &problems {
        let kind = if p.is_error() { "error" } else { "warning" };
        println!("{kind}: {} ({:?}, checked in {checked:?})", p.reason, p.setting);
    }

    let expected = read_dump(&read_to_string(reference).unwrap());
    let layers = sliced.context.plan.layers();
    let mut heights = 0.0f64;
    let mut worst = [(0.0f64, 0); 2];
    let mut total = [0.0; 2];
    let mut whole = 0.0;
    let mut apart = Vec::new();
    for (i, (ours, theirs)) in layers.iter().zip(&expected).enumerate() {
        for (a, b) in [(ours.print_z, theirs.z[0]), (ours.height, theirs.z[1]), (ours.slice_z, theirs.z[2])] {
            heights = heights.max((a - b).abs());
        }
        let id = rslicer_print::LayerId::from_index(i);
        if std::env::var("LAYER").is_ok_and(|l| l == i.to_string()) {
            let ours: Vec<f64> = sliced.outlines[id].regions().map(|(_, a)| a.area() / mm2()).collect();
            let layer = theirs;
            let theirs: Vec<f64> = theirs.regions.iter().map(|a| a.area() / mm2()).collect();
            for (r, area) in sliced.outlines[id].regions() {
                for part in area.xor(&layer.regions[r.index()]).iter().filter(|p| p.area() / mm2() > 0.05) {
                    let bounds = part.bounds();
                    println!(
                        "region {}: {:.3} mm2 at {:?} - {:?}",
                        r.index(),
                        part.area() / mm2(),
                        bounds.min.to_mm(),
                        bounds.max.to_mm()
                    );
                }
            }
            println!("areas of regions: ours {ours:.3?}, theirs {theirs:.3?}");
        }
        let islands = difference(sliced.islands[id].areas(), &theirs.islands);
        let regions = sliced.outlines[id].regions().map(|(r, area)| {
            theirs.regions.get(r.index()).map_or(area.area(), |t| difference(&area, t)) / mm2()
        });
        whole += theirs.islands.area() / mm2();
        let regions: f64 = regions.sum();
        if regions > 0.1 {
            apart.push(format!("{i}: {regions:.2}"));
        }
        for (k, difference) in [islands / mm2(), regions].into_iter().enumerate() {
            total[k] += difference;
            if difference > worst[k].0 {
                worst[k] = (difference, i);
            }
        }
    }
    if !apart.is_empty() {
        println!("mm2 apart by layer: {}", apart.join(", "));
    }
    let points: usize = sliced.outlines.iter().map(|(_, l)| l.all().points().len()).sum();
    println!("layers {} / {}, heights within {heights:.6} mm, {points} points", layers.len(), expected.len());
    for (name, k) in [("islands", 0), ("regions", 1)] {
        let (area, layer) = worst[k];
        println!("{name}: {:.5}% apart, worst {area:.4} mm2 on layer {layer}", 100.0 * total[k] / whole);
    }
    if let Some(marks) = args.get(3) {
        let theirs = read_dump(&read_to_string(marks).unwrap());
        let object = &plate.objects[0];
        let ours = slice::support_marks(&Job::default(), &sliced.context, object).unwrap();
        for (k, ours) in [&ours.enforcers, &ours.blockers].into_iter().enumerate() {
            let of = |i: usize| ours.get(i).cloned().unwrap_or_default();
            let apart: Vec<f64> =
                theirs.iter().enumerate().map(|(i, t)| difference(&of(i), &t.regions[k]) / mm2()).collect();
            let whole: f64 = theirs.iter().map(|t| t.regions[k].area() / mm2()).sum();
            let worst = apart.iter().copied().fold(0.0, f64::max);
            println!(
                "{}: {:.4} of {whole:.2} mm2 apart, worst {worst:.4}",
                ["enforcers", "blockers"][k],
                apart.iter().sum::<f64>()
            );
        }
    }
    println!("{:.1} ms", elapsed.as_secs_f64() * 1e3);
}

fn mm2() -> f64 {
    UNITS_PER_MM * UNITS_PER_MM
}

fn difference(a: &(impl Area + ?Sized), b: &MultiPolygon) -> f64 {
    a.xor(b).area()
}

/// Reads an OBJ file with a few additions: `o <kind>` starts a part, `c <key> <value>` overrides a setting of it,
/// `p <color|supports|fuzzy> <code>` paints the triangle before it as 3MF files do, and `r <from> <to> <key>=<value>...`
/// is a height range. `h <z> <height>...` are edited layer heights.
fn read_model(text: &str) -> Object {
    let mut vertices = Vec::new();
    let mut parts: Vec<(Part, Vec<[u32; 3]>)> = Vec::new();
    let mut ranges = Vec::new();
    let mut heights: Vec<Knot> = Vec::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some((kind, words)) = words.split_first() else { continue };
        match *kind {
            "o" => {
                let mut part = Part::new(Mesh::default());
                part.kind = match words.first() {
                    Some(&"negative") => PartKind::Negative,
                    Some(&"modifier") => PartKind::Modifier,
                    Some(&"enforcer") => PartKind::SupportEnforcer,
                    Some(&"blocker") => PartKind::SupportBlocker,
                    _ => PartKind::Solid,
                };
                parts.push((part, Vec::new()));
            }
            "c" => set(&mut parts.last_mut().unwrap().0.config, words[0], words[1]),
            "r" => {
                let [from, to] = [0, 1].map(|i: usize| words[i].parse().unwrap());
                let mut config = Default::default();
                for option in &words[2..] {
                    let (key, value) = option.split_once('=').unwrap();
                    set(&mut config, key, value);
                }
                ranges.push(Range { from, to, config });
            }
            "h" => {
                let numbers: Vec<f64> = words.iter().map(|w| w.parse().unwrap()).collect();
                heights = numbers.chunks(2).map(|k| Knot { z: k[0], height: k[1] }).collect();
            }
            "v" => {
                let v: Vec<f32> = words.iter().map(|w| w.parse().unwrap()).collect();
                vertices.push(Vec3::new(v[0], v[1], v[2]));
            }
            "f" => {
                let f: Vec<u32> =
                    words.iter().map(|w| w.split('/').next().unwrap().parse::<u32>().unwrap() - 1).collect();
                if parts.is_empty() {
                    parts.push((Part::new(Mesh::default()), Vec::new()));
                }
                parts.last_mut().unwrap().1.extend((2..f.len()).map(|i| [f[0], f[i - 1], f[i]]));
            }
            "p" => {
                let (part, triangles) = parts.last_mut().unwrap();
                let paint = match words[0] {
                    "color" => &mut part.colors,
                    "supports" => &mut part.supports,
                    _ => &mut part.fuzzy_skin,
                };
                Arc::make_mut(paint).set_hex(triangles.len() as u32 - 1, words[1]).unwrap();
            }
            _ => {}
        }
    }
    let build = |(mut part, triangles): (Part, Vec<[u32; 3]>)| {
        let corners: Vec<[Vec3; 3]> = triangles.iter().map(|t| t.map(|v| vertices[v as usize])).collect();
        part.mesh = Mesh::from_soup(&corners).unwrap().into();
        assert_eq!(part.mesh.triangles().len(), corners.len());
        part
    };
    let parts: Vec<Part> = parts.into_iter().map(build).collect();
    Object {
        parts: parts.into(),
        ranges: ranges.into(),
        heights: heights.into(),
        instances: vec![DAffine3::IDENTITY],
        ..Object::default()
    }
}

fn set(config: &mut Arc<DynamicConfig>, key: &str, value: &str) {
    Arc::make_mut(config).set_text(OptionId::from_key(key).unwrap(), value).unwrap();
}

#[derive(Default)]
struct Layer {
    /// Top, height and slicing height.
    z: [f64; 3],
    islands: MultiPolygon,
    regions: Vec<MultiPolygon>,
}

fn read_dump(text: &str) -> Vec<Layer> {
    let mut layers: Vec<Layer> = Vec::new();
    let mut in_islands = false;
    let mut rings: Vec<Polygon> = Vec::new();
    let flush = |layers: &mut Vec<Layer>, in_islands: bool, rings: &mut Vec<Polygon>| {
        if let Some(layer) = layers.last_mut().filter(|_| !rings.is_empty()) {
            let area = if in_islands { &mut layer.islands } else { layer.regions.last_mut().unwrap() };
            area.push_rings(rings.iter().map(|r| &**r));
        }
        rings.clear();
    };
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next().unwrap_or_default() {
            "layer" => {
                flush(&mut layers, in_islands, &mut rings);
                let mut z = words.skip(1).map(|w| w.split('=').nth(1).unwrap().parse().unwrap());
                let z = [(); 3].map(|()| z.next().unwrap());
                layers.push(Layer { z, ..Layer::default() });
            }
            "islands" => {
                flush(&mut layers, in_islands, &mut rings);
                in_islands = true;
            }
            "region" => {
                flush(&mut layers, in_islands, &mut rings);
                in_islands = false;
                layers.last_mut().unwrap().regions.push(MultiPolygon::new());
            }
            kind @ ("contour" | "hole") => {
                if kind == "contour" {
                    flush(&mut layers, in_islands, &mut rings);
                }
                rings.push(
                    words
                        .map(|w| {
                            let (x, y) = w.split_once(',').unwrap();
                            let units = |t: &str| (t.parse::<f64>().unwrap() * UNITS_PER_MM).round() as i32;
                            Point::new(units(x), units(y))
                        })
                        .collect(),
                );
            }
            _ => {}
        }
    }
    flush(&mut layers, in_islands, &mut rings);
    layers
}
