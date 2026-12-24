//! Compares the steps of this crate with the stage dumps of the reference. See `tools/oracle/README.md`.
//!
//! `cargo run --profile fast -p rslicer-support --example support-parity -- areas support-grid raft`

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context as _, Result};
use rslicer_geometry::{AreaOps, Cap, Join, MultiPolygon, Point, Rect};
use rslicer_print::{CancelToken, Job, Role};
use rslicer_support::{PlacedObject, Plate, SupportInput};

mod dump;

use dump::Case;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let what = args.next().context("say what to compare")?;
    let filters: Vec<String> = args.collect();
    // Cases that are not in the corpus can be elsewhere, in the same layout.
    let root = std::env::var_os("CASES").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.reference/cases"),
        std::path::PathBuf::from,
    );
    let mut dirs: Vec<_> = std::fs::read_dir(root)?.filter_map(|e| Some(e.ok()?.path())).collect();
    dirs.sort();
    for dir in dirs {
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !dir.join("stages/object0-8-support.txt").exists()
            || !filters.iter().any(|f| name.contains(f.as_str()))
        {
            continue;
        }
        let case = match Case::load(&dir) {
            Ok(case) => case,
            Err(error) => {
                println!("{name}: {error:#}");
                continue;
            }
        };
        match what.as_str() {
            "adhesion" => adhesion(&name, &case)?,
            "areas" => areas(&name, &case)?,
            "lines" => lines(&name, &case)?,
            "quality" => quality(&name, &case)?,
            other => anyhow::bail!("cannot compare {other}"),
        }
    }
    Ok(())
}

fn job() -> Job {
    Job::new(CancelToken::default(), Arc::new(()))
}

fn input(case: &Case) -> SupportInput<'_> {
    SupportInput {
        islands: &case.islands,
        outlines: &case.outlines,
        enforcers: &[],
        blockers: &[],
        enforced_points: &[],
        bed: None,
    }
}

const MM2: f64 = 1e10;

/// Draws areas over each other, for looking at what differs: ours red, theirs blue, the object grey.
fn draw(path: &str, layers: [&MultiPolygon; 3]) -> Result<()> {
    use std::fmt::Write as _;
    let bounds = layers.iter().filter(|a| !a.is_empty()).fold(Rect::EMPTY, |r, a| r.union(a.bounds()));
    let (min, size) = (bounds.min.to_mm(), bounds.size().as_f64() / 1e5);
    let mut out = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='{} {} {} {}' width='1000'>",
        min.x, min.y, size.x, size.y
    );
    for (area, style) in layers.iter().zip(["#bbb", "#f008", "#00f8"]) {
        let mut d = String::new();
        for ring in area.rings() {
            for (i, p) in ring.iter().enumerate() {
                write!(d, "{}{:.3} {:.3}", if i == 0 { 'M' } else { 'L' }, p.to_mm().x, p.to_mm().y)?;
            }
            d.push('Z');
        }
        write!(out, "<path d='{d}' fill='{style}' fill-rule='evenodd'/>")?;
    }
    std::fs::write(path, out + "</svg>")?;
    Ok(())
}

