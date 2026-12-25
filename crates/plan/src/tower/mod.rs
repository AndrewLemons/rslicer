//! The prime tower: where a filament gets ready to print after a change.
//!
//! There is one design for all printers. What differs is what happens around a change:
//!
//! * Bambu Lab printers flush the old filament elsewhere, so the tower only primes the nozzle. A nozzle that will have
//!   a rest first pushes out some filament. Filaments that do not stick to each other get blocks of their own.
//! * Printers with a filament changer (and one hotend) shape the tip of the old filament, pull it out, push the new one
//!   in and flush the hotend, all with moves on the tower.
//! * Tool changers only prime, and may push out some of the old filament before.
//!
//! [`Tower::new`] makes it from a [`ToolPlan`], and [`estimate`] tells its size before anything is sliced. A
//! [`TowerLayer`] has a [`Stop`] for each [`Visit`](crate::tools::Visit) of the layer, with the moves before and after
//! the change. Everything between the two, that is retracting, the G-code for the change and getting back to the tower,
//! is up to [`sequence`](crate::sequence).
//!
//! Within a layer, the changes take rows of the tower's blocks one after the other (`layout`). One filament prints the
//! walls (`wall`) and loose fill for the rest.

mod clearance;
mod draw;
mod estimate;
mod layout;
mod pen;
mod place;
mod settings;
#[cfg(test)]
mod tests;
mod wall;

use rayon::prelude::*;
use rslicer_config::PrintConfig;
use rslicer_config::enums::WipeTowerWallType;
use rslicer_gcode::{Cmd, Op};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{AreaOps, Point, Polygon, Rect, Rotation};
use rslicer_print::{FilamentId, RegionId};

pub use clearance::Obstacle;
pub use estimate::{Expected, estimate};
pub use place::PlaceError;

use crate::tools::{Request, ToolPlan, Visit};
use draw::{After, Painter};
use layout::{Layout, Need, Row, Slot, Wanted, kind};
use pen::Placement;
use settings::{MOST_SIZE, Settings};

/// mm³ to wipe after each filament that is primed before the print.
// Orca: WipeTower2.cpp::WipeTower2::prime
const PRIMING_VOLUME: f64 = 20.0;
const MAX_PRIMING_WIDTH: f64 = 60.0;

/// Moves on the tower, in plate coordinates at the height of its layer.
///
/// The filament has to be ready at the start and is so at the end, unless a [`Stop`] says something else.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Script {
    pub start: Point,
    /// [`Cmd::Raw`] refers to `text`. See [`steps`](Self::steps).
    pub ops: Vec<Op>,
    pub text: String,
    /// Where to wipe when leaving: from the end back over the last line.
    pub wipe: Vec<Point>,
}

/// A step of a [`Script`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step<'a> {
    Cmd(Cmd),
    /// Commands without an effect on moves, for [`Layer::push_text`](rslicer_gcode::Layer::push_text).
    Text(&'a str),
}

impl Script {
    pub fn steps(&self) -> impl Iterator<Item = Step<'_>> {
        self.ops.iter().map(|op| match op.cmd() {
            Cmd::Raw { start, len, .. } => Step::Text(&self.text[start as usize..(start + len) as usize]),
            cmd => Step::Cmd(cmd),
        })
    }

    pub fn end(&self) -> Point {
        self.wipe.first().copied().unwrap_or(self.start)
    }
}

/// Waiting for a nozzle to heat up where it cannot drip on the tower.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wait {
    pub at: Point,
    pub celsius: i32,
}

/// What a filament does on the tower at the start of its visit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stop {
    /// Printed with the old filament, before it is changed.
    pub before: Option<Script>,
    /// `before` pulls the filament out, so it must not be retracted for the change. Neither is it retracted afterwards:
    /// `after` pushes in the new one.
    pub swaps: bool,
    /// Where to go for the change if there is nothing to print before it.
    pub change_at: Option<Point>,
    /// After the change, before going on to the tower.
    pub wait: Option<Wait>,
    /// Printed with the new filament. Without a change, there is only this.
    pub after: Option<Script>,
    /// The new filament has to stick to another kind of filament, which may need another temperature.
    pub is_interface: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TowerLayer {
    /// Height of the nozzle in mm. It is below that of the print if layers without changes are left out.
    pub z: f64,
    pub height: f64,
    /// One for each visit of the layer.
    pub stops: Vec<Option<Stop>>,
}

