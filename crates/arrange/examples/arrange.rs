//! Arranges made-up plates, draws the results and times them. Compare with OrcaSlicer through `tests/oracle/arrange.cpp`:
//!
//! ```sh
//! cargo run --profile fast -p rslicer-arrange --example arrange -- make out        # writes out/*.txt
//! cargo run --profile fast -p rslicer-arrange --example arrange -- run out/*.txt   # places, times, draws *.svg
//! tools/oracle/run.sh crates/arrange/tests/oracle/arrange.cpp out/parts.txt > out/parts.orca
//! cargo run --profile fast -p rslicer-arrange --example arrange -- draw out/parts.txt out/parts.orca
//! ```

use std::fmt::Write;
use std::time::Instant;

use rslicer_arrange::*;
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::*;

/// A job as text, which the C++ side reads as well. Lengths are in mm.
///
/// ```text
/// options <spacing or 0> <rotate 0|1> <by object 0|1>
/// bed x y x y ...
/// keepout x y ...
/// fixed <height> <filament> x y ...
/// item <height> <filament> x y ...
/// ```
struct Job {
    plate: Plate,
    items: Vec<Item>,
    options: Options,
}

/// As the profile of a Voron 2.4 has it.
const HEAD: Clearance = Clearance {
    radius: 65.0,
    nozzle_radius: 4.0,
    nozzle_height: 2.5,
    rod_height: 36.0,
    rod_distance: 32.5,
    lid_height: 140.0,
};

fn outline(points: Polygon) -> MultiPolygon {
    points.merged()
}

fn parse(text: &str) -> Job {
    let mut job = Job { plate: Plate::default(), items: Vec::new(), options: Options::default() };
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let kind = words.next().unwrap_or("");
        let v: Vec<f64> = words.map(|w| w.parse().unwrap()).collect();
        let polygon = |v: &[f64]| -> Polygon {
            v.as_chunks::<2>()
                .0
                .iter()
                .map(|&[x, y]| Point::from_mm(DVec2::new(x, y)))
                .collect::<Vec<_>>()
                .into()
        };
        let part = || Item {
            outline: outline(polygon(&v[2..])),
            height: v[0],
            filaments: vec![v[1] as u16],
            reach: 1.0,
            ..Item::default()
        };
        match kind {
            "options" => {
                job.options.spacing = (v[0] > 0.0).then_some(v[0]);
                job.options.rotate = v[1] != 0.0;
                if v[2] != 0.0 {
                    job.options.by_object = Some(HEAD);
                    job.options.edge_margin = 5.0;
                }
            }
            "bed" => job.plate.area = polygon(&v),
            "keepout" => {
                let area = outline(polygon(&v));
                job.plate.keep_outs.push(KeepOut { area, gap: 1.0, ..KeepOut::default() });
            }
            "fixed" => job.plate.fixed.push(Fixed { part: part(), offset: Vector::ZERO }),
            "item" => job.items.push(part()),
            _ => {}
        }
    }
    job
}

/// Placements as text: `plate rotation x y` per item, plate -1 for those left over.
fn parse_placements(text: &str) -> Vec<Option<Placement>> {
    text.lines()
        .filter_map(|l| {
            let v: Vec<f64> = l.split_whitespace().map_while(|w| w.parse().ok()).collect();
            let &[plate, rotation, x, y] = &v[..] else { return None };
            let offset = Vector::from_mm(DVec2::new(x, y));
            Some(
                (plate >= 0.0)
                    .then_some(Placement { plate: plate as usize, pose: Pose { rotation, offset } }),
            )
        })
        .collect()
}

