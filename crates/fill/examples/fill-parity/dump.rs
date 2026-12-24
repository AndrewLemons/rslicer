//! Reads the stage dumps of `tools/oracle/dump.sh`.

use std::fs;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};
use rslicer_config::{Lookup, ObjectConfig, PrintConfig, RegionConfig, Settings, files};
use rslicer_geometry::{ExPolygon, MultiPolygon, Point, Polygon, Rect, glam::DVec2};
use rslicer_print::{
    HeightProfile, IslandLayer, Knot, LayerPlan, Layered, ObjectContext, ObjectId, PlanOptions, RegionAreas,
    RegionContext, Role, SlicingParams, SurfaceKind, Tools, WallAreas,
};

/// A line as printed.
pub struct Line {
    pub role: Role,
    pub width: f64,
    pub flow: f64,
    pub points: Vec<Point>,
}

#[derive(Default)]
pub struct Layer {
    pub z: f64,
    pub height: f64,
    pub islands: MultiPolygon,
    pub outline: MultiPolygon,
    pub walls: WallAreas,
    /// Kind, angle in radians, area.
    pub fill: Vec<(SurfaceKind, Option<f64>, MultiPolygon)>,
    pub lines: Vec<Line>,
}

pub struct Case {
    pub object: ObjectContext,
    pub layers: Vec<Layer>,
}

impl Case {
    pub fn load(dir: &Path) -> Result<Self> {
        let gcode = fs::File::open(dir.join("reference/plate_1.gcode"))?;
        let (config, _) = files::from_gcode(BufReader::new(gcode))?;
        let mut layers: Vec<Layer> = Vec::new();
        for stage in ["1-slices", "2-perimeters", "4-fill-surfaces", "6-ironing"] {
            read(&fs::read_to_string(dir.join(format!("stages/object0-{stage}.txt")))?, stage, &mut layers)?;
        }
        let object = context(&config, &layers)?;
        Ok(Self { object, layers })
    }

    pub fn islands(&self) -> Layered<IslandLayer> {
        self.layers.iter().map(|l| IslandLayer::new(l.islands.clone())).collect()
    }

    pub fn outlines(&self) -> Layered<RegionAreas> {
        self.layers.iter().map(|l| RegionAreas::from_regions([l.outline.iter()])).collect()
    }

    pub fn walls(&self) -> Layered<WallAreas> {
        self.layers.iter().map(|l| l.walls.clone()).collect()
    }
}

fn context(config: &impl Lookup, layers: &[Layer]) -> Result<ObjectContext> {
    let print = PrintConfig::from_lookup(config);
    let object = ObjectConfig::from_lookup(config);
    let region = RegionConfig::from_lookup(config);
    let tools = Tools::new(&print, false);
    let last = layers.last().context("no layers")?;
    let bottom = layers[0].z - layers[0].height;
    let slicing = SlicingParams::new(&print, &object, &tools, &[], last.z - bottom, 1.0)?;
    let mut z = 0.0;
    let mut knots = Vec::new();
    for layer in layers {
        knots.push(Knot { z, height: layer.height });
        z = layer.z - bottom;
        knots.push(Knot { z, height: layer.height });
    }
    let profile = HeightProfile::from_knots(knots, &slicing)
        .unwrap_or_else(|| HeightProfile::from_ranges(&slicing, &[]));
    let mut plan = LayerPlan::new(&slicing, &profile, PlanOptions::default())?;
    plan.truncate(layers.len());
    ensure!(plan.len() == layers.len(), "{} layers planned, {} dumped", plan.len(), layers.len());
    for ((_, a), b) in plan.iter().zip(layers) {
        ensure!(
            (a.height - b.height).abs() < 2e-3 && (a.print_z - b.z).abs() < 0.02,
            "{a:?} is not at {}",
            b.z
        );
    }
    let bounds =
        layers.iter().filter(|l| !l.islands.is_empty()).fold(Rect::EMPTY, |r, l| r.union(l.islands.bounds()));
    Ok(ObjectContext {
        id: ObjectId(0),
        print: Arc::new(print),
        config: Arc::new(object),
        regions: vec![RegionContext { config: Arc::new(region) }],
        tools: Arc::new(tools),
        slicing,
        plan: Arc::new(plan),
        bounds,
    })
}