/// Moves with the last filament after the print, at a height in mm.
#[derive(Clone, Debug, PartialEq)]
pub struct Unload {
    pub z: f64,
    pub script: Script,
}

/// How much room the tower takes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    /// The first layer in plate coordinates, without and with the brim.
    pub outline: Polygon,
    pub footprint: Polygon,
    /// Radians.
    pub rotation: f64,
    /// mm. Width and depth are those of the box, without ribs and the like.
    pub height: f64,
    pub width: f64,
    pub depth: f64,
    pub brim: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tower {
    /// Parallel to the layers of the only pass of the plan. `None` where the tower has nothing to do.
    pub layers: Vec<Option<TowerLayer>>,
    /// Getting all filaments ready at the edge of the bed, in this order, before the print.
    pub priming: Vec<(FilamentId, Stop)>,
    pub unload: Option<Unload>,
    pub shape: Shape,
    /// mm³ of each filament.
    pub used: Vec<f64>,
    /// Layers without a change were to be left out, but then the toolhead would hit something beside the tower.
    pub kept_sparse: bool,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum TowerError {
    #[error("a prime tower {width:.1} mm wide is too narrow: it needs at least {min:.1} mm")]
    TooNarrow { width: f64, min: f64 },
    #[error("a layer of it would be {height:.2} mm high, which lines {line:.2} mm wide cannot fill")]
    LayerTooHigh { height: f64, line: f64 },
    #[error("it would be larger than any bed, or has far too much filament to push out")]
    TooLarge,
}

/// The visits that share a layer of the tower.
#[derive(Clone, Debug, Default)]
struct Shared {
    /// The layer that completes it.
    last: usize,
    /// (layer, visit) of each change.
    changes: Vec<(usize, usize)>,
}

fn wanted(settings: &Settings, plan: &ToolPlan, visit: &Visit, from: Option<&Visit>) -> Option<Wanted> {
    let change = visit.change?;
    let nozzle_before = from.map_or(visit.nozzle, |v| v.nozzle);
    let tool = |n: u8| plan.nozzles[usize::from(n)].tool;
    let mut wanted = Wanted {
        from: change.from,
        to: visit.filament,
        tools: [tool(nozzle_before), tool(visit.nozzle)],
        leaves_nozzle: nozzle_before != visit.nozzle,
        volume: f64::from(change.rest),
    };
    let to = &settings.filaments[visit.filament.index()];
    if settings.primes_only {
        wanted.volume = to.prime[kind(&wanted)];
    } else {
        wanted.volume = settings.prime_volume.unwrap_or(wanted.volume);
        if settings.handles_interfaces {
            wanted.volume += to.interface.volume;
        }
    }
    Some(wanted)
}

fn needs(settings: &Settings, plan: &ToolPlan) -> (Vec<Need>, Vec<Shared>) {
    let mut needs: Vec<Need> = vec![];
    let mut shared: Vec<Shared> = vec![];
    let Some(pass) = plan.passes.first() else { return (needs, shared) };
    let mut goes_on = false;
    let mut last: Option<&Visit> = None;
    for (l, layer) in pass.layers.iter().enumerate() {
        let Some(span) = layer.tower else {
            last = layer.visits.last().or(last);
            continue;
        };
        let Some(first) = layer.visits.first() else { continue };
        if !std::mem::replace(&mut goes_on, !span.is_end) {
            let start = if first.change.is_some() { last.unwrap_or(first) } else { first };
            needs.push(Need {
                z: span.z,
                height: span.height,
                filament: first.change.map_or(first.filament, |c| c.from),
                tool: plan.tool(start),
                changes: vec![],
            });
            shared.push(Shared::default());
        }
        let (Some(need), Some(shared)) = (needs.last_mut(), shared.last_mut()) else { continue };
        shared.last = l;
        for (v, visit) in layer.visits.iter().enumerate() {
            if let Some(wanted) = wanted(settings, plan, visit, last) {
                need.changes.push(wanted);
                shared.changes.push((l, v));
            }
            last = Some(visit);
        }
    }
    (needs, shared)
}

/// The settings of a tower for a request.
fn settings_for(request: &Request, plan: &ToolPlan) -> Settings {
    let tool = plan.visits().next().map_or(rslicer_print::ToolId(0), |v| plan.tool(v));
    let object = request.objects.first().map(|o| o.context);
    let region = object.and_then(|o| o.regions.get(RegionId(0).index()));
    let mut settings = Settings::new(
        request.config,
        request.tower_type(),
        tool,
        region.map_or([0.0; 2], |r| {
            [
                r.config.speed.inner_wall_speed.at(tool.index()),
                r.config.speed.sparse_infill_speed.at(tool.index()),
            ]
        }),
    );
    if let (Some(object), Some(region)) = (object, region)
        && settings.primes_only
        && object.config.surfaces.set_other_flow_ratios
    {
        settings.first_flow = region.config.flow.first_layer_flow_ratio;
    }
    settings
}

/// Where all nozzles can print: the tower is for each of them. Empty if the bed is unknown.
// Orca: Print.cpp::Print::get_extruder_shared_printable_polygon
pub fn shared_area(config: &PrintConfig) -> Polygon {
    let polygon = |points: &[DVec2]| -> Polygon {
        let mut out: Polygon = points.iter().map(|p| Point::from_mm(*p)).collect();
        out.make_ccw();
        out
    };
    let bed = polygon(&config.bed.printable_area);
    let mut shared = bed.merged();
    for own in config.bed.extruder_printable_area.iter().filter(|a| a.len() >= 3) {
        shared = shared.intersection(&polygon(own));
    }
    let largest = shared.iter().map(|part| part.contour()).max_by(|a, b| a.area().total_cmp(&b.area()));
    largest.map_or(bed, |ring| ring.iter().copied().collect())
}

impl Tower {
    /// Builds the tower that a plan needs, or none if it needs none.
    ///
    /// Layers without a change are only left out if the toolhead can go down to the tower beside all `obstacles`, which
    /// have to be everything on the plate.
    // Orca: Print.cpp::Print::_make_wipe_tower
    pub fn new(
        request: &Request,
        plan: &ToolPlan,
        obstacles: &[Obstacle],
    ) -> Result<Option<Self>, TowerError> {
        let settings = settings_for(request, plan);
        let tower = Self::build(request, plan, &settings)?;
        let is_clear = |tower: &Self| {
            let layers = plan.passes[0].layers.iter().zip(&tower.layers);
            let levels = layers.filter_map(|(print, tower)| Some([print.z, tower.as_ref()?.z]));
            let levels: Vec<_> = levels.collect();
            clearance::is_clear(request.config, &tower.shape.footprint, &levels, obstacles)
        };
        if !settings.skips_sparse || tower.as_ref().is_none_or(is_clear) {
            return Ok(tower);
        }
        let full = Self::build(request, plan, &Settings { skips_sparse: false, ..settings })?;
        Ok(full.map(|tower| Self { kept_sparse: true, ..tower }))
    }

    fn build(request: &Request, plan: &ToolPlan, settings: &Settings) -> Result<Option<Self>, TowerError> {
        let (needs, shared) = needs(settings, plan);
        if needs.is_empty() || settings.skips_sparse && needs.iter().all(|n| n.changes.is_empty()) {
            return Ok(None);
        }
        let printed = needs.iter().filter(|n| !(settings.skips_sparse && n.changes.is_empty()));
        let layout = arrange(settings, &needs, printed.map(|n| n.height).sum())?;
        let placement = placement(settings, &layout);
        let painter = Painter { settings, layout: &layout, placement };
        let layer_count = plan.passes[0].layers.len();
        let mut tower = Self {
            layers: vec![None; layer_count],
            priming: vec![],
            unload: None,
            shape: painter.shape(),
            used: vec![0.0; settings.filaments.len()],
            kept_sparse: false,
        };
        let bed = shared_area(request.config);
        // (layer, visit, stop) and what each filament takes, by row.
        type Printed = (Vec<(usize, usize, Stop)>, Vec<(FilamentId, f64)>);
        let print = |(index, row): (usize, &Row)| -> Printed {
            let shared = &shared[row.need];
            let mut used = vec![];
            if row.changes.is_empty() {
                let mut pen = painter.pen(row, row.filament);
                painter.finish(&mut pen, index, row, After::Start);
                used.push((row.filament, pen.volume));
                let stop = Stop { after: pen.finish(), ..Stop::default() };
                return (vec![(shared.last, 0, stop)], used);
            }
            let stop = |(i, &(layer, visit)): (usize, &(usize, usize))| {
                let nozzle = request.regroups.then(|| plan.passes[0].layers[layer].visits[visit].nozzle);
                (layer, visit, painter.stop((index, row), i, nozzle, request, &bed, &mut used))
            };
            (shared.changes.iter().enumerate().map(stop).collect(), used)
        };
        let printed: Vec<Printed> = layout.rows.par_iter().enumerate().map(print).collect();
        for (row, (stops, used)) in layout.rows.iter().zip(printed) {
            used.iter().for_each(|(filament, volume)| tower.used[filament.index()] += volume);
            for (layer, visit, stop) in stops {
                let visits = plan.passes[0].layers[layer].visits.len();
                let layer = tower.layers[layer].get_or_insert_with(|| TowerLayer {
                    z: row.z,
                    height: row.height,
                    stops: vec![None; visits],
                });
                layer.stops[visit] = Some(stop);
            }
        }
        if settings.primes_first {
            tower.priming = prime(settings, plan, &bed, &mut tower.used)?;
        }
        tower.unload = painter.last_unload(plan, &mut tower.used);
        Ok(Some(tower))
    }

    /// The area that priming takes, without the space between filaments.
    pub fn primed_area(&self) -> Rect {
        let scripts = self.priming.iter().flat_map(|(_, stop)| stop.before.iter().chain(&stop.after));
        let points = scripts.flat_map(|script| {
            let moves = script.ops.iter().filter_map(|op| match op.cmd() {
                Cmd::Move { to, .. } => Some(to),
                _ => None,
            });
            std::iter::once(script.start).chain(moves)
        });
        Rect::from_points(points)
    }

    /// The moves for a visit of a layer.
    pub fn stop(&self, layer: usize, visit: usize) -> Option<&Stop> {
        self.layers.get(layer)?.as_ref()?.stops.get(visit)?.as_ref()
    }
}

/// Finds the size of the tower and the place for each change.
fn arrange(settings: &Settings, needs: &[Need], height: f64) -> Result<Layout, TowerError> {
    let min = 5.0 * settings.wipe_line().max(settings.parting_line());
    if !settings.width.is_finite() || settings.width < min {
        return Err(TowerError::TooNarrow { width: settings.width, min });
    }
    if settings.width > MOST_SIZE {
        return Err(TowerError::TooLarge);
    }
    Layout::new(settings, needs, height, |layout, row| {
        let painter = Painter { settings, layout, placement: placement(settings, layout) };
        let index = layout.rows.partition_point(|r| r.need < row.need);
        let after = row.walls_after.map_or(After::Start, After::Change);
        let mut pen = painter.pen(row, row.filament_after(row.walls_after));
        painter.finish(&mut pen, index, row, after);
        pen.volume
    })
}

/// The box of the tower starts at its position. If ribs stick out, their corner does.
// Orca: WipeTower.cpp::WipeTower::generate_new
fn placement(settings: &Settings, layout: &Layout) -> Placement {
    let mut placement = Placement {
        rotation: Rotation::new(settings.rotation),
        position: settings.position,
        offset: DVec2::ZERO,
    };
    if settings.wall == WipeTowerWallType::Rib
        && let Some(row) = layout.rows.first()
    {
        let painter = Painter { settings, layout, placement };
        placement.offset = -painter.outline(row).bounds().min.to_mm();
    }
    placement
}

impl Painter<'_> {
    fn shape(&self) -> Shape {
        let body = &self.layout.body;
        let Some(row) = self.layout.rows.first() else { return Shape::default() };
        let outline = self.outline(row);
        let (spacing, loops) = self.brim();
        // Up to the outside of the lines.
        let brim = loops as f64 * spacing + self.settings.line / 2.0;
        let outer = wall::brim(&outline, 1, brim).pop().unwrap_or_else(|| outline.clone());
        Shape {
            outline: self.placement.polygon(&outline),
            footprint: self.placement.polygon(&outer),
            rotation: self.settings.rotation,
            height: body.height,
            width: body.width,
            depth: body.depth,
            brim,
        }
    }

    fn stop(
        &self,
        (index, row): (usize, &Row),
        i: usize,
        nozzle: Option<u8>,
        request: &Request,
        bed: &Polygon,
        used: &mut Vec<(FilamentId, f64)>,
    ) -> Stop {
        let settings = self.settings;
        let change = &row.changes[i];
        let (from, to) = (change.wanted.from, change.wanted.to);
        let mut pen = self.pen(row, from);
        if i == 0 {
            self.finish(&mut pen, index, row, After::Start);
        }
        let is_interface = self.is_interface(row, change);
        let to_temperature = settings.filaments[to.index()].temperature[usize::from(!row.is_first)];
        let first_temperature =
            if is_interface { settings.filaments[to.index()].interface.temperature } else { to_temperature };
        let mut swaps = false;
        if settings.primes_only {
            if settings.ramming && change.wanted.leaves_nozzle {
                self.part(&mut pen, index, row, change, nozzle);
            }
        } else {
            swaps = settings.ramming && settings.hotend.is_some();
            if swaps && change.ram.is_none() {
                // There is nothing to push out, but the filament still has to come out over the tower.
                pen.hop(self.entry(index, row, change));
            }
            self.unload(&mut pen, index, row, change.ram.as_ref(), to_temperature);
        }
        used.push((from, pen.volume));
        let before = pen.finish();

        let entry = self.entry(index, row, change);
        let mut pen = self.pen(row, to);
        if swaps {
            self.load(&mut pen, entry);
        }
        self.wipe(&mut pen, index, row, change);
        self.finish(&mut pen, index, row, After::Change(i));
        if is_interface && !settings.cools_after_interfaces {
            pen.push(Cmd::Temperature {
                heater: rslicer_gcode::Heater::Nozzle,
                tool: Cmd::CURRENT_TOOL,
                celsius: to_temperature as f32,
                wait: false,
            });
        }
        used.push((to, pen.volume));
        let goes_there = request.config.tower.tool_change_on_wipe_tower || settings.hotend.is_some();
        Stop {
            swaps,
            change_at: (before.is_none() && goes_there && !settings.primes_only)
                .then(|| self.placement.apply(entry)),
            before,
            wait: settings.waits_beside.then(|| self.wait(row, entry, first_temperature, bed)).flatten(),
            after: pen.finish(),
            is_interface,
        }
    }

    /// A place beside the tower next to where a wipe starts.
    // Orca: WipeTower2.cpp::WipeTower2::toolchange_Change
    fn wait(&self, row: &Row, entry: DVec2, celsius: i32, bed: &Polygon) -> Option<Wait> {
        const GAPS: [f64; 2] = [0.5, 2.0];
        let outline = self.outline(row).bounds();
        let brim = if row.is_first { self.shape().brim } else { self.settings.line / 2.0 };
        let (min, max) = (outline.min.to_mm().x - brim, outline.max.to_mm().x + brim);
        let at = |x: f64| self.placement.apply(DVec2::new(x, entry.y));
        let fits = |x: f64| bed.is_empty() || bed.contains(at(x));
        let is_left = entry.x < self.layout.body.width / 2.0;
        let side = |is_left: bool, gap: f64| if is_left { min - gap } else { max + gap };
        let (close, far) = (side(is_left, GAPS[0]), side(is_left, GAPS[1]));
        let x = if fits(far) {
            far
        } else if fits(close) {
            // As far as the bed goes.
            let (mut on, mut off) = (close, far);
            for _ in 0..8 {
                let middle = (on + off) / 2.0;
                if fits(middle) { on = middle } else { off = middle }
            }
            on
        } else {
            Some(side(!is_left, GAPS[1])).filter(|x| fits(*x))?
        };
        Some(Wait { at: at(x), celsius })
    }

    /// Pulls out the last filament over the tower, at least at the height of the print.
    // Orca: WipeTower2.cpp::WipeTower2::generate
    fn last_unload(&self, plan: &ToolPlan, used: &mut [f64]) -> Option<Unload> {
        let settings = self.settings;
        settings.hotend.filter(|_| settings.ramming)?;
        let filament = plan.visits().last()?.filament;
        let row = self.layout.rows.last()?;
        let layers = &plan.passes[0].layers;
        let top = layers.last()?;
        // If the tower ends further down, the strand falls onto it. That is nothing against a thick tip of the filament,
        // which gets stuck when the next print loads it.
        let is_whole = top.tower.is_some() && !settings.skips_sparse;
        let z = if is_whole { row.z + row.height } else { top.z };
        let row = Row { z, is_first: false, ..row.clone() };
        let index = self.layout.rows.len();
        let ramming = settings.filaments[filament.index()].ramming.as_ref();
        let slot = ramming.map(|r| Slot {
            block: 0,
            start: 0.0,
            rows: (((row.depths[0] / (r.pitch * settings.spacing)) + 1e-6) as usize).max(1),
            pitch: (r.pitch * settings.spacing).min(row.depths[0]),
        });
        let mut pen = self.pen(&row, filament);
        if slot.is_none() {
            pen.describe(pen.stroke);
            pen.go(DVec2::new(settings.line, self.layout.span(&row, settings.line).start + settings.line));
        }
        self.unload(&mut pen, index, &row, slot.as_ref(), 0);
        used[filament.index()] += pen.volume;
        Some(Unload { z, script: pen.finish()? })
    }
}