fn draw(job: &Job, placements: &[Option<Placement>], towers: &[Option<Pose>]) -> (String, String) {
    let bed = job.plate.area.bounds();
    let size = bed.size().to_mm();
    let plates = placements.iter().flatten().map(|p| p.plate + 1).max().unwrap_or(1);
    let columns = plates.min(4);
    let mut svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='-5 -5 {} {}'><rect x='-5' y='-5' width='100%' height='100%' fill='white'/>\n",
        columns as f64 * (size.x + 10.0),
        plates.div_ceil(columns) as f64 * (size.y + 10.0)
    );
    let mut stats = String::new();
    for plate in 0..plates {
        let corner = DVec2::new((plate % columns) as f64, (plate / columns) as f64) * (size + 10.0);
        let mut path = |area: &MultiPolygon, fill: &str| {
            let mut d = String::new();
            for ring in area.rings() {
                for (i, p) in ring.iter().enumerate() {
                    let at = (*p - bed.min).to_mm();
                    let _ = write!(
                        d,
                        "{}{:.3} {:.3}",
                        if i == 0 { "M" } else { "L" },
                        corner.x + at.x,
                        corner.y + size.y - at.y
                    );
                }
                d.push('Z');
            }
            let _ = writeln!(
                svg,
                "<path d='{d}' fill='{fill}' stroke='#333' stroke-width='.3' fill-rule='evenodd'/>"
            );
        };
        path(&outline(job.plate.area.clone()), "#eee");
        job.plate.keep_outs.iter().for_each(|k| path(&k.area, "#e99"));
        job.plate
            .fixed
            .iter()
            .for_each(|f| path(&Pose { rotation: 0.0, offset: f.offset }.apply(&f.part.outline), "#999"));
        if let (Some(tower), Some(Some(pose))) = (&job.plate.tower, towers.get(plate)) {
            path(&pose.apply(&tower.outline), "#c6c");
        }
        let mut pile = Rect::EMPTY;
        let (mut count, mut area) = (0, 0.0);
        for (item, place) in job.items.iter().zip(placements) {
            let Some(place) = place.filter(|p| p.plate == plate) else { continue };
            let placed = place.pose.apply(&item.outline);
            path(&placed, ["#7ac", "#9c7", "#fb6", "#d88"][item.filaments[0] as usize % 4]);
            pile = pile.union(placed.bounds());
            count += 1;
            area += placed.area() / UNITS_PER_MM.powi(2);
        }
        let s = pile.size().to_mm();
        let _ = write!(stats, "  [{count} in {:.0}x{:.0}, {:.0}%]", s.x, s.y, 100.0 * area / (s.x * s.y));
    }
    svg.push_str("</svg>\n");
    let left = placements.iter().filter(|p| p.is_none()).count();
    (svg, format!("{plates} plates, {left} left over{stats}"))
}

/// Numbers that are the same on every run.
struct Random(u64);

impl Random {
    fn next(&mut self, low: f64, high: f64) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        low + (high - low) * ((self.0 >> 11) as f64 / (1u64 << 53) as f64)
    }
}

