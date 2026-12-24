//! Compares the slice step with the reference: slices <model.obj> <settings.gcode> <object-1-slices.txt>
//!
//! The settings are those at the end of a G-code file, and the slices come from `tools/oracle/dump.sh`. Every object in
//! the OBJ file (`o` line) becomes a part.

use std::fs::{File, read_to_string};
use std::io::BufReader;
use std::time::Instant;

use rslicer_config::files;
use rslicer_engine::{Object, Part, Plate, Snapshot, slice};
use rslicer_geometry::glam::{DAffine3, Vec3};
use rslicer_geometry::{Area, AreaOps, MultiPolygon, Point, Polygon, UNITS_PER_MM};
use rslicer_mesh::Mesh;
use rslicer_print::Job;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [model, settings, reference] = &args[..] else {
        eprintln!("usage: slices <model.obj> <settings.gcode> <object-1-slices.txt>");
        std::process::exit(2);
    };
    let (config, _) = files::from_gcode(BufReader::new(File::open(settings).unwrap())).unwrap();
    let parts: Vec<Part> = read_obj(&read_to_string(model).unwrap()).into_iter().map(Part::new).collect();
    let object = Object { parts: parts.into(), instances: vec![DAffine3::IDENTITY], ..Object::default() };
    let maps_filaments =
        config.text(rslicer_config::keys::PRINTER_MODEL).is_some_and(|m| m.starts_with("Bambu Lab"));
    let snapshot =
        Snapshot { config: config.into(), maps_filaments, objects: vec![object], ..Snapshot::default() };

    let started = Instant::now();
    let plate = Plate::new(&snapshot).unwrap_or_else(|p| panic!("{p:?}"));
    let sliced = slice::slice(&Job::default(), &plate, &plate.objects[0]).unwrap();
    let elapsed = started.elapsed();

    let expected = read_dump(&read_to_string(reference).unwrap());
    let layers = sliced.context.plan.layers();
    let mut heights = 0.0f64;
    let mut worst = [(0.0f64, 0); 2];
    let mut total = [0.0; 2];
    let mut whole = 0.0;
    for (i, (ours, theirs)) in layers.iter().zip(&expected).enumerate() {
        for (a, b) in [(ours.print_z, theirs.z[0]), (ours.height, theirs.z[1]), (ours.slice_z, theirs.z[2])] {
            heights = heights.max((a - b).abs());
        }
        let id = rslicer_print::LayerId::from_index(i);
        if std::env::var("LAYER").is_ok_and(|l| l == i.to_string()) {
            println!("ours {:?}\ntheirs {:?}", sliced.islands[id].areas(), theirs.islands);
        }
        let islands = difference(sliced.islands[id].areas(), &theirs.islands);
        let regions = sliced.outlines[id].regions().map(|(r, area)| {
            theirs.regions.get(r.index()).map_or(area.area(), |t| difference(&area, t)) / mm2()
        });
        whole += theirs.islands.area() / mm2();
        for (k, difference) in [islands / mm2(), regions.sum()].into_iter().enumerate() {
            total[k] += difference;
            if difference > worst[k].0 {
                worst[k] = (difference, i);
            }
        }
    }
    let points: usize = sliced.outlines.iter().map(|(_, l)| l.all().points().len()).sum();
    println!("layers {} / {}, heights within {heights:.6} mm, {points} points", layers.len(), expected.len());
    for (name, k) in [("islands", 0), ("regions", 1)] {
        let (area, layer) = worst[k];
        println!("{name}: {:.5}% apart, worst {area:.4} mm2 on layer {layer}", 100.0 * total[k] / whole);
    }
    println!("{:.1} ms", elapsed.as_secs_f64() * 1e3);
}

fn mm2() -> f64 {
    UNITS_PER_MM * UNITS_PER_MM
}

fn difference(a: &(impl Area + ?Sized), b: &MultiPolygon) -> f64 {
    a.xor(b).area()
}

fn read_obj(text: &str) -> Vec<Mesh> {
    let mut vertices = Vec::new();
    let mut parts: Vec<Vec<[Vec3; 3]>> = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("o") => parts.push(Vec::new()),
            Some("v") => {
                let v: Vec<f32> = words.map(|w| w.parse().unwrap()).collect();
                vertices.push(Vec3::new(v[0], v[1], v[2]));
            }
            Some("f") => {
                let f: Vec<usize> =
                    words.map(|w| w.split('/').next().unwrap().parse::<usize>().unwrap() - 1).collect();
                if parts.is_empty() {
                    parts.push(Vec::new());
                }
                let fan = (2..f.len()).map(|i| [vertices[f[0]], vertices[f[i - 1]], vertices[f[i]]]);
                parts.last_mut().unwrap().extend(fan);
            }
            _ => {}
        }
    }
    parts.iter().filter(|p| !p.is_empty()).map(|p| Mesh::from_soup(p).unwrap()).collect()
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
