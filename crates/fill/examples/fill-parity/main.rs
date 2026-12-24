//! Compares the steps of this crate with the stage dumps of the reference. See `tools/oracle/README.md`.
//!
//! `cargo run --profile fast -p rslicer-fill --example fill-parity -- shells cube idler-mk4s`
//!
//! - `shells` compares the areas of each kind,
//! - `infill` compares the lines, made from the areas of the reference,
//! - `both` compares the lines made from our own areas.
//!
//! `VOLUMES=1` lists all layers.
//! `INNER=1` only looks at what is 0.6 mm or more from the edge, where no links run that join lines along walls.
//! `PIECES=12` lists what differs on a layer, `LINES=12` prints its lines.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context as _, Result};
use rayon::prelude::*;
use rslicer_geometry::{AreaOps, Cap, Join, MITER, Mesh, MultiPolygon, Path as Line, glam::Vec3, stroke};
use rslicer_print::{
    CancelToken, Job, LayerId, Layered, RegionId, Role, StrokeWidth, Surface, SurfaceKind, Surfaces, coverage,
};

mod dump;

use dump::Case;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let what = args.next().context("say what to compare")?;
    let filters: Vec<String> = args.collect();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.reference/cases");
    let mut dirs: Vec<_> = std::fs::read_dir(root)?.filter_map(|e| Some(e.ok()?.path())).collect();
    dirs.sort();
    for dir in dirs {
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !dir.join("stages/object0-6-ironing.txt").exists()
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
            "shells" => shells(&name, &case)?,
            "infill" => infill(&name, &case, false)?,
            "both" => infill(&name, &case, true)?,
            other => anyhow::bail!("cannot compare {other}"),
        }
    }
    Ok(())
}

fn job() -> Job {
    Job::new(CancelToken::default(), Arc::new(()))
}

/// The bounds of the object as a mesh, which is all of a cube.
struct Block([Vec3; 8]);

impl Block {
    fn new(case: &Case) -> Self {
        let (bounds, height) = (case.object.bounds, case.object.slicing.printed_height());
        Self(std::array::from_fn(|i| {
            let corner = bounds.corners()[i % 4].as_f64() / 1e5;
            corner.extend(if i < 4 { 0.0 } else { height }).as_vec3()
        }))
    }

    fn model(&self) -> rslicer_fill::Model<'_> {
        const TRIANGLES: [[u32; 3]; 12] = [
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [1, 2, 6],
            [1, 6, 5],
            [2, 3, 7],
            [2, 7, 6],
            [3, 0, 4],
            [3, 4, 7],
        ];
        rslicer_fill::Model { rotation: 0.0, mesh: Some(Mesh { vertices: &self.0, triangles: &TRIANGLES }) }
    }
}

/// For each kind: area in mm² in the reference and here, how much of it differs, and the layers with the most difference.
fn shells(name: &str, case: &Case) -> Result<()> {
    let out = rslicer_fill::shells(
        &job(),
        &case.object,
        &case.islands(),
        &case.outlines(),
        &case.walls(),
        &Block::new(case).model(),
    )?;
    println!("{name}");
    use SurfaceKind::*;
    for kind in [Top, Bottom, BottomBridge, Internal, InternalSolid, InternalBridge, Void] {
        let (mut theirs, mut ours, mut wrong) = (0.0, 0.0, 0.0);
        let mut worst: Vec<(f64, usize)> = Vec::new();
        for (i, layer) in case.layers.iter().enumerate() {
            let reference: MultiPolygon =
                layer.fill.iter().filter(|(k, ..)| *k == kind).flat_map(|(_, _, a)| a.iter()).collect();
            let surfaces = out.fill[LayerId::from_index(i)].region(RegionId(0));
            let own: MultiPolygon = surfaces.filter(|(s, _)| s.kind == kind).map(|(_, a)| a).collect();
            let off = reference.xor(&own).area() / 1e10;
            if std::env::var("PIECES").is_ok_and(|l| l == i.to_string()) && off > 0.01 {
                for (what, pieces) in
                    [("only here", own.difference(&reference)), ("missing", reference.difference(&own))]
                {
                    for piece in pieces.iter().filter(|p| p.area() > 1e8) {
                        let b = piece.bounds();
                        println!(
                            "    {kind:?} {what}: {:.4} mm² in {:?} {:?}, length {:.2}",
                            piece.area() / 1e10,
                            b.min.to_mm(),
                            b.max.to_mm(),
                            piece.contour().length() / 1e5
                        );
                    }
                }
            }
            theirs += reference.area() / 1e10;
            ours += own.area() / 1e10;
            wrong += off;
            worst.push((off, i));
        }
        if theirs + ours == 0.0 {
            continue;
        }
        worst.sort_by(|a, b| b.0.total_cmp(&a.0));
        let places: Vec<_> =
            worst.iter().take(4).filter(|w| w.0 > 0.01).map(|(a, l)| format!("{l}:{a:.2}")).collect();
        println!(
            "  {kind:14?} {theirs:10.2} {ours:10.2}  off {wrong:8.3} = {:6.2}%  {}",
            100.0 * wrong / theirs.max(1e-9),
            places.join(" ")
        );
    }
    Ok(())
}

fn surfaces(case: &Case) -> Layered<Surfaces> {
    let layer = |layer: &dump::Layer| {
        let mut out = Surfaces::new();
        for (kind, angle, areas) in &layer.fill {
            let bridge_angle = angle.map(|a| a as f32);
            let surface = Surface { bridge_angle, ..Surface::new(*kind, layer.height as f32) };
            areas.iter().for_each(|a| out.push(surface, a));
        }
        out.end_region();
        out
    };
    case.layers.iter().map(layer).collect()
}