/// What makes support good, for trees whose branches need not be where those of the reference are: it stands, stays clear of
/// the object, and carries the overhangs.
fn quality(name: &str, case: &Case) -> Result<()> {
    let stack = rslicer_support::plan(&job(), &case.object, &input(case))?;
    let ours: Vec<(f64, MultiPolygon)> = stack
        .layers()
        .into_iter()
        .map(|l| (l.print_z, l.slabs.iter().map(|s| &s.area).collect::<Vec<_>>().merged()))
        .collect();
    let theirs: Vec<(f64, MultiPolygon)> = case.support.iter().map(|l| (l.z, l.islands.clone())).collect();
    let layers = case.object.plan.layers();
    let nothing = MultiPolygon::new();
    println!(
        "{name}: floating mm², mm² inside of the object, share of steep overhangs above support, share of flat ones"
    );
    for (who, support) in [("ours", &ours), ("reference", &theirs)] {
        let at = |z: f64| support.iter().find(|l| (l.0 - z).abs() < 2e-3).map_or(&nothing, |l| &l.1);
        let (mut floating, mut inside) = (0.0, 0.0);
        let mut held = [[0.0; 2]; 2];
        for (i, layer) in layers.iter().enumerate() {
            let object = case.islands.as_slice()[i].areas();
            let area = at(layer.print_z);
            inside += area.intersection(&object.offset(-1000.0)).area() / MM2;
            if i > 0 {
                let mut below = vec![at(layers[i - 1].print_z)];
                below.extend((i.saturating_sub(4)..i).map(|j| case.islands.as_slice()[j].areas()));
                let below = below.merged();
                let alone = area.iter().filter(|a| a.area() > 0.05 * MM2 && !a.overlaps(&below));
                floating += alone.map(|a| a.area() / MM2).sum::<f64>();
            }
            let gap = (case.object.slicing.support_top.gap / layer.height).round() as usize + 1;
            if i > gap {
                let below = case.islands.as_slice()[i - 1].areas();
                for (kind, reach) in [1.8 * layer.height, 1.0].into_iter().enumerate() {
                    let steep = object.difference(&below.offset(reach * 1e5));
                    // Bridges count too: what matters is that both are measured alike.
                    held[kind][0] += steep.area() / MM2;
                    held[kind][1] +=
                        steep.intersection(&at(layers[i - gap].print_z).offset(0.5e5)).area() / MM2;
                }
            }
        }
        let share = |h: [f64; 2]| 100.0 * h[1] / h[0].max(1e-9);
        println!("  {who:9} {floating:8.2} {inside:8.3} {:6.1}% {:6.1}%", share(held[0]), share(held[1]));
    }
    Ok(())
}

fn cover(points: &[Point], width: f64) -> MultiPolygon {
    let path = rslicer_geometry::Path::new(points);
    let round = Join::Round { tolerance: 500.0 };
    rslicer_geometry::stroke([path], width * 5e4, round, Cap::Round { tolerance: 500.0 })
}

/// Volume and coverage of the lines, by role. `LAYER` picks a layer to look at closely.
fn lines(name: &str, case: &Case) -> Result<()> {
    let start = Instant::now();
    let ours = rslicer_support::support(&job(), &case.object, &input(case))?;
    let time = start.elapsed();
    println!("{name}: {} layers, {} in the reference, {time:.1?}", ours.len(), case.support.len());
    let chosen: Option<usize> = std::env::var("LAYER").ok().and_then(|l| l.parse().ok());
    for role in [Role::Support, Role::SupportInterface, Role::SupportTransition, Role::Ironing] {
        let (mut volumes, mut areas, mut worst) = ([0.0; 2], [0.0; 3], Vec::new());
        for (i, theirs) in case.support.iter().enumerate() {
            let own = ours.iter().find(|l| (l.print_z - theirs.z).abs() < 2e-3);
            let own: Vec<_> =
                own.iter().flat_map(|l| l.toolpaths.paths()).filter(|p| p.role() == role).collect();
            let their: Vec<_> = theirs.lines.iter().filter(|l| l.role == role).collect();
            let length = |points: &[Point]| rslicer_geometry::Path::new(points).length() / 1e5;
            let volume = [
                own.iter().map(|p| p.volume()).sum::<f64>(),
                their.iter().map(|l| length(&l.points) * l.flow).sum(),
            ];
            let covers = [
                own.iter().map(|p| cover(p.points(), p.style().width.into())).collect::<Vec<_>>().merged(),
                their.iter().map(|l| cover(&l.points, l.width)).collect::<Vec<_>>().merged(),
            ];
            let missing = covers[1].difference(&covers[0].offset(5000.0)).area() / MM2;
            let extra = covers[0].difference(&covers[1].offset(5000.0)).area() / MM2;
            for (sum, v) in volumes.iter_mut().zip(volume) {
                *sum += v;
            }
            for (sum, a) in areas.iter_mut().zip([covers[1].area() / MM2, missing, extra]) {
                *sum += a;
            }
            worst.push((missing + extra, i, volume, missing, extra));
            if chosen == Some(i) && !their.is_empty() {
                for (who, lines) in [
                    (
                        "ours",
                        own.iter()
                            .map(|p| (p.points(), p.style().width, p.style().height, p.style().flow))
                            .collect::<Vec<_>>(),
                    ),
                    (
                        "theirs",
                        their
                            .iter()
                            .map(|l| (&*l.points, l.width as f32, l.height as f32, l.flow as f32))
                            .collect(),
                    ),
                ] {
                    println!("  {who} {role:?}");
                    for (points, width, height, flow) in lines.iter().take(12) {
                        let shown: Vec<String> =
                            points.iter().take(4).map(|p| p.to_mm().to_string()).collect();
                        println!(
                            "    w {width:.3} h {height:.3} f {flow:.4} {:.2} mm: {}",
                            length(points),
                            shown.join(" ")
                        );
                    }
                }
                if let Ok(path) = std::env::var("SVG") {
                    draw(&path, [&theirs.islands, &covers[0], &covers[1]])?;
                }
            }
        }
        if volumes == [0.0; 2] {
            continue;
        }
        println!(
            "  {role:?}: {:.2} of {:.2} mm³ ({:+.2}%), {:.2}% missing, {:.2}% extra",
            volumes[0],
            volumes[1],
            100.0 * (volumes[0] / volumes[1] - 1.0),
            100.0 * areas[1] / areas[0],
            100.0 * areas[2] / areas[0]
        );
        worst.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, i, volume, missing, extra) in worst.iter().take(4).filter(|w| w.0 > 0.2) {
            println!(
                "    layer {i} at {:.3}: {:.3} {:.3} mm³, {missing:.2} mm² missing, {extra:.2} extra",
                case.support[*i].z, volume[0], volume[1]
            );
        }
    }
    Ok(())
}

