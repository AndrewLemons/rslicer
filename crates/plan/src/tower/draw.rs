//! The lines of the tower and the moves around a change of filament.

use rslicer_config::enums::WipeTowerWallType;
use rslicer_gcode::{Cmd, Fan, Heater};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{AreaOps, UNITS_PER_MM};
use rslicer_print::FilamentId;

use super::layout::{Change, Layout, Row, Slot, kind};
use super::pen::{Flip, Pen, Placement, Stroke};
use super::settings::{Hotend, Settings, section};
use super::wall;

/// mm/s for lines on filament that they hardly stick to.
const CONTACT_SPEED: f64 = 20.0;
/// mm/s for leaving a nozzle over solid lines.
// Orca: WipeTower.cpp::WipeTower::ramming
const SOLID_PARTING_SPEED: f64 = 40.0;
/// A wipe starts slowly, as the filament is still under little pressure. Shares of the full speed by line, after which
/// each line is faster than the last by a bit, in mm/s.
// Orca: WipeTower.cpp::WipeTower::toolchange_wipe_new
const RAMP: [f64; 4] = [0.33, 0.375, 0.458, 0.875];
const RAMP_STEP: f64 = 50.0 / 60.0;
/// Lines over loose fill have at least the flow of a layer this high, or they would tear.
const MIN_BRIDGE_HEIGHT: f64 = 0.2;
/// Gaps in the wall are this many lines wide.
const GAP_LINES: f64 = 5.0;
/// mm of line that is smoothed at the start of a wipe, and the speeds for it in mm/s.
const IRONED: f64 = 3.0;
const IRON_SPEEDS: [f64; 2] = [10.0, 4.0];
/// How far the brim reaches up as a chamfer, in mm.
const CHAMFER: f64 = 3.0;
/// The pitch of solid fill under filament that dissolves, in lines.
const UNDER_SOLUBLE: f64 = 1.5;
/// mm of filament pulled out quickly first.
// Orca: WipeTower2.cpp::WipeTower2::toolchange_Unload
const QUICK_PULL: f64 = 15.0;
const PARK_SPEED: f64 = 2000.0 / 60.0;
/// mm/s while filament goes in or out.
const LOADING_TRAVEL: f64 = 50.0;
/// °C that the third multi-material unit is colder while ramming.
const COLD_RAMMING: i32 = 20;

pub(super) struct Painter<'a> {
    pub settings: &'a Settings,
    pub layout: &'a Layout,
    pub placement: Placement,
}

/// How a stop is printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum After {
    Start,
    Change(usize),
}

impl After {
    fn index(self) -> Option<usize> {
        match self {
            Self::Start => None,
            Self::Change(i) => Some(i),
        }
    }
}

fn shares(length: f64) -> [f64; 3] {
    [0.7 * length, 0.2 * length, 0.1 * length]
}