/// For each role: volume in mm³ in the reference and here, how much of the covered area is covered by both, give or take
/// 0.05 mm, the number of lines in both, and the worst layers.
fn infill(name: &str, case: &Case, own_areas: bool) -> Result<()> {
    let (job, islands, walls) = (job(), case.islands(), case.walls());
    let block = Block::new(case);
    let model = block.model();
    let start = Instant::now();
    let own = rslicer_fill::shells(&job, &case.object, &islands, &case.outlines(), &walls, &model)?;
    let fill = if own_areas { own.fill } else { surfaces(case) };
    let shells = start.elapsed();
    let start = Instant::now();
    let out =
        rslicer_fill::infill(&job, &case.object, &islands, &own.exposed, &fill, &walls, &own.guides, &model)?;
    println!("{name}: shells {shells:.0?}, infill {:.0?}", start.elapsed());

    let forgiven = 5000.0;
    let inner = std::env::var_os("INNER").is_some();
    use Role::*;
    for role in
        [SparseInfill, SolidInfill, TopSurface, BottomSurface, Bridge, InternalBridge, GapFill, Ironing]
    {
        let layers: Vec<[f64; 7]> = (0..case.layers.len())
            .into_par_iter()
            .map(|i| {
                let theirs: Vec<_> = case.layers[i].lines.iter().filter(|l| l.role == role).collect();
                let paths = || out[LayerId::from_index(i)].paths().filter(|p| p.style().role == role);
                if theirs.is_empty() && paths().next().is_none() {
                    return [0.0; 7];
                }
                let volume = |l: &&dump::Line| Line::new(&l.points).length() / 1e5 * l.flow;
                let filled = case.layers[i].fill.iter().flat_map(|(_, _, a)| a.iter());
                let room = inner.then(|| filled.collect::<MultiPolygon>().snug().offset(-60_000.0));
                let clip = |area: MultiPolygon| match &room {
                    Some(room) => area.intersection(room),
                    None => area,
                };
                let their_area = |by: f64| -> MultiPolygon {
                    let parts: Vec<_> = theirs
                        .iter()
                        .map(|l| {
                            stroke([Line::new(&l.points)], 0.5 * l.width * 1e5 + by, Join::Square, Cap::Butt)
                        })
                        .collect();
                    clip(parts.merged())
                };
                let (theirs_area, own) =
                    (their_area(0.0), clip(coverage(paths().flat_map(|p| p.strokes(StrokeWidth::Line)))));
                let missing = theirs_area.difference(&own.offset_with(forgiven, MITER)).area();
                let extra = own.difference(&their_area(forgiven)).area();
                let ours: f64 =
                    paths().flat_map(|p| p.lines()).map(|l| l.segment.length() / 1e5 * l.flow).sum();
                if std::env::var("LINES").is_ok_and(|l| l == i.to_string()) {
                    for l in &theirs {
                        let p: Vec<_> = l.points.iter().map(|p| (p.x / 1000, p.y / 1000)).collect();
                        println!("    their {role:?} w={:.3} f={:.4} {p:?}", l.width, l.flow);
                    }
                    for l in paths() {
                        let p: Vec<_> = l.points().iter().map(|p| (p.x / 1000, p.y / 1000)).collect();
                        println!("    our {role:?} w={:.3} f={:.4} {p:?}", l.style().width, l.style().flow);
                    }
                }
                [
                    theirs.iter().map(volume).sum(),
                    ours,
                    missing,
                    extra,
                    theirs_area.area() + own.area(),
                    theirs.len() as f64,
                    paths().count() as f64,
                ]
            })
            .collect();
        let sum = |k: usize| layers.iter().map(|l| l[k]).sum::<f64>();
        if sum(4) == 0.0 {
            continue;
        }
        if std::env::var_os("VOLUMES").is_some() {
            for (i, l) in layers.iter().enumerate().filter(|(_, l)| l[4] > 0.0) {
                println!(
                    "    layer {i} {role:?} {:.2} {:.2} mm³, {} {} lines {:.5}",
                    l[0],
                    l[1],
                    l[5],
                    l[6],
                    1.0 - (l[2] + l[3]) / l[4]
                );
            }
        }
        let score = |l: &[f64; 7]| if l[4] > 0.0 { 1.0 - (l[2] + l[3]) / l[4] } else { 1.0 };
        let mut worst: Vec<usize> = (0..layers.len()).collect();
        worst.sort_by(|&a, &b| score(&layers[a]).total_cmp(&score(&layers[b])));
        let places: Vec<_> = worst
            .iter()
            .take(4)
            .map(|&l| (l, score(&layers[l])))
            .filter(|w| w.1 < 0.99)
            .map(|(l, s)| format!("{l}:{:.1}", 100.0 * s))
            .collect();
        println!(
            "  {:22} {:9.2} {:9.2} {:+6.2}%  covered {:6.2}%  {:5} {:5} lines  {}",
            role.name(),
            sum(0),
            sum(1),
            100.0 * (sum(1) / sum(0) - 1.0),
            100.0 * score(&[0.0, 0.0, sum(2), sum(3), sum(4), 0.0, 0.0]),
            sum(5),
            sum(6),
            places.join(" ")
        );
    }
    Ok(())
}