fn points(text: &str) -> Vec<Point> {
    let pair = |t: &str| {
        let (x, y) = t.split_once(',')?;
        Some(Point::from_mm(DVec2::new(x.parse().ok()?, y.parse().ok()?)))
    };
    text.split_whitespace().filter_map(pair).collect()
}

fn read(text: &str, stage: &str, layers: &mut Vec<Layer>) -> Result<()> {
    enum Into {
        Islands,
        Outline,
        Fill,
        WithoutOverlap,
        Surface,
        Skip,
    }
    let mut into = Into::Skip;
    let mut open: Vec<ExPolygon> = Vec::new();
    let mut index = 0;
    let mut current: Option<usize> = None;
    let flush = |into: &Into, open: &mut Vec<ExPolygon>, layer: Option<usize>, layers: &mut Vec<Layer>| {
        let areas: MultiPolygon = open.iter().map(|a| a.as_ref()).collect();
        open.clear();
        let Some(layer) = layer.and_then(|i| layers.get_mut(i)) else { return };
        match into {
            Into::Islands => layer.islands = areas,
            Into::Outline => areas.iter().for_each(|a| layer.outline.push(a)),
            Into::Fill => layer.walls.fill = RegionAreas::from_regions([areas.iter()]),
            Into::WithoutOverlap => layer.walls.without_overlap = RegionAreas::from_regions([areas.iter()]),
            Into::Surface => {
                if let Some(last) = layer.fill.last_mut() {
                    last.2 = areas;
                }
            }
            Into::Skip => {}
        }
    };
    for line in text.lines() {
        let word = line.trim_start();
        if let Some(rest) = word.strip_prefix("contour ") {
            open.push(ExPolygon::new(Polygon::new(points(rest))));
            continue;
        }
        if let Some(rest) = word.strip_prefix("hole ") {
            let mut areas = open.pop().context("a hole without a contour")?;
            areas.push_hole(&Polygon::new(points(rest)));
            open.push(areas);
            continue;
        }
        if let Some(rest) = word.strip_prefix("path ") {
            let (head, tail) = rest.split_once(": ").context("no points")?;
            let at = head.find(" w=").context("no width")?;
            let value = |key: &str| {
                head.split_whitespace()
                    .find_map(|w| w.strip_prefix(key))
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(0.0)
            };
            if stage == "6-ironing"
                && let Some(layer) = current.and_then(|i| layers.get_mut(i))
            {
                layer.lines.push(Line {
                    role: Role::from_name(&head[..at]).with_context(|| head[..at].to_owned())?,
                    width: value("w="),
                    flow: value("mm3/mm="),
                    points: points(tail),
                });
            }
            continue;
        }
        flush(&into, &mut open, current, layers);
        into = Into::Skip;
        if word.starts_with("layer ") {
            let value = |key: &str| {
                word.split_whitespace().find_map(|w| w.strip_prefix(key)).and_then(|v| v.parse().ok())
            };
            if stage == "1-slices" {
                layers.push(Layer {
                    z: value("z=").context("no z")?,
                    height: value("h=").context("no height")?,
                    ..Layer::default()
                });
            }
            current = Some(index);
            index += 1;
        } else if word == "islands" {
            into = Into::Islands;
        } else if word.starts_with("slice ") {
            into = Into::Outline;
        } else if word == "fill area" {
            into = Into::Fill;
        } else if word == "fill area without overlap" {
            into = Into::WithoutOverlap;
        } else if let Some(rest) = word.strip_prefix("fill ") {
            let mut words = rest.split_whitespace();
            let kind = match words.next().context("no kind")? {
                "top" => SurfaceKind::Top,
                "bottom" => SurfaceKind::Bottom,
                "bottom_bridge" | "after_external_bridge" => SurfaceKind::BottomBridge,
                "internal" => SurfaceKind::Internal,
                "internal_solid" => SurfaceKind::InternalSolid,
                "internal_bridge" | "second_internal_bridge" => SurfaceKind::InternalBridge,
                "internal_void" => SurfaceKind::Void,
                other => anyhow::bail!("unknown surface {other}"),
            };
            let angle = words.next().and_then(|w| w.strip_prefix("angle=")).and_then(|a| a.parse().ok());
            if let Some(layer) = current.and_then(|i| layers.get_mut(i)) {
                layer.fill.push((kind, angle, MultiPolygon::new()));
            }
            into = Into::Surface;
        }
    }
    flush(&into, &mut open, current, layers);
    Ok(())
}