/// Length, volume and coverage of skirt and brim, for plates with one object.
fn adhesion(name: &str, case: &Case) -> Result<()> {
    let bed = Rect::from_points(case.object.print.bed.printable_area.iter().map(|p| Point::from_mm(*p)));
    let objects = [PlacedObject {
        context: &case.object,
        islands: &case.islands,
        outlines: &case.outlines,
        support: &[],
        copies: &[bed.center() - case.object.bounds.center()],
        ears: &[],
        has_parts: false,
    }];
    let tower = MultiPolygon::new();
    let plate = Plate {
        print: &case.object.print,
        objects: &objects,
        tower: &tower,
        filaments: &[rslicer_print::FilamentId(0)],
    };
    let start = Instant::now();
    let ours = rslicer_support::adhesion(&job(), &plate)?;
    let time = start.elapsed();
    let skirts = ours.skirts.iter().flat_map(|s| s.loops.paths());
    let ours: Vec<_> = skirts.chain(ours.brims.iter().flat_map(|b| b.loops.paths())).collect();
    for role in [Role::Skirt, Role::Brim] {
        let own = ours.iter().filter(|p| p.role() == role);
        let their: Vec<_> = case.first_layer.iter().filter(|l| l.role == role).collect();
        let covers = [
            own.clone().map(|p| cover(p.points(), p.style().width.into())).collect::<Vec<_>>().merged(),
            their.iter().map(|l| cover(&l.points, l.width)).collect::<Vec<_>>().merged(),
        ];
        let length = |points: &[Point]| rslicer_geometry::Path::new(points).length() / 1e5;
        let volume: f64 = own.clone().map(|p| p.volume()).sum();
        let expected: f64 = their.iter().map(|l| length(&l.points) * l.flow).sum();
        if covers.iter().all(|c| c.is_empty()) {
            continue;
        }
        let mut shifted = covers[0].clone();
        shifted.translate(covers[1].bounds().center() - covers[0].bounds().center());
        let missed = covers[1].difference(&shifted).area() / covers[1].area();
        let extra = shifted.difference(&covers[1]).area() / covers[1].area();
        println!(
            "{name:20} {role:?}: {} of {} loops, {volume:.3} of {expected:.3} mm³ ({:+.2}%), {:.2}% missing, {:.2}% \
             extra, {time:.1?}",
            own.count(),
            their.len(),
            100.0 * (volume / expected - 1.0),
            100.0 * missed,
            100.0 * extra
        );
    }
    Ok(())
}

