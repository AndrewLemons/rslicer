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
    RegionContext, Role, SlicingParams, Tools,
};

/// A line as printed.
pub struct Line {
    pub role: Role,
    pub width: f64,
    pub height: f64,
    /// In mm³ per mm.
    pub flow: f64,
    pub points: Vec<Point>,
}

#[derive(Default)]
pub struct Layer {
    pub z: f64,
    pub height: f64,
    pub islands: MultiPolygon,
    pub lines: Vec<Line>,
}

pub struct Case {
    pub object: ObjectContext,
    pub islands: Layered<IslandLayer>,
    pub outlines: Layered<RegionAreas>,
    pub support: Vec<Layer>,
    /// Skirt and brims.
    pub first_layer: Vec<Line>,
}

impl Case {
    pub fn load(dir: &Path) -> Result<Self> {
        let gcode = fs::File::open(dir.join("reference/plate_1.gcode"))?;
        let (config, _) = files::from_gcode(BufReader::new(gcode))?;
        let stage = |name: &str| fs::read_to_string(dir.join("stages").join(name));
        let layers = read(&stage("object0-1-slices.txt")?)?;
        let object = context(&config, &layers)?;
        let areas = || layers.iter().map(|l| &l.islands);
        Ok(Self {
            object,
            islands: areas().map(|a| IslandLayer::new(a.clone())).collect(),
            outlines: areas().map(|a| RegionAreas::from_regions([a.iter()])).collect(),
            support: read(&stage("object0-8-support.txt").unwrap_or_default())?,
            first_layer: read(&format!("layer z=0 h=0\n{}", stage("10-skirt-brim.txt").unwrap_or_default()))?
                .into_iter()
                .flat_map(|l| l.lines)
                .collect(),
        })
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

fn read(text: &str) -> Result<Vec<Layer>> {
    let mut layers: Vec<Layer> = Vec::new();
    let mut in_islands = false;
    let mut open: Option<ExPolygon> = None;
    let close = |open: &mut Option<ExPolygon>, layers: &mut Vec<Layer>| {
        if let (Some(area), Some(layer)) = (open.take(), layers.last_mut()) {
            layer.islands.push(area.as_ref());
        }
    };
    for line in text.lines() {
        let line = line.trim_start();
        let word = line.strip_prefix("support ").unwrap_or(line);
        let value = |key: &str| {
            let word = word.split(": ").next()?.split_whitespace().find_map(|w| w.strip_prefix(key))?;
            word.parse::<f64>().ok()
        };
        if let Some(rest) = word.strip_prefix("hole ") {
            if let Some(area) = &mut open {
                area.push_hole(&Polygon::new(points(rest)));
            }
            continue;
        }
        close(&mut open, &mut layers);
        if let Some(rest) = word.strip_prefix("contour ") {
            open = in_islands.then(|| ExPolygon::new(Polygon::new(points(rest))));
        } else if let Some(rest) = word.strip_prefix("path ") {
            let (head, tail) = rest.split_once(": ").context("no points")?;
            let role = &head[..head.find(" w=").context("no width")?];
            layers.last_mut().context("a path before the first layer")?.lines.push(Line {
                role: Role::from_name(role).with_context(|| role.to_owned())?,
                width: value("w=").unwrap_or(0.0),
                height: value("h=").unwrap_or(0.0),
                flow: value("mm3/mm=").unwrap_or(0.0),
                points: points(tail),
            });
        } else {
            if word.starts_with("layer ") {
                let (z, height) = (value("z=").context("no z")?, value("h=").context("no height")?);
                layers.push(Layer { z, height, ..Layer::default() });
            }
            in_islands = word == "islands";
        }
    }
    close(&mut open, &mut layers);
    Ok(layers)
}