/// Loads and wipes every filament once at the front of the bed, so that the first layer starts with a clean hotend.
// Orca: WipeTower2.cpp::WipeTower2::prime
fn prime(
    settings: &Settings,
    plan: &ToolPlan,
    bed: &Polygon,
    used: &mut [f64],
) -> Result<Vec<(FilamentId, Stop)>, TowerError> {
    // The first one of the print goes last.
    let mut order = plan.filaments.clone();
    order.sort_by_key(|f| Some(*f) == plan.first_filament());
    let bounds = bed.bounds();
    if !bounds.has_area() || order.is_empty() {
        return Ok(vec![]);
    }
    let size = bounds.size().to_mm();
    let is_round = bed.area() < 0.9 * bounds.size().as_f64().element_product();
    let share = if is_round { 0.5 } else { 0.9 };
    let width = (share * size.x / order.len() as f64).min(MAX_PRIMING_WIDTH);
    let height = plan.passes[0].layers.first().map_or(settings.nozzle / 2.0, |l| l.height);
    let corner = bounds.min.to_mm();
    let start = if is_round {
        corner + DVec2::new((size.x - width * order.len() as f64) / 2.0, 0.07 * size.y)
    } else {
        corner + DVec2::new(0.02 * size.x, 0.01 + settings.line / 2.0)
    };
    let settings = Settings { wall: WipeTowerWallType::Rectangle, ..settings.clone() };
    let settings = Settings { width, leaves_gaps: false, handles_interfaces: false, ..settings };
    let mut out = vec![];
    for (i, &filament) in order.iter().enumerate() {
        let next = order.get(i + 1).copied();
        // Like a layer of a tower with just this filament. What pulls it out goes behind the wipe.
        let wanted = Wanted {
            from: filament,
            to: next.unwrap_or(filament),
            tools: [rslicer_print::ToolId(0); 2],
            leaves_nozzle: false,
            volume: PRIMING_VOLUME,
        };
        let changes = vec![wanted];
        let need = Need { z: height, height, filament, tool: wanted.tools[0], changes };
        let layout = Layout::new(&settings, &[need], height, |_, _| 0.0)?;
        let position = start + DVec2::X * (i as f64 * width);
        let placement = Placement { rotation: Rotation::IDENTITY, position, offset: DVec2::ZERO };
        let painter = Painter { settings: &settings, layout: &layout, placement };
        let row = &layout.rows[0];
        let change = &row.changes[0];
        let mut pen = painter.pen(row, filament);
        painter.load(&mut pen, painter.entry(0, row, change));
        painter.wipe(&mut pen, 0, row, change);
        if let Some(next) = next {
            let celsius = settings.filaments[next.index()].temperature[0];
            painter.unload(&mut pen, 0, row, change.ram.as_ref(), celsius);
        }
        used[filament.index()] += pen.volume;
        out.push((filament, Stop { swaps: true, after: pen.finish(), ..Stop::default() }));
    }
    Ok(out)
}