/// Layer heights, area and the area that differs.
fn areas(name: &str, case: &Case) -> Result<()> {
    let start = Instant::now();
    let stack = rslicer_support::plan(&job(), &case.object, &input(case))?;
    let time = start.elapsed();
    let ours: Vec<(f64, f64, MultiPolygon)> = stack
        .layers()
        .into_iter()
        .map(|l| (l.print_z, l.height, l.slabs.iter().map(|s| &s.area).collect::<Vec<_>>().merged()))
        .collect();
    let theirs: Vec<&dump::Layer> = case.support.iter().filter(|l| !l.islands.is_empty()).collect();
    println!("{name}: {} layers, {} in the reference, {time:.1?}", ours.len(), theirs.len());
    let (mut total, mut wrong, mut worst) = (0.0, 0.0, Vec::new());
    let nothing = MultiPolygon::new();
    for (i, layer) in theirs.iter().enumerate() {
        // Layers can be at other heights. Then take what is there.
        let middle = layer.z - layer.height / 2.0;
        let near = ours.iter().find(|l| (l.0 - layer.z).abs() < 2e-4);
        let near = near.or_else(|| ours.iter().find(|l| l.0 > middle && l.0 - l.1 <= middle));
        let (z, height, area) = near.map_or((0.0, 0.0, &nothing), |l| (l.0, l.1, &l.2));
        if (z - layer.z).abs() > 2e-4 {
            println!("  no layer at {:.4}", layer.z);
        } else if (height - layer.height).abs() > 2e-4 {
            println!("  height {height:.4} at {z:.4}, {:.4} in the reference", layer.height);
        }
        if std::env::var("LAYER").is_ok_and(|l| l == i.to_string()) {
            let object = case.object.plan.layers().partition_point(|l| l.print_z < layer.z - 1e-3);
            if let Ok(path) = std::env::var("SVG") {
                draw(&path, [case.islands.as_slice()[object].areas(), area, &layer.islands])?;
            }
            for (what, pieces) in
                [("only here", area.difference(&layer.islands)), ("missing", layer.islands.difference(area))]
            {
                for piece in pieces.iter().filter(|p| p.area() > 0.02 * MM2) {
                    let bounds = piece.bounds();
                    println!(
                        "  {what}: {:.3} in {} {}",
                        piece.area() / MM2,
                        bounds.min.to_mm(),
                        bounds.max.to_mm()
                    );
                }
            }
        }
        let off = area.xor(&layer.islands).area() / MM2;
        total += layer.islands.area() / MM2 * layer.height;
        wrong += off * layer.height;
        worst.push((off, i, area.area() / MM2, layer.islands.area() / MM2));
    }
    for (z, height, _) in ours.iter().filter(|l| theirs.iter().all(|t| (t.z - l.0).abs() >= 2e-4)) {
        println!("  extra layer at {z:.4}, height {height:.4}");
    }
    let own: f64 = ours.iter().map(|l| l.2.area() / MM2 * l.1).sum();
    if let Some(step) = std::env::var("TABLE").ok().and_then(|s| s.parse().ok()) {
        for (_, i, own, their) in worst.iter().step_by(step) {
            println!("  layer {i}: {own:.1} {their:.1}");
        }
    }
    worst.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!(
        "  volume {own:.1} mm³, {total:.1} in the reference, {:.2}% differs",
        100.0 * wrong / total.max(1e-9)
    );
    for (off, i, own, their) in worst.iter().take(5).filter(|w| w.0 > 0.05) {
        println!("  layer {i} at {:.3}: {own:.2} {their:.2}, {off:.3} differs", theirs[*i].z);
    }
    Ok(())
}