fn make(dir: &str) {
    let mm = UNITS_PER_MM;
    let rect = |x: f64, y: f64| Polygon::from(Rect::new(Point::ZERO, Point::from_mm(DVec2::new(x, y))));
    let square_bed = "bed 0 0 250 0 250 250 0 250\n";
    let line = |kind: &str, height: f64, filament: u32, p: &Polygon| {
        let points: String = p.iter().map(|p| format!(" {:.4} {:.4}", p.to_mm().x, p.to_mm().y)).collect();
        format!("{kind} {height:.1} {filament}{points}\n")
    };
    let write = |name: &str, text: String| std::fs::write(format!("{dir}/{name}.txt"), text).unwrap();
    std::fs::create_dir_all(dir).unwrap();

    let same = |p: &Polygon, n: usize, h: f64| (0..n).map(|_| line("item", h, 1, p)).collect::<String>();
    write("cubes9", format!("options 0 0 0\n{square_bed}{}", same(&rect(20.0, 20.0), 9, 20.0)));
    write("cubes100", format!("options 5 0 0\n{square_bed}{}", same(&rect(20.0, 20.0), 100, 20.0)));
    write(
        "discs60",
        format!("options 2 0 0\n{square_bed}{}", same(&Polygon::regular(15.0 * mm, 64), 60, 20.0)),
    );

    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut blob = |low: f64, high: f64| {
        let (a, b, turn) = (random.next(low, high), random.next(low, high), random.next(0.0, 3.0));
        let corners = random.next(3.0, 14.0) as usize;
        let mut p = Polygon::regular(mm, corners);
        p.iter_mut().for_each(|q| *q = Point::from_f64(q.as_f64() * DVec2::new(a, b) / 2.0));
        p.rotate(Rotation::new(turn));
        (p, 10.0 + (a * 7.0) % 40.0)
    };
    let mut parts = |n: usize, low: f64, high: f64| -> String {
        (0..n)
            .map(|i| {
                let (p, h) = blob(low, high);
                line("item", h, 1 + i as u32 % 2, &p)
            })
            .collect()
    };
    write("parts20", format!("options 0 0 0\n{square_bed}{}", parts(20, 15.0, 60.0)));
    let hundred = parts(100, 10.0, 60.0);
    write("parts100", format!("options 3 0 0\n{square_bed}{hundred}"));
    write("parts100r", format!("options 3 1 0\n{square_bed}{hundred}"));
    let keep = "keepout 0 0 18 0 18 28 0 28\nfixed 30 1 100 100 150 100 150 150 100 150\n";
    write("obstacles", format!("options 3 1 0\n{square_bed}{keep}{}", parts(40, 10.0, 40.0)));
    let round = Polygon::regular(125.0 * mm, 90);
    let bed: String = round.iter().map(|p| format!(" {:.4} {:.4}", p.to_mm().x, p.to_mm().y)).collect();
    write("round", format!("options 3 1 0\nbed{bed}\n{}", parts(30, 10.0, 50.0)));
    write("byobject", format!("options 0 0 1\n{square_bed}{}", parts(8, 15.0, 30.0)));
    let l = Polygon::from(
        [(0, 0), (50, 0), (50, 12), (12, 12), (12, 50), (0, 50)]
            .map(|(x, y)| Point::from_mm(DVec2::new(x.into(), y.into())))
            .to_vec(),
    );
    write("angles", format!("options 3 1 0\n{square_bed}{}", same(&l, 24, 20.0)));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("make") => make(&args[1]),
        Some("run") => {
            for path in &args[1..] {
                let job = parse(&std::fs::read_to_string(path).unwrap());
                let go = || {
                    arrange(
                        std::slice::from_ref(&job.plate),
                        Some(&Plate { fixed: vec![], ..job.plate.clone() }),
                        30,
                        &job.items,
                        &job.options,
                        Monitor::NONE,
                    )
                    .unwrap()
                };
                let mut best = f64::INFINITY;
                for _ in 0..3 {
                    let start = Instant::now();
                    go();
                    best = best.min(start.elapsed().as_secs_f64() * 1e3);
                }
                let result = go();
                let placements: Vec<_> = result.placements.iter().map(|p| p.ok()).collect();
                let (svg, stats) = draw(&job, &placements, &result.towers);
                std::fs::write(path.replace(".txt", ".svg"), svg).unwrap();
                println!("{path}: {best:.1} ms, {stats}");
            }
        }
        Some("draw") => {
            let job = parse(&std::fs::read_to_string(&args[1]).unwrap());
            let text = std::fs::read_to_string(&args[2]).unwrap();
            let (svg, stats) = draw(&job, &parse_placements(&text), &[]);
            std::fs::write(format!("{}.svg", args[2]), svg).unwrap();
            println!("{}: {}, {stats}", args[2], text.lines().find(|l| l.contains("ms")).unwrap_or(""));
        }
        _ => eprintln!("arrange make <dir> | run <job.txt>... | draw <job.txt> <placements>"),
    }
}