impl<'a> Painter<'a> {
    pub fn pen(&self, row: &Row, filament: FilamentId) -> Pen<'a> {
        let filament = &self.settings.filaments[filament.index()];
        let stroke = self.stroke(row, self.settings.line);
        Pen::new(self.placement, filament, stroke, self.settings.travel_speed, self.settings.arcs)
    }

    fn stroke(&self, row: &Row, width: f64) -> Stroke {
        Stroke { width, height: row.height, flow: if row.is_first { self.settings.first_flow } else { 1.0 } }
    }

    /// Lines that wipe have the flow of others times a factor, and are wider by as much.
    fn wipe_stroke(&self, row: &Row) -> Stroke {
        let (line, wide) = (self.settings.line, self.settings.wipe_line());
        let mut stroke = self.stroke(row, wide);
        stroke.flow *= section(line, row.height) * self.settings.flow / section(wide, row.height).max(1e-9);
        stroke
    }

    /// The flow for lines over loose fill.
    fn bridging(&self, stroke: Stroke) -> Stroke {
        let factor =
            section(stroke.width, MIN_BRIDGE_HEIGHT) / section(stroke.width, stroke.height).max(1e-9);
        Stroke { flow: stroke.flow * factor.max(1.0), ..stroke }
    }

    /// Each layer starts in another corner of its blocks, so that no side gets all the starts.
    // Orca: WipeTower.cpp::WipeTower::get_next_pos
    fn flip(&self, index: usize, row: &Row, block: usize) -> Flip {
        let start = self.layout.block_start(row, block, self.settings.line);
        let x = Some(self.layout.body.width);
        let y = Some(2.0 * start + row.depths[block]);
        match index % 4 {
            0 => Flip::default(),
            1 => Flip { x, y },
            2 => Flip { x, y: None },
            _ => Flip { x: None, y },
        }
    }

    /// Ends of the lines of a slot in X, and the middle of the first in Y.
    fn origin(&self, row: &Row, slot: &Slot, pitch: f64, line: f64) -> (f64, f64, f64) {
        let margin = (self.settings.line + line) / 2.0;
        let y = self.layout.block_start(row, slot.block, self.settings.line) + slot.start + pitch / 2.0;
        (margin, self.layout.body.width - margin, y)
    }

    /// The lines of a slot: how many there are, and their distance.
    fn lines(&self, row: &Row, slot: &Slot, line: f64) -> (usize, f64) {
        if row.contact[slot.block] && slot.pitch > line {
            // Closed, to hold on to as much as possible.
            let count = (slot.depth() / line + 1e-6).floor().max(1.0);
            return (count as usize, slot.depth() / count);
        }
        (slot.rows, slot.pitch)
    }

    /// Where a wipe starts, in tower coordinates.
    pub fn entry(&self, index: usize, row: &Row, change: &Change) -> DVec2 {
        let line = self.settings.wipe_line();
        let (_, pitch) = self.lines(row, &change.wipe, line);
        let (left, _, y) = self.origin(row, &change.wipe, pitch, line);
        self.flip(index, row, change.wipe.block).apply(DVec2::new(left, y))
    }

    pub fn is_interface(&self, row: &Row, change: &Change) -> bool {
        self.settings.handles_interfaces
            && !row.is_first
            && (!self.settings.primes_only || row.contact[change.wipe.block])
    }

    /// Whether the row below has gaps in a block.
    fn is_over_gaps(&self, index: usize, block: usize) -> bool {
        index > 0 && !self.layout.rows[index - 1].solid[block]
    }

    // Orca: WipeTower.cpp::WipeTower::toolchange_wipe_new, WipeTower2.cpp::WipeTower2::toolchange_Wipe
    pub fn wipe(&self, pen: &mut Pen, index: usize, row: &Row, change: &Change) {
        let settings = self.settings;
        let filament = pen.filament();
        let line = settings.wipe_line();
        let (rows, pitch) = self.lines(row, &change.wipe, line);
        let (left, right, y) = self.origin(row, &change.wipe, pitch, line);
        let is_contact = row.contact[change.wipe.block];
        let is_interface = self.is_interface(row, change);
        let normal = filament.temperature[usize::from(!row.is_first)];
        pen.flip = self.flip(index, row, change.wipe.block);
        pen.stroke = self.wipe_stroke(row);
        if settings.primes_only && self.is_over_gaps(index, change.wipe.block) {
            pen.stroke = self.bridging(pen.stroke);
        }

        if is_interface {
            // The change itself heats printers of the other design, and so does waiting beside the tower.
            let wait = !settings.primes_only && !settings.waits_beside;
            let (heater, tool) = (Heater::Nozzle, Cmd::CURRENT_TOOL);
            let celsius = filament.interface.temperature as f32;
            pen.push(Cmd::Temperature { heater, tool, celsius, wait });
            pen.go(DVec2::new(left - filament.interface.distance, y));
            pen.filament_by(filament.interface.extra_length, filament.unretract_speed);
        } else {
            if settings.primes_only && filament.cooled_by > 0.0 && !row.is_first {
                set_temperature(pen, normal);
            }
            pen.go(DVec2::new(left, y));
        }
        let target = match () {
            () if row.is_first => settings.first_speed,
            () if is_contact || is_interface => settings.wipe_speed.min(CONTACT_SPEED),
            () => settings.wipe_speed,
        };
        let mut speed = 0.0;
        for i in 0..rows {
            speed = RAMP.get(i).map_or_else(|| f64::min(target, speed + RAMP_STEP), |share| share * target);
            if i == 0 && settings.leaves_gaps && settings.hotend.is_none() && !is_contact && !is_interface {
                self.scrub(pen, right, speed);
            }
            let to = if i % 2 == 0 { right } else { left };
            let y = y + i as f64 * pitch;
            pen.draw(DVec2::new(to, y), speed);
            if i + 1 < rows {
                pen.draw(DVec2::new(to, y + pitch), speed);
            }
        }
        if is_interface && settings.cools_after_interfaces {
            set_temperature(pen, normal);
        }
        pen.stroke = self.stroke(row, settings.line);
    }

    /// Smooths the blob at the start of a wipe, which would otherwise end up at the gap in the wall.
    fn scrub(&self, pen: &mut Pen, right: f64, speed: f64) {
        let filament = pen.filament();
        let at = pen.at();
        let length = IRONED.min((right - at.x).max(0.0));
        let end = DVec2::new(at.x + length, at.y);
        pen.draw(end, speed);
        pen.pull(filament.retraction);
        pen.go_at(DVec2::new(end.x - 1.5 * length, at.y), IRON_SPEEDS[0]);
        let center = DVec2::new(end.x - length, at.y);
        pen.go_at(center, IRON_SPEEDS[1]);
        if self.settings.irons {
            // A square spiral without filament.
            let step = self.settings.line;
            let turns =
                (filament.ironing_area.sqrt().min(self.layout.body.width) / step / 2.0).ceil() as usize;
            for i in 1..=turns {
                let (r, inner) = (i as f64 * step, (i - 1) as f64 * step);
                for corner in [[r, -inner], [r, r], [-r, r], [-r, -r], [r, -r]] {
                    pen.go_at(center + DVec2::from(corner), IRON_SPEEDS[0]);
                }
            }
        }
        pen.go_at(end, speed);
        pen.unpull(filament.retraction, 0.0);
    }

    /// Fills what the changes leave of a block.
    // Orca: WipeTower.cpp::WipeTower::finish_block, finish_block_solid; WipeTower2.cpp::WipeTower2::finish_layer
    fn fill(&self, pen: &mut Pen, index: usize, row: &Row, block: usize) {
        let settings = self.settings;
        let line = settings.line;
        let depth = row.depths[block] - row.used[block];
        if depth < 0.5 * line {
            return;
        }
        let speed = self.finish_speed(row, settings.wipe_speed);
        let start = self.layout.block_start(row, block, line) + row.used[block];
        let (left, right) = (line, self.layout.body.width - line);
        pen.flip = self.flip(index, row, block);
        pen.stroke = self.stroke(row, line);
        let is_soluble = |c: &Change| {
            [c.wanted.from, c.wanted.to].iter().any(|f| settings.filaments[f.index()].is_soluble)
        };
        let next = self.layout.rows.get(index + 1);
        let carries_soluble = next.is_some_and(|r| r.changes.iter().any(is_soluble));
        if row.solid[block] || carries_soluble || depth < 2.0 * line {
            let pitch = if row.solid[block] { line } else { UNDER_SOLUBLE * line };
            let rows = (depth / pitch + 1e-6).floor().max(1.0);
            let pitch = depth / rows;
            for i in 0..rows as usize {
                let y = start + (i as f64 + 0.5) * pitch;
                let (from, to) = if i % 2 == 0 { (left, right) } else { (right, left) };
                if i == 0 {
                    pen.hop(DVec2::new(from, y));
                } else {
                    pen.draw(DVec2::new(from, y), speed);
                }
                pen.draw(DVec2::new(to, y), speed);
            }
            return;
        }
        let (bottom, top) = (start + line / 2.0, start + depth - line / 2.0);
        pen.hop(DVec2::new(left, bottom));
        for corner in [[right, bottom], [right, top], [left, top], [left, bottom]] {
            pen.draw(DVec2::from(corner), speed);
        }
        if self.is_over_gaps(index, block) {
            pen.stroke = self.bridging(pen.stroke);
        }
        let count = ((right - left) / settings.bridge - 1e-6).ceil().max(1.0) as usize;
        for i in 1..count {
            let x = left + (right - left) * i as f64 / count as f64;
            let (from, to) = if i % 2 == 1 { (bottom, top) } else { (top, bottom) };
            pen.go(DVec2::new(x, from));
            pen.draw(DVec2::new(x, to), speed);
        }
    }

    fn finish_speed(&self, row: &Row, speed: f64) -> f64 {
        match () {
            () if row.is_first => self.settings.first_speed,
            () if row.contact.contains(&true) => speed.min(CONTACT_SPEED),
            () => speed,
        }
    }

    /// mm between the loops of the brim, and how many there are.
    // Orca: WipeTower.cpp::WipeTower::finish_layer_new
    pub fn brim(&self) -> (f64, usize) {
        /// Wider than any bed. The place of the tower is checked with it, which then is an error.
        const MOST: usize = 3000;
        let height = self.layout.rows.first().map_or(MIN_BRIDGE_HEIGHT, |r| r.height);
        let spacing = section(self.settings.line, height) / height;
        let brim = self.settings.brim;
        let brim = if brim < 0.0 { wall::auto_brim(self.layout.body.height) } else { brim };
        (spacing, (((brim + spacing / 2.0) / spacing) as usize).min(MOST))
    }

    /// The outline of a row in tower coordinates.
    pub fn outline(&self, row: &Row) -> rslicer_geometry::Polygon {
        self.layout.body.outline(self.layout.span(row, self.settings.line), row.z)
    }

    fn walls(&self, pen: &mut Pen, index: usize, row: &Row) {
        let settings = self.settings;
        let speed = self.finish_speed(row, settings.wall_speed);
        let outline = self.outline(row);
        pen.flip = Flip::default();
        pen.stroke = self.stroke(row, settings.line);
        let entries: Vec<DVec2> = if settings.leaves_gaps {
            row.changes.iter().map(|c| self.entry(index, row, c)).collect()
        } else {
            vec![]
        };
        for line in wall::with_gaps(&outline, &entries, GAP_LINES * settings.line, pen.at()) {
            pen.hop(line[0]);
            pen.follow(&line, speed);
        }

        let (spacing, loops) = self.brim();
        let around = |pen: &mut Pen, outline: &rslicer_geometry::Ring| {
            for line in wall::with_gaps(&outline.to_polygon(), &[], 0.0, pen.at()) {
                pen.hop(line[0]);
                pen.follow(&line, speed);
            }
        };
        if row.is_first && settings.wall == WipeTowerWallType::Cone {
            // What the cone adds to the box is solid at the bed.
            let own = self.layout.body;
            let inside = wall::Body { wall: WipeTowerWallType::Rectangle, ..own }
                .outline(self.layout.span(row, settings.line), 0.0);
            let mut rest = outline.difference(&inside).offset(-spacing * UNITS_PER_MM);
            while !rest.is_empty() {
                rest.rings().for_each(|ring| around(pen, ring));
                rest = rest.offset(-spacing * UNITS_PER_MM);
            }
        }
        // Higher up, the brim turns into a chamfer.
        let first = &self.layout.rows[0];
        let is_as_deep = row.depths.iter().zip(&first.depths).all(|(a, b)| (a - b).abs() < 1e-6);
        let count = match index {
            0 => loops,
            _ if settings.primes_only && is_as_deep => {
                loops.min((CHAMFER / spacing) as usize).saturating_sub(index)
            }
            _ => 0,
        };
        for ring in wall::brim(&outline, count, spacing) {
            around(pen, &ring);
        }
    }

    /// Prints what of walls and loose fill has its turn after a change.
    pub fn finish(&self, pen: &mut Pen, index: usize, row: &Row, after: After) {
        let has_walls = row.walls_after == after.index();
        if has_walls && self.settings.walls_first {
            self.walls(pen, index, row);
        }
        for block in 0..row.fills_after.len() {
            if row.fills_after[block] == after.index() {
                self.fill(pen, index, row, block);
            }
        }
        if has_walls && !self.settings.walls_first {
            self.walls(pen, index, row);
        }
    }

    /// Pushes out what is in a nozzle that will have a rest. `next` is the nozzle that takes over, if that can vary.
    // Orca: WipeTower.cpp::WipeTower::ramming
    pub fn part(&self, pen: &mut Pen, index: usize, row: &Row, change: &Change, next: Option<u8>) {
        let settings = self.settings;
        let filament = pen.filament();
        let stays_at_extruder = kind(&change.wanted) == 1;
        let parting = filament.parting[kind(&change.wanted)];
        // The firmware gets the next nozzle ready between these.
        let nozzle = next.map_or(String::new(), |n| format!(" H{n}"));
        let announce = format!("M632 S{}{nozzle} M N", change.wanted.to.0);
        if stays_at_extruder {
            pen.text(&announce);
            if settings.precools && parting.precooled > 0 {
                set_temperature(pen, parting.precooled);
                pen.push(Cmd::Fan(Fan::Part, 100.0));
            }
            pen.text("M633");
        }
        let Some(slot) = &change.ram else { return };
        let line = settings.parting_line();
        let (rows, pitch) = self.lines(row, slot, line);
        let (left, right, y) = self.origin(row, slot, pitch, line);
        pen.flip = self.flip(index, row, slot.block);
        pen.stroke = self.stroke(row, line);
        if self.is_over_gaps(index, slot.block) {
            pen.stroke = self.bridging(pen.stroke);
        }
        let mut speed = parting.flow / (section(line, row.height) * pen.stroke.flow).max(1e-9);
        if row.is_first || row.contact[slot.block] {
            speed = speed.min(SOLID_PARTING_SPEED);
        }
        let rate = settings.cooling_rates.get(change.wanted.tools[0].index()).copied().unwrap_or(0.0);
        if !stays_at_extruder && settings.precools && parting.precooled > 0 && rate > 0.0 {
            // Slow enough to have cooled down at the end.
            let normal = filament.temperature[usize::from(!row.is_first)];
            let time = f64::from((normal - parting.precooled).max(0)) / rate;
            if time > 0.0 {
                speed = speed.min(rows as f64 * (right - left) / time);
            }
            set_temperature(pen, parting.precooled);
        }
        pen.hop(DVec2::new(left, y));
        for i in 0..rows {
            let to = if i % 2 == 0 { right } else { left };
            let y = y + i as f64 * pitch;
            pen.draw(DVec2::new(to, y), speed);
            if i + 1 < rows {
                pen.draw(DVec2::new(to, y + pitch), speed);
            }
        }
        if stays_at_extruder {
            pen.text(&announce);
        }
        if parting.travel_time > 0.0 {
            // Back between the lines until nothing oozes any more.
            let inner = [left + settings.line, right - settings.line];
            let whole = rows as f64 * (inner[1] - inner[0]);
            let mut rest = (2.0 * speed * parting.travel_time).min(whole);
            let speed = (rest / parting.travel_time).max(1.0);
            let mut to_right = rows % 2 == 0;
            for i in (0..rows).rev() {
                let y = y + (i as f64 + 0.5) * pitch;
                let length = rest.min(inner[1] - inner[0]);
                let (from, sign) = if to_right { (inner[0], 1.0) } else { (inner[1], -1.0) };
                pen.go_at(DVec2::new(from, y), speed);
                pen.go_at(DVec2::new(from + sign * length, y), speed);
                rest -= length;
                to_right = !to_right;
                if rest < 1e-3 {
                    break;
                }
            }
        }
        if stays_at_extruder {
            pen.text("M633");
        }
    }

    /// Pushes filament out ever faster, so that its tip gets thin. Then pulls it out if others share its hotend.
    // Orca: WipeTower2.cpp::WipeTower2::toolchange_Unload
    pub fn unload(&self, pen: &mut Pen, index: usize, row: &Row, slot: Option<&Slot>, next: i32) {
        let settings = self.settings;
        let filament = pen.filament();
        let normal = filament.temperature[usize::from(!row.is_first)];
        let hotend = settings.hotend;
        if let Some(hotend) = hotend.filter(|_| pen.is_started() || slot.is_some()) {
            // For quick ramming.
            self.set_current(pen, &hotend, 750);
        }
        let is_cold = hotend.is_some_and(|h| h.is_mmu3);
        if let (Some(ramming), Some(slot)) = (&filament.ramming, slot) {
            let (left, right, y) = self.origin(row, slot, slot.pitch, ramming.width);
            pen.flip = self.flip(index, row, slot.block);
            pen.hop(DVec2::new(left, y));
            if is_cold {
                // Pressure advance stays on until the filament is pulled out.
                set_temperature(pen, normal - COLD_RAMMING);
                pen.text("M591 S0");
                pen.push(Cmd::Dwell(1.5));
            } else if hotend.is_some() {
                pen.push(Cmd::PressureAdvance(0.0));
            }
            pen.stroke = self.stroke(row, ramming.width);
            pen.stroke.flow = 1.0;
            let section = section(ramming.width, row.height);
            let (mut to_right, mut line) = (true, 0);
            for &(flow, time) in &ramming.steps {
                let mut rest = flow * time / section;
                while rest > 1e-6 {
                    let end = if to_right { right } else { left };
                    let at = pen.at();
                    let length = rest.min((end - at.x).abs());
                    let sign = if to_right { 1.0 } else { -1.0 };
                    // Far faster than for printing: that is what makes the tip thin.
                    pen.push_out(DVec2::new(at.x + sign * length, at.y), flow / section);
                    rest -= length;
                    if (end - pen.at().x).abs() < 1e-5 {
                        if line + 1 == slot.rows {
                            break;
                        }
                        line += 1;
                        to_right = !to_right;
                        pen.go(DVec2::new(end, at.y + slot.pitch));
                    }
                }
            }
            pen.stroke = self.stroke(row, settings.line);
        } else if !pen.is_started() {
            return;
        }
        let Some(hotend) = hotend.filter(|_| settings.ramming) else { return };
        self.pull_out(pen, &hotend, next, is_cold);
    }

    /// Sets the current of the motor that moves filament, in mA.
    fn set_current(&self, pen: &mut Pen, hotend: &Hotend, current: u32) {
        if let Some(command) = hotend.current_command {
            pen.text(&format!("{command} E{current}"));
        }
    }

    fn pull_out(&self, pen: &mut Pen, hotend: &Hotend, next: i32, is_cold: bool) {
        let swap = &pen.filament().swap;
        let tube = hotend.cooling_tube_length;
        let to_tube = hotend.cooling_tube_retraction + tube / 2.0;
        if to_tube > 0.0 {
            pen.filament_by(-QUICK_PULL.min(to_tube), swap.unloading_speed_start);
            let speeds = [1.0, 0.5, 0.3];
            for (length, share) in shares((to_tube - QUICK_PULL).max(0.0)).into_iter().zip(speeds) {
                pen.filament_by(-length, share * swap.unloading_speed);
            }
        }
        let cools = swap.cooling_moves > 0 && tube > 0.0;
        // Cold filament needs some heat for its last cooling move.
        let is_late = is_cold && cools;
        if next > 0 && !is_late {
            set_temperature(pen, next);
        }
        let (left, right) = (self.settings.line, self.layout.body.width - self.settings.line);
        if cools {
            if is_cold {
                pen.push(Cmd::PressureAdvance(0.0));
            }
            let old = pen.at();
            let turn = if right - old.x > old.x - left { right } else { left };
            let [first, last] = swap.cooling_speeds;
            let step = (last - first) / (2.0 * swap.cooling_moves as f64 - 1.0);
            let stamp = swap.stamping_distance + tube / 2.0;
            for i in 0..swap.cooling_moves {
                if i > 0 && swap.stamping_distance > 0.0 {
                    let to = (old.x + 20.0 * (turn - old.x).signum()).clamp(left, right);
                    let quick = stamp.min(5.0);
                    self.feed_along(pen, to, stamp - quick, swap.stamping_speed, 200.0);
                    self.feed_along(pen, old.x, quick, swap.stamping_speed, self.settings.travel_speed);
                    pen.go(old);
                    pen.filament_by(-stamp, swap.unloading_speed);
                }
                if is_late && next > 0 && i + 1 == swap.cooling_moves {
                    set_temperature(pen, next);
                }
                let speed = first + step * 2.0 * i as f64;
                self.feed_along(pen, turn, tube, speed, LOADING_TRAVEL);
                self.feed_along(pen, old.x, -tube, speed + step, LOADING_TRAVEL);
            }
            pen.go(old);
        }
        if swap.delay > 0.0 {
            pen.push(Cmd::Dwell(swap.delay as f32));
        }
        let to_park = hotend.parking_retraction - hotend.cooling_tube_retraction - tube / 2.0;
        pen.filament_by(-to_park, PARK_SPEED);
        // What follows must not start before all of that is done.
        pen.push(Cmd::Dwell(0.0));
    }

    /// Feeds filament at some speed, while the nozzle goes towards `x` no faster than `max` mm/s.
    // Orca: WipeTower2.cpp::WipeTowerWriter2::load_move_x_advanced
    fn feed_along(&self, pen: &mut Pen, x: f64, e: f64, speed: f64, max: f64) {
        if e.abs() < 1e-6 {
            return;
        }
        let at = pen.at();
        let time = (e / speed).abs();
        let way = (x - at.x).clamp(-max * time, max * time);
        if way.abs() < 1e-3 {
            return pen.filament_by(e, speed);
        }
        pen.feed(DVec2::new(at.x + way, at.y), e, way.abs() / time);
    }

    /// Pushes the next filament from where it was parked to the nozzle.
    // Orca: WipeTower2.cpp::WipeTower2::toolchange_Load
    pub fn load(&self, pen: &mut Pen, at: DVec2) {
        pen.go(at);
        let Some(hotend) = self.settings.hotend.filter(|_| self.settings.ramming) else { return };
        if hotend.is_mmu3 {
            pen.text("M591 R");
        }
        let length = hotend.parking_retraction + hotend.extra_loading;
        if length <= 0.0 {
            return;
        }
        let swap = &pen.filament().swap;
        let (left, right) = (0.75 * self.settings.line, self.layout.body.width - 0.75 * self.settings.line);
        let turn = if at.x - left < right - at.x { right } else { left };
        let [most, start, end] = shares(length);
        pen.filament_by(start, swap.loading_speed_start);
        self.feed_along(pen, turn, most, swap.loading_speed, LOADING_TRAVEL);
        self.feed_along(pen, at.x, end, 0.1 * swap.loading_speed, LOADING_TRAVEL);
        pen.go(at);
        self.set_current(pen, &hotend, 550);
    }
}

fn set_temperature(pen: &mut Pen, celsius: i32) {
    let (heater, tool) = (Heater::Nozzle, Cmd::CURRENT_TOOL);
    pen.push(Cmd::Temperature { heater, tool, celsius: celsius as f32, wait: false });
}
